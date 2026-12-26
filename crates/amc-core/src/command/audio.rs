use super::{FfmpegCommandBuilder, sanitize_ffmpeg_channel_layout};
use crate::audio_routing::{
    AudioChannelOperation, AudioRoutingConfig, AudioTrackEncoding, ChannelDownmix,
};
use crate::metadata::MediaMetadata;
use crate::preset::{CodecAudioFormat, CodecContainer, ExportPreset, PresetOptions};

impl FfmpegCommandBuilder {
    pub(super) fn apply_audio_routing(
        args: &mut Vec<String>,
        preset: ExportPreset,
        routing: &AudioRoutingConfig,
        options: &PresetOptions,
        source_metadata: Option<&MediaMetadata>,
    ) {
        let enabled = routing.enabled_tracks();

        // Remove default `-map 0:a?` / `-map 0:a` (and `-map 0` for stream copy -> re-map video explicitly)
        let mut i = 0;
        let mut removed_whole_map = false;
        while i < args.len() {
            if args[i] == "-map" && i + 1 < args.len() {
                let target = args[i + 1].as_str();
                if target == "0:a?" || target == "0:a" {
                    args.drain(i..=i + 1);
                    continue;
                }
                if target == "0" && preset == ExportPreset::StreamCopy {
                    args.drain(i..=i + 1);
                    removed_whole_map = true;
                    continue;
                }
            }
            i += 1;
        }
        if removed_whole_map {
            args.extend(["-map".into(), "0:v?".into()]);
        } else if preset != ExportPreset::AudioOnly {
            // Custom1..10 presets may omit `-map` altogether; preserve primary video before
            // adding explicit audio maps so FFmpeg doesn't disable automatic video selection.
            Self::ensure_explicit_primary_maps(args, false);
        }

        if routing.mute_all || (enabled.is_empty() && routing.channel_operation.is_none()) {
            // AudioOnly already emits `-vn`; adding `-an` would leave zero output streams.
            if preset == ExportPreset::AudioOnly {
                return;
            }
            // Strip existing audio codec/bitrate flags so FFmpeg doesn't warn on `-an`
            let mut j = 0;
            while j < args.len() {
                if matches!(
                    args[j].as_str(),
                    "-c:a" | "-b:a" | "-ar" | "-ac"
                ) && j + 1 < args.len()
                {
                    args.drain(j..=j + 1);
                    continue;
                }
                j += 1;
            }
            if !args.iter().any(|a| a == "-an") {
                args.push("-an".into());
            }
            return;
        }

        if let Some(op) = &routing.channel_operation {
            let passthrough = preset == ExportPreset::StreamCopy;
            if passthrough {
                Self::promote_audio_copy_to_aac(args, options);
            }
            match op {
                AudioChannelOperation::MergeToStereo(indices) if indices.len() >= 2 => {
                    let inputs: String = indices.iter().map(|i| format!("[0:a:{i}]")).collect();
                    let all_mono = source_metadata
                        .map(|meta| {
                            indices.iter().all(|&idx| {
                                meta.audio_streams
                                    .get(idx)
                                    .and_then(|s| s.channels)
                                    .unwrap_or(1)
                                    == 1
                            })
                        })
                        .unwrap_or(true);
                    let graph = if indices.len() == 2 && all_mono {
                        // Two 1-channel mono streams produce c0 (L) and c1 (R).
                        format!("{inputs}amerge=inputs=2,pan=stereo|c0=c0|c1=c1[amc_aout]")
                    } else {
                        // Multi-channel or >2 tracks: mix down cleanly into stereo without dropping tracks 3+.
                        format!(
                            "{inputs}amix=inputs={}:duration=longest:normalize=0,aformat=channel_layouts=stereo[amc_aout]",
                            indices.len()
                        )
                    };
                    args.extend([
                        "-filter_complex".into(),
                        graph,
                        "-map".into(),
                        "[amc_aout]".into(),
                    ]);
                    if passthrough {
                        args.extend(["-c:a:0".into(), "aac".into(), "-b:a:0".into(), "256k".into()]);
                    }
                    return;
                }
                AudioChannelOperation::SplitToMono {
                    stream_index,
                    layout,
                } => {
                    let eff_layout = if layout.trim().is_empty() {
                        "stereo"
                    } else {
                        sanitize_ffmpeg_channel_layout(layout).unwrap_or("stereo")
                    };
                    let ch_count = Self::channel_count_for_layout(
                        eff_layout,
                        source_metadata
                            .and_then(|m| m.audio_streams.get(*stream_index))
                            .and_then(|s| s.channels),
                    );
                    if ch_count <= 1 {
                        // Single-channel input: avoid `channelsplit` with 2 output pads (which
                        // crashes FFmpeg) and pass through as a single mono stream.
                        let graph =
                            format!("[0:a:{stream_index}]aformat=channel_layouts=mono[amc_aout]");
                        args.extend([
                            "-filter_complex".into(),
                            graph,
                            "-map".into(),
                            "[amc_aout]".into(),
                        ]);
                        if passthrough {
                            args.extend([
                                "-c:a:0".into(),
                                "aac".into(),
                                "-b:a:0".into(),
                                "256k".into(),
                            ]);
                        }
                    } else if ch_count == 2 {
                        let graph = format!(
                            "[0:a:{stream_index}]channelsplit=channel_layout={eff_layout}[splitL][splitR];[splitL]aformat=channel_layouts=mono[L];[splitR]aformat=channel_layouts=mono[R]"
                        );
                        args.extend([
                            "-filter_complex".into(),
                            graph,
                            "-map".into(),
                            "[L]".into(),
                            "-map".into(),
                            "[R]".into(),
                        ]);
                        if passthrough {
                            args.extend([
                                "-c:a:0".into(),
                                "aac".into(),
                                "-b:a:0".into(),
                                "256k".into(),
                                "-c:a:1".into(),
                                "aac".into(),
                                "-b:a:1".into(),
                                "256k".into(),
                            ]);
                        }
                    } else {
                        // Surround / multi-channel layout: emit one mono output per channel so
                        // `channelsplit` matches the exact channel count and drops no channels.
                        let raw_pads: String =
                            (0..ch_count).map(|c| format!("[split{c}]")).collect();
                        let mut parts = vec![format!(
                            "[0:a:{stream_index}]channelsplit=channel_layout={eff_layout}{raw_pads}"
                        )];
                        for c in 0..ch_count {
                            parts.push(format!(
                                "[split{c}]aformat=channel_layouts=mono[ch{c}]"
                            ));
                        }
                        args.extend(["-filter_complex".into(), parts.join(";")]);
                        for c in 0..ch_count {
                            args.extend(["-map".into(), format!("[ch{c}]")]);
                            if passthrough {
                                args.extend([
                                    format!("-c:a:{c}"),
                                    "aac".into(),
                                    format!("-b:a:{c}"),
                                    "256k".into(),
                                ]);
                            }
                        }
                    }
                    return;
                }
                AudioChannelOperation::SwapChannels(stream_index) => {
                    let graph = format!("[0:a:{stream_index}]pan=stereo|c0=c1|c1=c0[amc_aout]");
                    args.extend([
                        "-filter_complex".into(),
                        graph,
                        "-map".into(),
                        "[amc_aout]".into(),
                    ]);
                    if passthrough {
                        args.extend(["-c:a:0".into(), "aac".into(), "-b:a:0".into(), "256k".into()]);
                    }
                    return;
                }
                AudioChannelOperation::ExtractChannel {
                    stream_index,
                    channel_index,
                } => {
                    let graph = format!("[0:a:{stream_index}]pan=mono|c0=c{channel_index}[amc_aout]");
                    args.extend([
                        "-filter_complex".into(),
                        graph,
                        "-map".into(),
                        "[amc_aout]".into(),
                    ]);
                    if passthrough {
                        args.extend(["-c:a:0".into(), "aac".into(), "-b:a:0".into(), "256k".into()]);
                    }
                    return;
                }
                _ => {}
            }
        }

        if routing.mixdown_to_stereo && enabled.len() >= 2 {
            let passthrough = preset == ExportPreset::StreamCopy;
            Self::promote_audio_copy_to_aac(args, options);
            let inputs: String = enabled
                .iter()
                .map(|t| format!("[0:a:{}]", t.source_audio_index))
                .collect();
            let graph = format!(
                "{inputs}amix=inputs={}:duration=longest:normalize=0,aformat=channel_layouts=stereo[amc_aout]",
                enabled.len()
            );
            args.extend(["-filter_complex".into(), graph, "-map".into(), "[amc_aout]".into()]);
            if passthrough {
                args.extend(["-c:a:0".into(), "aac".into(), "-b:a:0".into(), "256k".into()]);
            }
            return;
        }

        let mut needs_audio_reencode = false;
        let passthrough_default = preset == ExportPreset::StreamCopy;
        for (out_idx, track) in enabled.iter().enumerate() {
            args.extend([
                "-map".into(),
                format!("0:a:{}", track.source_audio_index),
            ]);
            let is_downmixed = track.downmix != ChannelDownmix::Original;
            if let Some(ch) = track.downmix.channel_count() {
                needs_audio_reencode = true;
                args.extend([format!("-ac:a:{out_idx}"), ch.to_string()]);
            }
            match track.encoding {
                AudioTrackEncoding::Preset => {
                    if passthrough_default && is_downmixed {
                        args.extend([
                            format!("-c:a:{out_idx}"),
                            "aac".into(),
                            format!("-b:a:{out_idx}"),
                            "256k".into(),
                        ]);
                    }
                }
                AudioTrackEncoding::Copy => {
                    if !is_downmixed {
                        args.extend([format!("-c:a:{out_idx}"), "copy".into()]);
                    } else if passthrough_default {
                        args.extend([
                            format!("-c:a:{out_idx}"),
                            "aac".into(),
                            format!("-b:a:{out_idx}"),
                            "256k".into(),
                        ]);
                    }
                }
                enc => {
                    if let Some(kbps) = enc.aac_bitrate_kbps() {
                        args.extend([
                            format!("-c:a:{out_idx}"),
                            "aac".into(),
                            format!("-b:a:{out_idx}"),
                            format!("{kbps}k"),
                        ]);
                    }
                }
            }
            if let Some(title) = track.custom_title.as_deref().filter(|t| !t.trim().is_empty()) {
                args.extend([
                    format!("-metadata:s:a:{out_idx}"),
                    format!("title={}", title.trim()),
                ]);
            }
        }
        if needs_audio_reencode && !passthrough_default {
            // Only promote global `-c:a copy` / `-c copy` so explicit per-track `-c:a:<n> copy`
            // on non-downmixed tracks is preserved.
            Self::promote_audio_copy_to_aac_inner(args, options, false);
        }
    }

    pub(super) fn promote_audio_copy_to_aac(args: &mut Vec<String>, options: &PresetOptions) {
        Self::promote_audio_copy_to_aac_inner(args, options, true);
    }

    pub(super) fn promote_audio_copy_to_aac_inner(
        args: &mut Vec<String>,
        options: &PresetOptions,
        promote_per_stream: bool,
    ) {
        let bitrate = options.audio_bitrate.ffmpeg_value();
        let mut i = 0;
        while i + 1 < args.len() {
            if args[i] == "-c" && args[i + 1] == "copy" {
                args[i] = "-c:v".into();
                args.insert(i + 2, "-c:a".into());
                args.insert(i + 3, "aac".into());
                args.insert(i + 4, "-b:a".into());
                args.insert(i + 5, bitrate.into());
                i += 6;
                continue;
            }
            if args[i] == "-c:a" && args[i + 1] == "copy" {
                args[i + 1] = "aac".into();
                args.insert(i + 2, "-b:a".into());
                args.insert(i + 3, bitrate.into());
                i += 4;
                continue;
            }
            if promote_per_stream
                && let Some(stream_suffix) = args[i].strip_prefix("-c:a:")
                && !stream_suffix.is_empty()
                && args[i + 1] == "copy"
            {
                let bitrate_flag = format!("-b:a:{stream_suffix}");
                args[i + 1] = "aac".into();
                args.insert(i + 2, bitrate_flag);
                args.insert(i + 3, bitrate.into());
                i += 4;
                continue;
            }
            i += 1;
        }
    }

    pub(super) fn inject_audio_filter(args: &mut Vec<String>, audio_filter: &str, options: &PresetOptions) {
        // Cannot apply audio filters when audio codec is stream-copied; promote to AAC.
        Self::promote_audio_copy_to_aac(args, options);

        // If an audio `-filter_complex` already exists, splice inside it instead of emitting `-af`
        // (FFmpeg rejects `-af` and `-filter_complex` together on the same audio stream).
        if let Some(fc_idx) = args.iter().position(|a| a == "-filter_complex")
            && fc_idx + 1 < args.len()
        {
            let graph = args[fc_idx + 1].clone();
            if graph.ends_with("[amc_aout]") {
                let prefix = graph.trim_end_matches("[amc_aout]");
                args[fc_idx + 1] = format!("{prefix},{audio_filter}[amc_aout]");
                return;
            }
            if let Some(split_pos) = graph.find("channelsplit=") {
                // SplitToMono: apply upstream of channelsplit so L/R share linked loudness/gain/fades.
                let mut updated = String::with_capacity(graph.len() + audio_filter.len() + 1);
                updated.push_str(&graph[..split_pos]);
                updated.push_str(audio_filter);
                updated.push(',');
                updated.push_str(&graph[split_pos..]);
                args[fc_idx + 1] = updated;
                return;
            }
            if graph.contains("[silentsrc]") || graph.contains("[silent0]") {
                // Synthetic silence-only broadcast track: no source audio to filter.
                return;
            }
            if graph.contains("[mono0]") {
                // Broadcast mono PCM split: apply audio filters upstream on each `[<input>:a:<n>]`
                // source pad immediately before `aresample`/`asplit`/`pan=mono`/`aformat` so
                // multiple injected filters (adelay, atempo, volume, apad/atrim, afade, loudnorm)
                // execute in FIFO order while keeping 48 kHz s32 mono PCM output.
                let mut parts: Vec<String> = graph.split(';').map(str::to_string).collect();
                let mut spliced = false;
                for part in &mut parts {
                    let is_input_audio_pad = part.starts_with('[')
                        && part.find(']').is_some_and(|close| {
                            let inside = &part[1..close];
                            inside
                                .split_once(":a:")
                                .is_some_and(|(inp, _)| {
                                    !inp.is_empty() && inp.bytes().all(|b| b.is_ascii_digit())
                                })
                        });
                    if is_input_audio_pad
                        && let Some(close_bracket) = part.find(']')
                        && !part.contains("volume=0")
                    {
                        let tail = &part[close_bracket + 1..];
                        let anchor = ["aresample=", "asplit=", "pan=mono|", "aformat="]
                            .iter()
                            .filter_map(|needle| tail.find(needle))
                            .min()
                            .map(|offset| close_bracket + 1 + offset)
                            .unwrap_or(close_bracket + 1);
                        let mut next = String::with_capacity(part.len() + audio_filter.len() + 1);
                        next.push_str(&part[..anchor]);
                        next.push_str(audio_filter);
                        next.push(',');
                        next.push_str(&part[anchor..]);
                        *part = next;
                        spliced = true;
                    }
                }
                if spliced {
                    args[fc_idx + 1] = parts.join(";");
                    return;
                }
            }
        }

        if let Some(af_idx) = args.iter().position(|a| a == "-af")
            && af_idx + 1 < args.len()
        {
            args[af_idx + 1] = format!("{},{audio_filter}", args[af_idx + 1]);
        } else {
            args.push("-af".into());
            args.push(audio_filter.to_string());
        }
    }


    pub(super) fn channel_count_for_layout(layout: &str, probed_channels: Option<u32>) -> usize {
        let lower = layout.trim().to_ascii_lowercase();
        let from_name = match lower.as_str() {
            "mono" | "1.0" => Some(1),
            "stereo" | "2.0" => Some(2),
            "2.1" | "3.0" | "3.0(back)" => Some(3),
            "4.0" | "quad" | "quad(side)" | "3.1" => Some(4),
            "5.0" | "5.0(side)" | "4.1" => Some(5),
            "5.1" | "5.1(side)" | "6.0" | "6.0(front)" | "hexagonal" => Some(6),
            "6.1" | "6.1(back)" | "6.1(front)" | "7.0" | "7.0(front)" => Some(7),
            "7.1" | "7.1(wide)" | "7.1(wide-side)" | "octagonal" => Some(8),
            _ => lower
                .strip_suffix(" channels")
                .or_else(|| lower.strip_suffix("ch"))
                .and_then(|n| n.trim().parse::<usize>().ok()),
        };
        from_name
            .or_else(|| probed_channels.map(|c| c as usize))
            .unwrap_or(2)
            .max(1)
    }

    /// Replaces generic `-map 0:a?` / `-map 0:a` with explicit decodable stream indices when the
    /// source contains unsupported audio codecs (e.g. Apple `apac` spatial audio).
    pub(super) fn filter_unsupported_audio_streams(args: &mut Vec<String>, meta: &MediaMetadata) {
        if meta.audio_streams.is_empty() || meta.audio_streams.iter().all(|s| s.is_decodable()) {
            return;
        }
        let mut audio_map_indices = Vec::new();
        for i in 0..args.len().saturating_sub(1) {
            if args[i] == "-map" && (args[i + 1] == "0:a?" || args[i + 1] == "0:a") {
                audio_map_indices.push(i);
            }
        }
        if audio_map_indices.is_empty() {
            return;
        }
        let decodable_positions: Vec<usize> = meta
            .audio_streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_decodable())
            .map(|(idx, _)| idx)
            .collect();

        for &idx in audio_map_indices.iter().rev() {
            args.drain(idx..=idx + 1);
            if !decodable_positions.is_empty() {
                let mut insert_at = idx;
                for &pos in &decodable_positions {
                    args.insert(insert_at, "-map".into());
                    args.insert(insert_at + 1, format!("0:a:{pos}"));
                    insert_at += 2;
                }
            }
        }

        if decodable_positions.is_empty() {
            let mut j = 0;
            while j < args.len() {
                if matches!(args[j].as_str(), "-c:a" | "-b:a" | "-ar" | "-ac")
                    && j + 1 < args.len()
                {
                    args.drain(j..=j + 1);
                    continue;
                }
                j += 1;
            }
            if !args.iter().any(|a| a == "-an") {
                args.push("-an".into());
            }
        }
    }

    /// Splits decodable source audio streams into `target_channels` discrete 48 kHz mono PCM
    /// streams for SMPTE OP1a/RDD9 broadcast MXF presets (`TvAvcIntra`, `XdcamHd422`), padding
    /// missing channels with silence via `volume=0` (or `aevalsrc=0` when audio-less).
    pub(super) fn apply_broadcast_mono_pcm_split(
        args: &mut Vec<String>,
        meta: &MediaMetadata,
        duration: Option<f64>,
        target_channels: usize,
    ) {
        Self::apply_broadcast_mono_pcm_split_for_positions(args, meta, duration, target_channels, None);
    }

    pub(super) fn apply_broadcast_mono_pcm_split_for_positions(
        args: &mut Vec<String>,
        meta: &MediaMetadata,
        duration: Option<f64>,
        target_channels: usize,
        selected_positions: Option<&[usize]>,
    ) {
        if target_channels == 0 || args.iter().any(|a| a == "-filter_complex") {
            return;
        }
        // Remove generic audio map and `-ac` so each mono stream is mapped individually.
        let mut i = 0;
        while i < args.len() {
            if i + 1 < args.len()
                && ((args[i] == "-map" && (args[i + 1] == "0:a?" || args[i + 1] == "0:a"))
                    || args[i] == "-ac")
            {
                args.drain(i..=i + 1);
                continue;
            }
            i += 1;
        }

        let decodable: Vec<(usize, usize)> = if let Some(selected) = selected_positions {
            selected
                .iter()
                .filter_map(|&pos| {
                    meta.audio_streams
                        .get(pos)
                        .filter(|s| s.is_decodable())
                        .map(|s| (pos, s.channels.unwrap_or(2).max(1) as usize))
                })
                .collect()
        } else {
            meta.audio_streams
                .iter()
                .enumerate()
                .filter(|(_, s)| s.is_decodable())
                .map(|(pos, s)| (pos, s.channels.unwrap_or(2).max(1) as usize))
                .collect()
        };

        let mut filter_parts = Vec::new();
        let mut maps = Vec::new();

        if decodable.is_empty() {
            let dur_str = duration
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(|d| format!("{:.3}", d + 1.0))
                .unwrap_or_else(|| "3600".to_string());
            filter_parts.push(format!("aevalsrc=0:c=mono:s=48000:d={dur_str}[silentsrc]"));
            if target_channels == 1 {
                maps.extend(["-map".into(), "[silentsrc]".into()]);
            } else {
                let labels: String = (0..target_channels)
                    .map(|idx| format!("[silent{idx}]"))
                    .collect();
                filter_parts.push(format!("[silentsrc]asplit={target_channels}{labels}"));
                for idx in 0..target_channels {
                    maps.extend(["-map".into(), format!("[silent{idx}]")]);
                }
            }
            args.extend(["-filter_complex".into(), filter_parts.join(";")]);
            args.extend(maps);
            if !args.iter().any(|a| a == "-shortest") {
                args.push("-shortest".into());
            }
            return;
        }

        let mut mono_labels = Vec::new();
        for (audio_pos, ch_count) in &decodable {
            if mono_labels.len() >= target_channels {
                break;
            }
            if *ch_count == 1 {
                let out = format!("mono{}", mono_labels.len());
                filter_parts.push(format!(
                    "[0:a:{audio_pos}]aformat=sample_fmts=s32:sample_rates=48000:channel_layouts=mono[{out}]"
                ));
                mono_labels.push(out);
            } else {
                let take = (*ch_count).min(target_channels - mono_labels.len());
                let split_labels: Vec<String> = (0..take)
                    .map(|c| format!("s{audio_pos}c{c}"))
                    .collect();
                if take == 1 {
                    let out = format!("mono{}", mono_labels.len());
                    filter_parts.push(format!(
                        "[0:a:{audio_pos}]pan=mono|c0=c0,aformat=sample_fmts=s32:sample_rates=48000:channel_layouts=mono[{out}]"
                    ));
                    mono_labels.push(out);
                } else {
                    let joined: String = split_labels.iter().map(|l| format!("[{l}]")).collect();
                    filter_parts.push(format!("[0:a:{audio_pos}]asplit={take}{joined}"));
                    for (c, lbl) in split_labels.iter().enumerate() {
                        let out = format!("mono{}", mono_labels.len());
                        filter_parts.push(format!(
                            "[{lbl}]pan=mono|c0=c{c},aformat=sample_fmts=s32:sample_rates=48000:channel_layouts=mono[{out}]"
                        ));
                        mono_labels.push(out);
                    }
                }
            }
        }

        if mono_labels.len() < target_channels && !mono_labels.is_empty() {
            let needed = target_channels - mono_labels.len();
            let first = mono_labels[0].clone();
            let dup_main = format!("{first}_keep");
            let dup_sil = format!("{first}_silsrc");
            filter_parts.push(format!("[{first}]asplit=2[{dup_main}][{dup_sil}]"));
            mono_labels[0] = dup_main;
            if needed == 1 {
                let out = format!("mono{}", mono_labels.len());
                filter_parts.push(format!("[{dup_sil}]volume=0[{out}]"));
                mono_labels.push(out);
            } else {
                let mut sil_outs = Vec::new();
                for _ in 0..needed {
                    let out = format!("mono{}", mono_labels.len());
                    sil_outs.push(out.clone());
                    mono_labels.push(out);
                }
                let joined: String = sil_outs.iter().map(|l| format!("[{l}]")).collect();
                filter_parts.push(format!("[{dup_sil}]volume=0,asplit={needed}{joined}"));
            }
        }

        for lbl in mono_labels.iter().take(target_channels) {
            maps.extend(["-map".into(), format!("[{lbl}]")]);
        }
        args.extend(["-filter_complex".into(), filter_parts.join(";")]);
        args.extend(maps);
    }

    pub(super) fn append_audio_args(
        args: &mut Vec<String>,
        format: CodecAudioFormat,
        container: CodecContainer,
        options: &PresetOptions,
    ) {
        let resolved = match (format, container) {
            // Opus requires MKV in this preset container set; PCM (`pcm_s24le`) is rejected by MP4 muxer.
            (CodecAudioFormat::Opus, CodecContainer::Mp4 | CodecContainer::Mov) => {
                CodecAudioFormat::Aac
            }
            (CodecAudioFormat::Pcm24, CodecContainer::Mp4) => CodecAudioFormat::Aac,
            _ => format,
        };
        match resolved {
            CodecAudioFormat::Aac => {
                args.extend([
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    options.audio_bitrate.ffmpeg_value().into(),
                ]);
            }
            CodecAudioFormat::Opus => {
                args.extend([
                    "-c:a".into(),
                    "libopus".into(),
                    "-b:a".into(),
                    options.audio_bitrate.ffmpeg_value().into(),
                ]);
            }
            CodecAudioFormat::Pcm24 => {
                args.extend(["-c:a".into(), "pcm_s24le".into()]);
            }
            CodecAudioFormat::Copy => {
                args.extend(["-c:a".into(), "copy".into()]);
            }
        }
    }
}

use crate::adjustments::{MediaAdjustments, ReplacementAudioMode};
use crate::audio_routing::{
    AudioChannelOperation, AudioRoutingConfig, AudioTrackEncoding, ChannelDownmix,
};
use crate::cinema::ImageSequenceImport;
use crate::crop::CropRect;
use crate::filename::{
    DEFAULT_FILENAME_TEMPLATE, FileNameProcessingSettings, render_filename_stem_full,
};
use crate::loudness::{LoudnessConfig, LoudnessMeasurement};
use crate::metadata::MediaMetadata;
use crate::metadata_edit::{MetadataEdits, TimecodeMode, offset_timecode_by_seconds};
use crate::mxf_broadcast::StreamCopyEndCut;
use crate::preset::{
    AnimatedStillFormat, AudioOnlyFormat, CodecAudioFormat, CodecContainer, DnxHrContainer,
    ExportPreset, HardwareAccel, PresetOptions, ProxyCodec, TvFramerateMode, parse_shell_args,
};
use crate::subtitle_routing::{SubtitleRoutingConfig, SubtitleTrackRoute, SubtitleTrackSource};
use crate::subtitles::{
    SubtitleAttachment, SubtitleAttachmentPlan, SubtitleMappingPlan, SubtitleMode,
};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CommandBuildError {
    #[error("End trim ({end:.3}s) must be greater than start trim ({start:.3}s)")]
    InvalidTrimRange { start: f64, end: f64 },
    #[error("{0}")]
    IncompatibleAdjustments(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrimPlan {
    pub start: Option<f64>,
    pub end: Option<f64>,
}

impl TrimPlan {
    pub fn normalized(start: Option<f64>, end: Option<f64>) -> Result<Self, CommandBuildError> {
        let start = start.filter(|v| v.is_finite() && *v > 0.0005);
        let end = end.filter(|v| v.is_finite() && *v > 0.0005);
        if let (Some(s), Some(e)) = (start, end)
            && e <= s {
                return Err(CommandBuildError::InvalidTrimRange { start: s, end: e });
            }
        Ok(Self { start, end })
    }

    pub fn effective_duration(&self, source_duration: Option<f64>) -> Option<f64> {
        let start = self.start.unwrap_or(0.0);
        match (self.end, source_duration) {
            (Some(e), _) => Some((e - start).max(0.0)),
            (None, Some(dur)) => Some((dur - start).max(0.0)),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FfmpegCommand {
    pub args: Vec<String>,
    pub output_path: PathBuf,
    pub effective_duration: Option<f64>,
    pub source_fps: Option<f64>,
}

impl FfmpegCommand {
    /// Renders this command as a copy-pasteable POSIX shell command line.
    pub fn to_shell_string(&self, ffmpeg_bin: &str) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(shell_quote_arg(ffmpeg_bin));
        for arg in &self.args {
            parts.push(shell_quote_arg(arg));
        }
        parts.join(" ")
    }
}

/// Quotes a single shell argument only when needed for safe copy-paste into bash/zsh.
pub fn shell_quote_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'+' | b'=' | b'@')
        })
    {
        return arg.to_string();
    }
    let escaped = arg.replace('\'', r"'\''");
    format!("'{escaped}'")
}

/// Validates and canonicalizes an FFmpeg channel layout name against an explicit allowlist,
/// preventing filtergraph injection when interpolated into `channelsplit=channel_layout=...`.
pub fn sanitize_ffmpeg_channel_layout(layout: &str) -> Option<&'static str> {
    match layout.trim().to_ascii_lowercase().as_str() {
        "mono" => Some("mono"),
        "1.0" => Some("1.0"),
        "stereo" => Some("stereo"),
        "2.0" => Some("2.0"),
        "2.1" => Some("2.1"),
        "3.0" => Some("3.0"),
        "3.0(back)" => Some("3.0(back)"),
        "4.0" => Some("4.0"),
        "quad" => Some("quad"),
        "quad(side)" => Some("quad(side)"),
        "3.1" => Some("3.1"),
        "5.0" => Some("5.0"),
        "5.0(side)" => Some("5.0(side)"),
        "4.1" => Some("4.1"),
        "5.1" => Some("5.1"),
        "5.1(side)" => Some("5.1(side)"),
        "6.0" => Some("6.0"),
        "6.0(front)" => Some("6.0(front)"),
        "hexagonal" => Some("hexagonal"),
        "6.1" => Some("6.1"),
        "6.1(back)" => Some("6.1(back)"),
        "6.1(front)" => Some("6.1(front)"),
        "7.0" => Some("7.0"),
        "7.0(front)" => Some("7.0(front)"),
        "7.1" => Some("7.1"),
        "7.1(wide)" => Some("7.1(wide)"),
        "7.1(wide-side)" => Some("7.1(wide-side)"),
        "octagonal" => Some("octagonal"),
        "hexadecagonal" => Some("hexadecagonal"),
        _ => None,
    }
}

#[derive(Debug, Default, Clone)]
pub struct CommandExtras<'a> {
    pub crop: Option<&'a CropRect>,
    pub adjustments: Option<&'a MediaAdjustments>,
    pub audio_routing: Option<&'a AudioRoutingConfig>,
    pub subtitle_routing: Option<&'a SubtitleRoutingConfig>,
    pub loudness: Option<&'a LoudnessConfig>,
    pub loudness_measurement: Option<&'a LoudnessMeasurement>,
    pub metadata_edits: Option<&'a MetadataEdits>,
    pub comment: Option<&'a str>,
    pub subtitle: Option<&'a SubtitleAttachment>,
    pub image_sequence: Option<&'a ImageSequenceImport>,
    /// Preserve source subtitle tracks when no external subtitle attachment overrides them.
    pub keep_subtitles: bool,
    /// Number of non-image Matroska attachment streams (`0:t:<n>`) for tag restoration when stripping metadata.
    pub source_attachment_count: Option<usize>,
    /// Optional source video frame rate for frame-count progress fallback on stream-copy jobs.
    pub source_fps: Option<f64>,
    /// Optional clean B-frame end-cut decision probed via `framecrc` for Stream Copy trims.
    pub stream_copy_end_cut: Option<StreamCopyEndCut>,
    /// Probed source subtitle stream codecs (used to skip bitmap subs when encoding `mov_text`/`webvtt`).
    pub source_subtitle_codecs: Vec<String>,
    /// Optional probed source metadata for auto-deinterlacing, untagged SDR color-matrix protection,
    /// undecodable audio stream filtering, broadcast mono PCM splitting, `loudnorm` sample-rate
    /// preservation, and trimmed source timecode offsetting.
    pub source_metadata: Option<&'a MediaMetadata>,
    /// Optional background image for classic FFmpeg Waveform Video styles.
    pub waveform_background_image: Option<&'a Path>,
}

pub struct FfmpegCommandBuilder;

impl FfmpegCommandBuilder {
    pub fn desqueeze_filter(max_short_edge: Option<u32>) -> String {
        let base = "scale='trunc(ih*dar/2)*2:trunc(ih/2)*2',setsar=1/1";
        match max_short_edge {
            Some(max) => format!(
                "{base},scale=w='if(lte(iw,ih),min({max},iw),-2)':h='if(lte(iw,ih),-2,min({max},ih))'"
            ),
            None => base.to_string(),
        }
    }

    pub fn desqueeze_forced_16x9(width: u32, height: u32) -> String {
        format!(
            "scale='trunc(ih*dar/2)*2:trunc(ih/2)*2',setsar=1/1,scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:-1:-1:color=black"
        )
    }

    pub fn build(
        input: &Path,
        output: &Path,
        preset: ExportPreset,
        options: &PresetOptions,
        trim: &TrimPlan,
        source_duration: Option<f64>,
    ) -> Result<FfmpegCommand, CommandBuildError> {
        Self::build_with_crop(input, output, preset, options, trim, None, None, source_duration)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_with_crop(
        input: &Path,
        output: &Path,
        preset: ExportPreset,
        options: &PresetOptions,
        trim: &TrimPlan,
        crop: Option<&CropRect>,
        source_dimensions: Option<(u32, u32)>,
        source_duration: Option<f64>,
    ) -> Result<FfmpegCommand, CommandBuildError> {
        Self::build_full(
            input,
            output,
            preset,
            options,
            trim,
            crop,
            None,
            source_dimensions,
            source_duration,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_full(
        input: &Path,
        output: &Path,
        preset: ExportPreset,
        options: &PresetOptions,
        trim: &TrimPlan,
        crop: Option<&CropRect>,
        audio_routing: Option<&AudioRoutingConfig>,
        source_dimensions: Option<(u32, u32)>,
        source_duration: Option<f64>,
    ) -> Result<FfmpegCommand, CommandBuildError> {
        Self::build_with_loudness(
            input,
            output,
            preset,
            options,
            trim,
            crop,
            audio_routing,
            Some(&options.loudness),
            None,
            source_dimensions,
            source_duration,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_with_loudness(
        input: &Path,
        output: &Path,
        preset: ExportPreset,
        options: &PresetOptions,
        trim: &TrimPlan,
        crop: Option<&CropRect>,
        audio_routing: Option<&AudioRoutingConfig>,
        loudness: Option<&LoudnessConfig>,
        loudness_measurement: Option<&LoudnessMeasurement>,
        source_dimensions: Option<(u32, u32)>,
        source_duration: Option<f64>,
    ) -> Result<FfmpegCommand, CommandBuildError> {
        Self::build_with_extras(
            input,
            output,
            preset,
            options,
            trim,
            &CommandExtras {
                crop,
                adjustments: None,
                audio_routing,
                subtitle_routing: None,
                loudness,
                loudness_measurement,
                metadata_edits: None,
                comment: None,
                subtitle: None,
                image_sequence: None,
                keep_subtitles: false,
                source_attachment_count: None,
                source_fps: None,
                stream_copy_end_cut: None,
                source_subtitle_codecs: Vec::new(),
                source_metadata: None,
                waveform_background_image: None,
            },
            source_dimensions,
            source_duration,
        )
    }

    /// Standalone fast lossless remux that rewrites container metadata tags & start timecode.
    pub fn build_metadata_remux(
        input: &Path,
        output: &Path,
        edits: &MetadataEdits,
        source_duration: Option<f64>,
    ) -> FfmpegCommand {
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-map".into(),
            "0".into(),
            "-c".into(),
            "copy".into(),
        ];
        let ext = output
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_mov_mp4 = matches!(ext.as_str(), "mov" | "mp4" | "m4v" | "m4a");
        if is_mov_mp4 && edits.effective_timecode_mode() == crate::metadata_edit::TimecodeMode::Disable {
            // Exclude source `tmcd` data tracks and prevent the MOV/MP4 muxer from writing a new one.
            args.extend(["-map".into(), "-0:d?".into(), "-write_tmcd".into(), "0".into()]);
        }
        if edits.strip_existing_metadata {
            args.extend(["-map_metadata".into(), "-1".into()]);
        } else {
            args.extend(["-map_metadata".into(), "0".into()]);
        }
        edits.append_ffmpeg_args(&mut args);
        if is_mov_mp4 {
            args.extend(["-movflags".into(), "+use_metadata_tags".into()]);
        }
        args.push(output.to_string_lossy().into_owned());

        FfmpegCommand {
            args,
            output_path: output.to_path_buf(),
            effective_duration: source_duration,
            source_fps: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_with_extras(
        input: &Path,
        output: &Path,
        preset: ExportPreset,
        options: &PresetOptions,
        trim: &TrimPlan,
        extras: &CommandExtras<'_>,
        source_dimensions: Option<(u32, u32)>,
        source_duration: Option<f64>,
    ) -> Result<FfmpegCommand, CommandBuildError> {
        let trim = TrimPlan::normalized(trim.start, trim.end)?;
        let raw_trimmed_duration = trim.effective_duration(source_duration);
        let adjustments = extras.adjustments.filter(|a| a.is_active());
        if let Some(adj) = adjustments
            && let Err(msg) = adj.validate_for_preset(preset)
        {
            return Err(CommandBuildError::IncompatibleAdjustments(msg));
        }
        let effective_duration = adjustments
            .and_then(|a| a.adjusted_duration(raw_trimmed_duration))
            .or(raw_trimmed_duration);
        let crop = extras.crop;
        let audio_routing = extras.audio_routing;
        if preset == ExportPreset::AudioOnly
            && let Some(routing) = audio_routing
            && (routing.mute_all
                || (routing.enabled_tracks().is_empty() && routing.channel_operation.is_none()))
        {
            return Err(CommandBuildError::IncompatibleAdjustments(
                "Audio Only preset cannot mute all audio tracks.".into(),
            ));
        }
        let loudness = extras.loudness;
        let loudness_measurement = extras.loudness_measurement;
        let metadata_edits = extras.metadata_edits;
        let subtitle = extras.subtitle;
        let subtitle_routing = extras.subtitle_routing;

        let has_speed_change = adjustments.is_some_and(|a| a.has_speed_change())
            && !matches!(
                preset,
                ExportPreset::StreamCopy
                    | ExportPreset::WaveformVideo
                    | ExportPreset::Dcp
                    | ExportPreset::Imf
                    | ExportPreset::Av2
            );

        let preset_supports_soft_subtitles = !matches!(
            preset,
            ExportPreset::AudioOnly
                | ExportPreset::AnimatedStill
                | ExportPreset::VideoLoop
                | ExportPreset::WaveformVideo
                | ExportPreset::ImageSequence
                | ExportPreset::XdcamHd422
                | ExportPreset::TvAvcIntra
                | ExportPreset::Dcp
                | ExportPreset::Imf
        ) && !(preset == ExportPreset::DnxHr && options.dnxhr_container == DnxHrContainer::Mxf);

        let output_ext = output
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4");
        let container_supports_soft_subtitles = matches!(
            output_ext.to_ascii_lowercase().as_str(),
            "mkv" | "mks" | "mp4" | "m4v" | "mov" | "webm"
        );

        // Speed changes invalidate subtitle & chapter timestamps (Swift 4.8).
        let soft_mux_sub = if subtitle_routing.is_some() {
            None
        } else {
            subtitle.filter(|s| {
                s.mode == SubtitleMode::SoftMux
                    && !s.is_embedded()
                    && preset_supports_soft_subtitles
                    && !has_speed_change
            })
        };
        let routed_soft_tracks: Vec<&SubtitleTrackRoute> = if let Some(sr) = subtitle_routing {
            if preset_supports_soft_subtitles
                && container_supports_soft_subtitles
                && !has_speed_change
                && !sr.strip_all
            {
                sr.direct_mux_tracks()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let routed_burn_sub: Option<SubtitleAttachment> = subtitle_routing
            .and_then(|sr| sr.burn_in_track())
            .and_then(SubtitleTrackRoute::to_burn_attachment);
        let replacement_audio = adjustments
            .and_then(|a| {
                a.replacement_audio_path
                    .as_deref()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| (p, a.replacement_audio_mode))
            })
            .filter(|_| {
                !matches!(
                    preset,
                    ExportPreset::StreamCopy
                        | ExportPreset::VideoLoop
                        | ExportPreset::AnimatedStill
                        | ExportPreset::WaveformVideo
                        | ExportPreset::ImageSequence
                )
            });

        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
        ];

        // VA-API hardware encoders require initializing the render device before inputs
        let uses_vaapi = options.hardware_accel.effective_for_current_platform()
            == HardwareAccel::Vaapi
            && (matches!(
                preset,
                ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1
            ) || (preset == ExportPreset::Proxy && options.proxy_codec == ProxyCodec::Hevc));
        if uses_vaapi {
            let vaapi_dev = std::env::var("AMC_VAAPI_DEVICE")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/dev/dri/renderD128".to_string());
            args.extend(["-vaapi_device".into(), vaapi_dev]);
        }

        // Input-side seek when trimming
        if let Some(start) = trim.start {
            args.push("-ss".into());
            args.push(format!("{start:.3}"));
        }
        // When speed adjustments change output duration (`setpts`/`atempo`), apply `-t`
        // as an input duration limit so FFmpeg reads `[start, end]` of the source cleanly.
        if has_speed_change && let Some(end) = trim.end {
            let dur = end - trim.start.unwrap_or(0.0);
            args.push("-t".into());
            args.push(format!("{dur:.3}"));
        }

        // Image sequence input flags when source is a numbered image sequence
        let mut seq_audio_input_idx: Option<usize> = None;
        if let Some(seq) = extras.image_sequence {
            let eff_fps = seq.effective_fps();
            let fps_str = if (eff_fps - eff_fps.round()).abs() < 0.001 {
                format!("{}", eff_fps.round().max(1.0) as u32)
            } else {
                format!("{eff_fps:.4}")
            };
            args.extend([
                "-framerate".into(),
                fps_str,
                "-start_number".into(),
                seq.start_number.to_string(),
                "-i".into(),
                seq.pattern_path.to_string_lossy().into_owned(),
            ]);
        } else {
            args.push("-i".into());
            args.push(input.to_string_lossy().into_owned());
        }

        // Optional external associated audio for Image Sequence (seeked/trimmed to match video)
        let mut next_input_idx: usize = 1;
        if let Some(seq) = extras.image_sequence
            && let Some(audio_path) = seq
                .associated_audio_path
                .as_deref()
                .filter(|p| !p.as_os_str().is_empty())
            && replacement_audio.is_none()
            && !matches!(
                preset,
                ExportPreset::VideoLoop
                    | ExportPreset::AnimatedStill
                    | ExportPreset::ImageSequence
                    | ExportPreset::WaveformVideo
            )
        {
            if let Some(start) = trim.start
                && start > 0.0005
            {
                args.push("-ss".into());
                args.push(format!("{start:.3}"));
            }
            if has_speed_change && let Some(end) = trim.end {
                let dur = end - trim.start.unwrap_or(0.0);
                args.push("-t".into());
                args.push(format!("{dur:.3}"));
            }
            args.push("-i".into());
            args.push(audio_path.to_string_lossy().into_owned());
            seq_audio_input_idx = Some(next_input_idx);
            next_input_idx += 1;
        }
        let mut soft_mux_input_idx: Option<usize> = None;
        if let Some(sub) = soft_mux_sub {
            if let Some(start) = trim.start {
                args.push("-ss".into());
                args.push(format!("{start:.3}"));
            }
            args.push("-i".into());
            args.push(sub.path.to_string_lossy().into_owned());
            soft_mux_input_idx = Some(next_input_idx);
            next_input_idx += 1;
        }
        // Optional multiple external subtitle inputs from SubtitleRoutingConfig
        let mut routed_ext_inputs: Vec<Option<usize>> = Vec::with_capacity(routed_soft_tracks.len());
        for track in &routed_soft_tracks {
            if let SubtitleTrackSource::ExternalFile { path } = &track.source {
                if let Some(start) = trim.start {
                    args.push("-ss".into());
                    args.push(format!("{start:.3}"));
                }
                args.push("-i".into());
                args.push(path.to_string_lossy().into_owned());
                routed_ext_inputs.push(Some(next_input_idx));
                next_input_idx += 1;
            } else {
                routed_ext_inputs.push(None);
            }
        }

        // Optional external replacement audio input. Do NOT apply the video clip's `trim.start`
        // (`-ss`) to standalone replacement audio files, as they begin at 00:00 and seeking by the
        // video trim point would skip past their start or past EOF.
        let mut replacement_audio_input: Option<(usize, ReplacementAudioMode)> = None;
        if let Some((rep_path, rep_mode)) = replacement_audio {
            if has_speed_change && let Some(end) = trim.end {
                let dur = (end - trim.start.unwrap_or(0.0)).max(0.05);
                args.push("-t".into());
                args.push(format!("{dur:.3}"));
            }
            args.push("-i".into());
            args.push(rep_path.to_string_lossy().into_owned());
            replacement_audio_input = Some((next_input_idx, rep_mode));
            next_input_idx += 1;
        }

        // Optional background image input for classic FFmpeg Waveform Video (placed BEFORE `-t` so
        // `-t` remains an output duration limit rather than an input option on the background image).
        let mut waveform_bg_input_idx: Option<usize> = None;
        if preset == ExportPreset::WaveformVideo
            && !options.waveform_transparent
            && let Some(bg_path) = extras
                .waveform_background_image
                .filter(|p| !p.as_os_str().is_empty())
        {
            args.extend([
                "-loop".into(),
                "1".into(),
                "-i".into(),
                bg_path.to_string_lossy().into_owned(),
            ]);
            waveform_bg_input_idx = Some(next_input_idx);
        }

        // Duration limit when end trim is set (with optional B-frame-safe Stream Copy cut)
        let stream_copy_cut = if preset == ExportPreset::StreamCopy {
            extras.stream_copy_end_cut
        } else {
            None
        };
        if !has_speed_change && let Some(end) = trim.end {
            let dur = end - trim.start.unwrap_or(0.0);
            if let Some(cut) = stream_copy_cut {
                if let Some(clean_dur) = cut.duration(dur) {
                    args.push("-t".into());
                    args.push(format!("{clean_dur:.6}"));
                }
            } else {
                args.push("-t".into());
                args.push(format!("{dur:.3}"));
            }
        }

        Self::append_preset_args(&mut args, preset, options, waveform_bg_input_idx);

        // ProRes 4444 / 4444 XQ: use opaque 4:4:4 (`yuv444p10le` or `p410le` on VideoToolbox)
        // when the source video stream has no alpha channel (Swift FFMPEGCommandBuilder parity).
        if preset == ExportPreset::ProRes
            && matches!(
                options.prores_profile,
                crate::preset::ProResProfile::FourFourFourFour
                    | crate::preset::ProResProfile::FourFourFourFourXq
            )
            && let Some(meta) = extras.source_metadata
        {
            let has_alpha = meta
                .primary_video()
                .and_then(|v| v.pixel_format.as_deref())
                .is_some_and(crate::metadata::pixel_format_has_alpha);
            if !has_alpha
                && let Some(pos) = args.iter().position(|a| a == "-pix_fmt")
                && pos + 1 < args.len()
            {
                let is_vt = options.hardware_accel.effective_for_current_platform()
                    == HardwareAccel::VideoToolbox;
                args[pos + 1] = if is_vt {
                    options
                        .prores_profile
                        .videotoolbox_pixel_format_for_alpha(false)
                } else {
                    options.prores_profile.pixel_format_for_alpha(false)
                }
                .into();
            }
        }

        if let Some(noise_expr) = stream_copy_cut.and_then(|c| c.dropped_video_noise_expr()) {
            args.push("-bsf:v".into());
            args.push(format!("noise=drop={noise_expr}"));
        }

        // Inject crop clause into the video filter graph when applicable
        if preset.supports_crop(options)
            && let Some(crop_rect) = crop
            && let Some(crop_filter) = crop_rect.to_ffmpeg_filter(source_dimensions)
        {
            Self::inject_crop_filter(&mut args, &crop_filter);
        }

        // Inject picture geometry & deinterlace adjustments.
        // Manual `deinterlace` MUST run at the very start of `-vf` BEFORE desqueeze/scale/crop so
        // vertical scaling never blends opposite fields; rotation/flips run before broadcast pad.
        if preset.supports_video_filters()
            && let Some(adj) = adjustments
        {
            if let Some(deint) = adj.deinterlace_video_filter() {
                Self::prepend_video_filter(&mut args, deint);
            }
            for vf_clause in adj.geometry_video_filters() {
                Self::insert_video_transform_filter(&mut args, &vf_clause);
            }
            for vf_clause in adj.color_video_filters() {
                Self::append_video_filter(&mut args, &vf_clause);
            }
        }

        // Optional output CFR frame rate override for re-encoding delivery presets
        if preset.supports_video_filters()
            && !matches!(
                preset,
                ExportPreset::TvHevc
                    | ExportPreset::TvAvcIntra
                    | ExportPreset::XdcamHd422
                    | ExportPreset::AnimatedStill
                    | ExportPreset::WaveformVideo
            )
            && let Some(adj) = adjustments
            && let Some(fps_val) = adj.target_fps.ffmpeg_rate()
        {
            args.extend([
                "-r".into(),
                fps_val.into(),
                "-fps_mode".into(),
                "cfr".into(),
            ]);
        }

        // Auto-deinterlace interlaced sources when preset uses video filters and no deinterlacer is present
        if preset.supports_video_filters()
            && let Some(meta) = extras.source_metadata
            && meta.primary_video().and_then(|v| v.is_interlaced) == Some(true)
        {
            Self::apply_auto_deinterlace(&mut args);
        }

        // Inject hard subtitle burn-in filter into `-vf` on the upright source timeline.
        // Input-side `-ss` resets PTS to 0 while SRT/ASS/VTT cues keep source times, so shift PTS
        // into source time around the `subtitles=` filter when trimmed (Swift 4.8).
        let active_burn_sub: Option<&SubtitleAttachment> = if subtitle_routing.is_some() {
            routed_burn_sub.as_ref()
        } else {
            subtitle.filter(|s| s.mode == SubtitleMode::BurnIn)
        };
        if preset.supports_video_filters()
            && let Some(sub) = active_burn_sub
        {
            let burn = sub.ffmpeg_burn_filter_for_input(Some(input));
            if let Some(start) = trim.start
                && start > 0.0005
            {
                let shifted = format!("setpts=PTS+{start:.3}/TB,{burn},setpts=PTS-STARTPTS");
                Self::append_video_filter(&mut args, &shifted);
            } else {
                Self::append_video_filter(&mut args, &burn);
            }
        }

        // Inject timeline adjustments (speed `setpts`, fade-in, fade-out) after subtitle burn-in.
        if preset.supports_video_filters()
            && let Some(adj) = adjustments
        {
            for vf_clause in adj.post_subtitle_video_filters(raw_trimmed_duration) {
                Self::append_video_filter(&mut args, &vf_clause);
            }
        }

        // Upload frames to VA-API hardware surfaces at the end of `-vf` (after crop & subtitle burn-in)
        if uses_vaapi {
            let upload_clause = match preset {
                ExportPreset::H265 | ExportPreset::Av1 => "format=p010|nv12,hwupload",
                ExportPreset::Proxy if options.proxy_codec == ProxyCodec::Hevc => {
                    "format=p010|nv12,hwupload"
                }
                _ => "format=nv12,hwupload",
            };
            Self::append_video_filter(&mut args, upload_clause);
        }

        // Map soft-mux subtitle stream if attached
        if let Some(sub) = soft_mux_sub
            && let Some(sub_in) = soft_mux_input_idx
        {
            Self::ensure_explicit_primary_maps(&mut args, true);
            let ext = output
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("mp4");
            let sub_codec = SubtitleAttachment::soft_codec_for_extension(ext);
            args.extend([
                "-map".into(),
                format!("{sub_in}:0"),
                "-c:s".into(),
                sub_codec.into(),
                "-metadata:s:s:0".into(),
                format!("language={}", sub.language),
            ]);
        }

        // Apply external replacement / mixed audio if configured
        if let Some((rep_in, rep_mode)) = replacement_audio_input {
            // Remove default `-map 0:a?` / `-map 0:a`
            let mut i = 0;
            while i < args.len() {
                if args[i] == "-map"
                    && i + 1 < args.len()
                    && (args[i + 1] == "0:a?" || args[i + 1] == "0:a")
                {
                    args.drain(i..=i + 1);
                    continue;
                }
                i += 1;
            }
            Self::ensure_explicit_primary_maps(&mut args, false);
            Self::promote_audio_copy_to_aac(&mut args, options);
            let source_has_audio = extras
                .source_metadata
                .map(|m| m.audio_streams.iter().any(|a| a.is_decodable()))
                .unwrap_or(true);
            match rep_mode {
                ReplacementAudioMode::Replace
                | ReplacementAudioMode::Mix
                    if matches!(preset, ExportPreset::TvAvcIntra | ExportPreset::XdcamHd422)
                        && (rep_mode == ReplacementAudioMode::Replace || !source_has_audio) =>
                {
                    // Broadcast MXF (SMPTE OP1a / RDD9) requires discrete 48 kHz mono PCM tracks.
                    // Strip preset-level `-ac <N>` so FFmpeg does not upmix each mapped `[mono{c}]`
                    // track back to N channels.
                    let mut idx_ac = 0;
                    while idx_ac < args.len() {
                        if args[idx_ac] == "-ac" {
                            args.remove(idx_ac);
                            if idx_ac < args.len() {
                                args.remove(idx_ac);
                            }
                            continue;
                        }
                        idx_ac += 1;
                    }
                    let target_ch = match preset {
                        ExportPreset::TvAvcIntra => {
                            options.avc_intra_audio_channels.count() as usize
                        }
                        ExportPreset::XdcamHd422 => options.xdcam_audio_channels.count() as usize,
                        _ => 8,
                    };
                    let mut graph_parts = Vec::new();
                    let split_outs: String = (0..target_ch).map(|c| format!("[rep_s{c}]")).collect();
                    graph_parts.push(format!(
                        "[{rep_in}:a:0]aresample=48000,aformat=sample_fmts=s32:sample_rates=48000,asplit={target_ch}{split_outs}"
                    ));
                    for c in 0..target_ch {
                        if c < 2 {
                            graph_parts.push(format!(
                                "[rep_s{c}]pan=mono|c0=c{c},aformat=sample_fmts=s32:sample_rates=48000:channel_layouts=mono[mono{c}]"
                            ));
                        } else {
                            let dur = effective_duration.unwrap_or(1.0).max(0.1);
                            graph_parts.push(format!(
                                "[rep_s{c}]anullsink;anullsrc=r=48000:cl=mono:d={dur:.3},aformat=sample_fmts=s32:sample_rates=48000:channel_layouts=mono[mono{c}]"
                            ));
                        }
                    }
                    args.extend(["-filter_complex".into(), graph_parts.join(";")]);
                    for c in 0..target_ch {
                        args.extend(["-map".into(), format!("[mono{c}]")]);
                    }
                    if !args.iter().any(|a| a == "-shortest") {
                        args.push("-shortest".into());
                    }
                }
                ReplacementAudioMode::Replace => {
                    args.extend(["-map".into(), format!("{rep_in}:a:0")]);
                    if !args.iter().any(|a| a == "-shortest") {
                        args.push("-shortest".into());
                    }
                }
                ReplacementAudioMode::Mix if !source_has_audio => {
                    args.extend(["-map".into(), format!("{rep_in}:a:0")]);
                    if !args.iter().any(|a| a == "-shortest") {
                        args.push("-shortest".into());
                    }
                }
                ReplacementAudioMode::Mix => {
                    let graph = format!(
                        "[0:a:0][{rep_in}:a:0]amix=inputs=2:duration=first:normalize=0[amc_aout]"
                    );
                    args.extend([
                        "-filter_complex".into(),
                        graph,
                        "-map".into(),
                        "[amc_aout]".into(),
                    ]);
                }
                ReplacementAudioMode::AddTrack => {
                    if source_has_audio {
                        args.extend(["-map".into(), "0:a?".into()]);
                    }
                    args.extend(["-map".into(), format!("{rep_in}:a:0")]);
                    if !args.iter().any(|a| a == "-shortest") {
                        args.push("-shortest".into());
                    }
                }
            }
        } else if let Some(seq_a_in) = seq_audio_input_idx {
            let mut i = 0;
            while i < args.len() {
                if args[i] == "-map"
                    && i + 1 < args.len()
                    && (args[i + 1] == "0:a?" || args[i + 1] == "0:a")
                {
                    args.drain(i..=i + 1);
                    continue;
                }
                i += 1;
            }
            Self::ensure_explicit_primary_maps(&mut args, false);
            args.extend(["-map".into(), format!("{seq_a_in}:a:0?")]);
            if !args.iter().any(|a| a == "-shortest") {
                args.push("-shortest".into());
            }
        } else if let Some(routing) = audio_routing
            && routing.is_custom()
            && preset.supports_audio_routing(options)
        {
            if matches!(preset, ExportPreset::TvAvcIntra | ExportPreset::XdcamHd422)
                && !routing.mute_all
                && routing.channel_operation.is_none()
                && !routing.mixdown_to_stereo
                && routing
                    .enabled_tracks()
                    .iter()
                    .all(|t| t.downmix == ChannelDownmix::Original)
                && let Some(meta) = extras.source_metadata
            {
                let target_ch = match preset {
                    ExportPreset::TvAvcIntra => options.avc_intra_audio_channels.count() as usize,
                    ExportPreset::XdcamHd422 => options.xdcam_audio_channels.count() as usize,
                    _ => 8,
                };
                let enabled_tracks = routing.enabled_tracks();
                let selected_positions: Vec<usize> = enabled_tracks
                    .iter()
                    .map(|t| t.source_audio_index)
                    .collect();
                Self::apply_broadcast_mono_pcm_split_for_positions(
                    &mut args,
                    meta,
                    effective_duration,
                    target_ch,
                    Some(&selected_positions),
                );
                // Preserve any custom track titles on the corresponding mono broadcast channels
                let mut out_ch_idx = 0usize;
                for track in enabled_tracks {
                    let ch_span = meta
                        .audio_streams
                        .get(track.source_audio_index)
                        .and_then(|s| s.channels)
                        .unwrap_or(2)
                        .max(1) as usize;
                    if let Some(title) =
                        track.custom_title.as_deref().filter(|t| !t.trim().is_empty())
                    {
                        for offset in 0..ch_span {
                            if out_ch_idx + offset >= target_ch {
                                break;
                            }
                            args.extend([
                                format!("-metadata:s:a:{}", out_ch_idx + offset),
                                format!("title={}", title.trim()),
                            ]);
                        }
                    }
                    out_ch_idx += ch_span;
                    if out_ch_idx >= target_ch {
                        break;
                    }
                }
            } else {
                Self::apply_audio_routing(
                    &mut args,
                    preset,
                    routing,
                    options,
                    extras.source_metadata,
                );
            }
        } else if matches!(preset, ExportPreset::TvAvcIntra | ExportPreset::XdcamHd422)
            && let Some(meta) = extras.source_metadata
        {
            let target_ch = match preset {
                ExportPreset::TvAvcIntra => options.avc_intra_audio_channels.count() as usize,
                ExportPreset::XdcamHd422 => options.xdcam_audio_channels.count() as usize,
                _ => 8,
            };
            Self::apply_broadcast_mono_pcm_split(&mut args, meta, effective_duration, target_ch);
        } else if preset == ExportPreset::AudioOnly
            && let Some(meta) = extras.source_metadata
        {
            let decodable_indices: Vec<usize> = meta
                .audio_streams
                .iter()
                .enumerate()
                .filter(|(_, s)| s.is_decodable())
                .map(|(i, _)| i)
                .collect();
            if decodable_indices.len() > 1 {
                match options.audio_only_format {
                    AudioOnlyFormat::Wav | AudioOnlyFormat::Flac => {
                        // Single-stream containers (WAV/FLAC): merge multi-stream audio via amerge
                        let inputs_spec: String = decodable_indices
                            .iter()
                            .map(|i| format!("[0:a:{i}]"))
                            .collect();
                        let graph = format!(
                            "{inputs_spec}amerge=inputs={}[amc_aout]",
                            decodable_indices.len()
                        );
                        args.extend([
                            "-filter_complex".into(),
                            graph,
                            "-map".into(),
                            "[amc_aout]".into(),
                        ]);
                    }
                    AudioOnlyFormat::Aac | AudioOnlyFormat::Mp4Aac | AudioOnlyFormat::Opus => {
                        // Multi-stream containers preserve all decodable audio streams
                        for idx in decodable_indices {
                            args.extend(["-map".into(), format!("0:a:{idx}")]);
                        }
                    }
                    AudioOnlyFormat::Mp3 => {
                        args.extend(["-map".into(), format!("0:a:{}", decodable_indices[0])]);
                    }
                }
            } else if decodable_indices.len() == 1 && meta.audio_streams.len() > 1 {
                // Source has undecodable streams (e.g. Apple `apac`): map the sole decodable stream explicitly.
                args.extend(["-map".into(), format!("0:a:{}", decodable_indices[0])]);
            } else {
                Self::filter_unsupported_audio_streams(&mut args, meta);
            }
        } else if let Some(meta) = extras.source_metadata {
            Self::filter_unsupported_audio_streams(&mut args, meta);
        }

        // Apply per-item audio adjustments (offset, speed atempo, gain, fade in/out)
        if let Some(adj) = adjustments
            && adj.has_audio_adjustments()
            && !matches!(
                preset,
                ExportPreset::StreamCopy
                    | ExportPreset::VideoLoop
                    | ExportPreset::AnimatedStill
                    | ExportPreset::WaveformVideo
            )
            && !args.iter().any(|a| a == "-an")
        {
            let skip_gain = matches!(
                replacement_audio_input,
                Some((_, ReplacementAudioMode::Replace))
            );
            let fit_dur = replacement_audio_input.is_some() || adj.audio_offset_ms != 0;
            for af_clause in adj.audio_filters_with_options(raw_trimmed_duration, skip_gain, fit_dur)
            {
                Self::inject_audio_filter(&mut args, &af_clause, options);
            }
        }

        // Apply EBU R128 / LUFS loudness normalization when enabled and audio is present
        if let Some(loud) = loudness
            && loud.is_enabled()
            && !matches!(
                preset,
                ExportPreset::StreamCopy
                    | ExportPreset::VideoLoop
                    | ExportPreset::AnimatedStill
                    | ExportPreset::WaveformVideo
            )
            && !args.iter().any(|a| a == "-an")
        {
            let source_sr = extras
                .source_metadata
                .and_then(|m| m.audio_streams.iter().find(|a| a.is_decodable()))
                .and_then(|a| a.sample_rate);
            let filter_str = match loudness_measurement {
                Some(m) if loud.two_pass => loud.to_two_pass_filter_with_sr(m, source_sr),
                _ => loud.to_single_pass_filter_with_sr(source_sr),
            };
            Self::inject_audio_filter(&mut args, &filter_str, options);
        }

        // Metadata handling + custom tags / timecode override.
        // Custom presets keep source metadata unchanged unless explicitly stripped on the item
        // (matching Swift `SourceMetadataPlan.unchanged` for Custom presets).
        let strip_meta = if preset.custom_slot_index().is_some() {
            metadata_edits.is_some_and(|e| e.strip_existing_metadata)
        } else {
            !options.preserves_metadata_for(preset)
                || metadata_edits.is_some_and(|e| e.strip_existing_metadata)
        };
        let output_ext = output
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if strip_meta {
            args.extend([
                "-map_metadata".into(),
                "-1".into(),
                "-map_chapters".into(),
                "-1".into(),
                "-fflags".into(),
                "+bitexact".into(),
                "-metadata:s:v:0".into(),
                "encoder=".into(),
                "-metadata:s:a:0".into(),
                "encoder=".into(),
            ]);
        } else {
            args.push("-map_metadata".into());
            args.push("0".into());
            if matches!(output_ext.as_str(), "mov" | "mp4" | "m4v" | "m4a") {
                Self::ensure_movflag(&mut args, "+use_metadata_tags");
            }
        }
        let tc_mode = metadata_edits
            .map(|e| e.effective_timecode_mode())
            .unwrap_or(TimecodeMode::PreserveSource);
        if let Some(edits) = metadata_edits {
            edits.append_ffmpeg_args(&mut args);
            if tc_mode == TimecodeMode::Disable
                && matches!(output_ext.as_str(), "mov" | "mp4" | "m4v")
            {
                args.extend(["-write_tmcd".into(), "0".into()]);
            }
        }
        // Offset preserved source timecode when trimming starts after 0s (Swift TimecodeMetadataPlan).
        if tc_mode == TimecodeMode::PreserveSource
            && !strip_meta
            && let Some(start) = trim.start
            && start > 0.0005
            && let Some(src_tc) = extras
                .source_metadata
                .and_then(|m| m.timecode.as_deref())
                .map(str::trim)
                .filter(|tc| !tc.is_empty())
        {
            let fps = extras
                .source_fps
                .or_else(|| {
                    extras
                        .source_metadata
                        .and_then(|m| m.primary_video())
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| f.as_f64())
                })
                .unwrap_or(25.0);
            if let Some(shifted_tc) = offset_timecode_by_seconds(src_tc, start, fps) {
                args.extend(["-timecode".into(), shifted_tc]);
            }
        }
        if let Some(comment) = extras
            .comment
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && metadata_edits
                .and_then(|e| e.comment.as_deref())
                .map(str::trim)
                .is_none_or(str::is_empty)
        {
            args.push("-metadata".into());
            args.push(format!("comment={comment}"));
        }

        // Speed changes invalidate source chapters (Swift 4.8).
        if has_speed_change {
            args.push("-map_chapters".into());
            args.push("-1".into());
        }

        // Map routed subtitle streams (embedded + multiple external files with language/title/disposition metadata)
        if subtitle_routing.is_some() && !routed_soft_tracks.is_empty() {
            let ext_lower = output_ext.to_ascii_lowercase();
            let is_mkv = matches!(ext_lower.as_str(), "mkv" | "mks");
            if preset == ExportPreset::StreamCopy {
                // Remove StreamCopy's default `-map -0:s?` exclusion before applying explicit subtitle maps.
                if let Some(pos) = args
                    .windows(2)
                    .position(|w| w[0] == "-map" && w[1] == "-0:s?")
                {
                    args.drain(pos..pos + 2);
                }
                // When `-map 0` is active, exclude all source subtitle streams first so only
                // the routed tracks appear in the user's chosen order.
                if args.windows(2).any(|w| w[0] == "-map" && w[1] == "0") {
                    args.extend(["-map".into(), "-0:s?".into()]);
                }
            }
            Self::ensure_explicit_primary_maps(&mut args, true);
            let mut out_sub_idx: usize = 0;
            let mut copied_embedded_to_mkv = false;
            for (track, ext_in_opt) in routed_soft_tracks.iter().zip(routed_ext_inputs.iter()) {
                match (&track.source, ext_in_opt) {
                    (SubtitleTrackSource::Embedded { stream_index }, _) => {
                        let source_codec = extras
                            .source_subtitle_codecs
                            .get(*stream_index)
                            .map(String::as_str)
                            .or_else(|| {
                                extras
                                    .source_metadata
                                    .and_then(|m| m.subtitle_streams.get(*stream_index))
                                    .and_then(|s| s.codec.as_deref())
                            });
                        let is_bitmap =
                            source_codec.is_some_and(crate::subtitles::is_bitmap_subtitle_codec);
                        if !is_mkv && is_bitmap {
                            continue;
                        }
                        let codec = if is_mkv {
                            copied_embedded_to_mkv = true;
                            "copy"
                        } else if ext_lower == "webm" {
                            "webvtt"
                        } else {
                            "mov_text"
                        };
                        args.extend([
                            "-map".into(),
                            format!("0:s:{stream_index}?"),
                            format!("-c:s:{out_sub_idx}"),
                            codec.into(),
                        ]);
                    }
                    (SubtitleTrackSource::ExternalFile { path }, Some(ext_in)) => {
                        let codec = if is_mkv {
                            match path
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(|s| s.to_ascii_lowercase())
                                .as_deref()
                            {
                                Some("ass" | "ssa") => "ass",
                                Some("vtt") => "webvtt",
                                _ => "srt",
                            }
                        } else {
                            SubtitleAttachment::soft_codec_for_extension(&ext_lower)
                        };
                        args.extend([
                            "-map".into(),
                            format!("{ext_in}:0"),
                            format!("-c:s:{out_sub_idx}"),
                            codec.into(),
                        ]);
                    }
                    _ => continue,
                }
                let lang = track.normalized_language();
                if !lang.is_empty() {
                    args.extend([
                        format!("-metadata:s:s:{out_sub_idx}"),
                        format!("language={lang}"),
                    ]);
                }
                if let Some(title) = track
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    args.extend([
                        format!("-metadata:s:s:{out_sub_idx}"),
                        format!("title={title}"),
                    ]);
                }
                args.extend([
                    format!("-disposition:s:{out_sub_idx}"),
                    track.ffmpeg_disposition().into(),
                ]);
                out_sub_idx += 1;
            }
            if copied_embedded_to_mkv {
                let attach_plan = SubtitleAttachmentPlan::new(
                    SubtitleMappingPlan::Copy,
                    SubtitleAttachmentPlan::strips_stream_metadata(&args),
                    extras.source_attachment_count,
                );
                Self::apply_subtitle_attachments(&mut args, attach_plan);
            }
        }

        // Preserve source subtitle streams & Matroska font attachments when enabled (legacy path when subtitle_routing is None)
        if subtitle_routing.is_none()
            && soft_mux_sub.is_none()
            && !has_speed_change
            && extras.keep_subtitles
            && preset_supports_soft_subtitles
        {
            let ext = output
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("mp4");
            let sub_plan = SubtitleMappingPlan::for_output_with_codecs(
                true,
                ext,
                &extras.source_subtitle_codecs,
            );
            if sub_plan != SubtitleMappingPlan::Omit {
                if preset == ExportPreset::StreamCopy {
                    // Remove StreamCopy's default `-map -0:s?` exclusion before applying plan.
                    if let Some(pos) = args
                        .windows(2)
                        .position(|w| w[0] == "-map" && w[1] == "-0:s?")
                    {
                        args.drain(pos..pos + 2);
                    }
                    // If custom audio routing replaced `-map 0` with explicit video/audio maps,
                    // or if we need to selectively map text subtitles, emit explicit subtitle maps.
                    let has_whole_map = args.windows(2).any(|w| w[0] == "-map" && w[1] == "0");
                    let sub_args = sub_plan.arguments_for_codecs(&extras.source_subtitle_codecs);
                    if !has_whole_map {
                        args.extend(sub_args);
                    } else if matches!(
                        sub_plan,
                        SubtitleMappingPlan::QuickTimeText | SubtitleMappingPlan::WebVtt
                    ) {
                        // Exclude bitmap streams if mixed with text streams under `-map 0`.
                        for (idx, sub_codec) in extras.source_subtitle_codecs.iter().enumerate() {
                            if crate::subtitles::is_bitmap_subtitle_codec(sub_codec) {
                                args.extend(["-map".into(), format!("-0:s:{idx}")]);
                            }
                        }
                        args.extend([
                            "-c:s".into(),
                            if sub_plan == SubtitleMappingPlan::QuickTimeText {
                                "mov_text".into()
                            } else {
                                "webvtt".into()
                            },
                        ]);
                    }
                } else {
                    Self::ensure_explicit_primary_maps(&mut args, true);
                    args.extend(sub_plan.arguments_for_codecs(&extras.source_subtitle_codecs));
                }
                let attach_plan = SubtitleAttachmentPlan::new(
                    sub_plan,
                    SubtitleAttachmentPlan::strips_stream_metadata(&args),
                    extras.source_attachment_count,
                );
                Self::apply_subtitle_attachments(&mut args, attach_plan);
            }
        }

        // Protect untagged SDR YUV sources from BT.601<->BT.709 matrix shifts when scaling across SD/HD.
        if let Some(meta) = extras.source_metadata {
            let primary_input_path = extras
                .image_sequence
                .map(|s| s.pattern_path.as_path())
                .unwrap_or(input);
            Self::apply_untagged_sdr_color_plan(&mut args, preset, options, meta, primary_input_path);
        }

        args.push(output.to_string_lossy().into_owned());

        Ok(FfmpegCommand {
            args,
            output_path: output.to_path_buf(),
            effective_duration,
            source_fps: extras.source_fps,
        })
    }

    fn apply_audio_routing(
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

    fn promote_audio_copy_to_aac(args: &mut Vec<String>, options: &PresetOptions) {
        Self::promote_audio_copy_to_aac_inner(args, options, true);
    }

    fn promote_audio_copy_to_aac_inner(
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

    fn inject_audio_filter(args: &mut Vec<String>, audio_filter: &str, options: &PresetOptions) {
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

    /// Ensures primary video (and optionally audio) streams from input 0 remain mapped before
    /// appending an explicit `-map` flag (for Custom1..10 presets that omit `-map` and would
    /// otherwise lose automatic stream selection as soon as any explicit `-map` is added).
    fn ensure_explicit_primary_maps(args: &mut Vec<String>, include_audio: bool) {
        if args.iter().any(|a| a == "-map") {
            return;
        }
        let has_vn = args.iter().any(|a| a == "-vn");
        let has_an = args.iter().any(|a| a == "-an");
        if !has_vn {
            args.extend(["-map".into(), "0:v:0?".into()]);
        }
        if include_audio && !has_an {
            args.extend(["-map".into(), "0:a?".into()]);
        }
    }

    /// Emits Matroska font attachment mapping/tag restoration without duplicating `-map 0:t:N`
    /// when whole-file `-map 0` is active (which already maps every attachment stream).
    fn apply_subtitle_attachments(args: &mut Vec<String>, attach_plan: SubtitleAttachmentPlan) {
        let has_whole_map = args.windows(2).any(|w| w[0] == "-map" && w[1] == "0");
        if !has_whole_map {
            args.extend(attach_plan.arguments());
            return;
        }
        match attach_plan {
            SubtitleAttachmentPlan::CopyRestoringTags { count } => {
                for idx in 0..count {
                    args.push(format!("-map_metadata:s:t:{idx}"));
                    args.push(format!("0:s:t:{idx}"));
                }
            }
            SubtitleAttachmentPlan::CopyAll => {}
            SubtitleAttachmentPlan::Omit => {
                if SubtitleAttachmentPlan::strips_stream_metadata(args) {
                    args.extend(["-map".into(), "-0:t?".into()]);
                }
            }
        }
    }

    /// Finds the primary video filter flag index (`-vf`, `-filter:v`, `-filter:v:0`) so custom
    /// presets using `-filter:v` aliases integrate cleanly with crop/rotation/deinterlace/subtitles.
    fn find_video_filter_arg_index(args: &[String]) -> Option<usize> {
        args.iter()
            .position(|a| matches!(a.as_str(), "-vf" | "-filter:v" | "-filter:v:0"))
    }

    /// Prepends a filter clause to the very beginning of `-vf` (e.g., manual `bwdif` deinterlacing).
    fn prepend_video_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            args[vf_idx + 1] = format!("{vf_clause},{existing}");
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    /// Inserts picture geometry/deinterlace filters BEFORE forced 16:9 broadcast scale+pad,
    /// CineForm mod-16 pad, GIF palette split, broadcast re-interlacing, or hardware upload so
    /// rotated clips still conform to target frame dimensions.
    fn insert_video_transform_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            let anchor = existing
                .find(",pad=w=ceil(iw/16)*16")
                .or_else(|| {
                    existing
                        .find(":force_original_aspect_ratio=decrease")
                        .and_then(|pos| existing[..pos].rfind(",scale="))
                })
                .or_else(|| existing.find(",split[s0][s1]"))
                .or_else(|| {
                    existing
                        .find(",fps=50,tinterlace=")
                        .or_else(|| existing.find(",fps=60000/1001,tinterlace="))
                        .or_else(|| existing.find(",tinterlace="))
                });
            if let Some(pos) = anchor {
                let (before, after) = existing.split_at(pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else {
                args[vf_idx + 1] = format!("{existing},{vf_clause}");
            }
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    fn channel_count_for_layout(layout: &str, probed_channels: Option<u32>) -> usize {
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

    fn prepend_color_matrix_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            // Keep untagged SDR BT.601->BT.709 matrix conversion BEFORE RGB/LUT3D/EQ/subtitle
            // filters (and before hwupload/tinterlace), placing it immediately after any leading
            // deinterlacer (`yadif`/`bwdif`) so fields are progressive first.
            let mut insert_at = 0usize;
            for prefix in ["bwdif=", "bwdif,", "yadif=", "yadif,"] {
                if existing.starts_with(prefix) {
                    if let Some(comma) = existing.find(',') {
                        insert_at = comma + 1;
                    }
                    break;
                }
            }
            if insert_at > 0 && insert_at <= existing.len() {
                let (before, after) = existing.split_at(insert_at);
                args[vf_idx + 1] = format!("{before}{vf_clause},{after}");
            } else {
                args[vf_idx + 1] = format!("{vf_clause},{existing}");
            }
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    fn append_video_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            let is_hwupload = vf_clause.contains("hwupload");
            // For GIF palettegen/paletteuse chains, insert new filters BEFORE `split[s0][s1]`
            // so filters (like subtitle burn-in) operate on true-color frames rather than `pal8`.
            if !is_hwupload && let Some(split_pos) = existing.find(",split[s0][s1]") {
                let (before, after) = existing.split_at(split_pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else if !is_hwupload
                && let Some(hw_pos) = existing
                    .find(",format=p010|nv12,hwupload")
                    .or_else(|| existing.find(",format=nv12,hwupload"))
                    .or_else(|| existing.find(",hwupload"))
            {
                // Keep all software filters (such as untagged SDR color-matrix scale) BEFORE
                // VA-API hardware surface upload (`hwupload`).
                let (before, after) = existing.split_at(hw_pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else if !is_hwupload
                && let Some(interlace_pos) = existing
                    .find(",fps=50,tinterlace=")
                    .or_else(|| existing.find(",fps=60000/1001,tinterlace="))
                    .or_else(|| existing.find(",tinterlace="))
            {
                // Keep progressive filters (deinterlace, rotation, fades, subtitle burn-in)
                // BEFORE broadcast TV re-interlacing (`tinterlace` + `fieldorder=tff`).
                let (before, after) = existing.split_at(interlace_pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else {
                args[vf_idx + 1] = format!("{existing},{vf_clause}");
            }
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    fn inject_crop_filter(args: &mut Vec<String>, crop_filter: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            // Place crop right after the initial SAR desqueeze step so aspect ratios match oriented square pixels
            let base_desqueeze = "scale='trunc(ih*dar/2)*2:trunc(ih/2)*2',setsar=1/1";
            if let Some(rest) = existing.strip_prefix(base_desqueeze) {
                args[vf_idx + 1] = format!("{base_desqueeze},{crop_filter}{rest}");
            } else {
                args[vf_idx + 1] = format!("{crop_filter},{existing}");
            }
        } else {
            args.push("-vf".into());
            args.push(crop_filter.to_string());
        }
    }

    /// Merges a flag like `+use_metadata_tags` into an existing `-movflags` argument, or appends
    /// `-movflags <flag>` if none exists yet.
    fn ensure_movflag(args: &mut Vec<String>, flag: &str) {
        let bare = flag.trim_start_matches('+');
        if let Some(pos) = args.iter().position(|a| a == "-movflags")
            && pos + 1 < args.len()
        {
            if !args[pos + 1].contains(bare) {
                args[pos + 1].push_str(flag);
            }
        } else {
            args.extend(["-movflags".into(), flag.into()]);
        }
    }

    /// Auto-injects `bwdif=mode=send_field:parity=auto:deint=all` at the start of `-vf` for
    /// interlaced sources unless a deinterlace filter (`bwdif`/`yadif`) is already present.
    fn apply_auto_deinterlace(args: &mut Vec<String>) {
        const BWDIF: &str = "bwdif=mode=send_field:parity=auto:deint=all";
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            let has_deint = existing.split(',').any(|stage| {
                let name = stage
                    .trim()
                    .split(['=', '@'])
                    .next()
                    .unwrap_or("");
                name == "bwdif" || name == "yadif"
            });
            if !has_deint {
                args[vf_idx + 1] = format!("{BWDIF},{existing}");
            }
        } else {
            args.extend(["-vf".into(), BWDIF.into()]);
        }
    }

    /// Replaces generic `-map 0:a?` / `-map 0:a` with explicit decodable stream indices when the
    /// source contains unsupported audio codecs (e.g. Apple `apac` spatial audio).
    fn filter_unsupported_audio_streams(args: &mut Vec<String>, meta: &MediaMetadata) {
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
    fn apply_broadcast_mono_pcm_split(
        args: &mut Vec<String>,
        meta: &MediaMetadata,
        duration: Option<f64>,
        target_channels: usize,
    ) {
        Self::apply_broadcast_mono_pcm_split_for_positions(args, meta, duration, target_channels, None);
    }

    fn apply_broadcast_mono_pcm_split_for_positions(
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

    /// Protects untagged SDR YUV sources from BT.601<->BT.709 color shifts when a preset scales
    /// across the SD/HD boundary (Swift `UntaggedColorPlan`).
    fn apply_untagged_sdr_color_plan(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        meta: &MediaMetadata,
        input: &Path,
    ) {
        if matches!(
            preset,
            ExportPreset::Dcp
                | ExportPreset::Imf
                | ExportPreset::StreamCopy
                | ExportPreset::ImageSequence
                | ExportPreset::AnimatedStill
                | ExportPreset::AudioOnly
                | ExportPreset::Av2
                | ExportPreset::WaveformVideo
        ) {
            return;
        }
        let Some(video) = meta.primary_video() else {
            return;
        };
        let cs_untagged = video
            .color_space
            .as_deref()
            .map(str::trim)
            .is_none_or(|s| s.is_empty() || s.eq_ignore_ascii_case("unknown") || s.eq_ignore_ascii_case("unspecified"));
        if !cs_untagged {
            return;
        }
        // Skip HDR / wide-gamut sources
        let is_hdr_trc = video.color_transfer.as_deref().is_some_and(|t| {
            !matches!(
                t.to_ascii_lowercase().as_str(),
                "bt709" | "smpte170m" | "bt470bg" | "bt470m" | "gamma22" | "gamma28" | "bt601"
                    | "iec61966-2-1" | "unknown" | "unspecified"
            )
        });
        let is_wide_primaries = video.color_primaries.as_deref().is_some_and(|p| {
            matches!(
                p.to_ascii_lowercase().as_str(),
                "bt2020" | "smpte431" | "smpte432"
            )
        });
        if is_hdr_trc || is_wide_primaries {
            return;
        }
        // Only apply to YUV sources
        let is_rgb = video.pixel_format.as_deref().is_some_and(|pf| {
            let l = pf.to_ascii_lowercase();
            l.starts_with("rgb") || l.starts_with("bgr") || l.starts_with("gbr") || l.starts_with("argb") || l.starts_with("abgr") || l.starts_with("gray")
        });
        if is_rgb {
            return;
        }
        if args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-colorspace" | "-color_primaries" | "-color_trc" | "-color_range"
                    | "-colorspace:v" | "-color_primaries:v" | "-color_trc:v" | "-s"
            )
        }) {
            return;
        }

        let (Some(src_w), Some(src_h)) = (video.width, video.height) else {
            return;
        };
        let src_is_hd = src_w >= 1280 || src_h > 576;

        // Predict whether output dimensions cross the SD/HD threshold
        let target_dims: Option<(u32, u32)> = match preset {
            ExportPreset::TvHevc | ExportPreset::TvAvcIntra => options.tv_resolution.dimensions(),
            ExportPreset::XdcamHd422 => Some(options.xdcam_format.dimensions()),
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 | ExportPreset::Vp9 => {
                options.resolution_limit.max_short_edge().map(|short_e| {
                    let scale = (short_e as f64 / src_w.min(src_h).max(1) as f64).min(1.0);
                    (
                        ((src_w as f64 * scale).round() as u32).max(2),
                        ((src_h as f64 * scale).round() as u32).max(2),
                    )
                })
            }
            ExportPreset::Proxy => options.proxy_resolution.max_short_edge().map(|short_e| {
                let scale = (short_e as f64 / src_w.min(src_h).max(1) as f64).min(1.0);
                (
                    ((src_w as f64 * scale).round() as u32).max(2),
                    ((src_h as f64 * scale).round() as u32).max(2),
                )
            }),
            _ => None,
        };
        let Some((out_w, out_h)) = target_dims else {
            return;
        };
        let out_is_hd = out_w >= 1280 || out_h > 576;
        if src_is_hd == out_is_hd {
            return;
        }

        let input_str = input.to_string_lossy();
        let Some(input_idx) = args
            .windows(2)
            .position(|w| w[0] == "-i" && w[1] == input_str.as_ref())
        else {
            return;
        };

        let in_opts: Vec<String> = if src_is_hd {
            vec![
                "-colorspace".into(),
                "bt709".into(),
                "-color_primaries".into(),
                "bt709".into(),
                "-color_trc".into(),
                "bt709".into(),
            ]
        } else {
            let std_name = if src_h == 576 { "bt470bg" } else { "smpte170m" };
            Self::prepend_color_matrix_filter(
                args,
                &format!("scale=in_color_matrix={std_name}:out_color_matrix=bt709"),
            );
            vec![
                "-colorspace".into(),
                std_name.into(),
                "-color_primaries".into(),
                std_name.into(),
                "-color_trc".into(),
                "bt709".into(),
            ]
        };
        args.extend([
            "-colorspace".into(),
            "bt709".into(),
            "-color_primaries".into(),
            "bt709".into(),
            "-color_trc".into(),
            "bt709".into(),
        ]);
        args.splice(input_idx..input_idx, in_opts);
    }

    fn append_audio_args(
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

    fn append_preset_args(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        waveform_bg_input_idx: Option<usize>,
    ) {
        match preset {
            ExportPreset::VideoLoop => {
                args.extend([
                    "-bitexact".into(),
                    "-bsf:v".into(),
                    "filter_units=remove_types=6".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-movflags".into(),
                    "+faststart".into(),
                    "-preset".into(),
                    "slow".into(),
                    "-crf".into(),
                    "23".into(),
                    "-minrate".into(),
                    "3000k".into(),
                    "-maxrate".into(),
                    "9000k".into(),
                    "-bufsize".into(),
                    "18000k".into(),
                    "-profile:v".into(),
                    "main".into(),
                    "-level:v".into(),
                    "4.0".into(),
                    "-an".into(),
                    "-vf".into(),
                    Self::desqueeze_filter(Some(1080)),
                ]);
            }
            ExportPreset::VideoLoopWithSound => {
                args.extend([
                    "-bitexact".into(),
                    "-bsf:v".into(),
                    "filter_units=remove_types=6".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-movflags".into(),
                    "+faststart".into(),
                    "-preset".into(),
                    "slow".into(),
                    "-crf".into(),
                    "23".into(),
                    "-minrate".into(),
                    "3000k".into(),
                    "-maxrate".into(),
                    "9000k".into(),
                    "-bufsize".into(),
                    "18000k".into(),
                    "-profile:v".into(),
                    "main".into(),
                    "-level:v".into(),
                    "4.0".into(),
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    "128k".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-vf".into(),
                    Self::desqueeze_filter(Some(1080)),
                ]);
            }
            ExportPreset::H264 => {
                match options.hardware_accel.effective_for_current_platform() {
                    HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "h264_videotoolbox".into(),
                            "-q:v".into(),
                            options.quality.videotoolbox_qv().to_string(),
                            "-profile:v".into(),
                            "high".into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "h264_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            options.quality.h264_crf().to_string(),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "h264_vaapi".into(),
                            "-qp".into(),
                            options.quality.h264_crf().to_string(),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "h264_qsv".into(),
                            "-global_quality".into(),
                            options.quality.h264_crf().to_string(),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                            "-pix_fmt".into(),
                            "nv12".into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "h264_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            options.quality.h264_crf().to_string(),
                            "-qp_p".into(),
                            options.quality.h264_crf().to_string(),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx264".into(),
                            "-crf".into(),
                            options.quality.h264_crf().to_string(),
                            "-preset".into(),
                            options.speed.x26x_preset().into(),
                            "-profile:v".into(),
                            "high".into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                }
                if options.container != CodecContainer::Mkv {
                    args.extend(["-movflags".into(), "+faststart".into()]);
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                ]);
                Self::append_audio_args(args, options.audio_format, options.container, options);
                args.extend(["-map".into(), "0:a?".into()]);
            }
            ExportPreset::H265 => {
                match options.hardware_accel.effective_for_current_platform() {
                    HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_videotoolbox".into(),
                            "-q:v".into(),
                            options.quality.videotoolbox_qv().to_string(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            options.quality.h265_crf().to_string(),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_vaapi".into(),
                            "-qp".into(),
                            options.quality.h265_crf().to_string(),
                            "-tag:v".into(),
                            "hvc1".into(),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_qsv".into(),
                            "-global_quality".into(),
                            options.quality.h265_crf().to_string(),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            options.quality.h265_crf().to_string(),
                            "-qp_p".into(),
                            options.quality.h265_crf().to_string(),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx265".into(),
                            "-crf".into(),
                            options.quality.h265_crf().to_string(),
                            "-preset".into(),
                            options.speed.x26x_preset().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "yuv420p10le".into(),
                        ]);
                    }
                }
                if options.container != CodecContainer::Mkv {
                    args.extend(["-movflags".into(), "+faststart".into()]);
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                ]);
                Self::append_audio_args(args, options.audio_format, options.container, options);
                args.extend(["-map".into(), "0:a?".into()]);
            }
            ExportPreset::Av1 => {
                match options.hardware_accel.effective_for_current_platform() {
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "av1_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            options.quality.av1_crf().to_string(),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "av1_vaapi".into(),
                            "-qp".into(),
                            options.quality.av1_crf().to_string(),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "av1_qsv".into(),
                            "-global_quality".into(),
                            options.quality.av1_crf().to_string(),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "av1_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            options.quality.av1_crf().to_string(),
                            "-qp_p".into(),
                            options.quality.av1_crf().to_string(),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Software | HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "libsvtav1".into(),
                            "-crf".into(),
                            options.quality.av1_crf().to_string(),
                            "-preset".into(),
                            options.speed.svtav1_preset().to_string(),
                            "-pix_fmt".into(),
                            "yuv420p10le".into(),
                        ]);
                        let mut svt_params =
                            vec![format!("tune={}", options.av1_tune.svtav1_value())];
                        if options.av1_film_grain > 0 {
                            svt_params
                                .push(format!("film-grain={}", options.av1_film_grain.min(50)));
                            if options.av1_film_grain_denoise {
                                svt_params.push("film-grain-denoise=1".into());
                            }
                        }
                        if options.av1_sharpness != 0 {
                            svt_params
                                .push(format!("sharpness={}", options.av1_sharpness.clamp(-7, 7)));
                        }
                        if options.av1_variance_boost > 0 {
                            svt_params.push("enable-variance-boost=1".into());
                            svt_params.push(format!(
                                "variance-boost-strength={}",
                                options.av1_variance_boost.clamp(1, 4)
                            ));
                            svt_params.push(format!(
                                "variance-boost-curve={}",
                                options.av1_variance_boost_curve.min(4)
                            ));
                        }
                        if options.av1_fast_decode {
                            svt_params.push("fast-decode=1".into());
                        }
                        args.extend(["-svtav1-params".into(), svt_params.join(":")]);
                    }
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                ]);
                Self::append_audio_args(args, options.audio_format, options.container, options);
                args.extend(["-map".into(), "0:a?".into()]);
                if options.container != CodecContainer::Mkv {
                    args.extend(["-movflags".into(), "+faststart".into()]);
                }
            }
            ExportPreset::Av2 => {
                // Full AV2 pipeline runs via `amc_media::av2` (ffmpeg -> y4m | avmenc -> ivf/mkv).
                // Emit a readable preview command when displayed in the Inspector.
                let bit_depth = options.av2.bit_depth.resolve(None);
                let pix = if bit_depth >= 10 {
                    "yuv420p10le"
                } else {
                    "yuv420p"
                };
                args.extend([
                    "-map".into(),
                    "0:v:0".into(),
                    "-an".into(),
                    "-vf".into(),
                    Self::desqueeze_filter(options.av2.resolution_limit.max_short_edge()),
                    "-pix_fmt".into(),
                    pix.into(),
                    "-f".into(),
                    "yuv4mpegpipe".into(),
                    "-strict".into(),
                    "-1".into(),
                ]);
            }
            ExportPreset::Vp9 => {
                args.extend([
                    "-pix_fmt".into(),
                    options.vp9_bit_depth.pixel_format().into(),
                    "-c:v".into(),
                    "libvpx-vp9".into(),
                    "-profile:v".into(),
                    options.vp9_bit_depth.profile().into(),
                    "-crf".into(),
                    options.quality.av1_crf().to_string(),
                    "-b:v".into(),
                    "0".into(),
                    "-row-mt".into(),
                    "1".into(),
                ]);
                for a in options.vp9_speed.ffmpeg_args() {
                    args.push((*a).into());
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "libopus".into(),
                    "-b:a".into(),
                    options.audio_bitrate.ffmpeg_value().into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::ProRes => {
                if options.hardware_accel.effective_for_current_platform()
                    == HardwareAccel::VideoToolbox
                {
                    args.extend([
                        "-pix_fmt".into(),
                        options.prores_profile.videotoolbox_pixel_format().into(),
                        "-c:v".into(),
                        "prores_videotoolbox".into(),
                        "-profile:v".into(),
                        options.prores_profile.videotoolbox_name().into(),
                        "-allow_sw".into(),
                        "1".into(),
                    ]);
                } else {
                    args.extend([
                        "-pix_fmt".into(),
                        options.prores_profile.pixel_format().into(),
                        "-c:v".into(),
                        "prores_ks".into(),
                        "-profile:v".into(),
                        options.prores_profile.ks_profile_index().into(),
                    ]);
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(None),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::DnxHr => {
                args.extend([
                    "-pix_fmt".into(),
                    options.dnxhr_profile.pixel_format().into(),
                    "-c:v".into(),
                    "dnxhd".into(),
                    "-profile:v".into(),
                    options.dnxhr_profile.ffmpeg_profile().into(),
                    "-vf".into(),
                    Self::desqueeze_filter(None),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
                if options.dnxhr_container == DnxHrContainer::Mxf {
                    args.extend(["-ar".into(), "48000".into()]);
                }
            }
            ExportPreset::CineForm => {
                args.extend([
                    "-pix_fmt".into(),
                    options.cineform_profile.pixel_format().into(),
                    "-c:v".into(),
                    "cfhd".into(),
                    "-quality".into(),
                    options.cineform_quality.ffmpeg_name().into(),
                    "-vf".into(),
                    format!(
                        "{},pad=w=ceil(iw/16)*16:h=ih:x=(ow-iw)/2",
                        Self::desqueeze_filter(None)
                    ),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::LosslessFfv1 => {
                args.extend([
                    "-c:v".into(),
                    "ffv1".into(),
                    "-level".into(),
                    "3".into(),
                    "-coder".into(),
                    "1".into(),
                    "-context".into(),
                    "1".into(),
                    "-slicecrc".into(),
                    "1".into(),
                    "-c:a".into(),
                    "pcm_f64le".into(),
                    "-map".into(),
                    "0:v:0?".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::TvHevc => {
                let vf = match options.tv_resolution.dimensions() {
                    Some((w, h)) => Self::desqueeze_forced_16x9(w, h),
                    None => Self::desqueeze_filter(None),
                };
                args.extend([
                    "-pix_fmt".into(),
                    "yuv422p10le".into(),
                    "-c:v".into(),
                    "libx265".into(),
                    "-b:v".into(),
                    options.tv_resolution.bitrate().into(),
                    "-tag:v".into(),
                    "hvc1".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
                Self::append_tv_vf_and_fps(args, vf, options.tv_framerate, true);
            }
            ExportPreset::TvAvcIntra => {
                // SMPTE RP 2027 AVC-Intra 50/100/200 supports HD (1080/720); clamp 4K to 1080p.
                // AVC-Intra Class 50 requires 4:2:0 10-bit (`high10`) at anamorphic 1440x1080 / 960x720 (SAR 4:3).
                let cls = options.avc_intra_class;
                let is_class_50 = cls == crate::preset::AvcIntraClass::Class50;
                let (sq_w, sq_h) = if matches!(options.tv_resolution.dimensions(), Some((1280, 720))) {
                    (1280, 720)
                } else {
                    (1920, 1080)
                };
                let (w, h) = match (sq_h, is_class_50) {
                    (720, true) => (960, 720),
                    (720, false) => (1280, 720),
                    (_, true) => (1440, 1080),
                    (_, false) => (1920, 1080),
                };
                // Fit/pad in square-pixel 16:9 first, then horizontally squeeze to anamorphic Class 50.
                let mut vf = Self::desqueeze_forced_16x9(sq_w, sq_h);
                if is_class_50 {
                    vf.push_str(&format!(",scale={w}:{h},setsar=4/3"));
                }
                let pix_fmt = if is_class_50 {
                    "yuv420p10le"
                } else {
                    "yuv422p10le"
                };
                let profile = if is_class_50 { "high10" } else { "high422" };
                args.extend([
                    "-pix_fmt".into(),
                    pix_fmt.into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-x264opts".into(),
                    format!(
                        "avcintra-class={}:colorprim=bt709:transfer=bt709:colormatrix=bt709:force-cfr=1",
                        cls.class_number()
                    ),
                    "-coder".into(),
                    "0".into(),
                    "-b:v".into(),
                    cls.bitrate().into(),
                    "-g".into(),
                    "1".into(),
                    "-bf".into(),
                    "0".into(),
                    "-profile:v".into(),
                    profile.into(),
                    "-level:v".into(),
                    "4.1".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-ac".into(),
                    options.avc_intra_audio_channels.count().to_string(),
                ]);
                Self::append_tv_vf_and_fps(args, vf, options.tv_framerate, false);
            }
            ExportPreset::XdcamHd422 => {
                let fmt = options.xdcam_format;
                let (w, h) = fmt.dimensions();
                let mut vf = Self::desqueeze_forced_16x9(w, h);
                if let Some(field_rate) = fmt.field_rate() {
                    vf.push_str(&format!(
                        ",fps={field_rate},tinterlace=interleave_top,fieldorder=tff"
                    ));
                }
                args.extend([
                    "-pix_fmt".into(),
                    "yuv422p".into(),
                    "-c:v".into(),
                    "mpeg2video".into(),
                    "-profile:v".into(),
                    "0".into(),
                    "-level:v".into(),
                    "2".into(),
                    "-b:v".into(),
                    "50M".into(),
                    "-minrate".into(),
                    "50M".into(),
                    "-maxrate".into(),
                    "50M".into(),
                    "-bufsize".into(),
                    "17825792".into(),
                    "-rc_init_occupancy".into(),
                    "17825792".into(),
                    "-rc_max_vbv_use".into(),
                    "1".into(),
                    "-rc_min_vbv_use".into(),
                    "1".into(),
                    "-g".into(),
                    fmt.gop_size().to_string(),
                    "-bf".into(),
                    "2".into(),
                    "-sc_threshold".into(),
                    "1000000000".into(),
                    "-mpv_flags".into(),
                    "+strict_gop".into(),
                    "-flags".into(),
                    if fmt.is_interlaced() {
                        "+ilme+ildct+cgop".into()
                    } else {
                        "+cgop".into()
                    },
                ]);
                if fmt.is_interlaced() {
                    args.extend(["-alternate_scan".into(), "1".into()]);
                }
                args.extend([
                    "-intra_vlc".into(),
                    "1".into(),
                    "-non_linear_quant".into(),
                    "1".into(),
                    "-intra_dc_precision".into(),
                    "2".into(),
                    "-qmin".into(),
                    "1".into(),
                    "-qmax".into(),
                    "28".into(),
                    "-vf".into(),
                    vf,
                    "-r".into(),
                    fmt.frame_rate().into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-ac".into(),
                    options.xdcam_audio_channels.count().to_string(),
                    "-f".into(),
                    "mxf".into(),
                ]);
            }
            ExportPreset::Proxy => {
                let hw = options.hardware_accel.effective_for_current_platform();
                match options.proxy_codec {
                    ProxyCodec::Hevc => match hw {
                        HardwareAccel::VideoToolbox => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_videotoolbox".into(),
                                "-q:v".into(),
                                "55".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Nvenc => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_nvenc".into(),
                                "-rc".into(),
                                "vbr".into(),
                                "-cq".into(),
                                "26".into(),
                                "-b:v".into(),
                                "0".into(),
                                "-preset".into(),
                                "p3".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Vaapi => {
                            args.extend([
                                "-c:v".into(),
                                "hevc_vaapi".into(),
                                "-qp".into(),
                                "26".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Qsv => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_qsv".into(),
                                "-global_quality".into(),
                                "26".into(),
                                "-preset".into(),
                                "faster".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Amf => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_amf".into(),
                                "-rc".into(),
                                "cqp".into(),
                                "-qp_i".into(),
                                "26".into(),
                                "-qp_p".into(),
                                "26".into(),
                                "-quality".into(),
                                "speed".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Software => {
                            args.extend([
                                "-pix_fmt".into(),
                                "yuv420p10le".into(),
                                "-c:v".into(),
                                "libx265".into(),
                                "-crf".into(),
                                "26".into(),
                                "-preset".into(),
                                "fast".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                    },
                    ProxyCodec::ProRes => {
                        if hw == HardwareAccel::VideoToolbox {
                            args.extend([
                                "-pix_fmt".into(),
                                "p210le".into(),
                                "-c:v".into(),
                                "prores_videotoolbox".into(),
                                "-profile:v".into(),
                                "0".into(),
                                "-allow_sw".into(),
                                "1".into(),
                            ]);
                        } else {
                            args.extend([
                                "-pix_fmt".into(),
                                "yuv422p10le".into(),
                                "-c:v".into(),
                                "prores_ks".into(),
                                "-profile:v".into(),
                                "0".into(),
                            ]);
                        }
                    }
                    ProxyCodec::Dnxhd => {
                        args.extend([
                            "-pix_fmt".into(),
                            "yuv422p".into(),
                            "-c:v".into(),
                            "dnxhd".into(),
                            "-profile:v".into(),
                            "dnxhr_lb".into(),
                        ]);
                    }
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.proxy_resolution.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::StreamCopy => {
                args.extend([
                    "-map".into(),
                    "0".into(),
                    "-c".into(),
                    "copy".into(),
                    "-map".into(),
                    "-0:s?".into(),
                    "-copy_unknown".into(),
                ]);
            }
            ExportPreset::AudioOnly => {
                args.push("-vn".into());
                match options.audio_only_format {
                    AudioOnlyFormat::Wav => {
                        args.extend([
                            "-c:a".into(),
                            options.audio_only_wav_bit_depth.ffmpeg_codec().into(),
                            "-rf64".into(),
                            "auto".into(),
                        ]);
                    }
                    AudioOnlyFormat::Flac => {
                        args.extend(["-c:a".into(), "flac".into()]);
                    }
                    AudioOnlyFormat::Aac | AudioOnlyFormat::Mp4Aac => {
                        args.extend([
                            "-c:a".into(),
                            "aac".into(),
                            "-b:a".into(),
                            options.audio_bitrate.ffmpeg_value().into(),
                            "-movflags".into(),
                            "+faststart".into(),
                        ]);
                    }
                    AudioOnlyFormat::Mp3 => {
                        args.extend([
                            "-c:a".into(),
                            "libmp3lame".into(),
                            "-b:a".into(),
                            options.audio_bitrate.ffmpeg_value().into(),
                        ]);
                    }
                    AudioOnlyFormat::Opus => {
                        args.extend([
                            "-c:a".into(),
                            "libopus".into(),
                            "-b:a".into(),
                            options.audio_bitrate.ffmpeg_value().into(),
                        ]);
                    }
                }
            }
            ExportPreset::AnimatedStill => {
                let anim = &options.animated_still;
                let max_dim = (anim.max_dimension > 0).then_some(anim.max_dimension);
                let fps_prefix = if anim.fps > 0 {
                    format!("fps={},", anim.fps.clamp(1, 60))
                } else {
                    String::new()
                };
                match options.animated_still_format {
                    AnimatedStillFormat::Avif => {
                        let crf = (63u32.saturating_sub((anim.quality.min(100) * 50) / 100))
                            .clamp(12, 55);
                        args.extend([
                            "-pix_fmt".into(),
                            "yuv420p10le".into(),
                            "-c:v".into(),
                            "libsvtav1".into(),
                            "-preset".into(),
                            "6".into(),
                            "-crf".into(),
                            crf.to_string(),
                            "-f".into(),
                            "avif".into(),
                            "-an".into(),
                            "-vf".into(),
                            format!("{fps_prefix}{}", Self::desqueeze_filter(max_dim)),
                        ]);
                    }
                    AnimatedStillFormat::Gif => {
                        let gif_fps = if anim.fps > 0 {
                            anim.fps.clamp(1, 50)
                        } else {
                            15
                        };
                        let scale_chain = Self::desqueeze_filter(max_dim);
                        args.extend([
                            "-vf".into(),
                            format!(
                                "fps={gif_fps},{scale_chain},split[s0][s1];\
                                 [s0]palettegen=max_colors=256:stats_mode=diff[p];\
                                 [s1][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle"
                            ),
                            "-loop".into(),
                            anim.loop_count.to_string(),
                            "-an".into(),
                        ]);
                    }
                    AnimatedStillFormat::Apng => {
                        args.extend([
                            "-plays".into(),
                            anim.loop_count.to_string(),
                            "-vf".into(),
                            format!("{fps_prefix}{}", Self::desqueeze_filter(max_dim)),
                            "-an".into(),
                        ]);
                    }
                    AnimatedStillFormat::Webp => {
                        args.extend([
                            "-c:v".into(),
                            "libwebp_anim".into(),
                            "-lossless".into(),
                            if anim.lossless { "1" } else { "0" }.into(),
                            "-q:v".into(),
                            anim.quality.min(100).to_string(),
                            "-loop".into(),
                            anim.loop_count.to_string(),
                            "-vf".into(),
                            format!("{fps_prefix}{}", Self::desqueeze_filter(max_dim)),
                            "-an".into(),
                        ]);
                    }
                }
            }
            ExportPreset::WaveformVideo => {
                let (w, h) = options.waveform_resolution.dimensions();
                let mode = options.waveform_style.ffmpeg_mode();
                let fps = options.waveform_fps.clamp(15, 60);
                let fg_hex = options
                    .waveform_custom_fg_hex
                    .as_deref()
                    .and_then(parse_hex_to_ffmpeg)
                    .unwrap_or_else(|| options.waveform_color.ffmpeg_hex().to_string());
                let bg_hex = options
                    .waveform_custom_bg_hex
                    .as_deref()
                    .and_then(parse_hex_to_ffmpeg)
                    .unwrap_or_else(|| "0x111216".to_string());
                let opacity = options.waveform_opacity.clamp(0.1, 1.0);
                let color_spec = if opacity < 0.999 {
                    format!("{fg_hex}@{opacity:.2}")
                } else {
                    fg_hex
                };
                let audio_pre = if options.waveform_normalize {
                    "dynaudnorm=f=150:g=15,"
                } else {
                    ""
                };
                let wave_h = ((h as f64) * 0.45).round() as u32;
                let graph = if options.waveform_transparent {
                    format!(
                        "color=c=black@0.0:s={w}x{h}:r={fps},format=rgba[bg];\
                         [0:a]{audio_pre}showwaves=s={w}x{wave_h}:mode={mode}:rate={fps}:colors={color_spec},format=rgba[wave];\
                         [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuva444p10le[vout]"
                    )
                } else if let Some(bg_idx) = waveform_bg_input_idx {
                    format!(
                        "[{bg_idx}:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},fps={fps}[bg];\
                         [0:a]{audio_pre}showwaves=s={w}x{wave_h}:mode={mode}:rate={fps}:colors={color_spec}[wave];\
                         [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuv420p[vout]"
                    )
                } else {
                    format!(
                        "color=c={bg_hex}:s={w}x{h}:r={fps}[bg];\
                         [0:a]{audio_pre}showwaves=s={w}x{wave_h}:mode={mode}:rate={fps}:colors={color_spec}[wave];\
                         [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuv420p[vout]"
                    )
                };
                args.extend([
                    "-filter_complex".into(),
                    graph,
                    "-map".into(),
                    "[vout]".into(),
                    "-map".into(),
                    "0:a:0".into(),
                ]);
                if options.waveform_transparent {
                    args.extend([
                        "-c:v".into(),
                        "prores_ks".into(),
                        "-profile:v".into(),
                        "4".into(),
                        "-pix_fmt".into(),
                        "yuva444p10le".into(),
                        "-c:a".into(),
                        "pcm_s24le".into(),
                    ]);
                } else {
                    args.extend([
                        "-c:v".into(),
                        "libx264".into(),
                        "-crf".into(),
                        "20".into(),
                        "-preset".into(),
                        options.speed.x26x_preset().into(),
                        "-pix_fmt".into(),
                        "yuv420p".into(),
                        "-c:a".into(),
                        "aac".into(),
                        "-b:a".into(),
                        options.audio_bitrate.ffmpeg_value().into(),
                        "-movflags".into(),
                        "+faststart".into(),
                    ]);
                }
            }
            ExportPreset::ImageSequence => {
                args.extend(["-map".into(), "0:v:0".into(), "-an".into()]);
                args.extend(
                    options
                        .image_sequence_format
                        .ffmpeg_codec_args_with_quality(options.image_sequence_jpeg_quality),
                );
            }
            ExportPreset::Dcp | ExportPreset::Imf => {
                // Full multi-asset SMPTE packages are built by `amc_media::cinema`
                args.extend(["-map".into(), "0:v:0".into(), "-c:v".into(), "libopenjpeg".into()]);
            }
            ExportPreset::Custom1
            | ExportPreset::Custom2
            | ExportPreset::Custom3
            | ExportPreset::Custom4
            | ExportPreset::Custom5
            | ExportPreset::Custom6
            | ExportPreset::Custom7
            | ExportPreset::Custom8
            | ExportPreset::Custom9
            | ExportPreset::Custom10 => {
                if let Some(idx) = preset.custom_slot_index()
                    && let Some(slot) = options.custom_slots.get(idx)
                {
                    args.extend(parse_shell_args(&slot.ffmpeg_args));
                }
            }
        }
    }

    fn append_tv_vf_and_fps(
        args: &mut Vec<String>,
        base_vf: String,
        mode: TvFramerateMode,
        is_hevc: bool,
    ) {
        match mode {
            TvFramerateMode::Source => {
                args.extend(["-vf".into(), base_vf]);
            }
            TvFramerateMode::P25 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "25".into()]);
            }
            TvFramerateMode::P50 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "50".into()]);
            }
            TvFramerateMode::I50 => {
                if is_hevc {
                    args.extend(["-x265-params".into(), "interlace=tff".into()]);
                } else {
                    args.extend(["-flags".into(), "+ilme+ildct".into()]);
                }
                args.extend([
                    "-r".into(),
                    "25".into(),
                    "-vf".into(),
                    format!("{base_vf},fps=50,tinterlace=interleave_top,fieldorder=tff"),
                ]);
            }
            TvFramerateMode::P2997 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "30000/1001".into()]);
            }
            TvFramerateMode::P5994 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "60000/1001".into()]);
            }
            TvFramerateMode::I5994 => {
                if is_hevc {
                    args.extend(["-x265-params".into(), "interlace=tff".into()]);
                } else {
                    args.extend(["-flags".into(), "+ilme+ildct".into()]);
                }
                args.extend([
                    "-r".into(),
                    "30000/1001".into(),
                    "-vf".into(),
                    format!("{base_vf},fps=60000/1001,tinterlace=interleave_top,fieldorder=tff"),
                ]);
            }
        }
    }
}

/// Computes the target output path for `source` in `output_dir` using the default template.
pub fn resolve_output_path(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    custom_stem: Option<&str>,
    overwrite: bool,
) -> PathBuf {
    resolve_output_path_with_template(
        source,
        output_dir,
        preset,
        options,
        DEFAULT_FILENAME_TEMPLATE,
        custom_stem,
        overwrite,
    )
}

/// Computes the target output path using a configurable filename template (`{name}{suffix}`).
pub fn resolve_output_path_with_template(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    custom_stem: Option<&str>,
    overwrite: bool,
) -> PathBuf {
    resolve_output_path_with_comment(
        source,
        output_dir,
        preset,
        options,
        filename_template,
        custom_stem,
        None,
        overwrite,
    )
}

/// Computes the target output path using a configurable filename template including `{comment}`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_output_path_with_comment(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    custom_stem: Option<&str>,
    comment: Option<&str>,
    overwrite: bool,
) -> PathBuf {
    resolve_output_path_with_processing(
        source,
        output_dir,
        preset,
        options,
        filename_template,
        custom_stem,
        comment,
        None,
        None,
        &FileNameProcessingSettings::default(),
        overwrite,
    )
}

/// Computes the target output path applying full Swift 4.8 filename processing rules
/// (space/Scandinavian/special-char sanitization, preset suffix toggle, `{counter}`, `{framerate}`).
#[allow(clippy::too_many_arguments)]
pub fn resolve_output_path_with_processing(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    custom_stem: Option<&str>,
    comment: Option<&str>,
    framerate: Option<&str>,
    counter: Option<u64>,
    processing: &FileNameProcessingSettings,
    overwrite: bool,
) -> PathBuf {
    let stem = custom_stem
        .and_then(crate::filename::sanitize_output_stem)
        .unwrap_or_else(|| {
            let base = source
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");
            let suffix = preset.file_suffix(options);
            let preset_tag = suffix.trim_start_matches('_');
            let res_label = options.effective_resolution_label(preset);
            render_filename_stem_full(
                filename_template,
                base,
                &suffix,
                preset_tag,
                res_label.as_deref(),
                framerate,
                comment,
                counter,
                processing,
            )
        });

    let ext = preset.output_extension(options, Some(source));
    let is_dir_preset = matches!(
        preset,
        ExportPreset::Dcp | ExportPreset::Imf | ExportPreset::ImageSequence
    );
    let candidate = output_dir.join(format!("{stem}.{ext}"));
    let collision_path = |p: &Path| -> PathBuf {
        if is_dir_preset {
            p.with_extension("")
        } else {
            p.to_path_buf()
        }
    };

    // Never allow outputting directly onto the source file path, even when overwrite is enabled.
    let candidate_target = collision_path(&candidate);
    if candidate != source && candidate_target != source && (overwrite || !candidate_target.exists())
    {
        return candidate;
    }

    for n in 1..10_000u32 {
        let numbered = output_dir.join(format!("{stem}_{n}.{ext}"));
        let numbered_target = collision_path(&numbered);
        if numbered != source && numbered_target != source && !numbered_target.exists() {
            return numbered;
        }
    }
    candidate
}

fn parse_hex_to_ffmpeg(raw: &str) -> Option<String> {
    let hex = raw.trim().trim_start_matches('#').trim_start_matches("0x");
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(format!("0x{}", hex.to_ascii_lowercase()))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_h264_command_with_trim() {
        let opts = PresetOptions::default();
        let trim = TrimPlan {
            start: Some(2.5),
            end: Some(10.0),
        };
        let cmd = FfmpegCommandBuilder::build(
            Path::new("/tmp/clip.mov"),
            Path::new("/tmp/clip_h264.mp4"),
            ExportPreset::H264,
            &opts,
            &trim,
            Some(30.0),
        )
        .unwrap();

        assert!(cmd.args.contains(&"-ss".to_string()));
        assert!(cmd.args.contains(&"2.500".to_string()));
        assert!(cmd.args.contains(&"-t".to_string()));
        assert!(cmd.args.contains(&"7.500".to_string()));
        assert!(cmd.args.contains(&"libx264".to_string()));
        assert_eq!(cmd.effective_duration, Some(7.5));
    }

    #[test]
    fn rejects_inverted_trim_range() {
        let opts = PresetOptions::default();
        let trim = TrimPlan {
            start: Some(12.0),
            end: Some(5.0),
        };
        let err = FfmpegCommandBuilder::build(
            Path::new("/tmp/clip.mov"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &opts,
            &trim,
            Some(30.0),
        )
        .unwrap_err();
        assert!(matches!(err, CommandBuildError::InvalidTrimRange { .. }));
    }

    #[test]
    fn stream_copy_keeps_source_extension() {
        let opts = PresetOptions::default();
        let out = resolve_output_path(
            Path::new("/nonexistent/test.mkv"),
            Path::new("/nonexistent"),
            ExportPreset::StreamCopy,
            &opts,
            None,
            true,
        );
        assert_eq!(out, PathBuf::from("/nonexistent/test_copy.mkv"));
    }

    #[test]
    fn injects_loudnorm_and_promotes_audio_copy() {
        let opts = PresetOptions {
            audio_format: CodecAudioFormat::Copy,
            ..Default::default()
        };
        let loud = LoudnessConfig::for_target(crate::loudness::LoudnessTarget::EbuR128);
        let cmd = FfmpegCommandBuilder::build_with_loudness(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &opts,
            &TrimPlan::default(),
            None,
            None,
            Some(&loud),
            None,
            None,
            Some(10.0),
        )
        .unwrap();

        let af_idx = cmd.args.iter().position(|a| a == "-af").unwrap();
        assert!(cmd.args[af_idx + 1].contains("loudnorm=I=-23.0"));
        let ca_idx = cmd.args.iter().position(|a| a == "-c:a").unwrap();
        assert_eq!(cmd.args[ca_idx + 1], "aac");
    }

    #[test]
    fn vaapi_command_initializes_device_and_hwupload_after_subtitles() {
        let opts = PresetOptions {
            hardware_accel: HardwareAccel::Vaapi,
            ..Default::default()
        };
        let mut sub = SubtitleAttachment::new(PathBuf::from("/tmp/sub.srt"));
        sub.mode = SubtitleMode::BurnIn;
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                subtitle: Some(&sub),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();

        if HardwareAccel::Vaapi.effective_for_current_platform() == HardwareAccel::Vaapi {
            let dev_idx = cmd.args.iter().position(|a| a == "-vaapi_device").unwrap();
            let in_idx = cmd.args.iter().position(|a| a == "-i").unwrap();
            assert!(dev_idx < in_idx);
            let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
            let vf = &cmd.args[vf_idx + 1];
            let sub_pos = vf.find("subtitles=").unwrap();
            let upload_pos = vf.find("format=nv12,hwupload").unwrap();
            assert!(sub_pos < upload_pos);
        } else {
            // On macOS, VA-API falls back cleanly to Software without injecting -vaapi_device
            assert!(!cmd.args.iter().any(|a| a == "-vaapi_device"));
        }
    }

    #[test]
    fn resolve_output_never_overwrites_source_and_numbers_existing_dcp_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("clip.mp4");
        std::fs::write(&src, b"data").unwrap();

        let opts = PresetOptions::default();
        // Even with overwrite=true and template="{name}", must not return `src` itself
        let out = resolve_output_path_with_template(
            &src,
            dir.path(),
            ExportPreset::H264,
            &opts,
            "{name}",
            None,
            true,
        );
        assert_ne!(out, src);

        // Existing DCP directory collides when overwrite=false
        std::fs::create_dir_all(dir.path().join("clip_DCP")).unwrap();
        let dcp_out = resolve_output_path_with_template(
            &src,
            dir.path(),
            ExportPreset::Dcp,
            &opts,
            "{name}{suffix}",
            None,
            false,
        );
        assert_eq!(dcp_out.with_extension(""), dir.path().join("clip_DCP_1"));
    }

    #[test]
    fn stream_copy_applies_clean_bframe_end_cut_and_eof() {
        let opts = PresetOptions::default();
        let trim = TrimPlan {
            start: Some(2.0),
            end: Some(12.0),
        };
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::StreamCopy,
            &opts,
            &trim,
            &CommandExtras {
                stream_copy_end_cut: Some(StreamCopyEndCut::At {
                    end: 10.08,
                    frame: 0.04,
                }),
                ..Default::default()
            },
            None,
            Some(30.0),
        )
        .unwrap();
        let t_idx = cmd.args.iter().position(|a| a == "-t").unwrap();
        assert_eq!(cmd.args[t_idx + 1], "10.080000");
        let bsf_idx = cmd.args.iter().position(|a| a == "-bsf:v").unwrap();
        assert!(cmd.args[bsf_idx + 1].starts_with("noise=drop="));

        let cmd_eof = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::StreamCopy,
            &opts,
            &trim,
            &CommandExtras {
                stream_copy_end_cut: Some(StreamCopyEndCut::EndOfFile),
                ..Default::default()
            },
            None,
            Some(30.0),
        )
        .unwrap();
        assert!(!cmd_eof.args.contains(&"-t".to_string()));
        assert!(!cmd_eof.args.contains(&"-bsf:v".to_string()));
    }

    #[test]
    fn speed_trim_places_t_before_input_and_tv_interlace_stays_after_adjustments() {
        let opts = PresetOptions {
            tv_framerate: TvFramerateMode::I50,
            ..Default::default()
        };
        let trim = TrimPlan {
            start: Some(2.0),
            end: Some(10.0),
        };
        let adj = MediaAdjustments {
            speed: 0.5,
            flip_horizontal: true,
            ..Default::default()
        };
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mxf"),
            ExportPreset::TvHevc,
            &opts,
            &trim,
            &CommandExtras {
                adjustments: Some(&adj),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(20.0),
        )
        .unwrap();

        let t_idx = cmd.args.iter().position(|a| a == "-t").unwrap();
        let in_idx = cmd.args.iter().position(|a| a == "-i").unwrap();
        assert!(t_idx < in_idx, "speed-adjusted trim `-t` must precede `-i`");
        assert_eq!(cmd.args[t_idx + 1], "8.000");

        let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
        let vf = &cmd.args[vf_idx + 1];
        let flip_pos = vf.find("hflip").unwrap();
        let interlace_pos = vf.find("tinterlace=interleave_top").unwrap();
        assert!(flip_pos < interlace_pos, "adjustments must run before TV re-interlacing");
    }

    #[test]
    fn audio_routing_downmix_promotes_copy_and_stream_copy_keeps_subtitles() {
        use crate::audio_routing::{AudioTrackRoute, ChannelDownmix};

        let opts = PresetOptions {
            audio_format: CodecAudioFormat::Copy,
            ..Default::default()
        };
        let mut routing = AudioRoutingConfig {
            tracks: vec![AudioTrackRoute {
                source_audio_index: 0,
                enabled: true,
                downmix: ChannelDownmix::Stereo,
                custom_title: None,
                encoding: AudioTrackEncoding::Preset,
                mca_override: crate::audio_routing::AudioTrackMcaOverride::Auto,
                mca_audio_element: None,
            }],
            mixdown_to_stereo: false,
            mute_all: false,
            channel_operation: None,
        };
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mkv"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                ..Default::default()
            },
            None,
            Some(10.0),
        )
        .unwrap();
        let ca_idx = cmd.args.iter().position(|a| a == "-c:a").unwrap();
        assert_eq!(cmd.args[ca_idx + 1], "aac");

        routing.tracks[0].downmix = ChannelDownmix::Original;
        routing.tracks[0].custom_title = Some("Main".into());
        let sc = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mkv"),
            Path::new("/tmp/out.mkv"),
            ExportPreset::StreamCopy,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                keep_subtitles: true,
                ..Default::default()
            },
            None,
            Some(10.0),
        )
        .unwrap();
        assert!(
            sc.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s?"),
            "StreamCopy + custom audio routing + keep_subtitles must map 0:s?"
        );
    }

    #[test]
    fn custom_stem_path_traversal_cannot_escape_output_dir() {
        let dir = tempfile::tempdir().unwrap();
        let src = Path::new("/media/input.mov");
        let opts = PresetOptions::default();
        let proc = FileNameProcessingSettings::default();
        for bad in ["../../evil", "../outside", "/etc/passwd", "..", ".", "..."] {
            let resolved = resolve_output_path_with_processing(
                src,
                dir.path(),
                ExportPreset::H264,
                &opts,
                "{name}{suffix}",
                Some(bad),
                None,
                None,
                None,
                &proc,
                true,
            );
            assert_eq!(
                resolved.parent(),
                Some(dir.path()),
                "resolved path {resolved:?} escaped output_dir for stem {bad:?}"
            );
        }
    }

    #[test]
    fn speed_change_strips_chapters_and_subtitles_and_shifts_burnin_pts() {
        let opts = PresetOptions::default();
        let trim = TrimPlan {
            start: Some(5.0),
            end: Some(15.0),
        };
        let adj = MediaAdjustments {
            speed: 2.0,
            ..Default::default()
        };
        let mut sub = SubtitleAttachment::new(PathBuf::from("/tmp/captions.srt"));
        sub.mode = SubtitleMode::BurnIn;
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &opts,
            &trim,
            &CommandExtras {
                adjustments: Some(&adj),
                subtitle: Some(&sub),
                keep_subtitles: true,
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(30.0),
        )
        .unwrap();

        assert!(
            cmd.args.windows(2).any(|w| w[0] == "-map_chapters" && w[1] == "-1"),
            "speed change must strip stale chapters"
        );
        assert!(
            !cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s?"),
            "speed change must omit soft subtitles"
        );
        let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
        let vf = &cmd.args[vf_idx + 1];
        assert!(
            vf.contains("setpts=PTS+5.000/TB,subtitles="),
            "burn-in subtitle with trim.start must shift PTS forward, got: {vf}"
        );
        assert!(
            vf.contains(",setpts=PTS-STARTPTS,setpts=0.500000*PTS"),
            "burn-in subtitle must reset PTS before speed setpts, got: {vf}"
        );

        // AudioOnly + speed + trim must also place -t before -i
        let audio_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.wav"),
            Path::new("/tmp/out.wav"),
            ExportPreset::AudioOnly,
            &opts,
            &trim,
            &CommandExtras {
                adjustments: Some(&adj),
                ..Default::default()
            },
            None,
            Some(30.0),
        )
        .unwrap();
        let t_idx = audio_cmd.args.iter().position(|a| a == "-t").unwrap();
        let in_idx = audio_cmd.args.iter().position(|a| a == "-i").unwrap();
        assert!(t_idx < in_idx, "AudioOnly speed+trim must place -t on input");
    }

    #[test]
    fn rotation_runs_before_cineform_pad_and_broadcast_scale_and_vp9_xdcam_options_emit() {
        use crate::{
            CineFormProfile, CineFormQuality, VideoRotation, Vp9BitDepth, Vp9Container, Vp9Speed,
            XdcamAudioChannels, XdcamFormat,
        };

        // 1. CineForm quality + profile + rotation ordering
        let cf_opts = PresetOptions {
            cineform_profile: CineFormProfile::Rgba4444,
            cineform_quality: CineFormQuality::FilmScan2,
            ..Default::default()
        };
        let rot = MediaAdjustments {
            rotation: VideoRotation::Clockwise90,
            ..Default::default()
        };
        let cf_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mov"),
            ExportPreset::CineForm,
            &cf_opts,
            &TrimPlan::default(),
            &CommandExtras {
                adjustments: Some(&rot),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        let vf_idx = cf_cmd.args.iter().position(|a| a == "-vf").unwrap();
        let vf = &cf_cmd.args[vf_idx + 1];
        assert!(
            vf.find("transpose=1").unwrap() < vf.find("pad=w=ceil").unwrap(),
            "rotation must precede CineForm mod-16 padding, got: {vf}"
        );
        assert!(cf_cmd.args.windows(2).any(|w| w[0] == "-quality" && w[1] == "film2"));
        assert!(cf_cmd.args.windows(2).any(|w| w[0] == "-pix_fmt" && w[1] == "gbrap12le"));

        // 2. VP9 10-bit + speed + MKV container
        let vp9_opts = PresetOptions {
            vp9_container: Vp9Container::Mkv,
            vp9_bit_depth: Vp9BitDepth::Bit10,
            vp9_speed: Vp9Speed::Slow,
            ..Default::default()
        };
        let vp9_cmd = FfmpegCommandBuilder::build(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mkv"),
            ExportPreset::Vp9,
            &vp9_opts,
            &TrimPlan::default(),
            Some(10.0),
        )
        .unwrap();
        assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-profile:v" && w[1] == "2"));
        assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-pix_fmt" && w[1] == "yuv420p10le"));
        assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-cpu-used" && w[1] == "0"));
        assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-deadline" && w[1] == "good"));

        // 3. XDCAM HD422 Sony broadcast flags + 8-channel format
        let xd_opts = PresetOptions {
            xdcam_format: XdcamFormat::I5994_1080,
            xdcam_audio_channels: XdcamAudioChannels::Ch8,
            ..Default::default()
        };
        let xd_cmd = FfmpegCommandBuilder::build(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mxf"),
            ExportPreset::XdcamHd422,
            &xd_opts,
            &TrimPlan::default(),
            Some(10.0),
        )
        .unwrap();
        assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-rc_init_occupancy" && w[1] == "17825792"));
        assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-mpv_flags" && w[1] == "+strict_gop"));
        assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-ac" && w[1] == "8"));
        assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-g" && w[1] == "15"));
    }

    #[test]
    fn animated_webp_uses_libwebp_anim_nvenc_uses_vbr_and_pcm_mp4_coerces() {
        // 1. Animated WebP uses libwebp_anim and honors AnimatedStillOptions
        let webp_opts = PresetOptions {
            animated_still_format: AnimatedStillFormat::Webp,
            animated_still: crate::preset::AnimatedStillOptions {
                fps: 20,
                quality: 82,
                lossless: true,
                loop_count: 3,
                max_dimension: 720,
            },
            ..Default::default()
        };
        let webp_cmd = FfmpegCommandBuilder::build(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.webp"),
            ExportPreset::AnimatedStill,
            &webp_opts,
            &TrimPlan::default(),
            Some(5.0),
        )
        .unwrap();
        assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-c:v" && w[1] == "libwebp_anim"));
        assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-lossless" && w[1] == "1"));
        assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-q:v" && w[1] == "82"));
        assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-loop" && w[1] == "3"));
        let vf = webp_cmd.args.windows(2).find(|w| w[0] == "-vf").unwrap()[1].as_str();
        assert!(vf.contains("fps=20,"));

        // 2. NVENC uses -rc vbr -b:v 0 alongside -cq, and PCM in MP4 coerces to AAC
        let nv_opts = PresetOptions {
            hardware_accel: HardwareAccel::Nvenc,
            container: CodecContainer::Mp4,
            audio_format: CodecAudioFormat::Pcm24,
            ..Default::default()
        };
        let nv_cmd = FfmpegCommandBuilder::build(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &nv_opts,
            &TrimPlan::default(),
            Some(10.0),
        )
        .unwrap();
        if HardwareAccel::Nvenc.effective_for_current_platform() == HardwareAccel::Nvenc {
            assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-rc" && w[1] == "vbr"));
            assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-b:v" && w[1] == "0"));
        } else {
            assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-c:v" && w[1] == "libx264"));
        }
        assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "aac"));

        // 3. Bitmap subtitle codecs are skipped when muxing MP4 mov_text
        let sub_extras = CommandExtras {
            keep_subtitles: true,
            source_subtitle_codecs: vec!["hdmv_pgs_subtitle".into(), "subrip".into()],
            ..Default::default()
        };
        let sub_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mkv"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &sub_extras,
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(sub_cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:1?"));
        assert!(!sub_cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:0?"));

        // 4. Pixel format alpha helper rejects gray/vaapi/cuda and accepts real alpha formats
        assert!(!crate::metadata::pixel_format_has_alpha("gray"));
        assert!(!crate::metadata::pixel_format_has_alpha("vaapi"));
        assert!(!crate::metadata::pixel_format_has_alpha("cuda"));
        assert!(crate::metadata::pixel_format_has_alpha("rgba"));
        assert!(crate::metadata::pixel_format_has_alpha("yuva444p10le"));
        assert!(crate::metadata::pixel_format_has_alpha("gbrap12le"));

        // 5. Cross-platform settings snapshot with VideoToolbox deserializes cleanly everywhere
        let mac_json = r#"{"preset_options":{"hardware_accel":"VideoToolbox"}}"#;
        let imported = crate::settings::AppSettings::import_snapshot(mac_json).unwrap();
        assert_eq!(imported.schema_version, crate::settings::CURRENT_SETTINGS_SCHEMA_VERSION);
        assert_eq!(
            crate::preset::parse_preset_name("hevc", &imported.preset_options),
            Some(ExportPreset::H265)
        );
    }

    #[test]
    fn builds_channel_ops_replacement_audio_embedded_burn_and_disabled_tc() {
        // 1. Audio channel operation: MergeToStereo + SwapChannels + SplitToMono
        let mut routing = AudioRoutingConfig {
            channel_operation: Some(AudioChannelOperation::MergeToStereo(vec![0, 1])),
            ..Default::default()
        };
        let cmd_merge = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        let fc = cmd_merge
            .args
            .windows(2)
            .find(|w| w[0] == "-filter_complex")
            .map(|w| w[1].as_str())
            .unwrap();
        assert!(fc.contains("amerge=inputs=2"));

        routing.channel_operation = Some(AudioChannelOperation::SplitToMono {
            stream_index: 0,
            layout: "stereo".into(),
        });
        let cmd_split = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mov"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(cmd_split.args.windows(2).any(|w| w[0] == "-map" && w[1] == "[L]"));
        assert!(cmd_split.args.windows(2).any(|w| w[0] == "-map" && w[1] == "[R]"));

        // 2. External replacement audio (Replace and Mix modes)
        let adj_replace = MediaAdjustments {
            replacement_audio_path: Some(PathBuf::from("/tmp/vo.wav")),
            replacement_audio_mode: ReplacementAudioMode::Replace,
            ..Default::default()
        };
        let cmd_rep = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                adjustments: Some(&adj_replace),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(cmd_rep.args.windows(2).any(|w| w[0] == "-i" && w[1] == "/tmp/vo.wav"));
        assert!(cmd_rep.args.windows(2).any(|w| w[0] == "-map" && w[1] == "1:a:0"));
        assert!(cmd_rep.args.contains(&"-shortest".to_string()));

        let adj_mix = MediaAdjustments {
            replacement_audio_path: Some(PathBuf::from("/tmp/music.wav")),
            replacement_audio_mode: ReplacementAudioMode::Mix,
            ..Default::default()
        };
        let cmd_mix = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/in.mp4"),
            Path::new("/tmp/out.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                adjustments: Some(&adj_mix),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(cmd_mix
            .args
            .iter()
            .any(|a| a.contains("[0:a:0][1:a:0]amix=inputs=2")));

        // 3. Embedded subtitle burn-in with top position & background box + disabled timecode
        let mut sub = SubtitleAttachment::from_embedded_stream(1, Some("eng"));
        sub.burn_style.background_box = true;
        sub.burn_style.position = crate::subtitles::SubtitleBurnPosition::Top;
        sub.burn_style.font_size = 30;
        let edits = MetadataEdits {
            timecode_mode: TimecodeMode::Disable,
            ..Default::default()
        };
        let cmd_sub = FfmpegCommandBuilder::build_with_extras(
            Path::new("/tmp/source.mkv"),
            Path::new("/tmp/out.mov"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                subtitle: Some(&sub),
                metadata_edits: Some(&edits),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        let vf = cmd_sub
            .args
            .windows(2)
            .find(|w| w[0] == "-vf")
            .map(|w| w[1].as_str())
            .unwrap();
        assert!(vf.contains(":si=1:"));
        assert!(vf.contains("Alignment=8"));
        assert!(vf.contains("BorderStyle=3"));
        assert!(cmd_sub.args.windows(2).any(|w| w[0] == "-write_tmcd" && w[1] == "0"));

        // 4. SpecialCharRemovalMode (Loose keeps Unicode & safe punctuation, Strict strips non-ASCII) & CommentDateFormat
        let loose = crate::filename::FileNameProcessingSettings {
            special_char_mode: crate::filename::SpecialCharRemovalMode::Loose,
            ..Default::default()
        };
        assert_eq!(loose.sanitize_source_stem("Café! #1:bad?"), "Café! #1bad");
        let strict = crate::filename::FileNameProcessingSettings {
            special_char_mode: crate::filename::SpecialCharRemovalMode::Strict,
            ..Default::default()
        };
        assert_eq!(strict.sanitize_source_stem("Café! #1"), "Caf 1");

        let cs = crate::settings::CommentSettings {
            date_format: crate::settings::CommentDateFormat::DdMmmYyyy,
            ..Default::default()
        };
        let formatted = cs.format_comment(Some("Master"), true, "2026-12-12").unwrap();
        assert!(formatted.contains("12 Dec 2026"));
    }

    #[test]
    fn builds_wav_bit_depth_mp4_aac_and_svtav1_params() {
        // WAV 32-bit float with RF64 auto
        let opts_wav = PresetOptions {
            audio_only_format: AudioOnlyFormat::Wav,
            audio_only_wav_bit_depth: crate::preset::WavBitDepth::Float32,
            ..Default::default()
        };
        let cmd_wav = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.wav"),
            ExportPreset::AudioOnly,
            &opts_wav,
            &TrimPlan::default(),
            &CommandExtras::default(),
            None,
            None,
        )
        .unwrap();
        assert!(cmd_wav.args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "pcm_f32le"));
        assert!(cmd_wav.args.windows(2).any(|w| w[0] == "-rf64" && w[1] == "auto"));

        // MP4 Audio (AAC) with faststart
        let opts_mp4a = PresetOptions {
            audio_only_format: AudioOnlyFormat::Mp4Aac,
            ..Default::default()
        };
        let cmd_mp4a = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::AudioOnly,
            &opts_mp4a,
            &TrimPlan::default(),
            &CommandExtras::default(),
            None,
            None,
        )
        .unwrap();
        assert!(cmd_mp4a.args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "aac"));
        assert!(cmd_mp4a.args.windows(2).any(|w| {
            w[0] == "-movflags"
                && w[1].contains("+faststart")
                && w[1].contains("+use_metadata_tags")
        }));

        // AV1 SVT-AV1 tune, film-grain, fast-decode
        let opts_av1 = PresetOptions {
            hardware_accel: HardwareAccel::Software,
            av1_tune: crate::preset::Av1Tune::Ssim,
            av1_film_grain: 12,
            av1_fast_decode: true,
            ..Default::default()
        };
        let cmd_av1 = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mkv"),
            ExportPreset::Av1,
            &opts_av1,
            &TrimPlan::default(),
            &CommandExtras::default(),
            None,
            None,
        )
        .unwrap();
        let svt_params = cmd_av1
            .args
            .windows(2)
            .find(|w| w[0] == "-svtav1-params")
            .map(|w| w[1].as_str())
            .expect("-svtav1-params emitted");
        assert!(svt_params.contains("tune=2"));
        assert!(svt_params.contains("film-grain=12"));
        assert!(svt_params.contains("fast-decode=1"));
    }

    #[test]
    fn broadcast_mono_split_deinterlace_untagged_color_apac_loudnorm_sr_and_trimmed_tc() {
        use crate::metadata::{AudioStream, FrameRate, VideoStream};
        use crate::preset::{AvcIntraAudioChannels, AvcIntraClass};

        let meta = MediaMetadata {
            duration: Some(30.0),
            timecode: Some("01:00:00:00".into()),
            video_streams: vec![VideoStream {
                width: Some(720),
                height: Some(576),
                pixel_format: Some("yuv420p".into()),
                frame_rate: Some(FrameRate {
                    numerator: 25,
                    denominator: 1,
                }),
                is_interlaced: Some(true),
                ..Default::default()
            }],
            audio_streams: vec![
                AudioStream {
                    codec: Some("aac".into()),
                    channels: Some(2),
                    sample_rate: Some(44_100),
                    ..Default::default()
                },
                AudioStream {
                    codec: Some("apac".into()),
                    channels: Some(4),
                    sample_rate: Some(48_000),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // 1. AVC-Intra 50 + 4-ch mono PCM split + auto-deinterlace + untagged SD->HD color plan + trimmed TC offset
        let opts_avc = PresetOptions {
            avc_intra_class: AvcIntraClass::Class50,
            avc_intra_audio_channels: AvcIntraAudioChannels::Ch4,
            ..Default::default()
        };
        let trim = TrimPlan {
            start: Some(10.0),
            end: Some(20.0),
        };
        let cmd_avc = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/sd_interlaced.mov"),
            Path::new("/out/broadcast.mxf"),
            ExportPreset::TvAvcIntra,
            &opts_avc,
            &trim,
            &CommandExtras {
                source_metadata: Some(&meta),
                ..Default::default()
            },
            Some((720, 576)),
            Some(30.0),
        )
        .unwrap();
        assert!(cmd_avc.args.iter().any(|a| a.contains("avcintra-class=50")));
        assert!(cmd_avc.args.windows(2).any(|w| w[0] == "-b:v" && w[1] == "50M"));
        let fc = cmd_avc
            .args
            .windows(2)
            .find(|w| w[0] == "-filter_complex")
            .map(|w| w[1].as_str())
            .expect("mono split filter_complex");
        assert!(fc.contains("pan=mono|c0=c0"));
        assert!(fc.contains("pan=mono|c0=c1"));
        assert!(fc.contains("volume=0"));
        assert_eq!(
            cmd_avc
                .args
                .windows(2)
                .filter(|w| w[0] == "-map" && w[1].starts_with("[mono"))
                .count(),
            4
        );
        let vf = cmd_avc
            .args
            .windows(2)
            .find(|w| w[0] == "-vf")
            .map(|w| w[1].as_str())
            .expect("-vf present");
        assert!(vf.starts_with("bwdif=mode=send_field:parity=auto:deint=all,"));
        // Untagged SD (576p) -> HD (1080p) adds bt470bg input hint before -i and bt709 output tag
        let in_idx = cmd_avc.args.iter().position(|a| a == "-i").unwrap();
        let cs_in = cmd_avc
            .args
            .windows(2)
            .position(|w| w[0] == "-colorspace" && w[1] == "bt470bg")
            .expect("SD bt470bg input hint");
        assert!(cs_in < in_idx);
        assert!(cmd_avc
            .args
            .windows(2)
            .any(|w| w[0] == "-colorspace" && w[1] == "bt709"));
        // Trimmed source timecode shifted +10s @ 25fps => 01:00:10:00
        assert!(cmd_avc
            .args
            .windows(2)
            .any(|w| w[0] == "-timecode" && w[1] == "01:00:10:00"));

        // 2. APAC filtering + loudnorm sample-rate preservation (44100 Hz)
        let opts_h264 = PresetOptions {
            loudness: LoudnessConfig::for_target(crate::loudness::LoudnessTarget::EbuR128),
            ..Default::default()
        };
        let cmd_h264 = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/spatial.mov"),
            Path::new("/out/web.mp4"),
            ExportPreset::H264,
            &opts_h264,
            &TrimPlan::default(),
            &CommandExtras {
                loudness: Some(&opts_h264.loudness),
                source_metadata: Some(&meta),
                ..Default::default()
            },
            Some((720, 576)),
            Some(30.0),
        )
        .unwrap();
        assert!(cmd_h264.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:a:0"));
        assert!(!cmd_h264.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:a:1"));
        let af = cmd_h264
            .args
            .windows(2)
            .find(|w| w[0] == "-af")
            .map(|w| w[1].as_str())
            .expect("-af loudnorm");
        assert!(af.contains("loudnorm="));
        assert!(af.contains(",aresample=44100"));

        // 3. Custom preset slot apply_crop & apply_audio_routing gating
        let mut opts_custom = PresetOptions::default();
        opts_custom.custom_slots[0].apply_crop = false;
        opts_custom.custom_slots[0].apply_audio_routing = false;
        let crop = CropRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
            preset: None,
        };
        let routing = AudioRoutingConfig {
            mute_all: true,
            ..Default::default()
        };
        let cmd_custom_off = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::Custom1,
            &opts_custom,
            &TrimPlan::default(),
            &CommandExtras {
                crop: Some(&crop),
                audio_routing: Some(&routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(!cmd_custom_off.args.iter().any(|a| a.contains("crop=")));
        assert!(!cmd_custom_off.args.iter().any(|a| a == "-an"));

        opts_custom.custom_slots[0].apply_crop = true;
        opts_custom.custom_slots[0].apply_audio_routing = true;
        let cmd_custom_on = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::Custom1,
            &opts_custom,
            &TrimPlan::default(),
            &CommandExtras {
                crop: Some(&crop),
                audio_routing: Some(&routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(cmd_custom_on.args.iter().any(|a| a.contains("crop=")));
        assert!(cmd_custom_on.args.iter().any(|a| a == "-an"));
    }

    #[test]
    fn prores_4444_conditional_alpha_audio_only_amerge_and_svtav1_params() {
        use crate::metadata::{AudioStream, VideoStream};
        use crate::preset::ProResProfile;
        // 1. ProRes 4444 uses yuv444p10le for opaque source and yuva444p10le for alpha source
        let mut opts = PresetOptions {
            prores_profile: ProResProfile::FourFourFourFour,
            ..Default::default()
        };
        let mut opaque_meta = MediaMetadata::default();
        opaque_meta.video_streams.push(VideoStream {
            codec: Some("h264".into()),
            pixel_format: Some("yuv420p".into()),
            ..Default::default()
        });
        let cmd_opaque = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mp4"),
            Path::new("/out/clip.mov"),
            ExportPreset::ProRes,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                source_metadata: Some(&opaque_meta),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(5.0),
        )
        .unwrap();
        let pix_idx = cmd_opaque.args.iter().position(|a| a == "-pix_fmt").unwrap();
        assert_eq!(cmd_opaque.args[pix_idx + 1], "yuv444p10le");

        let mut alpha_meta = MediaMetadata::default();
        alpha_meta.video_streams.push(VideoStream {
            codec: Some("prores".into()),
            pixel_format: Some("yuva444p10le".into()),
            ..Default::default()
        });
        let cmd_alpha = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/alpha.mov"),
            Path::new("/out/alpha.mov"),
            ExportPreset::ProRes,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                source_metadata: Some(&alpha_meta),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(5.0),
        )
        .unwrap();
        let pix_idx_a = cmd_alpha.args.iter().position(|a| a == "-pix_fmt").unwrap();
        assert_eq!(cmd_alpha.args[pix_idx_a + 1], "yuva444p10le");

        // 2. AudioOnly WAV merges multi-stream audio via amerge
        let mut multi_audio_meta = MediaMetadata::default();
        multi_audio_meta.audio_streams.push(AudioStream {
            codec: Some("pcm_s24le".into()),
            channels: Some(1),
            ..Default::default()
        });
        multi_audio_meta.audio_streams.push(AudioStream {
            codec: Some("pcm_s24le".into()),
            channels: Some(1),
            ..Default::default()
        });
        opts.audio_only_format = AudioOnlyFormat::Wav;
        let cmd_wav = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/multi.mxf"),
            Path::new("/out/multi.wav"),
            ExportPreset::AudioOnly,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                source_metadata: Some(&multi_audio_meta),
                ..Default::default()
            },
            None,
            Some(5.0),
        )
        .unwrap();
        assert!(
            cmd_wav
                .args
                .iter()
                .any(|a| a.contains("amerge=inputs=2[amc_aout]"))
        );

        // 3. SVT-AV1 advanced params
        opts.av1_film_grain = 8;
        opts.av1_film_grain_denoise = true;
        opts.av1_sharpness = 2;
        opts.av1_variance_boost = 2;
        opts.av1_variance_boost_curve = 1;
        let cmd_av1 = FfmpegCommandBuilder::build(
            Path::new("/in/clip.mp4"),
            Path::new("/out/clip.mp4"),
            ExportPreset::Av1,
            &opts,
            &TrimPlan::default(),
            Some(5.0),
        )
        .unwrap();
        let svt_idx = cmd_av1
            .args
            .iter()
            .position(|a| a == "-svtav1-params")
            .unwrap();
        let svt = &cmd_av1.args[svt_idx + 1];
        assert!(svt.contains("film-grain=8"));
        assert!(svt.contains("film-grain-denoise=1"));
        assert!(svt.contains("sharpness=2"));
        assert!(svt.contains("enable-variance-boost=1"));
        assert!(svt.contains("variance-boost-strength=2"));
        assert!(svt.contains("variance-boost-curve=1"));

        // 4. Custom preset with -filter:v alias receives crop cleanly and skips metadata strip
        let mut custom_opts = PresetOptions {
            preserve_metadata: false,
            ..Default::default()
        };
        custom_opts.custom_slots[0].ffmpeg_args = "-c:v libx264 -filter:v scale=1280:-2".into();
        custom_opts.custom_slots[0].apply_crop = true;
        let crop = CropRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
            preset: None,
        };
        let cmd_c = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::Custom1,
            &custom_opts,
            &TrimPlan::default(),
            &CommandExtras {
                crop: Some(&crop),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(5.0),
        )
        .unwrap();
        let fv_idx = cmd_c.args.iter().position(|a| a == "-filter:v").unwrap();
        assert!(cmd_c.args[fv_idx + 1].contains("crop="));
        assert!(!cmd_c.args.iter().any(|a| a == "+bitexact"));
    }

    #[test]
    fn broadcast_mxf_and_split_to_mono_splice_audio_filters_without_af_conflict() {
        use crate::loudness::{LoudnessConfig, LoudnessTarget};
        use crate::metadata::{AudioStream, MediaMetadata, VideoStream};

        let mut meta = MediaMetadata::default();
        meta.video_streams.push(VideoStream {
            width: Some(1920),
            height: Some(1080),
            ..Default::default()
        });
        meta.audio_streams.push(AudioStream {
            index: Some(0),
            codec: Some("pcm_s24le".into()),
            channels: Some(2),
            sample_rate: Some(48_000),
            ..Default::default()
        });

        let loud = LoudnessConfig {
            target: LoudnessTarget::EbuR128,
            ..Default::default()
        };
        let adj = MediaAdjustments {
            audio_gain_db: 3.0,
            ..Default::default()
        };

        // 1. Broadcast MXF (TvAvcIntra) with loudnorm + gain must NOT emit `-af` alongside `-filter_complex`
        let mxf_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mxf"),
            ExportPreset::TvAvcIntra,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                source_metadata: Some(&meta),
                adjustments: Some(&adj),
                loudness: Some(&loud),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(!mxf_cmd.args.iter().any(|a| a == "-af"));
        let fc_idx = mxf_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        let fc = &mxf_cmd.args[fc_idx + 1];
        assert!(fc.contains("volume=3.00dB"));
        assert!(fc.contains("loudnorm="));
        // volume must run BEFORE loudnorm (FIFO order) so EBU R128 loudness & true-peak hold
        assert!(
            fc.find("volume=3.00dB").unwrap() < fc.find("loudnorm=").unwrap(),
            "volume must precede loudnorm in broadcast MXF graph: {fc}"
        );

        // 2. SplitToMono with loudnorm must splice upstream of channelsplit without `-af`
        let routing = AudioRoutingConfig {
            channel_operation: Some(AudioChannelOperation::SplitToMono {
                stream_index: 0,
                layout: "stereo".into(),
            }),
            ..Default::default()
        };
        let split_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                source_metadata: Some(&meta),
                audio_routing: Some(&routing),
                loudness: Some(&loud),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(!split_cmd.args.iter().any(|a| a == "-af"));
        let sfc_idx = split_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        let sfc = &split_cmd.args[sfc_idx + 1];
        assert!(sfc.find("loudnorm=").unwrap() < sfc.find("channelsplit=").unwrap());

        // 3. MergeToStereo with 2 mono streams uses c0=c0|c1=c1 (never invalid c2/c3)
        let mut mono_meta = MediaMetadata::default();
        mono_meta.audio_streams.push(AudioStream {
            index: Some(0),
            codec: Some("pcm_s24le".into()),
            channels: Some(1),
            ..Default::default()
        });
        mono_meta.audio_streams.push(AudioStream {
            index: Some(1),
            codec: Some("pcm_s24le".into()),
            channels: Some(1),
            ..Default::default()
        });
        let merge_routing = AudioRoutingConfig {
            channel_operation: Some(AudioChannelOperation::MergeToStereo(vec![0, 1])),
            ..Default::default()
        };
        let merge_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                source_metadata: Some(&mono_meta),
                audio_routing: Some(&merge_routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        let mfc_idx = merge_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        let mfc = &merge_cmd.args[mfc_idx + 1];
        assert!(mfc.contains("pan=stereo|c0=c0|c1=c1"));
        assert!(!mfc.contains("c2"));
    }

    #[test]
    fn emits_hdr_tonemap_lut3d_color_eq_cfr_fps_and_full_size_gif() {
        use crate::adjustments::{HdrTonemapAlgorithm, TargetFrameRate};
        let adj = MediaAdjustments {
            hdr_tonemap: HdrTonemapAlgorithm::Hable,
            lut_path: Some(PathBuf::from("/tmp/slog3_rec709.cube")),
            brightness: 0.1,
            contrast: 1.15,
            saturation: 1.1,
            gamma: 1.05,
            target_fps: TargetFrameRate::Fps23976,
            ..Default::default()
        };
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/hdr.mov"),
            Path::new("/out/sdr.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                adjustments: Some(&adj),
                ..Default::default()
            },
            Some((3840, 2160)),
            Some(10.0),
        )
        .unwrap();
        let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
        let vf = &cmd.args[vf_idx + 1];
        assert!(vf.contains("tonemap=hable"));
        assert!(vf.contains("lut3d=file='/tmp/slog3_rec709.cube'"));
        assert!(vf.contains("eq=brightness=0.100:contrast=1.150:saturation=1.100:gamma=1.050"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-r" && w[1] == "24000/1001"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-fps_mode" && w[1] == "cfr"));

        // GIF respects max_dimension=900 instead of silently clamping to 480
        let mut gif_opts = PresetOptions {
            animated_still_format: AnimatedStillFormat::Gif,
            ..Default::default()
        };
        gif_opts.animated_still.max_dimension = 900;
        let gif_cmd = FfmpegCommandBuilder::build(
            Path::new("/in/clip.mp4"),
            Path::new("/out/clip.gif"),
            ExportPreset::AnimatedStill,
            &gif_opts,
            &TrimPlan::default(),
            Some(4.0),
        )
        .unwrap();
        let gvf_idx = gif_cmd.args.iter().position(|a| a == "-vf").unwrap();
        assert!(gif_cmd.args[gvf_idx + 1].contains("900"));
        assert!(!gif_cmd.args[gvf_idx + 1].contains("scale=480:-1"));
    }

    #[test]
    fn subtitle_routing_muxes_multiple_embedded_and_external_tracks_with_language_metadata_and_burn_in() {
        use crate::metadata::SubtitleStream;
        use crate::subtitle_routing::SubtitleRoutingConfig;

        let streams = vec![
            SubtitleStream {
                codec: Some("hdmv_pgs_subtitle".into()),
                language: Some("eng".into()),
                ..Default::default()
            },
            SubtitleStream {
                codec: Some("subrip".into()),
                language: Some("nor".into()),
                title: Some("Norwegian".into()),
                is_default: true,
                ..Default::default()
            },
        ];
        let mut routing = SubtitleRoutingConfig::from_streams(&streams, true);
        routing.add_external_file(
            PathBuf::from("/tmp/movie.eng.srt"),
            Some("eng"),
            Some("English CC".into()),
        );
        routing.add_external_file(
            PathBuf::from("/tmp/movie.deu.srt"),
            Some("deu"),
            Some("German".into()),
        );
        // Mark German external file as Burn-In
        routing.toggle_burn_in(3);
        // Make English external track default + forced
        routing.toggle_default(2);
        routing.toggle_forced(2);

        // MP4 output should skip bitmap PGS (#0), mux embedded text (#1) + external eng (#2), and burn in deu (#3)
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/movie.mkv"),
            Path::new("/out/movie.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                subtitle_routing: Some(&routing),
                source_subtitle_codecs: vec!["hdmv_pgs_subtitle".into(), "subrip".into()],
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(60.0),
        )
        .unwrap();

        let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
        assert!(
            cmd.args[vf_idx + 1].contains("subtitles=filename='/tmp/movie.deu.srt'"),
            "Burn-in track must be injected into -vf, got: {}",
            cmd.args[vf_idx + 1]
        );
        assert!(cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:1?"));
        assert!(!cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:0?"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "1:0"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-c:s:0" && w[1] == "mov_text"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-c:s:1" && w[1] == "mov_text"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:0" && w[1] == "language=nor"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:0" && w[1] == "title=Norwegian"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-disposition:s:0" && w[1] == "0"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:1" && w[1] == "language=eng"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:1" && w[1] == "title=English CC"));
        assert!(cmd.args.windows(2).any(|w| w[0] == "-disposition:s:1" && w[1] == "default+forced"));

        // Strip all omits everything
        let mut stripped = routing.clone();
        stripped.strip_all = true;
        let strip_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/movie.mkv"),
            Path::new("/out/movie.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                subtitle_routing: Some(&stripped),
                keep_subtitles: true,
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(60.0),
        )
        .unwrap();
        assert!(!strip_cmd.args.iter().any(|a| a.starts_with("-c:s")));
        assert!(!strip_cmd.args.iter().any(|a| a.contains("subtitles=")));
    }

    #[test]
    fn per_track_audio_copy_promotes_with_af_and_stream_copy_honors_mixdown() {
        use crate::audio_routing::{
            AudioRoutingConfig, AudioTrackEncoding, AudioTrackRoute, ChannelDownmix,
        };
        use crate::loudness::LoudnessTarget;

        let mut routing = AudioRoutingConfig {
            tracks: vec![
                AudioTrackRoute {
                    source_audio_index: 0,
                    enabled: true,
                    downmix: ChannelDownmix::Original,
                    encoding: AudioTrackEncoding::Copy,
                    custom_title: None,
                    mca_audio_element: None,
                    mca_override: Default::default(),
                },
                AudioTrackRoute {
                    source_audio_index: 1,
                    enabled: true,
                    downmix: ChannelDownmix::Original,
                    encoding: AudioTrackEncoding::Copy,
                    custom_title: None,
                    mca_audio_element: None,
                    mca_override: Default::default(),
                },
            ],
            ..Default::default()
        };
        let mut opts = PresetOptions::default();
        opts.loudness.target = LoudnessTarget::EbuR128;
        opts.loudness.two_pass = false;

        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::H264,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                loudness: Some(&opts.loudness),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        // Per-track `-c:a:0 copy` / `-c:a:1 copy` must be promoted to `aac` when `-af loudnorm` is present
        assert!(cmd.args.iter().any(|a| a == "-af"));
        assert!(!cmd.args.windows(2).any(|w| w[0].starts_with("-c:a:") && w[1] == "copy"));
        assert!(cmd.args.windows(2).any(|w| w == ["-c:a:0", "aac"]));
        assert!(cmd.args.windows(2).any(|w| w == ["-c:a:1", "aac"]));

        // StreamCopy with mixdown_to_stereo emits amix + AAC 256k
        routing.mixdown_to_stereo = true;
        let sc_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mov"),
            ExportPreset::StreamCopy,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        let fc_idx = sc_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(sc_cmd.args[fc_idx + 1].contains("amix=inputs=2"));
        assert!(sc_cmd.args.windows(2).any(|w| w == ["-c:a:0", "aac"]));
        assert!(sc_cmd.args.windows(2).any(|w| w == ["-b:a:0", "256k"]));
    }

    #[test]
    fn vaapi_inserts_untagged_sdr_color_scale_before_hwupload() {
        let mut args = vec![
            "-vf".to_string(),
            "scale=1920:1080,format=nv12,hwupload".to_string(),
        ];
        FfmpegCommandBuilder::append_video_filter(
            &mut args,
            "scale=in_color_matrix=bt601:out_color_matrix=bt709",
        );
        let vf = &args[1];
        let color_pos = vf.find("out_color_matrix=bt709").unwrap();
        let hw_pos = vf.find("format=nv12,hwupload").unwrap();
        assert!(color_pos < hw_pos, "color scale must precede hwupload: {vf}");
    }

    #[test]
    fn custom_preset_preserves_video_and_audio_when_adding_explicit_maps() {
        use crate::audio_routing::{AudioTrackEncoding, AudioTrackRoute, ChannelDownmix};

        let mut opts = PresetOptions::default();
        opts.custom_slots[0].apply_audio_routing = true;

        // 1. Custom1 + keep_subtitles must map video & audio before mapping subtitles
        let sub_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mkv"),
            Path::new("/out/clip.mkv"),
            ExportPreset::Custom1,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                keep_subtitles: true,
                source_subtitle_codecs: vec!["subrip".into()],
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(sub_cmd.args.windows(2).any(|w| w == ["-map", "0:v:0?"]));
        assert!(sub_cmd.args.windows(2).any(|w| w == ["-map", "0:a?"]));
        assert!(sub_cmd.args.windows(2).any(|w| w == ["-map", "0:s?"]));

        // 2. Custom1 + audio_routing must still map primary video
        let routing = AudioRoutingConfig {
            tracks: vec![AudioTrackRoute {
                source_audio_index: 0,
                enabled: true,
                downmix: ChannelDownmix::default(),
                encoding: AudioTrackEncoding::default(),
                custom_title: None,
                mca_override: Default::default(),
                mca_audio_element: None,
            }],
            mixdown_to_stereo: true,
            ..Default::default()
        };
        let route_cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            ExportPreset::Custom1,
            &opts,
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(route_cmd.args.windows(2).any(|w| w == ["-map", "0:v:0?"]));
    }

    #[test]
    fn stream_copy_mkv_attachments_avoid_duplicates_and_preserve_fonts_with_audio_routing() {
        use crate::audio_routing::{AudioTrackEncoding, AudioTrackRoute, ChannelDownmix};
        use crate::preset::StreamCopyContainer;

        let strip_opts = PresetOptions {
            stream_copy_container: StreamCopyContainer::Mkv,
            ..Default::default()
        };
        let strip_edits = MetadataEdits {
            strip_existing_metadata: true,
            ..Default::default()
        };

        // 1. StreamCopy + `-map 0` + `-map_metadata -1` must restore tags without re-mapping `0:t:N`
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mkv"),
            Path::new("/out/clip.mkv"),
            ExportPreset::StreamCopy,
            &strip_opts,
            &TrimPlan::default(),
            &CommandExtras {
                keep_subtitles: true,
                source_subtitle_codecs: vec!["ass".into()],
                source_attachment_count: Some(2),
                metadata_edits: Some(&strip_edits),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(cmd.args.windows(2).any(|w| w == ["-map", "0"]));
        assert!(
            !cmd.args.windows(2).any(|w| w[0] == "-map" && w[1].starts_with("0:t:")),
            "must not duplicate 0:t:N under -map 0: {:?}",
            cmd.args
        );
        assert!(cmd.args.windows(2).any(|w| w == ["-map_metadata:s:t:0", "0:s:t:0"]));
        assert!(cmd.args.windows(2).any(|w| w == ["-map_metadata:s:t:1", "0:s:t:1"]));

        // 2. StreamCopy + custom audio routing (replaces `-map 0`) + preserve metadata must copy fonts
        let keep_opts = PresetOptions {
            stream_copy_container: StreamCopyContainer::Mkv,
            ..Default::default()
        };
        let routing = AudioRoutingConfig {
            tracks: vec![AudioTrackRoute {
                source_audio_index: 0,
                enabled: true,
                downmix: ChannelDownmix::default(),
                encoding: AudioTrackEncoding::default(),
                custom_title: None,
                mca_override: Default::default(),
                mca_audio_element: None,
            }],
            mute_all: false,
            mixdown_to_stereo: true,
            ..Default::default()
        };
        let cmd2 = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mkv"),
            Path::new("/out/clip.mkv"),
            ExportPreset::StreamCopy,
            &keep_opts,
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing),
                keep_subtitles: true,
                source_subtitle_codecs: vec!["ass".into()],
                source_attachment_count: Some(2),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(cmd2.args.windows(2).any(|w| w == ["-map", "0:t?"]));
        assert!(cmd2.args.windows(2).any(|w| w == ["-c:t", "copy"]));
    }

    #[test]
    fn split_to_mono_handles_mono_and_surround_and_audio_only_accepts_channel_ops() {
        // 1. Mono SplitToMono must not request 2 outputs from channelsplit
        let routing_mono = AudioRoutingConfig {
            channel_operation: Some(AudioChannelOperation::SplitToMono {
                stream_index: 0,
                layout: "mono".into(),
            }),
            ..Default::default()
        };
        let cmd_mono = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/mono.wav"),
            Path::new("/out/mono.wav"),
            ExportPreset::AudioOnly,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing_mono),
                ..Default::default()
            },
            None,
            Some(5.0),
        )
        .unwrap();
        let fc_idx = cmd_mono.args.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(!cmd_mono.args[fc_idx + 1].contains("channelsplit"));
        assert!(cmd_mono.args[fc_idx + 1].contains("aformat=channel_layouts=mono[amc_aout]"));

        // 2. 5.1 SplitToMono emits all 6 mono outputs instead of truncating to 2
        let routing_51 = AudioRoutingConfig {
            channel_operation: Some(AudioChannelOperation::SplitToMono {
                stream_index: 0,
                layout: "5.1(side)".into(),
            }),
            ..Default::default()
        };
        let cmd_51 = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/surround.mov"),
            Path::new("/out/surround.mov"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: Some(&routing_51),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        for ch in 0..6 {
            assert!(
                cmd_51.args.windows(2).any(|w| w == ["-map", &format!("[ch{ch}]")]),
                "missing mono output [ch{ch}] in {:?}",
                cmd_51.args
            );
        }

        // 3. Subtitle burn-in path with `=` uses explicit `filename=`
        let mut sub = SubtitleAttachment::new(PathBuf::from("/tmp/watch?v=dQw4w9WgXcQ.srt"));
        sub.mode = SubtitleMode::BurnIn;
        assert!(
            sub.ffmpeg_burn_filter()
                .starts_with("subtitles=filename='/tmp/watch?v=dQw4w9WgXcQ.srt':")
        );

        // 4. build_metadata_remux emits +use_metadata_tags and disables tmcd on MOV/MP4
        let edits = MetadataEdits {
            title: Some("Master".into()),
            timecode_mode: TimecodeMode::Disable,
            ..Default::default()
        };
        let remux = FfmpegCommandBuilder::build_metadata_remux(
            Path::new("/in/src.mov"),
            Path::new("/out/dst.mov"),
            &edits,
            Some(10.0),
        );
        assert!(remux.args.windows(2).any(|w| w == ["-movflags", "+use_metadata_tags"]));
        assert!(remux.args.windows(2).any(|w| w == ["-write_tmcd", "0"]));
        assert!(remux.args.windows(2).any(|w| w == ["-map", "-0:d?"]));
    }

    #[test]
    fn broadcast_mxf_with_replacement_audio_strips_ac_and_splices_filters() {
        let adj = MediaAdjustments {
            replacement_audio_path: Some(PathBuf::from("/tmp/voiceover.wav")),
            replacement_audio_mode: ReplacementAudioMode::Replace,
            ..Default::default()
        };
        let cmd = FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/src.mov"),
            Path::new("/out/dst.mxf"),
            ExportPreset::TvAvcIntra,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                adjustments: Some(&adj),
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap();
        assert!(
            !cmd.args.iter().any(|a| a == "-ac"),
            "global -ac must be stripped for broadcast mono split: {:?}",
            cmd.args
        );
        assert!(
            !cmd.args.iter().any(|a| a == "-af"),
            "-af must not coexist with -filter_complex: {:?}",
            cmd.args
        );
        let fc_idx = cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        let fc = &cmd.args[fc_idx + 1];
        assert!(fc.contains("[1:a:0]"), "expected [1:a:0] in {fc}");
        assert!(fc.contains("atrim="), "expected spliced atrim in {fc}");
    }
}

mod audio;
mod filters;
mod matte;
mod output_path;
mod presets;
#[cfg(test)]
mod tests;

pub use matte::{
    MATTE_EXTRACTION_FILTER, matte_output_options, matte_sidecar_command, matte_sidecar_path,
    output_keeps_alpha, unique_matte_sidecar_path,
};
pub use output_path::{
    resolve_output_path, resolve_output_path_with_comment, resolve_output_path_with_processing,
    resolve_output_path_with_template,
};

use crate::adjustments::{MediaAdjustments, ReplacementAudioMode};
use crate::audio_routing::{AudioRoutingConfig, ChannelDownmix};
use crate::cinema::ImageSequenceImport;
use crate::crop::CropRect;
use crate::loudness::{LoudnessConfig, LoudnessMeasurement};
use crate::metadata::MediaMetadata;
use crate::metadata_edit::{MetadataEdits, TimecodeMode, offset_timecode_by_seconds};
use crate::mxf_broadcast::StreamCopyEndCut;
use crate::preset::{
    AudioBitrate, AudioOnlyFormat, DnxHrContainer, ExportPreset, HardwareAccel, PresetOptions,
    ProxyCodec,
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
        // H.264, H.265 and AV1 keep their own encoder settings; put them in the shared
        // fields so every helper below reads the selected codec's values.
        let mut resolved_options = options.resolved_for(preset);
        if preset.custom_slot_index().is_some() {
            // Custom presets have no audio bitrate setting. When their audio copy is switched
            // to AAC (for loudness, say), use the bitrate Stream Copy's audio routing uses.
            resolved_options.to_mut().audio_bitrate = AudioBitrate::K256;
        }
        let options: &PresetOptions = &resolved_options;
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
}

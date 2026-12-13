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
use crate::metadata_edit::{MetadataEdits, TimecodeMode};
use crate::mxf_broadcast::StreamCopyEndCut;
use crate::preset::{
    AnimatedStillFormat, AudioOnlyFormat, CodecAudioFormat, CodecContainer, DnxHrContainer,
    ExportPreset, HardwareAccel, PresetOptions, ProxyCodec, TvFramerateMode, parse_shell_args,
};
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

#[derive(Debug, Default, Clone)]
pub struct CommandExtras<'a> {
    pub crop: Option<&'a CropRect>,
    pub adjustments: Option<&'a MediaAdjustments>,
    pub audio_routing: Option<&'a AudioRoutingConfig>,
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
        if edits.strip_existing_metadata {
            args.extend(["-map_metadata".into(), "-1".into()]);
        } else {
            args.extend(["-map_metadata".into(), "0".into()]);
        }
        edits.append_ffmpeg_args(&mut args);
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
            && (routing.mute_all || routing.enabled_tracks().is_empty())
        {
            return Err(CommandBuildError::IncompatibleAdjustments(
                "Audio Only preset cannot mute all audio tracks.".into(),
            ));
        }
        let loudness = extras.loudness;
        let loudness_measurement = extras.loudness_measurement;
        let metadata_edits = extras.metadata_edits;
        let subtitle = extras.subtitle;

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

        // Speed changes invalidate subtitle & chapter timestamps (Swift 4.8).
        let soft_mux_sub = subtitle.filter(|s| {
            s.mode == SubtitleMode::SoftMux
                && !s.is_embedded()
                && preset_supports_soft_subtitles
                && !has_speed_change
        });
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
        let uses_vaapi = options.hardware_accel == HardwareAccel::Vaapi
            && matches!(preset, ExportPreset::H264 | ExportPreset::H265);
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
        if let Some(seq) = extras.image_sequence {
            args.extend([
                "-framerate".into(),
                seq.fps.max(1).to_string(),
                "-start_number".into(),
                seq.start_number.to_string(),
                "-i".into(),
                seq.pattern_path.to_string_lossy().into_owned(),
            ]);
        } else {
            args.push("-i".into());
            args.push(input.to_string_lossy().into_owned());
        }

        // Optional external subtitle input for SoftMux
        let mut next_input_idx: usize = 1;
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

        // Optional external replacement audio input
        let mut replacement_audio_input: Option<(usize, ReplacementAudioMode)> = None;
        if let Some((rep_path, rep_mode)) = replacement_audio {
            args.push("-i".into());
            args.push(rep_path.to_string_lossy().into_owned());
            replacement_audio_input = Some((next_input_idx, rep_mode));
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

        Self::append_preset_args(&mut args, preset, options);

        if let Some(noise_expr) = stream_copy_cut.and_then(|c| c.dropped_video_noise_expr()) {
            args.push("-bsf:v".into());
            args.push(format!("noise=drop={noise_expr}"));
        }

        // Inject crop clause into the video filter graph when applicable
        if preset.supports_video_filters()
            && let Some(crop_rect) = crop
            && let Some(crop_filter) = crop_rect.to_ffmpeg_filter(source_dimensions)
        {
            Self::inject_crop_filter(&mut args, &crop_filter);
        }

        // Inject picture geometry & deinterlace adjustments (deinterlace, rotation, flips)
        // BEFORE broadcast scaling/padding and mod-16 padding so rotated clips still fit frame constraints.
        if preset.supports_video_filters()
            && let Some(adj) = adjustments
        {
            for vf_clause in adj.transform_video_filters() {
                Self::insert_video_transform_filter(&mut args, &vf_clause);
            }
        }

        // Inject hard subtitle burn-in filter into `-vf` on the upright source timeline.
        // Input-side `-ss` resets PTS to 0 while SRT/ASS/VTT cues keep source times, so shift PTS
        // into source time around the `subtitles=` filter when trimmed (Swift 4.8).
        if preset.supports_video_filters()
            && let Some(sub) = subtitle.filter(|s| s.mode == SubtitleMode::BurnIn)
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
                ExportPreset::H265 => "format=p010|nv12,hwupload",
                _ => "format=nv12,hwupload",
            };
            Self::append_video_filter(&mut args, upload_clause);
        }

        // Map soft-mux subtitle stream if attached
        if let Some(sub) = soft_mux_sub
            && let Some(sub_in) = soft_mux_input_idx
        {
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
            Self::promote_audio_copy_to_aac(&mut args, options);
            match rep_mode {
                ReplacementAudioMode::Replace => {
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
            }
        } else if let Some(routing) = audio_routing
            && routing.is_custom()
            && !matches!(
                preset,
                ExportPreset::VideoLoop | ExportPreset::AnimatedStill | ExportPreset::WaveformVideo
            )
        {
            Self::apply_audio_routing(&mut args, preset, routing, options);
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
            for af_clause in adj.audio_filters(raw_trimmed_duration) {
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
            let filter_str = match loudness_measurement {
                Some(m) if loud.two_pass => loud.to_two_pass_filter(m),
                _ => loud.to_single_pass_filter(),
            };
            Self::inject_audio_filter(&mut args, &filter_str, options);
        }

        // Metadata handling + custom tags / timecode override
        let strip_meta = !options.preserve_metadata
            || metadata_edits.is_some_and(|e| e.strip_existing_metadata);
        if strip_meta {
            args.push("-map_metadata".into());
            args.push("-1".into());
        } else {
            args.push("-map_metadata".into());
            args.push("0".into());
        }
        if let Some(edits) = metadata_edits {
            edits.append_ffmpeg_args(&mut args);
            if edits.effective_timecode_mode() == TimecodeMode::Disable {
                let ext = output
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "mov" | "mp4" | "m4v") {
                    args.extend(["-write_tmcd".into(), "0".into()]);
                }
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

        // Preserve source subtitle streams & Matroska font attachments when enabled
        if soft_mux_sub.is_none()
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
                    args.extend(sub_plan.arguments_for_codecs(&extras.source_subtitle_codecs));
                }
                let attach_plan = SubtitleAttachmentPlan::new(
                    sub_plan,
                    SubtitleAttachmentPlan::strips_stream_metadata(&args),
                    extras.source_attachment_count,
                );
                if preset != ExportPreset::StreamCopy
                    || matches!(attach_plan, SubtitleAttachmentPlan::CopyRestoringTags { .. })
                {
                    args.extend(attach_plan.arguments());
                }
            }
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
                    let pan = if indices.len() == 2 {
                        "pan=stereo|c0<c0+c2|c1<c1+c3"
                    } else {
                        "pan=stereo|c0<c0|c1<c1"
                    };
                    let graph = format!("{inputs}amerge=inputs={},{pan}[amc_aout]", indices.len());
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
                        layout.trim()
                    };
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

        if routing.mixdown_to_stereo && enabled.len() >= 2 && preset != ExportPreset::StreamCopy {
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
            Self::promote_audio_copy_to_aac(args, options);
        }
    }

    fn promote_audio_copy_to_aac(args: &mut Vec<String>, options: &PresetOptions) {
        if let Some(ca_idx) = args.iter().position(|a| a == "-c:a")
            && ca_idx + 1 < args.len()
            && args[ca_idx + 1] == "copy"
        {
            args[ca_idx + 1] = "aac".into();
            args.insert(ca_idx + 2, "-b:a".into());
            args.insert(ca_idx + 3, options.audio_bitrate.ffmpeg_value().into());
        }
    }

    fn inject_audio_filter(args: &mut Vec<String>, audio_filter: &str, options: &PresetOptions) {
        // Cannot apply audio filters when audio codec is stream-copied; promote to AAC.
        Self::promote_audio_copy_to_aac(args, options);

        // If audio routing created a `-filter_complex` targeting `[amc_aout]`, chain inside it
        if let Some(fc_idx) = args.iter().position(|a| a == "-filter_complex")
            && fc_idx + 1 < args.len()
            && args[fc_idx + 1].ends_with("[amc_aout]")
        {
            let prefix = args[fc_idx + 1].trim_end_matches("[amc_aout]").to_string();
            args[fc_idx + 1] = format!("{prefix},{audio_filter}[amc_aout]");
            return;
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

    /// Inserts picture geometry/deinterlace filters BEFORE forced 16:9 broadcast scale+pad,
    /// CineForm mod-16 pad, GIF palette split, broadcast re-interlacing, or hardware upload so
    /// rotated clips still conform to target frame dimensions.
    fn insert_video_transform_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = args.iter().position(|a| a == "-vf")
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

    fn append_video_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = args.iter().position(|a| a == "-vf")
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
        if let Some(vf_idx) = args.iter().position(|a| a == "-vf")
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

    fn append_preset_args(args: &mut Vec<String>, preset: ExportPreset, options: &PresetOptions) {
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
                            "-b:v".into(),
                            "10M".into(),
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
                            "p5".into(),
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
                            "-b:v".into(),
                            "10M".into(),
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
                            "p5".into(),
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
                let mut svt_params = vec![format!("tune={}", options.av1_tune.svtav1_value())];
                if options.av1_film_grain > 0 {
                    svt_params.push(format!("film-grain={}", options.av1_film_grain.min(50)));
                }
                if options.av1_fast_decode {
                    svt_params.push("fast-decode=1".into());
                }
                args.extend(["-svtav1-params".into(), svt_params.join(":")]);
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
                        options.prores_profile.pixel_format().into(),
                        "-c:v".into(),
                        "prores_videotoolbox".into(),
                        "-profile:v".into(),
                        options.prores_profile.videotoolbox_name().into(),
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
                let (w, h) = options.tv_resolution.dimensions().unwrap_or((1920, 1080));
                let vf = Self::desqueeze_forced_16x9(w, h);
                args.extend([
                    "-pix_fmt".into(),
                    "yuv422p10le".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-x264opts".into(),
                    "avcintra-class=100:colorprim=bt709:transfer=bt709:colormatrix=bt709:force-cfr=1".into(),
                    "-coder".into(),
                    "0".into(),
                    "-b:v".into(),
                    "100M".into(),
                    "-g".into(),
                    "1".into(),
                    "-bf".into(),
                    "0".into(),
                    "-profile:v".into(),
                    "high422".into(),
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
                match options.proxy_codec {
                    ProxyCodec::Hevc => {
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
                    ProxyCodec::ProRes => {
                        args.extend([
                            "-pix_fmt".into(),
                            "yuv422p10le".into(),
                            "-c:v".into(),
                            "prores_ks".into(),
                            "-profile:v".into(),
                            "0".into(),
                        ]);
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
                        let gif_w = if anim.max_dimension > 0 && anim.max_dimension < 900 {
                            anim.max_dimension
                        } else {
                            480
                        };
                        args.extend([
                            "-vf".into(),
                            format!(
                                "fps={gif_fps},scale={gif_w}:-1:flags=lanczos,split[s0][s1];\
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
                let color = options.waveform_color.ffmpeg_hex();
                let wave_h = ((h as f64) * 0.45).round() as u32;
                let graph = format!(
                    "color=c=0x111216:s={w}x{h}:r=30[bg];\
                     [0:a]showwaves=s={w}x{wave_h}:mode={mode}:rate=30:colors={color}[wave];\
                     [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuv420p[vout]"
                );
                args.extend([
                    "-filter_complex".into(),
                    graph,
                    "-map".into(),
                    "[vout]".into(),
                    "-map".into(),
                    "0:a:0".into(),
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
            ExportPreset::ImageSequence => {
                args.extend(["-map".into(), "0:v:0".into(), "-an".into()]);
                args.extend(options.image_sequence_format.ffmpeg_codec_args());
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

        let dev_idx = cmd.args.iter().position(|a| a == "-vaapi_device").unwrap();
        let in_idx = cmd.args.iter().position(|a| a == "-i").unwrap();
        assert!(dev_idx < in_idx);
        let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
        let vf = &cmd.args[vf_idx + 1];
        let sub_pos = vf.find("subtitles=").unwrap();
        let upload_pos = vf.find("format=nv12,hwupload").unwrap();
        assert!(sub_pos < upload_pos);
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
        assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-rc" && w[1] == "vbr"));
        assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-b:v" && w[1] == "0"));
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

        // 4. SpecialCharRemovalMode (Loose keeps Unicode, Strict strips non-ASCII) & CommentDateFormat
        let loose = crate::filename::FileNameProcessingSettings {
            special_char_mode: crate::filename::SpecialCharRemovalMode::Loose,
            ..Default::default()
        };
        assert_eq!(loose.sanitize_source_stem("Café! #1"), "Café 1");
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
        assert!(cmd_mp4a.args.windows(2).any(|w| w[0] == "-movflags" && w[1] == "+faststart"));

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
}

use crate::command::{FfmpegCommand, TrimPlan};
use crate::keyframes::KeyframeIndex;
use crate::metadata::{MediaMetadata, Ratio, format_timecode};
use crate::preset::{ExportPreset, HardwareAccel, PresetOptions};
use crate::queue::QueueItemId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum MergePlanError {
    #[error("At least 2 clips are required to merge")]
    TooFewClips,
    #[error("Crossfade duration ({crossfade:.2}s) must be shorter than every clip (shortest is {shortest:.2}s)")]
    CrossfadeTooLong { crossfade: f64, shortest: f64 },
    #[error("No video or audio streams are available to merge with the selected preset")]
    NoOutputStreams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MergeMode {
    #[default]
    Reencode,
    StreamCopy,
}

impl MergeMode {
    pub const ALL: &'static [Self] = &[Self::Reencode, Self::StreamCopy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Reencode => "Re-encode (Normalized)",
            Self::StreamCopy => "Stream Copy (Fast Concat)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MergeResolution {
    #[default]
    MatchFirst,
    Uhd4K,
    Fhd1080p,
    Hd720p,
    Vertical1080p,
}

impl MergeResolution {
    pub const ALL: &'static [Self] = &[
        Self::MatchFirst,
        Self::Uhd4K,
        Self::Fhd1080p,
        Self::Hd720p,
        Self::Vertical1080p,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::MatchFirst => "Match First Clip",
            Self::Uhd4K => "4K (3840×2160)",
            Self::Fhd1080p => "1080p (1920×1080)",
            Self::Hd720p => "720p (1280×720)",
            Self::Vertical1080p => "Vertical (1080×1920)",
        }
    }

    pub fn dimensions(self, first_clip: Option<(u32, u32)>) -> (u32, u32) {
        match self {
            Self::MatchFirst => {
                let (w, h) = first_clip.unwrap_or((1920, 1080));
                // Ensure even dimensions for yuv420p/yuv422p encoders
                ((w / 2).max(1) * 2, (h / 2).max(1) * 2)
            }
            Self::Uhd4K => (3840, 2160),
            Self::Fhd1080p => (1920, 1080),
            Self::Hd720p => (1280, 720),
            Self::Vertical1080p => (1080, 1920),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MergeTransition {
    #[default]
    Cut,
    Crossfade05s,
    Crossfade10s,
    Crossfade15s,
}

impl MergeTransition {
    pub const ALL: &'static [Self] = &[
        Self::Cut,
        Self::Crossfade05s,
        Self::Crossfade10s,
        Self::Crossfade15s,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Hard Cut",
            Self::Crossfade05s => "Crossfade 0.5s",
            Self::Crossfade10s => "Crossfade 1.0s",
            Self::Crossfade15s => "Crossfade 1.5s",
        }
    }

    pub fn duration_secs(self) -> f64 {
        match self {
            Self::Cut => 0.0,
            Self::Crossfade05s => 0.5,
            Self::Crossfade10s => 1.0,
            Self::Crossfade15s => 1.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeClip {
    pub id: QueueItemId,
    pub path: PathBuf,
    pub trim: TrimPlan,
    pub source_duration: Option<f64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub dimensions: Option<(u32, u32)>,
    pub video_codec: Option<String>,
    pub pixel_format: Option<String>,
    pub fps: Option<f64>,
    pub audio_codec: Option<String>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u32>,
    pub start_timecode: Option<String>,
    /// Sample (pixel) aspect ratio of the primary video stream; `None` when unknown or square.
    pub pixel_aspect_ratio: Option<Ratio>,
}

impl MergeClip {
    pub fn from_metadata(
        id: QueueItemId,
        path: PathBuf,
        trim: TrimPlan,
        meta: Option<&MediaMetadata>,
    ) -> Self {
        let video = meta.and_then(|m| m.primary_video());
        let audio = meta.and_then(|m| m.audio_streams.first());
        Self {
            id,
            path,
            trim,
            source_duration: meta.and_then(|m| m.duration),
            has_video: meta.map(|m| m.has_video()).unwrap_or(true),
            has_audio: meta.map(|m| m.has_audio()).unwrap_or(true),
            dimensions: video.and_then(|v| v.oriented_dimensions()),
            video_codec: video.and_then(|v| v.codec.clone()),
            pixel_format: video.and_then(|v| v.pixel_format.clone()),
            fps: video
                .and_then(|v| v.frame_rate.as_ref())
                .map(|r| r.as_f64()),
            audio_codec: audio.and_then(|a| a.codec.clone()),
            audio_sample_rate: audio.and_then(|a| a.sample_rate),
            audio_channels: audio.and_then(|a| a.channels),
            start_timecode: meta.and_then(|m| m.timecode.clone()),
            pixel_aspect_ratio: video.and_then(|v| v.pixel_aspect_ratio.clone()),
        }
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Clip")
            .to_string()
    }

    pub fn trim_start(&self) -> f64 {
        self.trim.start.unwrap_or(0.0).max(0.0)
    }

    pub fn trim_end(&self) -> f64 {
        let dur = self.source_duration.unwrap_or(1.0).max(0.05);
        self.trim
            .end
            .unwrap_or(dur)
            .clamp(self.trim_start() + 0.05, dur.max(self.trim_start() + 0.05))
    }

    pub fn effective_duration(&self) -> f64 {
        self.trim
            .effective_duration(self.source_duration)
            .unwrap_or(1.0)
            .max(0.05)
    }

    pub fn is_mxf(&self) -> bool {
        self.path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mxf"))
    }
}

/// Compatibility report for lossless stream-copy concatenation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeCompatibility {
    Compatible,
    Incompatible { reasons: Vec<String> },
    Unknown,
}

impl MergeCompatibility {
    pub fn is_compatible(&self) -> bool {
        matches!(self, Self::Compatible)
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Compatible => "Stream Copy Compatible".to_string(),
            Self::Unknown => "Metadata incomplete — compatibility unverified".to_string(),
            Self::Incompatible { reasons } => {
                format!("Re-encode needed: {}", reasons.join("; "))
            }
        }
    }
}

/// Frame-rate tolerance for merge compatibility (Swift `MergeCompatibilityPolicy`): tight enough
/// that 29.97 vs 30 fps and 23.976 vs 24 fps are treated as different rates.
pub const MERGE_FPS_TOLERANCE: f64 = 0.01;

/// True when two probed frame rates are equal for stream-copy concatenation.
pub fn merge_frame_rates_match(a: f64, b: f64) -> bool {
    (a - b).abs() <= MERGE_FPS_TOLERANCE
}

/// Pixel-aspect-ratio equality used by merge compatibility (Swift `MergeCompatibilityPolicy`):
/// an unknown PAR counts as square, and known ratios must agree within 0.001.
pub fn merge_pixel_aspect_ratios_match(a: Option<&Ratio>, b: Option<&Ratio>) -> bool {
    let value = |r: Option<&Ratio>| {
        r.map(Ratio::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(1.0)
    };
    (value(a) - value(b)).abs() <= 0.001
}

fn par_label(r: Option<&Ratio>) -> String {
    r.map(Ratio::display).unwrap_or_else(|| "1:1".to_string())
}

/// Evaluates whether a list of clips can be safely concatenated via stream copy.
pub fn check_stream_copy_compatibility(clips: &[MergeClip]) -> MergeCompatibility {
    if clips.is_empty() {
        return MergeCompatibility::Unknown;
    }
    if clips.len() == 1 {
        return MergeCompatibility::Compatible;
    }

    let first = &clips[0];
    let mut reasons = Vec::new();
    let mut missing_metadata = false;

    for (idx, clip) in clips.iter().enumerate().skip(1) {
        let clip_label = format!("clip #{} ({})", idx + 1, clip.file_name());
        if clip.has_video != first.has_video {
            reasons.push(format!("{clip_label} video presence differs"));
        }
        if clip.has_audio != first.has_audio {
            reasons.push(format!("{clip_label} audio presence differs"));
        }

        if first.has_video && clip.has_video {
            match (&first.video_codec, &clip.video_codec) {
                (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => {
                    reasons.push(format!("video codec mismatch ({a} vs {b})"));
                }
                (None, _) | (_, None) => missing_metadata = true,
                _ => {}
            }
            match (first.dimensions, clip.dimensions) {
                (Some(a), Some(b)) if a != b => {
                    reasons.push(format!(
                        "resolution mismatch ({}×{} vs {}×{})",
                        a.0, a.1, b.0, b.1
                    ));
                }
                (None, _) | (_, None) => missing_metadata = true,
                _ => {}
            }
            match (&first.pixel_format, &clip.pixel_format) {
                (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => {
                    reasons.push(format!("pixel format mismatch ({a} vs {b})"));
                }
                _ => {}
            }
            match (first.fps, clip.fps) {
                (Some(a), Some(b)) if !merge_frame_rates_match(a, b) => {
                    reasons.push(format!("frame rate mismatch ({a:.3} vs {b:.3} fps)"));
                }
                _ => {}
            }
            if !merge_pixel_aspect_ratios_match(
                first.pixel_aspect_ratio.as_ref(),
                clip.pixel_aspect_ratio.as_ref(),
            ) {
                reasons.push(format!(
                    "pixel aspect ratio mismatch ({} vs {})",
                    par_label(first.pixel_aspect_ratio.as_ref()),
                    par_label(clip.pixel_aspect_ratio.as_ref())
                ));
            }
        }

        if first.has_audio && clip.has_audio {
            match (&first.audio_codec, &clip.audio_codec) {
                (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => {
                    reasons.push(format!("audio codec mismatch ({a} vs {b})"));
                }
                (None, _) | (_, None) => missing_metadata = true,
                _ => {}
            }
            match (first.audio_sample_rate, clip.audio_sample_rate) {
                (Some(a), Some(b)) if a != b => {
                    reasons.push(format!("audio sample rate mismatch ({a} Hz vs {b} Hz)"));
                }
                _ => {}
            }
            match (first.audio_channels, clip.audio_channels) {
                (Some(a), Some(b)) if a != b => {
                    reasons.push(format!("audio channel count mismatch ({a} ch vs {b} ch)"));
                }
                _ => {}
            }
        }
    }

    reasons.sort();
    reasons.dedup();
    if !reasons.is_empty() {
        MergeCompatibility::Incompatible { reasons }
    } else if missing_metadata {
        MergeCompatibility::Unknown
    } else {
        MergeCompatibility::Compatible
    }
}

/// Reference clip format that non-matching clips must conform to for lossless concat
/// (ported from Swift `MergeCompatibilityPolicy.swift` / `ConformanceTarget`).
fn default_has_video_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConformanceTarget {
    pub reference_clip_index: usize,
    pub reference_file_name: String,
    #[serde(default = "default_has_video_true")]
    pub has_video: bool,
    pub video_codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub pixel_format: Option<String>,
    pub has_audio: bool,
    pub audio_codec: Option<String>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u32>,
    pub container_ext: String,
    /// Reference pixel aspect ratio; `None` means square pixels.
    #[serde(default)]
    pub pixel_aspect_ratio: Option<Ratio>,
}

/// Per-clip conformance check result relative to a `ConformanceTarget`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipConformanceDiff {
    pub clip_index: usize,
    pub file_name: String,
    pub conforms: bool,
    pub mismatches: Vec<String>,
}

/// Full conformance analysis across a merge clip sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConformanceReport {
    pub target: Option<ConformanceTarget>,
    pub clips: Vec<ClipConformanceDiff>,
}

impl ConformanceReport {
    pub fn conforming_count(&self) -> usize {
        self.clips.iter().filter(|c| c.conforms).count()
    }

    pub fn non_conforming_count(&self) -> usize {
        self.clips.iter().filter(|c| !c.conforms).count()
    }

    pub fn all_conform(&self) -> bool {
        !self.clips.is_empty() && self.clips.iter().all(|c| c.conforms)
    }

    pub fn summary(&self) -> String {
        let non = self.non_conforming_count();
        if non == 0 {
            format!("All {} clips conform for lossless Stream Copy", self.clips.len())
        } else {
            format!(
                "{non} of {} clip(s) require conformance to match reference",
                self.clips.len()
            )
        }
    }
}

/// Analyzes a sequence of `MergeClip`s against a chosen reference clip (defaults to clip 0)
/// to determine which clips can stay lossless and which must be conformed.
pub fn analyze_conformance(clips: &[MergeClip], reference_index: usize) -> ConformanceReport {
    if clips.is_empty() {
        return ConformanceReport {
            target: None,
            clips: Vec::new(),
        };
    }
    let ref_idx = reference_index.min(clips.len() - 1);
    let r = &clips[ref_idx];
    let (w, h) = r.dimensions.unwrap_or((1920, 1080));
    let target = ConformanceTarget {
        reference_clip_index: ref_idx,
        reference_file_name: r.file_name(),
        has_video: r.has_video,
        video_codec: r
            .video_codec
            .clone()
            .unwrap_or_else(|| "h264".to_string()),
        width: (w / 2).max(1) * 2,
        height: (h / 2).max(1) * 2,
        fps: r.fps.unwrap_or(25.0).clamp(1.0, 240.0),
        pixel_format: r.pixel_format.clone(),
        has_audio: r.has_audio,
        audio_codec: r.audio_codec.clone(),
        audio_sample_rate: r.audio_sample_rate,
        audio_channels: r.audio_channels,
        container_ext: r
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase(),
        pixel_aspect_ratio: r
            .pixel_aspect_ratio
            .clone()
            .filter(|par| !merge_pixel_aspect_ratios_match(Some(par), None)),
    };

    let mut diffs = Vec::with_capacity(clips.len());
    for (idx, clip) in clips.iter().enumerate() {
        if idx == ref_idx {
            diffs.push(ClipConformanceDiff {
                clip_index: idx,
                file_name: clip.file_name(),
                conforms: true,
                mismatches: Vec::new(),
            });
            continue;
        }
        let mut mismatches = Vec::new();
        if clip.has_video != r.has_video {
            mismatches.push("video presence differs".into());
        }
        if clip.has_audio != r.has_audio {
            mismatches.push("audio presence differs".into());
        }
        if r.has_video && clip.has_video {
            match &clip.video_codec {
                Some(c) if !c.eq_ignore_ascii_case(&target.video_codec) => {
                    mismatches.push(format!("codec {c} ≠ {}", target.video_codec));
                }
                None => {
                    mismatches.push("video codec unknown (unprobed)".into());
                }
                _ => {}
            }
            match clip.dimensions {
                Some((cw, ch)) if cw != w || ch != h => {
                    mismatches.push(format!("{cw}×{ch} ≠ {w}×{h}"));
                }
                None => {
                    mismatches.push("dimensions unknown (unprobed)".into());
                }
                _ => {}
            }
            if let (Some(rf), Some(cf)) = (r.fps, clip.fps)
                && !merge_frame_rates_match(rf, cf)
            {
                mismatches.push(format!("{cf:.3} fps ≠ {rf:.3} fps"));
            }
            if !merge_pixel_aspect_ratios_match(
                r.pixel_aspect_ratio.as_ref(),
                clip.pixel_aspect_ratio.as_ref(),
            ) {
                mismatches.push(format!(
                    "PAR {} ≠ {}",
                    par_label(clip.pixel_aspect_ratio.as_ref()),
                    par_label(r.pixel_aspect_ratio.as_ref())
                ));
            }
            if let (Some(rp), Some(cp)) = (&target.pixel_format, &clip.pixel_format)
                && !rp.eq_ignore_ascii_case(cp)
            {
                mismatches.push(format!("pix_fmt {cp} ≠ {rp}"));
            }
        }
        if r.has_audio && clip.has_audio {
            if let (Some(ra), Some(ca)) = (&target.audio_codec, &clip.audio_codec)
                && !ra.eq_ignore_ascii_case(ca)
            {
                mismatches.push(format!("audio {ca} ≠ {ra}"));
            }
            if let (Some(rsr), Some(csr)) = (target.audio_sample_rate, clip.audio_sample_rate)
                && rsr != csr
            {
                mismatches.push(format!("{csr} Hz ≠ {rsr} Hz"));
            }
            if let (Some(rch), Some(cch)) = (target.audio_channels, clip.audio_channels)
                && rch != cch
            {
                mismatches.push(format!("{cch} ch ≠ {rch} ch"));
            }
        }
        diffs.push(ClipConformanceDiff {
            clip_index: idx,
            file_name: clip.file_name(),
            conforms: mismatches.is_empty(),
            mismatches,
        });
    }

    ConformanceReport {
        target: Some(target),
        clips: diffs,
    }
}

/// Builds an FFmpeg command that conforms a single non-matching `MergeClip` to `target`
/// so it can be losslessly stream-copy concatenated with already-conforming clips.
pub fn build_clip_conformance_command(
    clip: &MergeClip,
    target: &ConformanceTarget,
    output_path: &Path,
) -> FfmpegCommand {
    build_clip_conformance_command_with_hw(
        clip,
        target,
        output_path,
        crate::preset::HardwareAccel::Software,
    )
}

fn format_conformance_fps_expr(fps: f64) -> String {
    if (fps - 24000.0 / 1001.0).abs() < 0.02 {
        "24000/1001".to_string()
    } else if (fps - 30000.0 / 1001.0).abs() < 0.02 {
        "30000/1001".to_string()
    } else if (fps - 60000.0 / 1001.0).abs() < 0.02 {
        "60000/1001".to_string()
    } else if (fps - fps.round()).abs() < 0.001 {
        format!("{}", fps.round().max(1.0) as u32)
    } else {
        format!("{fps:.3}")
    }
}

/// The scale/pad chain that gives `clip` the reference's stored size and pixel aspect
/// ratio without distorting it. The clip is made square-pixel first, fitted and padded
/// into the reference's display size (stored width × SAR), then squeezed to the stored
/// size and tagged with the reference SAR, so the display aspect matches the reference.
/// A clip that already has the reference geometry is only tagged.
fn conformance_geometry_filter(clip: &MergeClip, target: &ConformanceTarget) -> String {
    let (w, h) = (target.width, target.height);
    let target_par = target
        .pixel_aspect_ratio
        .as_ref()
        .filter(|par| par.numerator > 0 && par.denominator > 0);
    let sar = target_par
        .map(|par| format!("{}/{}", par.numerator, par.denominator))
        .unwrap_or_else(|| "1".to_string());
    if clip.dimensions == Some((w, h))
        && merge_pixel_aspect_ratios_match(clip.pixel_aspect_ratio.as_ref(), target_par)
    {
        return format!("setsar={sar}");
    }
    let display_w = match target_par {
        Some(par) => {
            let exact = f64::from(w) * par.numerator as f64 / par.denominator as f64;
            (((exact / 2.0).round() as u32) * 2).max(2)
        }
        None => w,
    };
    let mut vf = format!(
        "scale='trunc(iw*sar/2)*2':ih,setsar=1,\
         scale={display_w}:{h}:force_original_aspect_ratio=decrease,\
         pad={display_w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black"
    );
    if display_w != w {
        vf.push_str(&format!(",scale={w}:{h}"));
    }
    vf.push_str(&format!(",setsar={sar}"));
    vf
}

pub fn build_clip_conformance_command_with_hw(
    clip: &MergeClip,
    target: &ConformanceTarget,
    output_path: &Path,
    hw: crate::preset::HardwareAccel,
) -> FfmpegCommand {
    let mut args = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-nostdin".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-stats_period".into(),
        "0.25".into(),
    ];

    let codec_lc = target.video_codec.to_ascii_lowercase();
    let effective_hw = hw.effective_for_current_platform();
    let uses_vaapi = target.has_video
        && effective_hw == crate::preset::HardwareAccel::Vaapi
        && matches!(
            codec_lc.as_str(),
            "hevc" | "h265" | "hvc1" | "hev1" | "h264" | "avc1" | "avc"
        );
    if uses_vaapi {
        let vaapi_dev = std::env::var("AMC_VAAPI_DEVICE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/dev/dri/renderD128".to_string());
        args.extend(["-vaapi_device".into(), vaapi_dev]);
    }

    if let Some(start) = clip.trim.start
        && start > 0.0005
    {
        args.push("-ss".into());
        args.push(format!("{start:.3}"));
    }
    if let Some(end) = clip.trim.end
        && end > 0.0005
    {
        let dur = (end - clip.trim.start.unwrap_or(0.0)).max(0.05);
        args.push("-t".into());
        args.push(format!("{dur:.3}"));
    }
    args.push("-i".into());
    args.push(clip.path.to_string_lossy().into_owned());

    let synthesize_video = target.has_video && !clip.has_video;
    let synthesize_silence = target.has_audio && !clip.has_audio;
    let mut next_input_idx: usize = 1;
    let synth_video_idx = if synthesize_video {
        let idx = next_input_idx;
        next_input_idx += 1;
        let w = target.width.max(2);
        let h = target.height.max(2);
        let fps_expr = format_conformance_fps_expr(target.fps);
        let dur_opt = if !clip.has_audio {
            format!(":d={:.3}", clip.effective_duration().max(0.05))
        } else {
            String::new()
        };
        args.push("-f".into());
        args.push("lavfi".into());
        args.push("-i".into());
        args.push(format!("color=c=black:s={w}x{h}:r={fps_expr}{dur_opt}"));
        Some(idx)
    } else {
        None
    };

    let synth_audio_idx = if synthesize_silence {
        let idx = next_input_idx;
        let sr = target.audio_sample_rate.unwrap_or(48_000);
        let ch = target.audio_channels.unwrap_or(2).clamp(1, 8);
        let layout = match ch {
            1 => "mono",
            2 => "stereo",
            4 => "quad",
            6 => "5.1",
            8 => "7.1",
            _ => "stereo",
        };
        args.push("-f".into());
        args.push("lavfi".into());
        args.push("-i".into());
        if !target.has_video || synthesize_video {
            // Bound synthetic silence when no finite video stream is mapped, preventing infinite encoding.
            let dur = clip.effective_duration().max(0.05);
            args.push(format!(
                "anullsrc=channel_layout={layout}:sample_rate={sr}:d={dur:.3}"
            ));
        } else {
            args.push(format!("anullsrc=channel_layout={layout}:sample_rate={sr}"));
        }
        Some(idx)
    } else {
        None
    };

    if synthesize_video || synthesize_silence {
        if target.has_video {
            let v_src = synth_video_idx
                .map(|i| format!("{i}:v:0"))
                .unwrap_or_else(|| "0:v:0".to_string());
            args.push("-map".into());
            args.push(v_src);
        }
        if target.has_audio {
            let a_src = synth_audio_idx
                .map(|i| format!("{i}:a:0"))
                .unwrap_or_else(|| "0:a:0".to_string());
            args.push("-map".into());
            args.push(a_src);
        }
        let has_finite_mapped =
            (target.has_video && !synthesize_video) || (target.has_audio && !synthesize_silence);
        if has_finite_mapped {
            args.push("-shortest".into());
        }
    }

    if target.has_video {
        let fps_expr = format_conformance_fps_expr(target.fps);
        let geometry = conformance_geometry_filter(clip, target);
        let mut vf = format!("{geometry},fps={fps_expr}");

        // Map target video codec (including ISO-BMFF FourCCs) to an FFmpeg encoder, honoring hardware_accel when applicable
        let prores_profile = match codec_lc.as_str() {
            "apco" => "0",
            "apcs" => "1",
            "apcn" => "2",
            "ap4h" => "4",
            "ap4x" => "5",
            _ => "3",
        };
        let dnxhr_profile = match target.pixel_format.as_deref() {
            Some(p) if p.contains("444") => "dnxhr_444",
            Some(p) if p.contains("10") => "dnxhr_hqx",
            _ => "dnxhr_hq",
        };
        let (v_enc, extra_v): (&str, Vec<&str>) = match codec_lc.as_str() {
            "hevc" | "h265" | "hvc1" | "hev1" => match effective_hw {
                crate::preset::HardwareAccel::VideoToolbox => (
                    "hevc_videotoolbox",
                    vec!["-q:v", "65", "-tag:v", "hvc1"],
                ),
                crate::preset::HardwareAccel::Nvenc => (
                    "hevc_nvenc",
                    vec!["-cq", "20", "-preset", "p5", "-tag:v", "hvc1"],
                ),
                crate::preset::HardwareAccel::Vaapi => (
                    "hevc_vaapi",
                    vec!["-qp", "20", "-tag:v", "hvc1"],
                ),
                crate::preset::HardwareAccel::Qsv => (
                    "hevc_qsv",
                    vec!["-global_quality", "20", "-tag:v", "hvc1"],
                ),
                crate::preset::HardwareAccel::Amf => (
                    "hevc_amf",
                    vec!["-rc", "cqp", "-qp_i", "20", "-qp_p", "20", "-tag:v", "hvc1"],
                ),
                _ => (
                    "libx265",
                    vec!["-crf", "18", "-preset", "medium", "-tag:v", "hvc1"],
                ),
            },
            "prores" | "apco" | "apcs" | "apcn" | "apch" | "ap4h" | "ap4x" => {
                if effective_hw == crate::preset::HardwareAccel::VideoToolbox {
                    (
                        "prores_videotoolbox",
                        vec!["-profile:v", prores_profile, "-allow_sw", "1"],
                    )
                } else {
                    ("prores_ks", vec!["-profile:v", prores_profile])
                }
            }
            "dnxhd" | "dnxhr" => ("dnxhd", vec!["-profile:v", dnxhr_profile]),
            "mpeg2video" => (
                "mpeg2video",
                vec!["-b:v", "50M", "-maxrate", "50M", "-bufsize", "17825792"],
            ),
            "vp9" => ("libvpx-vp9", vec!["-crf", "24", "-b:v", "0"]),
            "av1" | "av01" => ("libsvtav1", vec!["-crf", "26", "-preset", "6"]),
            "cfhd" | "cineform" => ("cfhd", vec!["-quality", "film1"]),
            _ => match effective_hw {
                crate::preset::HardwareAccel::VideoToolbox => {
                    ("h264_videotoolbox", vec!["-q:v", "65"])
                }
                crate::preset::HardwareAccel::Nvenc => {
                    ("h264_nvenc", vec!["-cq", "19", "-preset", "p5"])
                }
                crate::preset::HardwareAccel::Vaapi => ("h264_vaapi", vec!["-qp", "19"]),
                crate::preset::HardwareAccel::Qsv => {
                    ("h264_qsv", vec!["-global_quality", "19"])
                }
                crate::preset::HardwareAccel::Amf => (
                    "h264_amf",
                    vec!["-rc", "cqp", "-qp_i", "19", "-qp_p", "19"],
                ),
                _ => ("libx264", vec!["-crf", "18", "-preset", "medium"]),
            },
        };
        if uses_vaapi {
            let upload = if v_enc == "hevc_vaapi" {
                "format=p010|nv12,hwupload"
            } else {
                "format=nv12,hwupload"
            };
            vf.push(',');
            vf.push_str(upload);
        }
        args.push("-vf".into());
        args.push(vf);
        args.push("-c:v".into());
        args.push(v_enc.into());
        for a in extra_v {
            args.push(a.into());
        }
        if !uses_vaapi {
            let mapped_pix_fmt: String = match v_enc {
                "prores_videotoolbox" => match target.pixel_format.as_deref() {
                    Some(p) if p.contains("yuva444") => "ayuv64le".into(),
                    Some(p) if p.contains("444") => "p410le".into(),
                    _ => "p210le".into(),
                },
                "hevc_videotoolbox" => match target.pixel_format.as_deref() {
                    Some(p) if p.contains("422") && p.contains("10") => "p210le".into(),
                    Some(p) if p.contains("10") => "p010le".into(),
                    Some(p) => p.to_string(),
                    None => "yuv420p".into(),
                },
                "h264_qsv" => "nv12".into(),
                "hevc_qsv" => match target.pixel_format.as_deref() {
                    Some(p) if p.contains("10") => "p010le".into(),
                    _ => "nv12".into(),
                },
                "hevc_nvenc" | "hevc_amf" => match target.pixel_format.as_deref() {
                    Some(p) if p.contains("10") => "p010le".into(),
                    Some(p) => p.to_string(),
                    None => "yuv420p".into(),
                },
                _ => target
                    .pixel_format
                    .clone()
                    .unwrap_or_else(|| "yuv420p".into()),
            };
            args.push("-pix_fmt".into());
            args.push(mapped_pix_fmt);
        }
    } else {
        args.push("-vn".into());
    }

    if target.has_audio {
        let ac_lc = target
            .audio_codec
            .as_deref()
            .unwrap_or("aac")
            .to_ascii_lowercase();
        let a_enc = if ac_lc.starts_with("pcm_") {
            ac_lc.as_str()
        } else if ac_lc == "opus" {
            "libopus"
        } else if ac_lc == "mp3" {
            "libmp3lame"
        } else if ac_lc == "flac" {
            "flac"
        } else {
            "aac"
        };
        args.push("-c:a".into());
        args.push(a_enc.into());
        if a_enc == "aac" || a_enc == "libopus" || a_enc == "libmp3lame" {
            args.push("-b:a".into());
            args.push("192k".into());
        }
        if let Some(sr) = target.audio_sample_rate {
            args.push("-ar".into());
            args.push(sr.to_string());
        }
        if let Some(ch) = target.audio_channels {
            args.push("-ac".into());
            args.push(ch.to_string());
        }
    } else {
        args.push("-an".into());
    }

    args.push(output_path.to_string_lossy().into_owned());

    FfmpegCommand {
        args,
        output_path: output_path.to_path_buf(),
        effective_duration: Some(clip.effective_duration()),
        source_fps: Some(target.fps),
    }
}

/// Resolved playback location inside a gapless multi-clip stitching timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineLocation {
    pub clip_index: usize,
    pub clip_id: QueueItemId,
    pub source_time: f64,
    pub clip_offset: f64,
}

/// A user-placed timeline marker with sequence timestamp, optional source-relative anchor
/// (`clip_id` + `source_time` so markers follow clips across reorder/trim/split), and label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineMarker {
    pub id: Uuid,
    pub sequence_time: f64,
    pub label: String,
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_id: Option<QueueItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_time: Option<f64>,
}

impl TimelineMarker {
    pub fn new(sequence_time: f64, label: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            sequence_time: sequence_time.max(0.0),
            label: label.into(),
            color: "cyan".to_string(),
            clip_id: None,
            source_time: None,
        }
    }

    pub fn anchored(
        clip_id: QueueItemId,
        source_time: f64,
        sequence_time: f64,
        label: impl Into<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            sequence_time: sequence_time.max(0.0),
            label: label.into(),
            color: "cyan".to_string(),
            clip_id: Some(clip_id),
            source_time: Some(source_time.max(0.0)),
        }
    }

    /// Recomputes `sequence_time` from `(clip_id, source_time)` when anchored so the marker
    /// survives clip reordering and trimming. Returns `false` if the anchor was trimmed away.
    pub fn resync_to_clips(&mut self, clips: &[MergeClip]) -> bool {
        let (Some(cid), Some(src_t)) = (self.clip_id, self.source_time) else {
            return true;
        };
        let mut cursor = 0.0_f64;
        for clip in clips {
            let eff = clip.effective_duration();
            if clip.id == cid {
                let trim_in = clip.trim.start.unwrap_or(0.0);
                let trim_out = trim_in + eff;
                if src_t + 0.02 >= trim_in && src_t - 0.02 <= trim_out {
                    self.sequence_time = (cursor + (src_t - trim_in).clamp(0.0, eff)).max(0.0);
                    return true;
                }
                return false;
            }
            cursor += eff;
        }
        false
    }
}

/// Undo/redo edit stack for non-destructive timeline operations (tracks both clips & markers).
#[derive(Debug, Clone)]
pub struct TimelineEditHistory {
    undo_stack: Vec<(Vec<MergeClip>, Vec<TimelineMarker>)>,
    redo_stack: Vec<(Vec<MergeClip>, Vec<TimelineMarker>)>,
    max_entries: usize,
}

impl Default for TimelineEditHistory {
    fn default() -> Self {
        Self::new(50)
    }
}

impl TimelineEditHistory {
    pub fn new(max_entries: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_entries: max_entries.max(1),
        }
    }

    pub fn push_snapshot(&mut self, clips: &[MergeClip]) {
        self.push_snapshot_with_markers(clips, &[]);
    }

    pub fn push_snapshot_with_markers(&mut self, clips: &[MergeClip], markers: &[TimelineMarker]) {
        if self
            .undo_stack
            .last()
            .is_some_and(|(prev_c, prev_m)| prev_c.as_slice() == clips && prev_m.as_slice() == markers)
        {
            return;
        }
        self.undo_stack.push((clips.to_vec(), markers.to_vec()));
        if self.undo_stack.len() > self.max_entries {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self, current: &mut Vec<MergeClip>) -> bool {
        let mut ignored = Vec::new();
        self.undo_with_markers(current, &mut ignored)
    }

    pub fn undo_with_markers(
        &mut self,
        current: &mut Vec<MergeClip>,
        markers: &mut Vec<TimelineMarker>,
    ) -> bool {
        let Some((prev_clips, prev_markers)) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push((current.clone(), markers.clone()));
        *current = prev_clips;
        *markers = prev_markers;
        true
    }

    pub fn redo(&mut self, current: &mut Vec<MergeClip>) -> bool {
        let mut ignored = Vec::new();
        self.redo_with_markers(current, &mut ignored)
    }

    pub fn redo_with_markers(
        &mut self,
        current: &mut Vec<MergeClip>,
        markers: &mut Vec<TimelineMarker>,
    ) -> bool {
        let Some((next_clips, next_markers)) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push((current.clone(), markers.clone()));
        *current = next_clips;
        *markers = next_markers;
        true
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

/// How a Stream Copy timeline edit resolves a requested source time (Swift
/// `StitchingTimeline.StreamCopyEditResolution`). Rust scans a clip's keyframes in one
/// pass, so there are no partially scanned regions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StreamCopyEdit {
    /// Cut on this keyframe.
    Keyframe(f64),
    /// The scan found no keyframes (unreadable or intra-only index); snap to frames.
    FrameFallback,
    /// Keyframes exist, but none inside the allowed bounds; leave the edit alone.
    NoKeyframe,
    /// The clip hasn't been scanned yet.
    NeedsScan,
}

/// Pure-Rust gapless stitching timeline operations (matching Swift's `StitchingTimeline`).
pub struct StitchingTimeline;

impl StitchingTimeline {
    pub fn total_duration(clips: &[MergeClip]) -> f64 {
        clips.iter().map(|c| c.effective_duration()).sum()
    }

    pub fn clip_offset(clips: &[MergeClip], index: usize) -> f64 {
        clips
            .iter()
            .take(index)
            .map(|c| c.effective_duration())
            .sum()
    }

    pub fn location_at(clips: &[MergeClip], sequence_time: f64) -> Option<TimelineLocation> {
        if clips.is_empty() || !sequence_time.is_finite() {
            return None;
        }
        let target = sequence_time.max(0.0);
        let mut offset = 0.0;
        for (idx, clip) in clips.iter().enumerate() {
            let dur = clip.effective_duration();
            if target < offset + dur || idx == clips.len() - 1 {
                let local = (target - offset).clamp(0.0, dur);
                return Some(TimelineLocation {
                    clip_index: idx,
                    clip_id: clip.id,
                    source_time: clip.trim_start() + local,
                    clip_offset: offset,
                });
            }
            offset += dur;
        }
        None
    }

    /// Splits the clip under `sequence_time` into two independently trimmed clips.
    /// Returns the new right-hand clip's ID if split succeeded.
    pub fn split_at(clips: &mut Vec<MergeClip>, sequence_time: f64) -> Option<QueueItemId> {
        let loc = Self::location_at(clips, sequence_time)?;
        let clip = &clips[loc.clip_index];
        let start = clip.trim_start();
        let end = clip.trim_end();
        let fps = clip.fps.filter(|f| f.is_finite() && *f > 0.0);
        let split_point = match fps {
            Some(r) => (loc.source_time * r).round() / r,
            None => loc.source_time,
        };
        let min_seg = fps.map(|r| (1.0 / r).max(0.05)).unwrap_or(0.05);
        if split_point - start < min_seg || end - split_point < min_seg {
            return None;
        }

        let mut right = clip.clone();
        right.id = Uuid::new_v4();
        right.trim.start = Some(split_point);

        clips[loc.clip_index].trim.end = Some(split_point);
        let right_id = right.id;
        clips.insert(loc.clip_index + 1, right);
        Some(right_id)
    }

    /// Ripple-trims the clip at `sequence_time`: if `trim_start` is true, moves its in-point
    /// forward to `sequence_time`; otherwise moves its out-point back to `sequence_time`.
    pub fn ripple_trim(
        clips: &mut [MergeClip],
        sequence_time: f64,
        trim_start: bool,
    ) -> Option<QueueItemId> {
        let loc = Self::location_at(clips, sequence_time)?;
        let clip = &mut clips[loc.clip_index];
        // Swift's rippleTrim is a frame-snapped trim to the playhead's source time.
        Self::trim_edge(clip, trim_start, loc.source_time).then_some(clip.id)
    }

    /// Deletes a source time range `[start, end]` from a single clip, leaving independent
    /// trimmed clips on either side if any duration remains.
    pub fn delete_range(
        clips: &mut Vec<MergeClip>,
        clip_id: QueueItemId,
        start: f64,
        end: f64,
    ) -> bool {
        let Some(idx) = clips.iter().position(|c| c.id == clip_id) else {
            return false;
        };
        let original = clips[idx].clone();
        let lower = start.max(original.trim_start());
        let upper = end.min(original.trim_end());
        if upper - lower < 0.05 {
            return false;
        }
        let mut retained = Vec::new();
        if lower - original.trim_start() >= 0.05 {
            let mut left = original.clone();
            left.trim.end = Some(lower);
            retained.push(left);
        }
        if original.trim_end() - upper >= 0.05 {
            let mut right = original.clone();
            right.id = Uuid::new_v4();
            right.trim.start = Some(upper);
            retained.push(right);
        }
        clips.splice(idx..=idx, retained);
        true
    }

    /// Ripple-deletes a sequence time range `[start_seq, end_seq]` across one or multiple clips,
    /// splitting or trimming overlapping clips and removing any clips completely enclosed in the range.
    pub fn delete_sequence_range(
        clips: &mut Vec<MergeClip>,
        start_seq: f64,
        end_seq: f64,
    ) -> bool {
        let total = Self::total_duration(clips);
        let lo = start_seq.min(end_seq).clamp(0.0, total);
        let hi = start_seq.max(end_seq).clamp(0.0, total);
        if hi - lo < 0.05 {
            return false;
        }
        let mut cursor = 0.0;
        let mut next_clips = Vec::with_capacity(clips.len() + 1);
        let mut changed = false;

        for clip in clips.iter() {
            let dur = clip.effective_duration();
            let c_start = cursor;
            let c_end = cursor + dur;
            cursor = c_end;

            if c_end <= lo + 1e-4 || c_start >= hi - 1e-4 {
                next_clips.push(clip.clone());
                continue;
            }
            changed = true;
            let keep_left = (lo - c_start).max(0.0);
            let keep_right = (c_end - hi).max(0.0);
            let src_in = clip.trim_start();
            let src_out = clip.trim_end();

            if keep_left >= 0.05 {
                let mut left = clip.clone();
                left.trim.end = Some((src_in + keep_left).min(src_out));
                next_clips.push(left);
            }
            if keep_right >= 0.05 {
                let mut right = clip.clone();
                if keep_left >= 0.05 {
                    right.id = Uuid::new_v4();
                }
                right.trim.start = Some((src_out - keep_right).max(src_in));
                next_clips.push(right);
            }
        }

        if changed {
            *clips = next_clips;
        }
        changed
    }

    /// The clip's frame rate for snapping trims, when known and plausible (1–1000 fps).
    pub fn clip_frame_rate(clip: &MergeClip) -> Option<f64> {
        clip.fps.filter(|r| r.is_finite() && (1.0..=1000.0).contains(r))
    }

    /// Moves one trim edge of `clip` to `value` (source seconds), as Swift's
    /// `StitchingTimeline.trim` does for clip-edge drags: the value snaps to the nearest
    /// whole frame and stays at least one frame (and the editor's 0.05 s floor) away from
    /// the other edge. Dragging past either end of the source clears that trim. Returns
    /// whether the trim changed; clips with an unknown duration can't be trimmed.
    pub fn trim_edge(clip: &mut MergeClip, start: bool, value: f64) -> bool {
        let Some(duration) = clip.source_duration.filter(|d| d.is_finite() && *d > 0.0) else {
            return false;
        };
        if !value.is_finite() {
            return false;
        }
        let rate = Self::clip_frame_rate(clip);
        let gap = rate.map_or(0.1, |r| 1.0 / r).max(0.05).min(duration);
        let snapped = rate.map_or(value, |r| (value * r).round() / r);
        let before = clip.trim.clone();
        if start {
            let end = clip.trim.end.unwrap_or(duration).min(duration);
            let latest = rate.map_or(end - gap, |r| ((end - gap) * r + 1e-6).floor() / r);
            let v = snapped.min(latest).max(0.0);
            clip.trim.start = (v > 0.0).then_some(v);
        } else {
            let begin = clip.trim_start();
            let earliest = rate.map_or(begin + gap, |r| ((begin + gap) * r - 1e-6).ceil() / r);
            let v = if value >= duration {
                duration
            } else {
                snapped.max(earliest).min(duration)
            };
            clip.trim.end = (v < duration).then_some(v);
        }
        clip.trim != before
    }

    /// The shortest span between a clip's trim edges: one frame, at least the editor's
    /// 0.05 s floor.
    fn trim_gap(clip: &MergeClip, duration: f64) -> f64 {
        Self::clip_frame_rate(clip)
            .map_or(0.01, |r| 1.0 / r)
            .max(0.05)
            .min(duration)
    }

    /// Resolves a Stream Copy cut at `time` against the clip's keyframe index, keeping the
    /// cut within `lo..=hi` (Swift `resolveStreamCopyEdit`).
    pub fn resolve_stream_copy_edit(
        time: f64,
        lo: f64,
        hi: f64,
        keyframes: Option<&KeyframeIndex>,
    ) -> StreamCopyEdit {
        if !time.is_finite() || !lo.is_finite() || !hi.is_finite() || lo > hi {
            return StreamCopyEdit::NeedsScan;
        }
        let Some(index) = keyframes else {
            return StreamCopyEdit::NeedsScan;
        };
        if index.is_empty() {
            return StreamCopyEdit::FrameFallback;
        }
        index
            .timestamps
            .iter()
            .copied()
            .filter(|t| (lo..=hi).contains(t))
            .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()))
            .map_or(StreamCopyEdit::NoKeyframe, StreamCopyEdit::Keyframe)
    }

    /// Stream Copy version of [`Self::trim_edge`] (Swift `setTrim`): the edge moves to the
    /// nearest keyframe that keeps the clip non-empty. Dragging past the source ends clears
    /// the trim, and clips without a usable index fall back to frame snapping (they are
    /// realigned by [`Self::align_trims_to_keyframes`] once scanned).
    pub fn trim_edge_stream_copy(
        clip: &mut MergeClip,
        start: bool,
        value: f64,
        keyframes: Option<&KeyframeIndex>,
    ) -> bool {
        let Some(duration) = clip.source_duration.filter(|d| d.is_finite() && *d > 0.0) else {
            return false;
        };
        if !value.is_finite() {
            return false;
        }
        let before = clip.trim.clone();
        let gap = Self::trim_gap(clip, duration);
        if start && value <= 0.0 {
            clip.trim.start = None;
        } else if !start && value >= duration {
            clip.trim.end = None;
        } else {
            let (lo, hi) = if start {
                let end = clip.trim.end.unwrap_or(duration).min(duration);
                (0.0, (end - gap).max(0.0))
            } else {
                ((clip.trim_start() + gap).min(duration), duration)
            };
            match Self::resolve_stream_copy_edit(value, lo, hi, keyframes) {
                StreamCopyEdit::Keyframe(point) => {
                    if start {
                        clip.trim.start = (point > 0.0).then_some(point);
                    } else {
                        clip.trim.end = (point < duration).then_some(point);
                    }
                }
                StreamCopyEdit::FrameFallback | StreamCopyEdit::NeedsScan => {
                    return Self::trim_edge(clip, start, value);
                }
                StreamCopyEdit::NoKeyframe => {}
            }
        }
        clip.trim != before
    }

    /// Moves stored trims onto the nearest keyframes that keep the clip non-empty (Swift
    /// `alignStoredStreamCopyTrims`), so Stream Copy cuts land where the export will.
    pub fn align_trims_to_keyframes(clip: &mut MergeClip, keyframes: &KeyframeIndex) -> bool {
        let Some(duration) = clip.source_duration.filter(|d| d.is_finite() && *d > 0.0) else {
            return false;
        };
        if keyframes.is_empty() {
            return false;
        }
        let before = clip.trim.clone();
        let gap = Self::trim_gap(clip, duration);
        if let Some(start) = clip.trim.start.filter(|s| *s > 0.0) {
            let end = clip.trim.end.unwrap_or(duration).min(duration);
            if end - gap >= 0.0
                && let StreamCopyEdit::Keyframe(point) =
                    Self::resolve_stream_copy_edit(start, 0.0, end - gap, Some(keyframes))
            {
                clip.trim.start = (point > 0.0).then_some(point);
            }
        }
        if let Some(end) = clip.trim.end {
            let lo = clip.trim_start() + gap;
            if lo <= duration
                && let StreamCopyEdit::Keyframe(point) =
                    Self::resolve_stream_copy_edit(end, lo, duration, Some(keyframes))
            {
                clip.trim.end = (point < duration).then_some(point);
            }
        }
        clip.trim != before
    }

    /// Snaps a range boundary at `source_time` inside `clip` (Swift `rangeBoundary`): it
    /// stays within the clip's kept part; Stream Copy prefers the nearest keyframe there,
    /// and otherwise the nearest whole frame.
    pub fn snap_range_boundary(
        clip: &MergeClip,
        source_time: f64,
        keyframes: Option<&KeyframeIndex>,
        stream_copy: bool,
    ) -> f64 {
        let (lo, hi) = (clip.trim_start(), clip.trim_end());
        let clamped = source_time.clamp(lo, hi);
        if clamped <= lo || clamped >= hi {
            return clamped;
        }
        if stream_copy
            && let StreamCopyEdit::Keyframe(point) =
                Self::resolve_stream_copy_edit(clamped, lo, hi, keyframes)
        {
            return point;
        }
        Self::clip_frame_rate(clip)
            .map_or(clamped, |r| (clamped * r).round() / r)
            .clamp(lo, hi)
    }

    /// Snaps a sequence time to a range boundary in the clip beneath it.
    pub fn snap_sequence_range_boundary<'a>(
        clips: &[MergeClip],
        sequence_time: f64,
        keyframes: impl Fn(&Path) -> Option<&'a KeyframeIndex>,
        stream_copy: bool,
    ) -> f64 {
        let Some(loc) = Self::location_at(clips, sequence_time) else {
            return sequence_time;
        };
        let clip = &clips[loc.clip_index];
        let index = if stream_copy { keyframes(&clip.path) } else { None };
        let source = Self::snap_range_boundary(clip, loc.source_time, index, stream_copy);
        loc.clip_offset + (source - clip.trim_start())
    }

    pub fn reset_trim(clips: &mut [MergeClip], clip_id: QueueItemId) -> bool {
        let Some(clip) = clips.iter_mut().find(|c| c.id == clip_id) else {
            return false;
        };
        if clip.trim.start.is_none() && clip.trim.end.is_none() {
            return false;
        }
        clip.trim = TrimPlan::default();
        true
    }

    /// Moves the clips in `selection`, keeping their timeline order, into the gap before
    /// `boundary` (0..=len, counted in the current order), like Swift's
    /// `StitchingTimeline.move(selection:to:)`. Returns whether the order changed.
    pub fn move_selection(clips: &mut Vec<MergeClip>, selection: &[QueueItemId], boundary: usize) -> bool {
        let boundary = boundary.min(clips.len());
        let before: Vec<QueueItemId> = clips.iter().map(|c| c.id).collect();
        let insertion = clips[..boundary]
            .iter()
            .filter(|c| !selection.contains(&c.id))
            .count();
        let (moving, mut rest): (Vec<MergeClip>, Vec<MergeClip>) =
            std::mem::take(clips).into_iter().partition(|c| selection.contains(&c.id));
        let tail = rest.split_off(insertion.min(rest.len()));
        rest.extend(moving);
        rest.extend(tail);
        *clips = rest;
        clips.iter().map(|c| c.id).ne(before)
    }

    pub fn move_clip(clips: &mut Vec<MergeClip>, from_idx: usize, to_idx: usize) -> bool {
        if from_idx >= clips.len() || to_idx >= clips.len() || from_idx == to_idx {
            return false;
        }
        let item = clips.remove(from_idx);
        clips.insert(to_idx, item);
        true
    }

    /// Exports timeline markers as CSV (`Timecode,Seconds,Label,Color`).
    pub fn export_markers_csv(markers: &[TimelineMarker], fps: f64) -> String {
        let mut out = String::from("Timecode,Seconds,Label,Color\n");
        let mut sorted = markers.to_vec();
        sorted.sort_by(|a, b| a.sequence_time.total_cmp(&b.sequence_time));
        for m in sorted {
            let tc = format_timecode(m.sequence_time, fps);
            let escaped = m.label.replace('"', "\"\"");
            let escaped_color = m.color.replace('"', "\"\"");
            out.push_str(&format!(
                "{tc},{:.3},\"{escaped}\",\"{escaped_color}\"\n",
                m.sequence_time
            ));
        }
        out
    }

    /// Exports timeline markers as a CMX 3600 EDL compatible with DaVinci Resolve / Premiere.
    pub fn export_markers_edl(markers: &[TimelineMarker], title: &str, fps: f64) -> String {
        let safe_title = crate::marker_export::sanitize_edl_label(title);
        let mut out = format!("TITLE: {safe_title}\nFCM: NON-DROP FRAME\n\n");
        let mut sorted = markers.to_vec();
        sorted.sort_by(|a, b| a.sequence_time.total_cmp(&b.sequence_time));
        let frame_dur = if fps.is_finite() && fps > 0.0 {
            1.0 / fps
        } else {
            1.0 / 25.0
        };
        for (i, m) in sorted.iter().enumerate() {
            let idx = i + 1;
            let tc_in = format_timecode(m.sequence_time, fps);
            let tc_out = format_timecode(m.sequence_time + frame_dur, fps);
            let color_tag = match m.color.to_ascii_lowercase().as_str() {
                "red" => "ResolveColorRed",
                "green" => "ResolveColorGreen",
                "yellow" => "ResolveColorYellow",
                "blue" => "ResolveColorBlue",
                _ => "ResolveColorCyan",
            };
            out.push_str(&format!(
                "{idx:03}  001      V     C        {tc_in} {tc_out} {tc_in} {tc_out}\n"
            ));
            out.push_str(&format!(
                " |C:{color_tag} |M:{} |D:1\n\n",
                crate::marker_export::sanitize_edl_label(&m.label)
            ));
        }
        out
    }
}

/// True while any part of `group` is encoding. The Timeline Editor is read-only then
/// (Swift `StitchingEditorView` is disabled while the group is converting).
/// Chapters for a merged file that keeps its sources' chapters (Swift's "Keep Existing
/// Chapters"): each source's chapters, cut to the clip's trim and moved onto the merged
/// timeline, plus the user's timeline markers. `source_chapters[i]` belongs to `clips[i]`.
pub fn chapters_keeping_source_chapters(
    clips: &[MergeClip],
    source_chapters: &[Vec<crate::metadata::Chapter>],
    markers: &[TimelineMarker],
    transition: MergeTransition,
) -> Vec<crate::marker_export::ExportMarkerRecord> {
    let crossfade = transition.duration_secs();
    let mut records = Vec::new();
    let mut offset = 0.0;
    for (idx, clip) in clips.iter().enumerate() {
        let (trim_start, duration) = (clip.trim_start(), clip.effective_duration());
        let chapters = source_chapters.get(idx).map(Vec::as_slice).unwrap_or_default();
        for (n, chapter) in chapters.iter().enumerate() {
            let end = chapter
                .end_time
                .or_else(|| chapters.get(n + 1).map(|c| c.start_time))
                .unwrap_or(f64::INFINITY);
            let start = (chapter.start_time - trim_start).max(0.0);
            let end = (end - trim_start).min(duration);
            if end <= start {
                continue;
            }
            let title = chapter
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| format!("Chapter {}", n + 1));
            records.push(crate::marker_export::ExportMarkerRecord {
                label: title,
                start_secs: offset + start,
                duration_secs: end - start,
                source_timecode: None,
                is_manual: false,
                color: None,
            });
        }
        offset += duration;
        if idx + 1 < clips.len() && crossfade > 0.0 {
            offset = (offset - crossfade).max(0.0);
        }
    }
    records.extend(
        crate::marker_export::collect_timeline_markers(clips, markers, transition)
            .into_iter()
            .filter(|r| r.is_manual),
    );
    records.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    records
}

pub fn group_timeline_locked(group: &crate::group::EncodingGroup) -> bool {
    use crate::queue::ConversionStatus;
    group.status == ConversionStatus::Converting
        || group
            .items
            .iter()
            .any(|i| i.status == ConversionStatus::Converting)
}

/// What `apply_timeline_edits_to_group` changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupTimelineSave {
    /// Anything in the group changed (clips, order, markers or name).
    pub changed: bool,
    /// Clips whose conversion state was reset because their output is now stale.
    pub reset_item_ids: Vec<QueueItemId>,
}

/// A group clip's trims as the Timeline Editor loaded (or last saved) it.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedClipTrims {
    /// The timeline's trim, after any Stream Copy keyframe alignment.
    pub editor: TrimPlan,
    /// The queue item's trim, which alignment leaves alone.
    pub queue: TrimPlan,
}

/// Fits a Timeline Editor save to queue changes made since the editor loaded the group.
///
/// `loaded` holds the group's clips the editor started from, with their trims, and
/// `taken_ids` the ids used outside the group. Editor clips the queue has since moved out
/// of the group (or removed), pieces split from them, and clips whose id is now used
/// elsewhere are left out, so a save never brings a moved clip back or duplicates an id.
/// A clip trimmed in the queue meanwhile keeps that trim unless the editor changed the
/// same clip's trim. Group items the editor never saw (added in the queue meanwhile) are
/// kept after the editor's clips. Markers are re-anchored to the clips that remain.
pub fn reconcile_timeline_save_with_group(
    group: &crate::group::EncodingGroup,
    clips: &[MergeClip],
    markers: &[TimelineMarker],
    loaded: &std::collections::HashMap<QueueItemId, LoadedClipTrims>,
    taken_ids: &std::collections::HashSet<QueueItemId>,
) -> (Vec<MergeClip>, Vec<TimelineMarker>) {
    use std::collections::HashSet;
    let loaded_ids: HashSet<QueueItemId> = loaded.keys().copied().collect();
    let group_ids: HashSet<QueueItemId> = group.items.iter().map(|i| i.id).collect();
    let group_paths: HashSet<&Path> = group.items.iter().map(|i| i.source_path.as_path()).collect();
    let removed_paths: HashSet<&Path> = clips
        .iter()
        .filter(|c| loaded_ids.contains(&c.id) && !group_ids.contains(&c.id))
        .map(|c| c.path.as_path())
        .filter(|p| !group_paths.contains(p))
        .collect();
    let mut kept: Vec<MergeClip> = clips
        .iter()
        .filter(|c| {
            if group_ids.contains(&c.id) {
                return true;
            }
            let left_group = loaded_ids.contains(&c.id);
            let split_from_left = removed_paths.contains(c.path.as_path());
            !left_group && !split_from_left && !taken_ids.contains(&c.id)
        })
        .cloned()
        .collect();
    let mut trims_from_queue = false;
    for clip in &mut kept {
        let (Some(loaded_trims), Some(item)) = (
            loaded.get(&clip.id),
            group.items.iter().find(|i| i.id == clip.id),
        ) else {
            continue;
        };
        // Each side is compared with its own loaded trim: Stream Copy aligns the editor's
        // trims to keyframes but not the queue's, and that alignment isn't a queue edit.
        if clip.trim == loaded_trims.editor && item.trim != loaded_trims.queue {
            clip.trim = item.trim.clone();
            trims_from_queue = true;
        }
    }
    let editor_ids: HashSet<QueueItemId> = clips.iter().map(|c| c.id).collect();
    kept.extend(
        group
            .items
            .iter()
            .filter(|i| !loaded_ids.contains(&i.id) && !editor_ids.contains(&i.id))
            .map(|i| {
                MergeClip::from_metadata(i.id, i.source_path.clone(), i.trim.clone(), i.metadata.as_ref())
            }),
    );
    let mut markers = markers.to_vec();
    let unchanged = !trims_from_queue
        && kept.len() == clips.len()
        && kept.iter().zip(clips).all(|(a, b)| a.id == b.id);
    if !unchanged {
        markers.retain_mut(|m| m.resync_to_clips(&kept));
    }
    (kept, markers)
}

/// Writes Timeline Editor clips, markers and name back into `group`.
///
/// A merged output depends on every clip, the order, the markers and the group name, so any
/// change resets the whole group. Without a merge each clip is saved as its own file: only
/// clips whose source or trim changed (or that are new) are reset, matching Swift, where the
/// editor edits the group in place and only split or range-deleted clips lose their state.
pub fn apply_timeline_edits_to_group(
    group: &mut crate::group::EncodingGroup,
    clips: &[MergeClip],
    markers: &[TimelineMarker],
    master_name: &str,
) -> GroupTimelineSave {
    let merges = group.concat_enabled;
    let old_items = std::mem::take(&mut group.items);
    let mut rebuilt = Vec::with_capacity(clips.len());
    let mut changed = old_items.len() != clips.len();
    let mut reset_item_ids = Vec::new();
    for (idx, mc) in clips.iter().enumerate() {
        let existing = old_items
            .iter()
            .find(|i| i.id == mc.id)
            .or_else(|| old_items.iter().find(|i| i.source_path == mc.path));
        let (item_changed, moved) = match existing {
            Some(orig) => (
                orig.id != mc.id || orig.source_path != mc.path || orig.trim != mc.trim,
                old_items.get(idx).is_none_or(|at| at.id != orig.id),
            ),
            None => (true, true),
        };
        let mut item = existing
            .cloned()
            .unwrap_or_else(|| crate::queue::QueueItem::new(mc.path.clone()));
        item.id = mc.id;
        item.trim = mc.trim.clone();
        if item_changed || (merges && moved) {
            item.reset();
            reset_item_ids.push(item.id);
        }
        changed |= item_changed || moved;
        rebuilt.push(item);
    }
    group.items = rebuilt;
    if group.markers != markers {
        group.markers = markers.to_vec();
        changed = true;
    }
    if !master_name.trim().is_empty() && group.name != master_name {
        group.name = master_name.to_string();
        changed = true;
    }
    group.normalize_sequential_naming();
    if changed && merges {
        group.reset();
        reset_item_ids = group.items.iter().map(|i| i.id).collect();
    }
    GroupTimelineSave {
        changed,
        reset_item_ids,
    }
}

#[derive(Debug, Clone)]
pub struct MergePlan {
    pub clips: Vec<MergeClip>,
    pub mode: MergeMode,
    pub resolution: MergeResolution,
    pub transition: MergeTransition,
    pub fps: u32,
    pub output_path: PathBuf,
    pub preset: ExportPreset,
}

impl MergePlan {
    /// Total stitched output duration accounting for trim ranges and crossfade overlaps.
    pub fn total_duration(&self) -> f64 {
        if self.clips.is_empty() {
            return 0.0;
        }
        let raw_sum: f64 = self.clips.iter().map(|c| c.effective_duration()).sum();
        let xfade = if self.mode == MergeMode::Reencode {
            self.transition.duration_secs()
        } else {
            0.0
        };
        let overlap = xfade * (self.clips.len().saturating_sub(1) as f64);
        (raw_sum - overlap).max(0.05)
    }

    /// Generates an FFmpeg concat demuxer manifest (`ffconcat version 1.0`).
    pub fn build_concat_list_content(&self) -> String {
        self.build_concat_list_content_with_start_times(&[])
    }

    /// [`Self::build_concat_list_content`] for clips whose container timestamps don't start
    /// at zero. Trims count from the start of the file, like `-ss` before `-i`, but concat
    /// `inpoint`/`outpoint` are file timestamps, so `start_times[i]` (clip `i`'s container
    /// start time; missing entries count as zero) is added to them.
    pub fn build_concat_list_content_with_start_times(&self, start_times: &[f64]) -> String {
        let mut out = String::from("ffconcat version 1.0\n");
        for (idx, clip) in self.clips.iter().enumerate() {
            let escaped = clip
                .path
                .to_string_lossy()
                .replace('\'', "'\\''");
            let offset = start_times
                .get(idx)
                .copied()
                .filter(|t| t.is_finite())
                .unwrap_or(0.0);
            out.push_str(&format!("file '{escaped}'\n"));
            if let Some(start) = clip.trim.start
                && start > 0.0005
            {
                out.push_str(&format!("inpoint {:.3}\n", (start + offset).max(0.0)));
            }
            if let Some(end) = clip.trim.end
                && end > 0.0005
            {
                out.push_str(&format!("outpoint {:.3}\n", (end + offset).max(0.0)));
            }
        }
        out
    }

    /// Evaluates whether the clips in this plan can be merged via Stream Copy.
    pub fn check_stream_copy_compatibility(&self) -> MergeCompatibility {
        check_stream_copy_compatibility(&self.clips)
    }

    /// True if every clip is an MXF file and no trims are active, making native
    /// `bmxtranswrap` OP1a concatenation possible.
    /// Returns `true` when all clips and the output target are MXF files in Stream Copy mode,
    /// allowing native `bmxtranswrap` concatenation (either direct or via trimmed segment rewrap).
    pub fn can_use_native_mxf_merge(&self) -> bool {
        self.mode == MergeMode::StreamCopy
            && self.clips.len() >= 2
            && self.clips.iter().all(|c| c.is_mxf())
            && self
                .output_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mxf"))
    }

    /// Returns `true` when any clip in the plan has active trim in/out points.
    pub fn has_any_trims(&self) -> bool {
        self.clips
            .iter()
            .any(|c| c.trim.start.is_some() || c.trim.end.is_some())
    }

    /// Builds a lossless concat-demuxer stream copy FFmpeg command.
    pub fn build_stream_copy_command(
        &self,
        concat_list_path: &Path,
    ) -> Result<FfmpegCommand, MergePlanError> {
        if self.clips.is_empty() {
            return Err(MergePlanError::TooFewClips);
        }

        let mut args = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            concat_list_path.to_string_lossy().into_owned(),
            "-map".into(),
            "0".into(),
            "-c".into(),
            "copy".into(),
        ];

        let ext = self
            .output_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "m4a") {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }

        args.push(self.output_path.to_string_lossy().into_owned());

        Ok(FfmpegCommand {
            args,
            output_path: self.output_path.clone(),
            effective_duration: Some(self.total_duration()),
            source_fps: self.clips.first().and_then(|c| c.fps),
        })
    }

    /// Builds a full filter_complex re-encoding stitch command supporting mixed resolutions,
    /// framerates, audio layouts, optional per-clip trims, and crossfade transitions.
    pub fn build_reencode_command(
        &self,
        options: &PresetOptions,
    ) -> Result<FfmpegCommand, MergePlanError> {
        if self.clips.is_empty() {
            return Err(MergePlanError::TooFewClips);
        }
        // H.264, H.265 and AV1 keep their own encoder settings (see `PresetOptions::resolved_for`).
        let resolved_options = options.resolved_for(self.preset);
        let options: &PresetOptions = &resolved_options;

        let xfade = if self.clips.len() >= 2 {
            self.transition.duration_secs()
        } else {
            0.0
        };
        if xfade > 0.0 {
            let clip_count = self.clips.len();
            for (idx, clip) in self.clips.iter().enumerate() {
                let dur = clip.effective_duration();
                let is_middle = clip_count >= 3 && idx > 0 && idx + 1 < clip_count;
                let required = if is_middle { xfade * 2.0 } else { xfade };
                if dur <= required + 0.05 {
                    return Err(MergePlanError::CrossfadeTooLong {
                        crossfade: required,
                        shortest: dur,
                    });
                }
            }
        }

        let any_video = self.clips.iter().any(|c| c.has_video);
        let any_audio = self.preset != ExportPreset::VideoLoop
            && self.clips.iter().any(|c| c.has_audio);
        if !any_video && !any_audio {
            return Err(MergePlanError::NoOutputStreams);
        }
        let (raw_w, raw_h) = self
            .resolution
            .dimensions(self.clips.iter().find_map(|c| c.dimensions));
        let is_avc_intra_50 = self.preset == ExportPreset::TvAvcIntra
            && options.avc_intra_class == crate::preset::AvcIntraClass::Class50;
        let (target_w, target_h, avc_intra_50_squeeze) = if is_avc_intra_50 {
            if raw_h <= 720 {
                (1280u32, 720u32, Some((960u32, 720u32)))
            } else {
                (1920u32, 1080u32, Some((1440u32, 1080u32)))
            }
        } else {
            (raw_w, raw_h, None)
        };
        let fps_num = self.fps.clamp(12, 120);
        let fps = self.effective_fps_expr(fps_num);

        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
        ];

        let effective_hw = options.hardware_accel.effective_for_current_platform();
        let uses_vaapi = any_video
            && effective_hw == HardwareAccel::Vaapi
            && !matches!(
                self.preset,
                ExportPreset::Vp9
                    | ExportPreset::ProRes
                    | ExportPreset::DnxHr
                    | ExportPreset::CineForm
                    | ExportPreset::LosslessFfv1
                    | ExportPreset::TvAvcIntra
                    | ExportPreset::XdcamHd422
            );
        if uses_vaapi {
            let vaapi_dev = std::env::var("AMC_VAAPI_DEVICE")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/dev/dri/renderD128".to_string());
            args.extend(["-vaapi_device".into(), vaapi_dev]);
        }

        for clip in &self.clips {
            if let Some(start) = clip.trim.start
                && start > 0.0005
            {
                args.push("-ss".into());
                args.push(format!("{start:.3}"));
            }
            if let Some(end) = clip.trim.end
                && end > 0.0005
            {
                let dur = (end - clip.trim.start.unwrap_or(0.0)).max(0.05);
                args.push("-t".into());
                args.push(format!("{dur:.3}"));
            }
            args.push("-i".into());
            args.push(clip.path.to_string_lossy().into_owned());
        }

        let mut filters: Vec<String> = Vec::new();
        let n = self.clips.len();

        let merge_pix_fmt = match self.preset {
            ExportPreset::ProRes => {
                if effective_hw == HardwareAccel::VideoToolbox {
                    options.prores_profile.videotoolbox_pixel_format()
                } else {
                    options.prores_profile.pixel_format()
                }
            }
            ExportPreset::DnxHr => options.dnxhr_profile.pixel_format(),
            ExportPreset::TvAvcIntra => {
                if options.avc_intra_class == crate::preset::AvcIntraClass::Class50 {
                    "yuv420p10le"
                } else {
                    "yuv422p10le"
                }
            }
            ExportPreset::XdcamHd422 => "yuv422p",
            ExportPreset::TvHevc => {
                if effective_hw == HardwareAccel::VideoToolbox {
                    "p210le"
                } else {
                    "yuv422p10le"
                }
            }
            ExportPreset::CineForm => options.cineform_profile.pixel_format(),
            ExportPreset::Vp9 if options.vp9_bit_depth == crate::preset::Vp9BitDepth::Bit10 => {
                "yuv420p10le"
            }
            ExportPreset::H265
                if matches!(
                    effective_hw,
                    HardwareAccel::VideoToolbox
                        | HardwareAccel::Nvenc
                        | HardwareAccel::Qsv
                        | HardwareAccel::Amf
                ) =>
            {
                "p010le"
            }
            ExportPreset::Av1
                if matches!(
                    effective_hw,
                    HardwareAccel::Nvenc | HardwareAccel::Qsv | HardwareAccel::Amf
                ) =>
            {
                "p010le"
            }
            ExportPreset::H265 | ExportPreset::Av1 if !uses_vaapi => "yuv420p10le",
            _ if effective_hw == HardwareAccel::Qsv => "nv12",
            _ => "yuv420p",
        };

        // Normalize each input's video & audio streams
        let squeeze_suffix = match avc_intra_50_squeeze {
            Some((sw, sh)) => format!(",scale={sw}:{sh},setsar=4/3"),
            None => ",setsar=1".to_string(),
        };
        for (idx, clip) in self.clips.iter().enumerate() {
            let dur = clip.effective_duration();
            if any_video {
                if clip.has_video {
                    filters.push(format!(
                        "[{idx}:v]scale={target_w}:{target_h}:force_original_aspect_ratio=decrease,pad={target_w}:{target_h}:(ow-iw)/2:(oh-ih)/2:color=black,fps={fps},format={merge_pix_fmt}{squeeze_suffix},setpts=PTS-STARTPTS[v{idx}]"
                    ));
                } else {
                    filters.push(format!(
                        "color=c=black:s={target_w}x{target_h}:r={fps}:d={dur:.3},format={merge_pix_fmt}{squeeze_suffix},setpts=PTS-STARTPTS[v{idx}]"
                    ));
                }
            }
            if any_audio {
                if clip.has_audio {
                    filters.push(format!(
                        "[{idx}:a]aformat=sample_rates=48000:channel_layouts=stereo,asetpts=PTS-STARTPTS[a{idx}]"
                    ));
                } else {
                    filters.push(format!(
                        "anullsrc=r=48000:cl=stereo:d={dur:.3},asetpts=PTS-STARTPTS[a{idx}]"
                    ));
                }
            }
        }

        // Stitch either with concat or chained xfade + acrossfade
        if xfade <= 0.0 {
            let mut concat_inputs = String::new();
            for idx in 0..n {
                if any_video {
                    concat_inputs.push_str(&format!("[v{idx}]"));
                }
                if any_audio {
                    concat_inputs.push_str(&format!("[a{idx}]"));
                }
            }
            let v_flag = if any_video { 1 } else { 0 };
            let a_flag = if any_audio { 1 } else { 0 };
            let mut out_labels = String::new();
            if any_video {
                out_labels.push_str("[vout]");
            }
            if any_audio {
                out_labels.push_str("[aout]");
            }
            filters.push(format!(
                "{concat_inputs}concat=n={n}:v={v_flag}:a={a_flag}{out_labels}"
            ));
        } else {
            if any_video {
                let mut prev_label = "v0".to_string();
                let mut cumulative_dur = self.clips[0].effective_duration();
                for (idx, clip) in self.clips.iter().enumerate().skip(1) {
                    let offset = (cumulative_dur - xfade).max(0.0);
                    let out_label = if idx == n - 1 {
                        "vout".to_string()
                    } else {
                        format!("vx{idx}")
                    };
                    filters.push(format!(
                        "[{prev_label}][v{idx}]xfade=transition=fade:duration={xfade:.3}:offset={offset:.3}[{out_label}]"
                    ));
                    prev_label = out_label;
                    cumulative_dur = offset + clip.effective_duration();
                }
            }
            if any_audio {
                let mut prev_label = "a0".to_string();
                for idx in 1..n {
                    let out_label = if idx == n - 1 {
                        "aout".to_string()
                    } else {
                        format!("ax{idx}")
                    };
                    filters.push(format!(
                        "[{prev_label}][a{idx}]acrossfade=d={xfade:.3}:c1=tri:c2=tri[{out_label}]"
                    ));
                    prev_label = out_label;
                }
            }
        }

        // Optional loudness normalization on merged audio (resample back to 48 kHz so loudnorm
        // does not inflate output audio to 192 kHz).
        let final_audio_label = if any_audio && options.loudness.is_enabled() {
            filters.push(format!(
                "[aout]{}[aout_norm]",
                options.loudness.to_single_pass_filter_with_sr(Some(48_000))
            ));
            "[aout_norm]"
        } else {
            "[aout]"
        };

        let final_video_label = if uses_vaapi {
            let upload = if matches!(
                self.preset,
                ExportPreset::H265 | ExportPreset::TvHevc | ExportPreset::Av1
            ) {
                "format=p010|nv12,hwupload"
            } else {
                "format=nv12,hwupload"
            };
            filters.push(format!("[vout]{upload}[vout_hw]"));
            "[vout_hw]"
        } else {
            "[vout]"
        };

        args.push("-filter_complex".into());
        args.push(filters.join(";"));

        let ext = self
            .output_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase();

        if any_video {
            args.extend(["-map".into(), final_video_label.into()]);
            Self::append_video_codec(&mut args, self.preset, options, &ext);
        } else {
            args.push("-vn".into());
        }

        if any_audio {
            args.extend(["-map".into(), final_audio_label.into()]);
            Self::append_audio_codec(&mut args, self.preset, options, &ext);
        } else {
            args.push("-an".into());
        }

        if matches!(ext.as_str(), "mp4" | "mov" | "m4v") {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }

        args.push(self.output_path.to_string_lossy().into_owned());

        Ok(FfmpegCommand {
            args,
            output_path: self.output_path.clone(),
            effective_duration: Some(self.total_duration()),
            source_fps: self.clips.first().and_then(|c| c.fps),
        })
    }

    fn append_video_codec(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        output_ext: &str,
    ) {
        let crf = options.quality.h264_crf();
        let hevc_crf = options.quality.h265_crf();
        let speed = options.speed.x26x_preset();
        let hw = options.hardware_accel.effective_for_current_platform();
        match preset {
            ExportPreset::H265 | ExportPreset::TvHevc => {
                match hw {
                    HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_videotoolbox".into(),
                            "-q:v".into(),
                            options.quality.videotoolbox_qv().to_string(),
                        ]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            format!("{hevc_crf}"),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_vaapi".into(),
                            "-qp".into(),
                            format!("{hevc_crf}"),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_qsv".into(),
                            "-global_quality".into(),
                            format!("{hevc_crf}"),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            format!("{hevc_crf}"),
                            "-qp_p".into(),
                            format!("{hevc_crf}"),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx265".into(),
                            "-crf".into(),
                            format!("{hevc_crf}"),
                            "-preset".into(),
                            speed.into(),
                        ]);
                    }
                }
                if matches!(output_ext, "mp4" | "mov" | "m4v") {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            ExportPreset::Vp9 => {
                args.extend([
                    "-c:v".into(),
                    "libvpx-vp9".into(),
                    "-pix_fmt".into(),
                    options.vp9_bit_depth.pixel_format().into(),
                    "-profile:v".into(),
                    options.vp9_bit_depth.profile().into(),
                    "-crf".into(),
                    format!("{}", options.quality.av1_crf()),
                    "-b:v".into(),
                    "0".into(),
                    "-row-mt".into(),
                    "1".into(),
                ]);
                for a in options.vp9_speed.ffmpeg_args() {
                    args.push((*a).into());
                }
            }
            ExportPreset::ProRes => {
                if hw == HardwareAccel::VideoToolbox {
                    args.extend([
                        "-c:v".into(),
                        "prores_videotoolbox".into(),
                        "-profile:v".into(),
                        options.prores_profile.ks_profile_index().into(),
                        "-allow_sw".into(),
                        "1".into(),
                        "-pix_fmt".into(),
                        options.prores_profile.videotoolbox_pixel_format().into(),
                    ]);
                } else {
                    args.extend([
                        "-c:v".into(),
                        "prores_ks".into(),
                        "-profile:v".into(),
                        options.prores_profile.ks_profile_index().into(),
                        "-pix_fmt".into(),
                        options.prores_profile.pixel_format().into(),
                    ]);
                }
            }
            ExportPreset::DnxHr => {
                args.extend([
                    "-c:v".into(),
                    "dnxhd".into(),
                    "-profile:v".into(),
                    options.dnxhr_profile.ffmpeg_profile().into(),
                    "-pix_fmt".into(),
                    options.dnxhr_profile.pixel_format().into(),
                ]);
            }
            ExportPreset::CineForm => {
                args.extend([
                    "-c:v".into(),
                    "cfhd".into(),
                    "-quality".into(),
                    options.cineform_quality.ffmpeg_name().into(),
                    "-pix_fmt".into(),
                    options.cineform_profile.pixel_format().into(),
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
                ]);
            }
            ExportPreset::XdcamHd422 => {
                args.extend([
                    "-c:v".into(),
                    "mpeg2video".into(),
                    "-pix_fmt".into(),
                    "yuv422p".into(),
                    "-b:v".into(),
                    "50M".into(),
                    "-maxrate".into(),
                    "50M".into(),
                    "-bufsize".into(),
                    "17825792".into(),
                ]);
            }
            ExportPreset::Av1 => match hw {
                HardwareAccel::Nvenc => {
                    args.extend([
                        "-c:v".into(),
                        "av1_nvenc".into(),
                        "-rc".into(),
                        "vbr".into(),
                        "-cq".into(),
                        format!("{}", options.quality.av1_crf()),
                        "-b:v".into(),
                        "0".into(),
                        "-preset".into(),
                        options.speed.nvenc_preset().into(),
                    ]);
                }
                HardwareAccel::Vaapi => {
                    args.extend([
                        "-c:v".into(),
                        "av1_vaapi".into(),
                        "-qp".into(),
                        format!("{}", options.quality.av1_crf()),
                    ]);
                }
                HardwareAccel::Qsv => {
                    args.extend([
                        "-c:v".into(),
                        "av1_qsv".into(),
                        "-global_quality".into(),
                        format!("{}", options.quality.av1_crf()),
                        "-preset".into(),
                        options.speed.qsv_preset().into(),
                    ]);
                }
                HardwareAccel::Amf => {
                    args.extend([
                        "-c:v".into(),
                        "av1_amf".into(),
                        "-rc".into(),
                        "cqp".into(),
                        "-qp_i".into(),
                        format!("{}", options.quality.av1_crf()),
                        "-qp_p".into(),
                        format!("{}", options.quality.av1_crf()),
                        "-quality".into(),
                        options.speed.amf_quality().into(),
                    ]);
                }
                HardwareAccel::Software | HardwareAccel::VideoToolbox => {
                    args.extend([
                        "-c:v".into(),
                        "libsvtav1".into(),
                        "-crf".into(),
                        format!("{}", options.quality.av1_crf()),
                        "-preset".into(),
                        format!("{}", options.speed.svtav1_preset()),
                    ]);
                }
            },
            ExportPreset::TvAvcIntra => {
                let cls = options.avc_intra_class;
                let is_class_50 = cls == crate::preset::AvcIntraClass::Class50;
                let pix_fmt = if is_class_50 {
                    "yuv420p10le"
                } else {
                    "yuv422p10le"
                };
                let profile = if is_class_50 { "high10" } else { "high422" };
                args.extend([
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
                    "-pix_fmt".into(),
                    pix_fmt.into(),
                ]);
            }
            _ => {
                // Default to H.264
                match hw {
                    HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "h264_videotoolbox".into(),
                            "-q:v".into(),
                            options.quality.videotoolbox_qv().to_string(),
                        ]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "h264_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            format!("{crf}"),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "h264_vaapi".into(),
                            "-qp".into(),
                            format!("{crf}"),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "h264_qsv".into(),
                            "-global_quality".into(),
                            format!("{crf}"),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "h264_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            format!("{crf}"),
                            "-qp_p".into(),
                            format!("{crf}"),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx264".into(),
                            "-crf".into(),
                            format!("{crf}"),
                            "-preset".into(),
                            speed.into(),
                        ]);
                    }
                }
                if hw == HardwareAccel::Qsv {
                    args.extend(["-pix_fmt".into(), "nv12".into()]);
                } else if hw != HardwareAccel::Vaapi {
                    args.extend(["-pix_fmt".into(), "yuv420p".into()]);
                }
            }
        }
    }

    fn effective_fps_expr(&self, fallback_fps: u32) -> String {
        if let Some(src_fps) = self
            .clips
            .iter()
            .find_map(|c| c.fps.filter(|f| f.is_finite() && *f > 0.0))
        {
            if (src_fps - 24000.0 / 1001.0).abs() < 0.02 && fallback_fps == 24 {
                return "24000/1001".to_string();
            }
            if (src_fps - 30000.0 / 1001.0).abs() < 0.02 && fallback_fps == 30 {
                return "30000/1001".to_string();
            }
            if (src_fps - 60000.0 / 1001.0).abs() < 0.02 && fallback_fps == 60 {
                return "60000/1001".to_string();
            }
        }
        fallback_fps.to_string()
    }

    fn append_audio_codec(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        output_ext: &str,
    ) {
        match preset {
            ExportPreset::ProRes
            | ExportPreset::DnxHr
            | ExportPreset::CineForm
            | ExportPreset::TvAvcIntra
            | ExportPreset::XdcamHd422
            | ExportPreset::LosslessFfv1 => {
                args.extend(["-c:a".into(), "pcm_s24le".into(), "-ar".into(), "48000".into()]);
            }
            ExportPreset::Av1 | ExportPreset::Vp9 => {
                if matches!(output_ext, "mkv" | "webm") {
                    args.extend([
                        "-c:a".into(),
                        "libopus".into(),
                        "-b:a".into(),
                        options.audio_bitrate.ffmpeg_value().into(),
                    ]);
                } else {
                    args.extend([
                        "-c:a".into(),
                        "aac".into(),
                        "-b:a".into(),
                        options.audio_bitrate.ffmpeg_value().into(),
                        "-ar".into(),
                        "48000".into(),
                    ]);
                }
            }
            _ => {
                args.extend([
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    options.audio_bitrate.ffmpeg_value().into(),
                    "-ar".into(),
                    "48000".into(),
                ]);
            }
        }
    }
}

/// Audio streams as the timeline's source meter shows them (Swift `SourceAudioMeterGroup`):
/// every mono stream together in one multi-mono group, placed at the first mono stream,
/// and each other stream on its own. `tracks` are 0-based audio stream indices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioMeterGroup {
    pub tracks: Vec<usize>,
}

impl AudioMeterGroup {
    pub fn id(&self) -> usize {
        self.tracks[0]
    }

    pub fn is_multi_mono(&self) -> bool {
        self.tracks.len() > 1
    }

    /// Groups streams by their channel counts (`None` when unknown).
    pub fn groups(channel_counts: &[Option<u32>]) -> Vec<Self> {
        let mono: Vec<usize> = (0..channel_counts.len())
            .filter(|&i| channel_counts[i] == Some(1))
            .collect();
        (0..channel_counts.len())
            .filter_map(|i| {
                if channel_counts[i] == Some(1) {
                    (mono.first() == Some(&i)).then(|| Self { tracks: mono.clone() })
                } else {
                    Some(Self { tracks: vec![i] })
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn audio_meter_groups_gather_mono_streams_at_the_first_one() {
        let groups = AudioMeterGroup::groups(&[Some(2), Some(1), Some(1), Some(6), Some(1), None]);
        let tracks: Vec<Vec<usize>> = groups.iter().map(|g| g.tracks.clone()).collect();
        assert_eq!(tracks, vec![vec![0], vec![1, 2, 4], vec![3], vec![5]]);
        assert!(groups[1].is_multi_mono());
        assert_eq!(groups[1].id(), 1);
        assert!(!groups[0].is_multi_mono());

        // A single mono stream is an ordinary one-track group.
        let single = AudioMeterGroup::groups(&[Some(1), Some(2)]);
        assert!(!single[0].is_multi_mono());
        assert!(AudioMeterGroup::groups(&[]).is_empty());
    }

    fn sample_clip(name: &str, dur: f64) -> MergeClip {
        MergeClip {
            id: Uuid::new_v4(),
            path: PathBuf::from(name),
            trim: TrimPlan::default(),
            source_duration: Some(dur),
            has_video: true,
            has_audio: true,
            dimensions: Some((1920, 1080)),
            video_codec: Some("h264".into()),
            pixel_format: Some("yuv420p".into()),
            fps: Some(25.0),
            audio_codec: Some("aac".into()),
            audio_sample_rate: Some(48000),
            audio_channels: Some(2),
            start_timecode: None,
            pixel_aspect_ratio: None,
        }
    }

    #[test]
    fn trim_edge_snaps_to_frames_and_keeps_a_minimum_clip() {
        let mut clip = sample_clip("a.mp4", 10.0);
        // 25 fps: 1.013 s snaps to frame 25 (1.0 s); 1.03 s to frame 26 (1.04 s).
        assert!(StitchingTimeline::trim_edge(&mut clip, true, 1.013));
        assert_eq!(clip.trim.start, Some(1.0));
        assert!(StitchingTimeline::trim_edge(&mut clip, true, 1.03));
        assert!((clip.trim.start.unwrap() - 1.04).abs() < 1e-9);
        assert!(!StitchingTimeline::trim_edge(&mut clip, true, 1.035));

        assert!(StitchingTimeline::trim_edge(&mut clip, false, 4.0));
        assert_eq!(clip.trim.end, Some(4.0));
        // The in-point can't pass the out-point: it stops 0.05 s (two frames) before it.
        StitchingTimeline::trim_edge(&mut clip, true, 9.0);
        assert!((clip.trim.start.unwrap() - 3.92).abs() < 1e-9);
        // And the out-point stops the same distance after the in-point.
        StitchingTimeline::trim_edge(&mut clip, false, 0.0);
        assert!((clip.trim.end.unwrap() - 4.0).abs() < 1e-9);

        // Dragging past either end clears that trim.
        assert!(StitchingTimeline::trim_edge(&mut clip, false, 12.0));
        assert_eq!(clip.trim.end, None);
        assert!(StitchingTimeline::trim_edge(&mut clip, true, -3.0));
        assert_eq!(clip.trim.start, None);
    }

    #[test]
    fn stream_copy_edits_resolve_to_keyframes_within_bounds() {
        let index = KeyframeIndex::from_unsorted(vec![0.0, 2.0, 4.0, 6.0, 8.0]);
        let resolve = StitchingTimeline::resolve_stream_copy_edit;
        assert_eq!(resolve(4.9, 0.0, 10.0, Some(&index)), StreamCopyEdit::Keyframe(4.0));
        assert_eq!(resolve(4.9, 5.0, 10.0, Some(&index)), StreamCopyEdit::Keyframe(6.0));
        assert_eq!(resolve(4.9, 4.2, 5.8, Some(&index)), StreamCopyEdit::NoKeyframe);
        assert_eq!(resolve(4.9, 0.0, 10.0, None), StreamCopyEdit::NeedsScan);
        let empty = KeyframeIndex::default();
        assert_eq!(resolve(4.9, 0.0, 10.0, Some(&empty)), StreamCopyEdit::FrameFallback);
        assert_eq!(resolve(4.9, 6.0, 5.0, Some(&index)), StreamCopyEdit::NeedsScan);
    }

    #[test]
    fn stream_copy_trims_snap_to_keyframes_and_fall_back_to_frames() {
        let index = KeyframeIndex::from_unsorted(vec![0.0, 2.0, 4.0, 6.0, 8.0]);
        let mut clip = sample_clip("a.mp4", 10.0);
        assert!(StitchingTimeline::trim_edge_stream_copy(&mut clip, true, 2.7, Some(&index)));
        assert_eq!(clip.trim.start, Some(2.0));
        assert!(StitchingTimeline::trim_edge_stream_copy(&mut clip, false, 7.4, Some(&index)));
        assert_eq!(clip.trim.end, Some(8.0));
        // The out-point can't land on or before the in-point's keyframe.
        assert!(StitchingTimeline::trim_edge_stream_copy(&mut clip, false, 1.0, Some(&index)));
        assert_eq!(clip.trim.end, Some(4.0));
        // Past the source ends the trim clears.
        assert!(StitchingTimeline::trim_edge_stream_copy(&mut clip, false, 11.0, Some(&index)));
        assert_eq!(clip.trim.end, None);
        assert!(StitchingTimeline::trim_edge_stream_copy(&mut clip, true, -1.0, Some(&index)));
        assert_eq!(clip.trim.start, None);
        // Not scanned yet: frame snapping, realigned once the index arrives.
        assert!(StitchingTimeline::trim_edge_stream_copy(&mut clip, true, 2.713, None));
        assert!((clip.trim.start.unwrap() - 2.72).abs() < 1e-9);
        assert!(StitchingTimeline::align_trims_to_keyframes(&mut clip, &index));
        assert_eq!(clip.trim.start, Some(2.0));
        assert!(!StitchingTimeline::align_trims_to_keyframes(&mut clip, &index));
    }

    #[test]
    fn range_boundaries_snap_to_frames_or_keyframes_inside_the_clip() {
        let index = KeyframeIndex::from_unsorted(vec![0.0, 2.0, 4.0, 6.0, 8.0]);
        let mut clip = sample_clip("a.mp4", 10.0);
        clip.trim.start = Some(1.0);
        clip.trim.end = Some(9.0);
        let snap = StitchingTimeline::snap_range_boundary;
        assert!((snap(&clip, 3.013, None, false) - 3.0).abs() < 1e-9);
        assert_eq!(snap(&clip, 0.2, None, false), 1.0);
        assert_eq!(snap(&clip, 3.1, Some(&index), true), 4.0);
        assert!((snap(&clip, 3.013, None, true) - 3.0).abs() < 1e-9);

        let clips = vec![sample_clip("a.mp4", 10.0), sample_clip("b.mp4", 10.0)];
        let seq = StitchingTimeline::snap_sequence_range_boundary(
            &clips,
            12.9,
            |_| Some(&index),
            true,
        );
        assert!((seq - 12.0).abs() < 1e-9);
    }

    #[test]
    fn kept_source_chapters_follow_trims_onto_the_merged_timeline() {
        use crate::metadata::Chapter;
        let chapter = |start: f64, end: Option<f64>, title: Option<&str>| Chapter {
            start_time: start,
            end_time: end,
            title: title.map(str::to_string),
        };
        let mut first = sample_clip("a.mp4", 10.0);
        first.trim.start = Some(2.0);
        first.trim.end = Some(8.0);
        let second = sample_clip("b.mp4", 5.0);
        let chapters = vec![
            vec![
                chapter(0.0, Some(3.0), Some("Intro")),
                chapter(3.0, Some(9.0), Some("Body")),
                chapter(9.0, None, Some("Outro")),
            ],
            vec![chapter(1.0, None, None)],
        ];
        let markers = vec![TimelineMarker::new(7.0, "Note")];
        let records = chapters_keeping_source_chapters(
            &[first, second],
            &chapters,
            &markers,
            MergeTransition::Cut,
        );
        let got: Vec<(String, f64, f64)> = records
            .iter()
            .map(|r| (r.label.clone(), r.start_secs, r.duration_secs))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Intro".to_string(), 0.0, 1.0),
                ("Body".to_string(), 1.0, 5.0),
                ("Chapter 1".to_string(), 7.0, 4.0),
                ("Note".to_string(), 7.0, 0.0),
            ]
        );
    }

    #[test]
    fn moving_a_selection_keeps_its_order_and_lands_at_the_boundary() {
        let mut clips: Vec<MergeClip> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|n| sample_clip(n, 5.0))
            .collect();
        let name = |clips: &[MergeClip]| -> String {
            clips.iter().map(|c| c.path.to_string_lossy().into_owned()).collect()
        };
        let ids: Vec<QueueItemId> = clips.iter().map(|c| c.id).collect();
        // Move b and d to the end.
        assert!(StitchingTimeline::move_selection(&mut clips, &[ids[3], ids[1]], 5));
        assert_eq!(name(&clips), "acebd");
        // Move b and d back before c (boundary 1 in "acebd").
        assert!(StitchingTimeline::move_selection(&mut clips, &[ids[1], ids[3]], 1));
        assert_eq!(name(&clips), "abdce");
        // Dropping next to itself changes nothing.
        assert!(!StitchingTimeline::move_selection(&mut clips, &[ids[1], ids[3]], 3));
        assert!(!StitchingTimeline::move_selection(&mut clips, &[], 0));
    }

    #[test]
    fn ripple_trims_snap_to_frames() {
        let mut clips = vec![sample_clip("a.mp4", 10.0)];
        StitchingTimeline::ripple_trim(&mut clips, 2.013, true).expect("trims in");
        assert_eq!(clips[0].trim.start, Some(2.0));
        StitchingTimeline::ripple_trim(&mut clips, 3.03, false).expect("trims out");
        assert!((clips[0].trim.end.unwrap() - 5.04).abs() < 1e-9);
        assert!(StitchingTimeline::ripple_trim(&mut clips, 0.0, true).is_none());
    }

    #[test]
    fn trim_edge_needs_a_duration_and_tolerates_unknown_frame_rates() {
        let mut clip = sample_clip("a.mp4", 10.0);
        clip.fps = None;
        assert!(StitchingTimeline::trim_edge(&mut clip, true, 1.013));
        assert_eq!(clip.trim.start, Some(1.013));
        StitchingTimeline::trim_edge(&mut clip, false, 0.0);
        assert!((clip.trim.end.unwrap() - 1.113).abs() < 1e-9);

        clip.source_duration = None;
        assert!(!StitchingTimeline::trim_edge(&mut clip, true, 0.5));
        assert!(!StitchingTimeline::trim_edge(&mut clip, true, f64::NAN));
    }

    fn done_group(concat: bool) -> crate::group::EncodingGroup {
        use crate::queue::{ConversionStatus, QueueItem};
        let items: Vec<QueueItem> = ["/tmp/a.mp4", "/tmp/b.mp4", "/tmp/c.mp4"]
            .into_iter()
            .map(|p| {
                let mut it = QueueItem::new(PathBuf::from(p));
                it.status = ConversionStatus::Done;
                it.output_path = Some(PathBuf::from(format!("{p}.out")));
                it
            })
            .collect();
        let mut group = crate::group::EncodingGroup::new("Group", items);
        group.concat_enabled = concat;
        group.status = ConversionStatus::Done;
        group
    }

    fn group_clips(group: &crate::group::EncodingGroup) -> Vec<MergeClip> {
        group
            .items
            .iter()
            .map(|i| MergeClip::from_metadata(i.id, i.source_path.clone(), i.trim.clone(), None))
            .collect()
    }

    #[test]
    fn stale_timeline_save_keeps_queue_changes_and_never_duplicates_ids() {
        use std::collections::HashSet;
        let mut group = done_group(false);
        // The editor loaded a, b, c and split b.
        let loaded = group_clips(&group);
        let loaded_ids = loaded_trims(&loaded);
        let mut clips = loaded.clone();
        let mut b_tail = clips[1].clone();
        b_tail.id = Uuid::new_v4();
        b_tail.trim = TrimPlan { start: Some(2.0), end: None };
        clips[1].trim = TrimPlan { start: None, end: Some(2.0) };
        clips.insert(2, b_tail);
        let added = Uuid::new_v4();
        let mut from_disk = sample_clip("/tmp/new.mp4", 4.0);
        from_disk.id = added;
        clips.push(from_disk);

        // Meanwhile the queue moved b out of the group and added d to it.
        let b = group.items.remove(1);
        let taken: HashSet<QueueItemId> = [b.id].into_iter().collect();
        let d = crate::queue::QueueItem::new(PathBuf::from("/tmp/d.mp4"));
        let d_id = d.id;
        group.items.push(d);

        let (saved, _) = reconcile_timeline_save_with_group(&group, &clips, &[], &loaded_ids, &taken);
        let ids: Vec<QueueItemId> = saved.iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![loaded[0].id, loaded[2].id, added, d_id]);

        apply_timeline_edits_to_group(&mut group, &saved, &[], "");
        let group_ids: HashSet<QueueItemId> = group.items.iter().map(|i| i.id).collect();
        assert_eq!(group_ids.len(), group.items.len());
        assert!(!group_ids.contains(&b.id), "the moved clip stays out of the group");
        assert!(group_ids.contains(&d_id), "the clip added in the queue stays in the group");

        // Nothing changed in the queue: the save is the editor's timeline as it is.
        let group = done_group(true);
        let clips = group_clips(&group);
        let ids = loaded_trims(&clips);
        let markers = vec![TimelineMarker::new(1.0, "Note")];
        let (saved, saved_markers) =
            reconcile_timeline_save_with_group(&group, &clips, &markers, &ids, &HashSet::new());
        assert_eq!(saved, clips);
        assert_eq!(saved_markers, markers);
    }

    fn loaded_trims(clips: &[MergeClip]) -> std::collections::HashMap<QueueItemId, LoadedClipTrims> {
        clips
            .iter()
            .map(|c| (c.id, LoadedClipTrims { editor: c.trim.clone(), queue: c.trim.clone() }))
            .collect()
    }

    #[test]
    fn stale_timeline_save_keeps_trims_changed_in_the_queue() {
        use std::collections::HashSet;
        let mut group = done_group(false);
        let loaded = group_clips(&group);
        // The editor trims a; meanwhile the queue trims b and c.
        let mut clips = loaded.clone();
        clips[0].trim = TrimPlan { start: Some(0.5), end: None };
        clips[2].trim = TrimPlan { start: Some(0.2), end: None };
        group.items[1].trim = TrimPlan { start: Some(1.0), end: None };
        group.items[2].trim = TrimPlan { start: None, end: Some(2.0) };

        let (saved, _) = reconcile_timeline_save_with_group(
            &group,
            &clips,
            &[],
            &loaded_trims(&loaded),
            &HashSet::new(),
        );
        let trims: Vec<TrimPlan> = saved.iter().map(|c| c.trim.clone()).collect();
        assert_eq!(
            trims,
            vec![
                TrimPlan { start: Some(0.5), end: None },
                // Only the queue changed b: its trim is kept.
                TrimPlan { start: Some(1.0), end: None },
                // Both changed c: the editor's save wins.
                TrimPlan { start: Some(0.2), end: None },
            ]
        );
    }

    #[test]
    fn stream_copy_keyframe_alignment_is_not_a_queue_trim_edit() {
        use std::collections::HashSet;
        let mut group = done_group(false);
        group.items[1].trim = TrimPlan { start: Some(1.3), end: None };
        let queue_clips = group_clips(&group);
        // Stream Copy moved b's start back to the keyframe at 1 s, in the editor only.
        let mut clips = queue_clips.clone();
        clips[1].trim = TrimPlan { start: Some(1.0), end: None };
        let mut loaded = loaded_trims(&queue_clips);
        loaded.get_mut(&clips[1].id).unwrap().editor = clips[1].trim.clone();
        // The user moved a marker and saved, without touching b.
        let (saved, _) =
            reconcile_timeline_save_with_group(&group, &clips, &[], &loaded, &HashSet::new());
        assert_eq!(saved, clips, "the aligned trim is saved, not the queue's unaligned one");
    }

    #[test]
    fn saving_timeline_edits_resets_only_changed_clips_without_a_merge() {
        use crate::queue::ConversionStatus;
        let mut group = done_group(false);
        let mut clips = group_clips(&group);
        clips[1].trim = TrimPlan { start: Some(1.0), end: None };
        clips.swap(0, 2);
        let markers = vec![TimelineMarker::new(1.0, "Note")];
        let outcome = apply_timeline_edits_to_group(&mut group, &clips, &markers, "Renamed");
        assert!(outcome.changed);
        assert_eq!(outcome.reset_item_ids, vec![clips[1].id]);
        let status = |id| group.items.iter().find(|i| i.id == id).unwrap().status;
        assert_eq!(status(clips[0].id), ConversionStatus::Done);
        assert_eq!(status(clips[1].id), ConversionStatus::Waiting);
        assert_eq!(status(clips[2].id), ConversionStatus::Done);
        assert_eq!(group.items[0].id, clips[0].id, "order follows the timeline");
        assert_eq!(group.name, "Renamed");
        assert_eq!(group.markers, markers);

        // A split adds a new clip from the same source: only the two halves reset.
        let mut group = done_group(false);
        let mut clips = group_clips(&group);
        let mut second = clips[0].clone();
        second.id = Uuid::new_v4();
        second.trim = TrimPlan { start: Some(2.0), end: None };
        clips[0].trim = TrimPlan { start: None, end: Some(2.0) };
        clips.insert(1, second.clone());
        let outcome = apply_timeline_edits_to_group(&mut group, &clips, &[], "");
        assert_eq!(outcome.reset_item_ids, vec![clips[0].id, second.id]);
        assert_eq!(group.items.len(), 4);
        assert!(group.items[1].output_path.is_none());
        assert_eq!(group.items[2].status, ConversionStatus::Done);
        assert_eq!(group.name, "Group", "a blank name keeps the group name");
    }

    #[test]
    fn saving_timeline_edits_resets_the_whole_merge() {
        use crate::queue::ConversionStatus;
        let mut group = done_group(true);
        let mut clips = group_clips(&group);
        clips.swap(1, 2);
        let outcome = apply_timeline_edits_to_group(&mut group, &clips, &[], "Group");
        assert!(outcome.changed);
        assert_eq!(outcome.reset_item_ids.len(), 3);
        assert_eq!(group.status, ConversionStatus::Waiting);
        assert!(group.items.iter().all(|i| i.status == ConversionStatus::Waiting));

        // Saving without edits leaves a finished merge alone.
        let mut group = done_group(true);
        let clips = group_clips(&group);
        let outcome = apply_timeline_edits_to_group(&mut group, &clips, &[], "Group");
        assert_eq!(outcome, GroupTimelineSave::default());
        assert_eq!(group.status, ConversionStatus::Done);
    }

    #[test]
    fn timeline_editing_locks_while_any_part_of_the_group_encodes() {
        use crate::queue::ConversionStatus;
        let mut group = done_group(false);
        assert!(!group_timeline_locked(&group));
        group.items[1].status = ConversionStatus::Converting;
        assert!(group_timeline_locked(&group));
        let mut merge = done_group(true);
        merge.status = ConversionStatus::Converting;
        assert!(group_timeline_locked(&merge));
    }

    #[test]
    fn stream_copy_compatibility_separates_ntsc_and_integer_frame_rates() {
        let mut a = sample_clip("/tmp/a.mp4", 5.0);
        let mut b = sample_clip("/tmp/b.mp4", 5.0);
        for (x, y) in [(30000.0 / 1001.0, 30.0), (24000.0 / 1001.0, 24.0), (25.0, 24.99)] {
            a.fps = Some(x);
            b.fps = Some(y);
            let compat = check_stream_copy_compatibility(&[a.clone(), b.clone()]);
            assert!(
                matches!(&compat, MergeCompatibility::Incompatible { reasons }
                    if reasons.iter().any(|r| r.contains("frame rate"))),
                "{x} vs {y} must not stream-copy: {compat:?}"
            );
            let report = analyze_conformance(&[a.clone(), b.clone()], 0);
            assert!(!report.clips[1].conforms, "{x} vs {y} must need conformance");
        }
        a.fps = Some(30000.0 / 1001.0);
        b.fps = Some(29.97);
        assert!(check_stream_copy_compatibility(&[a, b]).is_compatible());
        assert!(merge_frame_rates_match(25.0, 25.004));
        assert!(!merge_frame_rates_match(30.0, 29.97));
    }

    #[test]
    fn stream_copy_compatibility_checks_pixel_aspect_ratio() {
        let a = sample_clip("/tmp/a.mp4", 5.0);
        let mut b = sample_clip("/tmp/b.mp4", 5.0);
        // Unknown PAR counts as square.
        b.pixel_aspect_ratio = Ratio::new(1, 1);
        assert!(check_stream_copy_compatibility(&[a.clone(), b.clone()]).is_compatible());
        b.pixel_aspect_ratio = Ratio::new(4, 3);
        let compat = check_stream_copy_compatibility(&[a.clone(), b.clone()]);
        assert!(matches!(&compat, MergeCompatibility::Incompatible { reasons }
            if reasons.iter().any(|r| r.contains("pixel aspect ratio"))));
        let report = analyze_conformance(&[b.clone(), a.clone()], 0);
        assert!(!report.clips[1].conforms);
        let target = report.target.unwrap();
        assert_eq!(target.pixel_aspect_ratio, Ratio::new(4, 3));
        let cmd = build_clip_conformance_command(&a, &target, Path::new("/tmp/out.mp4"));
        assert!(cmd.args.iter().any(|arg| arg.contains("setsar=4/3")));
        assert!(merge_pixel_aspect_ratios_match(Ratio::new(4, 3).as_ref(), Ratio::new(8, 6).as_ref()));
        assert!(merge_pixel_aspect_ratios_match(None, Ratio::new(1, 1).as_ref()));
        assert!(!merge_pixel_aspect_ratios_match(None, Ratio::new(4, 3).as_ref()));
    }

    fn conformance_vf(clip: &MergeClip, target: &ConformanceTarget) -> String {
        let cmd = build_clip_conformance_command(clip, target, Path::new("/tmp/out.mp4"));
        let idx = cmd.args.iter().position(|a| a == "-vf").expect("video filter");
        cmd.args[idx + 1].clone()
    }

    #[test]
    fn conformance_keeps_display_aspect_with_anamorphic_reference() {
        // 1440x1080 with 4:3 pixels (HDV) displays as 16:9.
        let mut reference = sample_clip("/tmp/hdv.mxf", 5.0);
        reference.dimensions = Some((1440, 1080));
        reference.pixel_aspect_ratio = Ratio::new(4, 3);
        reference.video_codec = Some("mpeg2video".into());
        let square = sample_clip("/tmp/square.mp4", 5.0);
        let target = analyze_conformance(&[reference.clone(), square.clone()], 0)
            .target
            .unwrap();

        // Square pixels first, fit and pad into the 1920x1080 display size, then squeeze to
        // the stored 1440x1080 and tag 4:3, so a 16:9 clip stays 16:9.
        assert_eq!(
            conformance_vf(&square, &target),
            "scale='trunc(iw*sar/2)*2':ih,setsar=1,\
             scale=1920:1080:force_original_aspect_ratio=decrease,\
             pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black,\
             scale=1440:1080,setsar=4/3,fps=25"
        );

        // Same stored size but square pixels (4:3 display): pillarboxed, not stretched.
        let mut same_size = square.clone();
        same_size.dimensions = Some((1440, 1080));
        assert!(conformance_vf(&same_size, &target).starts_with("scale='trunc(iw*sar/2)*2':ih,setsar=1,"));

        // A clip that already has the reference geometry is only tagged.
        let mut matching = reference.clone();
        matching.video_codec = Some("h264".into());
        assert_eq!(conformance_vf(&matching, &target), "setsar=4/3,fps=25");
    }

    #[test]
    fn conformance_to_square_reference_desqueezes_anamorphic_clips() {
        let reference = sample_clip("/tmp/square.mp4", 5.0);
        let mut anamorphic = sample_clip("/tmp/hdv.mxf", 5.0);
        anamorphic.dimensions = Some((1440, 1080));
        anamorphic.pixel_aspect_ratio = Ratio::new(4, 3);
        let target = analyze_conformance(&[reference, anamorphic.clone()], 0)
            .target
            .unwrap();
        assert_eq!(
            conformance_vf(&anamorphic, &target),
            "scale='trunc(iw*sar/2)*2':ih,setsar=1,\
             scale=1920:1080:force_original_aspect_ratio=decrease,\
             pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps=25"
        );
    }

    #[test]
    fn builds_concat_manifest_with_trims() {
        let mut c1 = sample_clip("/tmp/clip's 1.mp4", 5.0);
        c1.trim = TrimPlan {
            start: Some(1.0),
            end: Some(4.0),
        };
        let c2 = sample_clip("/tmp/clip2.mp4", 3.0);
        let plan = MergePlan {
            clips: vec![c1, c2],
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 30,
            output_path: PathBuf::from("/tmp/out.mp4"),
            preset: ExportPreset::H264,
        };
        let manifest = plan.build_concat_list_content();
        assert!(manifest.contains("file '/tmp/clip'\\''s 1.mp4'"));
        assert!(manifest.contains("inpoint 1.000"));
        assert!(manifest.contains("outpoint 4.000"));
        assert!((plan.total_duration() - 6.0).abs() < 1e-6);

        // Concat in/out points are file timestamps: a clip whose container starts at 1.48 s
        // (MTS) is cut 1.48 s later in file time, so the cut matches the 0-based trim.
        let offset = plan.build_concat_list_content_with_start_times(&[1.48, 0.0]);
        assert!(offset.contains("inpoint 2.480\noutpoint 5.480\n"), "{offset}");
        assert_eq!(plan.build_concat_list_content_with_start_times(&[]), manifest);
    }

    #[test]
    fn builds_reencode_crossfade_filter_graph_and_duration() {
        let plan = MergePlan {
            clips: vec![sample_clip("a.mp4", 4.0), sample_clip("b.mp4", 3.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Crossfade10s,
            fps: 30,
            output_path: PathBuf::from("/tmp/merged.mp4"),
            preset: ExportPreset::H264,
        };
        // 4 + 3 - 1.0 overlap = 6.0s
        assert!((plan.total_duration() - 6.0).abs() < 1e-6);
        let cmd = plan
            .build_reencode_command(&PresetOptions::default())
            .expect("should build crossfade command");
        let fc_idx = cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        let fc = &cmd.args[fc_idx + 1];
        assert!(fc.contains("xfade=transition=fade:duration=1.000:offset=3.000"));
        assert!(fc.contains("acrossfade=d=1.000"));
    }

    #[test]
    fn rejects_crossfade_longer_than_clip() {
        let plan = MergePlan {
            clips: vec![sample_clip("a.mp4", 0.8), sample_clip("b.mp4", 3.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Crossfade10s,
            fps: 30,
            output_path: PathBuf::from("/tmp/merged.mp4"),
            preset: ExportPreset::H264,
        };
        assert!(matches!(
            plan.build_reencode_command(&PresetOptions::default()),
            Err(MergePlanError::CrossfadeTooLong { .. })
        ));
    }

    #[test]
    fn stream_copy_omits_faststart_for_mkv_and_checks_compatibility() {
        let c1 = sample_clip("a.mkv", 4.0);
        let mut c2 = sample_clip("b.mkv", 3.0);
        let plan = MergePlan {
            clips: vec![c1.clone(), c2.clone()],
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: PathBuf::from("/tmp/out.mkv"),
            preset: ExportPreset::H264,
        };
        assert_eq!(
            plan.check_stream_copy_compatibility(),
            MergeCompatibility::Compatible
        );
        let cmd = plan
            .build_stream_copy_command(Path::new("/tmp/concat.txt"))
            .unwrap();
        assert!(!cmd.args.contains(&"-movflags".to_string()));

        c2.dimensions = Some((1280, 720));
        c2.video_codec = Some("hevc".into());
        let compat = check_stream_copy_compatibility(&[c1, c2]);
        assert!(matches!(compat, MergeCompatibility::Incompatible { .. }));
    }

    #[test]
    fn timeline_split_ripple_trim_delete_range_and_undo_redo() {
        let mut clips = vec![sample_clip("a.mp4", 10.0), sample_clip("b.mp4", 6.0)];
        let mut history = TimelineEditHistory::new(32);

        history.push_snapshot(&clips);
        let right_id = StitchingTimeline::split_at(&mut clips, 4.0).expect("should split");
        assert_eq!(clips.len(), 3);
        assert_eq!(clips[1].id, right_id);
        assert!((clips[0].effective_duration() - 4.0).abs() < 0.05);
        assert!((clips[1].effective_duration() - 6.0).abs() < 0.05);

        history.push_snapshot(&clips);
        StitchingTimeline::ripple_trim(&mut clips, 5.0, true).expect("should trim in");
        assert!((clips[1].trim_start() - 5.0).abs() < 0.05);
        assert!((StitchingTimeline::total_duration(&clips) - 15.0).abs() < 0.05);

        history.push_snapshot(&clips);
        let third_id = clips[2].id;
        assert!(StitchingTimeline::delete_range(&mut clips, third_id, 1.0, 3.0));
        assert_eq!(clips.len(), 4);

        assert!(history.undo(&mut clips));
        assert_eq!(clips.len(), 3);
        assert!(history.undo(&mut clips));
        assert!((StitchingTimeline::total_duration(&clips) - 16.0).abs() < 0.05);
        assert!(history.redo(&mut clips));
        assert!((StitchingTimeline::total_duration(&clips) - 15.0).abs() < 0.05);

        let markers = vec![TimelineMarker::new(4.0, "Scene B")];
        let edl = StitchingTimeline::export_markers_edl(&markers, "Card1", 25.0);
        assert!(edl.contains("TITLE: Card1"));
        assert!(edl.contains("|M:Scene B"));
        let csv = StitchingTimeline::export_markers_csv(&markers, 25.0);
        assert!(csv.contains("00:00:04:00,4.000,\"Scene B\""));
    }

    #[test]
    fn conformance_flags_unprobed_clips_and_middle_crossfade_and_10bit_merge() {
        let mut probed = sample_clip("a.mp4", 10.0);
        probed.video_codec = Some("h264".into());
        probed.dimensions = Some((1920, 1080));
        probed.fps = Some(25.0);
        let unprobed = MergeClip::from_metadata(
            QueueItemId::new_v4(),
            PathBuf::from("b.mp4"),
            TrimPlan::default(),
            None,
        );
        let report = analyze_conformance(&[probed, unprobed], 0);
        assert!(!report.clips[1].conforms);

        // Middle clip shorter than 2 * xfade must be rejected
        let plan = MergePlan {
            clips: vec![
                sample_clip("a.mp4", 5.0),
                sample_clip("mid.mp4", 1.5),
                sample_clip("c.mp4", 5.0),
            ],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Crossfade10s,
            fps: 30,
            output_path: PathBuf::from("/tmp/out.mp4"),
            preset: ExportPreset::H264,
        };
        assert!(matches!(
            plan.build_reencode_command(&PresetOptions::default()),
            Err(MergePlanError::CrossfadeTooLong { .. })
        ));

        // 10-bit ProRes re-encode preserves yuv422p10le
        let prores_plan = MergePlan {
            clips: vec![sample_clip("a.mov", 5.0), sample_clip("b.mov", 5.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Cut,
            fps: 30,
            output_path: PathBuf::from("/tmp/out.mov"),
            preset: ExportPreset::ProRes,
        };
        let cmd = prores_plan
            .build_reencode_command(&PresetOptions::default())
            .unwrap();
        let fc = &cmd.args[cmd.args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(fc.contains("format=yuv422p10le"));
    }

    #[test]
    fn delete_sequence_range_handles_single_and_multi_clip_spans() {
        // Single-clip middle cut splits into two trimmed segments
        let mut single = vec![sample_clip("a.mp4", 10.0)];
        assert!(StitchingTimeline::delete_sequence_range(&mut single, 3.0, 7.0));
        assert_eq!(single.len(), 2);
        assert!((single[0].effective_duration() - 3.0).abs() < 1e-6);
        assert!((single[1].effective_duration() - 3.0).abs() < 1e-6);
        assert!((StitchingTimeline::total_duration(&single) - 6.0).abs() < 1e-6);

        // Multi-clip span trims first clip, drops middle clip completely, trims last clip
        let mut multi = vec![
            sample_clip("a.mp4", 5.0),
            sample_clip("b.mp4", 5.0),
            sample_clip("c.mp4", 5.0),
        ];
        assert!(StitchingTimeline::delete_sequence_range(&mut multi, 3.0, 12.0));
        assert_eq!(multi.len(), 2);
        assert_eq!(multi[0].file_name(), "a.mp4");
        assert!((multi[0].effective_duration() - 3.0).abs() < 1e-6);
        assert_eq!(multi[1].file_name(), "c.mp4");
        assert!((multi[1].effective_duration() - 3.0).abs() < 1e-6);
        assert!((StitchingTimeline::total_duration(&multi) - 6.0).abs() < 1e-6);
    }

    #[test]
    fn timeline_edit_history_undoes_and_redoes_markers_with_clips() {
        let mut hist = TimelineEditHistory::default();
        let mut clips = vec![sample_clip("a.mp4", 10.0)];
        let mut markers = vec![TimelineMarker::new(2.0, "Intro")];

        hist.push_snapshot_with_markers(&clips, &markers);
        markers.push(TimelineMarker::new(6.0, "Climax"));
        assert_eq!(markers.len(), 2);

        assert!(hist.undo_with_markers(&mut clips, &mut markers));
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].label, "Intro");

        assert!(hist.redo_with_markers(&mut clips, &mut markers));
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[1].label, "Climax");
    }

    #[test]
    fn conformance_and_reencode_honor_videotoolbox_and_vaapi_pixel_formats() {
        let clip = sample_clip("a.mov", 5.0);
        let prores_target = ConformanceTarget {
            reference_clip_index: 0,
            reference_file_name: "a.mov".into(),
            video_codec: "prores".into(),
            width: 1920,
            height: 1080,
            fps: 25.0,
            pixel_format: Some("yuv422p10le".into()),
            has_video: true,
            has_audio: true,
            audio_codec: Some("pcm_s24le".into()),
            audio_sample_rate: Some(48_000),
            audio_channels: Some(2),
            container_ext: "mov".into(),
            pixel_aspect_ratio: None,
        };
        let vt_cmd = build_clip_conformance_command_with_hw(
            &clip,
            &prores_target,
            Path::new("/tmp/out.mov"),
            HardwareAccel::VideoToolbox,
        );
        if cfg!(target_os = "macos") {
            assert!(vt_cmd.args.windows(2).any(|w| w == ["-c:v", "prores_videotoolbox"]));
            assert!(vt_cmd.args.windows(2).any(|w| w == ["-allow_sw", "1"]));
            assert!(vt_cmd.args.windows(2).any(|w| w == ["-pix_fmt", "p210le"]));
        }

        let vp9_plan = MergePlan {
            clips: vec![sample_clip("a.mp4", 4.0), sample_clip("b.mp4", 4.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Cut,
            fps: 30,
            output_path: PathBuf::from("/tmp/out.webm"),
            preset: ExportPreset::Vp9,
        };
        let opts = PresetOptions {
            hardware_accel: HardwareAccel::Vaapi,
            ..Default::default()
        };
        let vp9_cmd = vp9_plan.build_reencode_command(&opts).unwrap();
        let fc = &vp9_cmd.args[vp9_cmd.args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(!fc.contains("hwupload"), "VP9 merge must not inject VA-API hwupload: {fc}");
    }

    #[test]
    fn conformance_handles_qsv_nvenc_pix_fmt_audio_only_and_video_only_clips() {
        // 1. QSV / NVENC 10-bit HEVC conformance pixel format mapping
        let clip = sample_clip("a.mp4", 5.0);
        let hevc10_target = ConformanceTarget {
            reference_clip_index: 0,
            reference_file_name: "a.mp4".into(),
            video_codec: "hevc".into(),
            width: 1920,
            height: 1080,
            fps: 30.0,
            pixel_format: Some("yuv420p10le".into()),
            has_video: true,
            has_audio: true,
            audio_codec: Some("aac".into()),
            audio_sample_rate: Some(48_000),
            audio_channels: Some(2),
            container_ext: "mp4".into(),
            pixel_aspect_ratio: None,
        };
        let qsv_cmd = build_clip_conformance_command_with_hw(
            &clip,
            &hevc10_target,
            Path::new("/tmp/qsv.mp4"),
            HardwareAccel::Qsv,
        );
        if cfg!(not(target_os = "macos")) {
            assert!(qsv_cmd.args.windows(2).any(|w| w == ["-pix_fmt", "p010le"]));
        }

        // 2. Audio-only clip conformed to video+audio target synthesizes black video
        let mut audio_only = sample_clip("voice.wav", 4.0);
        audio_only.has_video = false;
        let av_cmd = build_clip_conformance_command_with_hw(
            &audio_only,
            &hevc10_target,
            Path::new("/tmp/av.mp4"),
            HardwareAccel::Software,
        );
        assert!(av_cmd.args.iter().any(|a| a.starts_with("color=c=black:s=1920x1080")));
        assert!(av_cmd.args.windows(2).any(|w| w == ["-map", "1:v:0"]));
        assert!(av_cmd.args.windows(2).any(|w| w == ["-map", "0:a:0"]));
        assert!(av_cmd.args.iter().any(|a| a == "-shortest"));

        // 3. Video-only clip conformed to audio-only target bounds synthetic silence duration
        let mut video_only = sample_clip("silent.mp4", 3.5);
        video_only.has_audio = false;
        let audio_target = ConformanceTarget {
            has_video: false,
            has_audio: true,
            ..hevc10_target
        };
        let ao_cmd = build_clip_conformance_command_with_hw(
            &video_only,
            &audio_target,
            Path::new("/tmp/ao.m4a"),
            HardwareAccel::Software,
        );
        assert!(ao_cmd.args.iter().any(|a| a.contains("anullsrc=") && a.contains(":d=3.500")));
        assert!(!ao_cmd.args.iter().any(|a| a == "-shortest"));
    }

    #[test]
    fn reencode_merge_supports_avc_intra_and_mutes_video_loop() {
        let avc_plan = MergePlan {
            clips: vec![sample_clip("a.mov", 4.0), sample_clip("b.mov", 4.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: PathBuf::from("/tmp/out.mxf"),
            preset: ExportPreset::TvAvcIntra,
        };
        let avc_cmd = avc_plan.build_reencode_command(&PresetOptions::default()).unwrap();
        assert!(avc_cmd.args.iter().any(|a| a.contains("avcintra-class=")));
        assert!(avc_cmd.args.windows(2).any(|w| w == ["-pix_fmt", "yuv422p10le"]));

        let loop_plan = MergePlan {
            clips: vec![sample_clip("a.mp4", 4.0), sample_clip("b.mp4", 4.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Cut,
            fps: 30,
            output_path: PathBuf::from("/tmp/loop.mp4"),
            preset: ExportPreset::VideoLoop,
        };
        let loop_cmd = loop_plan.build_reencode_command(&PresetOptions::default()).unwrap();
        assert!(loop_cmd.args.iter().any(|a| a == "-an"));
        assert!(!loop_cmd.args.windows(2).any(|w| w == ["-c:a", "aac"]));

        // AVC-Intra Class 50 must horizontally squeeze 1920x1080 -> 1440x1080 with setsar=4/3
        let opts_50 = PresetOptions {
            avc_intra_class: crate::preset::AvcIntraClass::Class50,
            ..Default::default()
        };
        let avc50_cmd = avc_plan.build_reencode_command(&opts_50).unwrap();
        let fc_idx = avc50_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(avc50_cmd.args[fc_idx + 1].contains("scale=1440:1080,setsar=4/3"));

        // Audio-only clips merged with VideoLoop (which mutes audio) must return NoOutputStreams
        let mut audio_only = sample_clip("a.wav", 4.0);
        audio_only.has_video = false;
        let mut audio_only_2 = sample_clip("b.wav", 4.0);
        audio_only_2.has_video = false;
        let empty_plan = MergePlan {
            clips: vec![audio_only, audio_only_2],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: PathBuf::from("/tmp/empty.mp4"),
            preset: ExportPreset::VideoLoop,
        };
        assert!(matches!(
            empty_plan.build_reencode_command(&PresetOptions::default()),
            Err(MergePlanError::NoOutputStreams)
        ));
    }
}

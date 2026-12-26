//! Per-scene quality-targeted encoding (Netflix Dynamic Optimizer / Av1an-style).
//!
//! Pure domain models, scene-cut planner, secant/interpolation CRF solver,
//! FFmpeg command builders (including HDR10 metadata and SVT-AV1 film grain),
//! and per-shot / whole-movie optimization statistics.

use crate::metadata::{format_bitrate, format_duration};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Configuration & Presets
// ---------------------------------------------------------------------------

/// Software video encoder supported for per-scene adaptive CRF encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SceneCodec {
    /// 10-bit SVT-AV1 (`libsvtav1`) — best compression ratio for movie libraries.
    #[default]
    SvtAv1,
    /// 10-bit x265 (`libx265`) — high efficiency with broad hardware decode support.
    X265,
    /// x264 (`libx264`) — maximum compatibility across legacy players.
    X264,
}

impl SceneCodec {
    pub const ALL: &'static [Self] = &[Self::SvtAv1, Self::X265, Self::X264];

    pub fn label(self) -> &'static str {
        match self {
            Self::SvtAv1 => "AV1 (SVT-AV1 10-bit)",
            Self::X265 => "H.265 (x265 10-bit)",
            Self::X264 => "H.264 (x264)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::SvtAv1 => "SVT-AV1",
            Self::X265 => "x265",
            Self::X264 => "x264",
        }
    }

    pub fn ffmpeg_encoder(self) -> &'static str {
        match self {
            Self::SvtAv1 => "libsvtav1",
            Self::X265 => "libx265",
            Self::X264 => "libx264",
        }
    }

    pub fn crf_bounds(self) -> (u8, u8) {
        match self {
            Self::SvtAv1 => (1, 63),
            Self::X265 | Self::X264 => (1, 51),
        }
    }

    pub fn default_reference_crf(self) -> u8 {
        match self {
            Self::SvtAv1 => 30,
            Self::X265 => 21,
            Self::X264 => 19,
        }
    }

    pub fn default_probe_preset(self) -> &'static str {
        match self {
            Self::SvtAv1 => "8",
            Self::X265 => "veryfast",
            Self::X264 => "veryfast",
        }
    }

    pub fn default_final_preset(self) -> &'static str {
        match self {
            Self::SvtAv1 => "5",
            Self::X265 => "medium",
            Self::X264 => "slow",
        }
    }

    pub fn preset_choices(self) -> &'static [&'static str] {
        match self {
            Self::SvtAv1 => &["2", "3", "4", "5", "6", "7", "8", "9", "10"],
            Self::X265 => &[
                "veryslow", "slower", "slow", "medium", "fast", "faster", "veryfast", "superfast",
            ],
            Self::X264 => &[
                "veryslow", "slower", "slow", "medium", "fast", "faster", "veryfast", "superfast",
            ],
        }
    }

    /// Approximate quality points gained per 1 CRF decrease (used for Probe 2 slope seeding).
    pub fn approx_vmaf_per_crf(self) -> f64 {
        match self {
            Self::SvtAv1 => 0.45,
            Self::X265 => 0.75,
            Self::X264 => 0.80,
        }
    }

    pub fn approx_ssim2_per_crf(self) -> f64 {
        match self {
            Self::SvtAv1 => 1.15,
            Self::X265 => 1.80,
            Self::X264 => 1.90,
        }
    }

    /// Rough per-worker RAM footprint estimate (bytes) at 1080p for RAM-bounded concurrency.
    pub fn approx_worker_bytes_1080p(self) -> u64 {
        match self {
            Self::SvtAv1 => 1_400 * 1024 * 1024,
            Self::X265 => 950 * 1024 * 1024,
            Self::X264 => 600 * 1024 * 1024,
        }
    }

    pub fn pixel_format(self, source_bit_depth: Option<u32>) -> &'static str {
        match self {
            Self::SvtAv1 | Self::X265 => "yuv420p10le",
            Self::X264 => {
                if source_bit_depth.unwrap_or(8) > 8 {
                    "yuv420p10le"
                } else {
                    "yuv420p"
                }
            }
        }
    }
}

/// Output container for per-scene adaptive encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SceneContainer {
    /// Matroska (`.mkv`) — preserves PGS/ASS/SRT subtitles, chapters, and attachments cleanly.
    #[default]
    Mkv,
    /// MP4 (`.mp4`) — broad playback compatibility (faststart).
    Mp4,
}

impl SceneContainer {
    pub const ALL: &'static [Self] = &[Self::Mkv, Self::Mp4];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::Mp4 => "mp4",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mkv => "MKV (Matroska)",
            Self::Mp4 => "MP4 (Faststart)",
        }
    }
}

/// Perceptual quality metric target evaluated per scene.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum QualityMetricTarget {
    /// Target Netflix VMAF score (0..100, e.g. 94.0).
    Vmaf { target: f64 },
    /// Target SSIMULACRA2 score (0..100, e.g. 74.0).
    Ssimulacra2 { target: f64 },
    /// Both VMAF and SSIMULACRA2 must satisfy their respective floors.
    Dual {
        vmaf_target: f64,
        ssimulacra2_target: f64,
    },
}

impl Default for QualityMetricTarget {
    fn default() -> Self {
        Self::Vmaf { target: 94.0 }
    }
}

impl QualityMetricTarget {
    pub fn uses_vmaf(self) -> bool {
        matches!(self, Self::Vmaf { .. } | Self::Dual { .. })
    }

    pub fn uses_ssimulacra2(self) -> bool {
        matches!(self, Self::Ssimulacra2 { .. } | Self::Dual { .. })
    }

    pub fn label(self) -> String {
        match self {
            Self::Vmaf { target } => format!("VMAF ≥ {target:.1}"),
            Self::Ssimulacra2 { target } => format!("SSIMULACRA2 ≥ {target:.1}"),
            Self::Dual {
                vmaf_target,
                ssimulacra2_target,
            } => format!("VMAF ≥ {vmaf_target:.1} & SSIM2 ≥ {ssimulacra2_target:.1}"),
        }
    }

    pub fn short_metric_name(self) -> &'static str {
        match self {
            Self::Vmaf { .. } => "VMAF",
            Self::Ssimulacra2 { .. } => "SSIM2",
            Self::Dual { .. } => "VMAF+SSIM2",
        }
    }
}

/// How per-frame metric scores inside a scene are pooled into a single scene score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum QualityAggregation {
    /// 5th percentile — prevents localized quality drops inside a scene.
    #[default]
    Percentile5,
    /// Arithmetic mean across sampled frames.
    Mean,
    /// Harmonic mean (penalizes dips more than arithmetic mean).
    HarmonicMean,
    /// Strict minimum frame score in the scene.
    Min,
}

impl QualityAggregation {
    pub const ALL: &'static [Self] = &[
        Self::Percentile5,
        Self::HarmonicMean,
        Self::Mean,
        Self::Min,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Percentile5 => "5th Percentile (p5)",
            Self::HarmonicMean => "Harmonic Mean",
            Self::Mean => "Mean",
            Self::Min => "Minimum (Strict)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Percentile5 => "p5",
            Self::HarmonicMean => "hmean",
            Self::Mean => "mean",
            Self::Min => "min",
        }
    }
}

/// VMAF model selection policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VmafModelMode {
    /// Auto-select 4K model when source height >= 1440, else standard 1080p (or NEG if enabled).
    #[default]
    Auto,
    /// Standard 1080p `vmaf_v0.6.1`.
    Standard,
    /// No Enhancement Gain `vmaf_v0.6.1neg` (resists sharpening/grain score inflation).
    StandardNeg,
    /// 4K UHD `vmaf_4k_v0.6.1`.
    Uhd4k,
}

impl VmafModelMode {
    pub const ALL: &'static [Self] = &[
        Self::Auto,
        Self::Standard,
        Self::StandardNeg,
        Self::Uhd4k,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (4K / NEG)",
            Self::Standard => "Standard (1080p)",
            Self::StandardNeg => "NEG (No Enhancement Gain)",
            Self::Uhd4k => "4K UHD",
        }
    }

    /// Returns the `libvmaf` model `version=` string when explicitly requested.
    pub fn resolve_model_version(self, width: u32, height: u32, prefer_neg: bool) -> &'static str {
        match self {
            Self::Auto => {
                if height >= 1440 || width >= 2560 {
                    "vmaf_4k_v0.6.1"
                } else if prefer_neg {
                    "vmaf_v0.6.1neg"
                } else {
                    "vmaf_v0.6.1"
                }
            }
            Self::Standard => "vmaf_v0.6.1",
            Self::StandardNeg => "vmaf_v0.6.1neg",
            Self::Uhd4k => "vmaf_4k_v0.6.1",
        }
    }
}

/// Audio handling during final remux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SceneAudioPolicy {
    /// Stream-copy all audio tracks untouched (ideal for movie libraries).
    #[default]
    CopyAll,
    /// Re-encode audio to Opus 128 kbps per track.
    Opus128,
    /// Re-encode audio to AAC 192 kbps per track.
    Aac192,
    /// Strip audio tracks.
    None,
}

impl SceneAudioPolicy {
    pub const ALL: &'static [Self] = &[Self::CopyAll, Self::Opus128, Self::Aac192, Self::None];

    pub fn label(self) -> &'static str {
        match self {
            Self::CopyAll => "Copy All Tracks (Lossless)",
            Self::Opus128 => "Opus 128 kbps",
            Self::Aac192 => "AAC 192 kbps",
            Self::None => "No Audio",
        }
    }
}

/// One-click presets tailored for movie-library batch optimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SceneEncodePreset {
    Archival,
    BalancedLibrary,
    Compact,
    HevcBalanced,
    H264Compatible,
}

impl SceneEncodePreset {
    pub const ALL: &'static [Self] = &[
        Self::Archival,
        Self::BalancedLibrary,
        Self::Compact,
        Self::HevcBalanced,
        Self::H264Compatible,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Archival => "Archival (AV1)",
            Self::BalancedLibrary => "Balanced Library (AV1)",
            Self::Compact => "Compact (AV1)",
            Self::HevcBalanced => "Balanced HEVC (x265)",
            Self::H264Compatible => "Compatible H.264 (x264)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Archival => {
                "Near-transparent SVT-AV1 10-bit targeting VMAF ≥ 96 (p5), CRF 14–38."
            }
            Self::BalancedLibrary => {
                "Sweet spot for movie libraries: SVT-AV1 10-bit targeting VMAF ≥ 94 (p5), CRF 18–44."
            }
            Self::Compact => {
                "Maximum space savings with SVT-AV1 10-bit targeting VMAF ≥ 90 (p5), CRF 22–50."
            }
            Self::HevcBalanced => {
                "10-bit x265 for broad hardware playback targeting VMAF ≥ 94 (p5), CRF 16–30."
            }
            Self::H264Compatible => {
                "Universal x264 playback targeting VMAF ≥ 94 (p5), CRF 15–28."
            }
        }
    }
}

/// Complete configuration for a per-scene adaptive encoding run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneEncodeConfig {
    pub codec: SceneCodec,
    pub container: SceneContainer,
    pub metric: QualityMetricTarget,
    pub aggregation: QualityAggregation,
    /// Lower CRF guardrail (higher quality / larger file).
    pub crf_min: u8,
    /// Upper CRF guardrail (lower quality / smaller file).
    pub crf_max: u8,
    /// Constant-CRF baseline used for Probe 1 and measured A/B savings statistics.
    pub reference_crf: u8,
    /// Faster encoder preset used during quality search probes.
    pub probe_preset: String,
    /// Final quality encoder preset used once optimal CRF is found.
    pub final_preset: String,
    /// Optional CRF offset applied when moving from `probe_preset` to `final_preset`.
    pub probe_crf_offset: i8,
    /// Maximum probes per scene (default 4, clamped 1..=8).
    pub max_probes: u8,
    /// Acceptable overshoot above target score before stopping search early.
    pub score_tolerance: f64,
    /// Frame subsample stride during VMAF probing (e.g. 3 = every 3rd frame).
    pub frame_subsample: u32,
    /// Maximum frames per scene scored by SSIMULACRA2 during probing.
    pub ssimulacra2_probe_frames: usize,
    /// FFmpeg `scdet` scene cut detection threshold (1..100, default 12.0).
    pub scene_threshold: f64,
    /// Minimum scene duration in seconds (shorter shots are merged with neighbors).
    pub min_scene_secs: f64,
    /// Maximum scene duration in seconds (longer takes are subdivided for parallelism).
    pub max_scene_secs: f64,
    /// Concurrent scene workers (0 = auto based on CPU cores and available RAM).
    pub max_workers: usize,
    pub audio_policy: SceneAudioPolicy,
    pub copy_subtitles: bool,
    pub copy_chapters: bool,
    pub vmaf_model: VmafModelMode,
    /// Prefer NEG (`vmaf_v0.6.1neg`) in Auto mode for 1080p content.
    pub vmaf_neg: bool,
    /// SVT-AV1 synthetic film grain level (0 = off, 1..=50). Applied on final encode only
    /// so pixel-aligned probes are not penalized by non-aligned synthetic grain.
    pub film_grain: u8,
    /// SVT-AV1 `film-grain-denoise` flag (false keeps original texture/grain during synthesis).
    pub film_grain_denoise: bool,
    /// Inject identical HDR10 color & mastering display metadata across every chunk.
    pub preserve_hdr10: bool,
    /// Output filename suffix (e.g. `"_scene_opt"`).
    pub output_suffix: String,
    /// Enable SHA-256 per-scene checkpoint recovery for pause/resume & crash recovery.
    pub enable_resume: bool,
}

impl Default for SceneEncodeConfig {
    fn default() -> Self {
        Self::from_preset(SceneEncodePreset::BalancedLibrary)
    }
}

impl SceneEncodeConfig {
    pub fn from_preset(preset: SceneEncodePreset) -> Self {
        match preset {
            SceneEncodePreset::Archival => Self {
                codec: SceneCodec::SvtAv1,
                container: SceneContainer::Mkv,
                metric: QualityMetricTarget::Vmaf { target: 96.0 },
                aggregation: QualityAggregation::Percentile5,
                crf_min: 14,
                crf_max: 38,
                reference_crf: 26,
                probe_preset: "8".into(),
                final_preset: "4".into(),
                probe_crf_offset: 0,
                max_probes: 4,
                score_tolerance: 0.35,
                frame_subsample: 3,
                ssimulacra2_probe_frames: 12,
                scene_threshold: 12.0,
                min_scene_secs: 2.0,
                max_scene_secs: 15.0,
                max_workers: 0,
                audio_policy: SceneAudioPolicy::CopyAll,
                copy_subtitles: true,
                copy_chapters: true,
                vmaf_model: VmafModelMode::Auto,
                vmaf_neg: true,
                film_grain: 0,
                film_grain_denoise: false,
                preserve_hdr10: true,
                output_suffix: "_scene_archival".into(),
                enable_resume: true,
            },
            SceneEncodePreset::BalancedLibrary => Self {
                codec: SceneCodec::SvtAv1,
                container: SceneContainer::Mkv,
                metric: QualityMetricTarget::Vmaf { target: 94.0 },
                aggregation: QualityAggregation::Percentile5,
                crf_min: 18,
                crf_max: 44,
                reference_crf: 30,
                probe_preset: "8".into(),
                final_preset: "5".into(),
                probe_crf_offset: 0,
                max_probes: 4,
                score_tolerance: 0.4,
                frame_subsample: 3,
                ssimulacra2_probe_frames: 10,
                scene_threshold: 12.0,
                min_scene_secs: 2.0,
                max_scene_secs: 15.0,
                max_workers: 0,
                audio_policy: SceneAudioPolicy::CopyAll,
                copy_subtitles: true,
                copy_chapters: true,
                vmaf_model: VmafModelMode::Auto,
                vmaf_neg: true,
                film_grain: 0,
                film_grain_denoise: false,
                preserve_hdr10: true,
                output_suffix: "_scene_opt".into(),
                enable_resume: true,
            },
            SceneEncodePreset::Compact => Self {
                codec: SceneCodec::SvtAv1,
                container: SceneContainer::Mkv,
                metric: QualityMetricTarget::Vmaf { target: 90.0 },
                aggregation: QualityAggregation::Percentile5,
                crf_min: 22,
                crf_max: 50,
                reference_crf: 35,
                probe_preset: "9".into(),
                final_preset: "6".into(),
                probe_crf_offset: 0,
                max_probes: 4,
                score_tolerance: 0.5,
                frame_subsample: 4,
                ssimulacra2_probe_frames: 8,
                scene_threshold: 12.0,
                min_scene_secs: 2.0,
                max_scene_secs: 15.0,
                max_workers: 0,
                audio_policy: SceneAudioPolicy::CopyAll,
                copy_subtitles: true,
                copy_chapters: true,
                vmaf_model: VmafModelMode::Auto,
                vmaf_neg: false,
                film_grain: 0,
                film_grain_denoise: false,
                preserve_hdr10: true,
                output_suffix: "_scene_compact".into(),
                enable_resume: true,
            },
            SceneEncodePreset::HevcBalanced => Self {
                codec: SceneCodec::X265,
                container: SceneContainer::Mkv,
                metric: QualityMetricTarget::Vmaf { target: 94.0 },
                aggregation: QualityAggregation::Percentile5,
                crf_min: 16,
                crf_max: 30,
                reference_crf: 21,
                probe_preset: "veryfast".into(),
                final_preset: "medium".into(),
                probe_crf_offset: 0,
                max_probes: 4,
                score_tolerance: 0.4,
                frame_subsample: 3,
                ssimulacra2_probe_frames: 10,
                scene_threshold: 12.0,
                min_scene_secs: 2.0,
                max_scene_secs: 15.0,
                max_workers: 0,
                audio_policy: SceneAudioPolicy::CopyAll,
                copy_subtitles: true,
                copy_chapters: true,
                vmaf_model: VmafModelMode::Auto,
                vmaf_neg: true,
                film_grain: 0,
                film_grain_denoise: false,
                preserve_hdr10: true,
                output_suffix: "_scene_hevc".into(),
                enable_resume: true,
            },
            SceneEncodePreset::H264Compatible => Self {
                codec: SceneCodec::X264,
                container: SceneContainer::Mp4,
                metric: QualityMetricTarget::Vmaf { target: 94.0 },
                aggregation: QualityAggregation::Percentile5,
                crf_min: 15,
                crf_max: 28,
                reference_crf: 19,
                probe_preset: "veryfast".into(),
                final_preset: "slow".into(),
                probe_crf_offset: 0,
                max_probes: 4,
                score_tolerance: 0.4,
                frame_subsample: 3,
                ssimulacra2_probe_frames: 10,
                scene_threshold: 12.0,
                min_scene_secs: 2.0,
                max_scene_secs: 15.0,
                max_workers: 0,
                audio_policy: SceneAudioPolicy::CopyAll,
                copy_subtitles: true,
                copy_chapters: true,
                vmaf_model: VmafModelMode::Auto,
                vmaf_neg: true,
                film_grain: 0,
                film_grain_denoise: false,
                preserve_hdr10: true,
                output_suffix: "_scene_h264".into(),
                enable_resume: true,
            },
        }
    }

    /// Returns a sanitized copy with all fields clamped into valid codec/algorithm bounds.
    pub fn sanitized(&self) -> Self {
        let mut cfg = self.clone();
        let (lo, hi) = cfg.codec.crf_bounds();
        cfg.crf_min = cfg.crf_min.clamp(lo, hi);
        cfg.crf_max = cfg.crf_max.clamp(cfg.crf_min, hi);
        cfg.reference_crf = cfg.reference_crf.clamp(cfg.crf_min, cfg.crf_max);
        cfg.max_probes = cfg.max_probes.clamp(1, 8);
        cfg.score_tolerance = cfg.score_tolerance.clamp(0.05, 5.0);
        cfg.frame_subsample = cfg.frame_subsample.clamp(1, 12);
        cfg.ssimulacra2_probe_frames = cfg.ssimulacra2_probe_frames.clamp(2, 60);
        cfg.scene_threshold = cfg.scene_threshold.clamp(2.0, 80.0);
        cfg.min_scene_secs = cfg.min_scene_secs.clamp(0.5, 30.0);
        cfg.max_scene_secs = cfg.max_scene_secs.clamp(cfg.min_scene_secs + 0.5, 120.0);
        cfg.film_grain = cfg.film_grain.min(50);
        cfg.probe_crf_offset = cfg.probe_crf_offset.clamp(-6, 6);
        if cfg.probe_preset.trim().is_empty() {
            cfg.probe_preset = cfg.codec.default_probe_preset().into();
        }
        if cfg.final_preset.trim().is_empty() {
            cfg.final_preset = cfg.codec.default_final_preset().into();
        }
        match &mut cfg.metric {
            QualityMetricTarget::Vmaf { target } => *target = target.clamp(50.0, 99.5),
            QualityMetricTarget::Ssimulacra2 { target } => *target = target.clamp(20.0, 95.0),
            QualityMetricTarget::Dual {
                vmaf_target,
                ssimulacra2_target,
            } => {
                *vmaf_target = vmaf_target.clamp(50.0, 99.5);
                *ssimulacra2_target = ssimulacra2_target.clamp(20.0, 95.0);
            }
        }
        cfg
    }

    /// Resolves the output path for a given input movie file.
    pub fn resolve_output_path(&self, input: &Path, output_dir: Option<&Path>) -> PathBuf {
        let dir = output_dir
            .map(PathBuf::from)
            .or_else(|| input.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("output");
        let suffix = if self.output_suffix.trim().is_empty() {
            "_scene_opt"
        } else {
            self.output_suffix.trim()
        };
        dir.join(format!("{stem}{suffix}.{}", self.container.extension()))
    }
}

/// Computes RAM- and CPU-bounded scene worker count.
pub fn recommended_scene_workers(
    config: &SceneEncodeConfig,
    width: u32,
    height: u32,
    cpu_cores: usize,
    available_ram_bytes: u64,
) -> usize {
    let cores = cpu_cores.max(1);
    // Reserve ~2–3 threads per encoder instance for good intra-frame efficiency.
    let threads_per_worker = match config.codec {
        SceneCodec::SvtAv1 => 3,
        SceneCodec::X265 => 3,
        SceneCodec::X264 => 2,
    };
    let cpu_cap = (cores / threads_per_worker).clamp(1, 12);

    let pixels = (width as u64).saturating_mul(height as u64).max(1);
    let scale_1080p = (pixels as f64 / (1920.0 * 1080.0)).clamp(0.4, 4.5);
    let per_worker = (config.codec.approx_worker_bytes_1080p() as f64 * scale_1080p) as u64;
    // Keep at least 25% headroom so OS and UI stay responsive.
    let usable_ram = (available_ram_bytes as f64 * 0.75) as u64;
    let ram_cap = (usable_ram / per_worker.max(1)).clamp(1, 12) as usize;

    let auto = cpu_cap.min(ram_cap).max(1);
    if config.max_workers > 0 {
        config.max_workers.clamp(1, ram_cap.max(1))
    } else {
        auto
    }
}

// ---------------------------------------------------------------------------
// HDR10 / Color Metadata & Source Geometry
// ---------------------------------------------------------------------------

/// Color signaling & HDR10 static metadata preserved identically across all chunks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HdrColorParams {
    pub color_primaries: Option<String>,
    pub color_trc: Option<String>,
    pub colorspace: Option<String>,
    pub color_range: Option<String>,
    /// Normalized `G(x,y)B(x,y)R(x,y)WP(x,y)L(max,min)` mastering display string.
    pub master_display: Option<String>,
    /// Normalized `max_cll,max_fall` string (e.g. `"1000,400"`).
    pub max_cll: Option<String>,
}

impl HdrColorParams {
    pub fn is_hdr10(&self) -> bool {
        self.color_trc
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("smpte2084"))
            || self.master_display.is_some()
            || self.max_cll.is_some()
    }

    pub fn is_hlg(&self) -> bool {
        self.color_trc
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("arib-std-b67"))
    }

    /// FFmpeg container/stream-level color flags shared by all chunks.
    pub fn ffmpeg_color_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(p) = &self.color_primaries
            && !p.is_empty()
            && p != "unknown"
        {
            args.push("-color_primaries".into());
            args.push(p.clone());
        }
        if let Some(t) = &self.color_trc
            && !t.is_empty()
            && t != "unknown"
        {
            args.push("-color_trc".into());
            args.push(t.clone());
        }
        if let Some(s) = &self.colorspace
            && !s.is_empty()
            && s != "unknown"
        {
            args.push("-colorspace".into());
            args.push(s.clone());
        }
        if let Some(r) = &self.color_range
            && !r.is_empty()
            && r != "unknown"
        {
            args.push("-color_range".into());
            args.push(r.clone());
        }
        args
    }

    /// Formats `master-display` and `content-light` entries for `-svtav1-params`.
    pub fn svtav1_hdr_params(&self) -> Vec<String> {
        let mut params = Vec::new();
        if self.is_hdr10() || self.is_hlg() {
            params.push("enable-hdr=1".into());
        }
        if let Some(md) = &self.master_display
            && !md.is_empty()
        {
            params.push(format!("mastering-display={md}"));
        }
        if let Some(cll) = &self.max_cll
            && !cll.is_empty()
        {
            params.push(format!("content-light={cll}"));
        }
        params
    }

    /// Formats HDR10 entries for `-x265-params`.
    pub fn x265_hdr_params(&self) -> Vec<String> {
        let mut params = Vec::new();
        if self.is_hdr10() {
            params.push("hdr10=1".into());
            params.push("hdr10-opt=1".into());
            params.push("repeat-headers=1".into());
        }
        if let Some(md) = &self.master_display
            && !md.is_empty()
        {
            params.push(format!("master-display={md}"));
        }
        if let Some(cll) = &self.max_cll
            && !cll.is_empty()
        {
            params.push(format!("max-cll={cll}"));
        }
        params
    }
}

/// Probed geometry and metadata for a movie entering per-scene optimization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSourceInfo {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub duration_secs: f64,
    /// Video stream start PTS in seconds (usually `0.0`, non-zero on some TS/MXF/BD rips).
    pub start_time_secs: f64,
    pub total_frames: Option<u64>,
    pub bit_depth: Option<u32>,
    pub pix_fmt: Option<String>,
    pub source_bytes: u64,
    pub hdr: HdrColorParams,
    pub has_audio: bool,
    pub has_subtitles: bool,
}

impl SceneSourceInfo {
    pub fn fps(&self) -> f64 {
        if self.fps_den == 0 || self.fps_num == 0 {
            24.0
        } else {
            self.fps_num as f64 / self.fps_den as f64
        }
    }

    pub fn estimated_frames(&self) -> u64 {
        self.total_frames
            .filter(|&f| f > 0)
            .unwrap_or_else(|| (self.duration_secs.max(0.0) * self.fps()).round() as u64)
            .max(1)
    }
}

// ---------------------------------------------------------------------------
// Scene Cut Planning
// ---------------------------------------------------------------------------

/// A planned shot/scene segment bounded by half-open PTS `[start_secs, end_secs)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSegment {
    pub index: usize,
    pub start_secs: f64,
    pub end_secs: f64,
    pub start_frame: u64,
    pub end_frame: u64,
    /// True on the last scene so extraction does not clip any trailing frames.
    pub is_last: bool,
    /// `scdet` scene cut score that began this shot (if initiated by a detected cut).
    pub cut_score: Option<f64>,
}

impl SceneSegment {
    pub fn duration_secs(&self) -> f64 {
        (self.end_secs - self.start_secs).max(0.0)
    }

    pub fn frame_count(&self) -> u64 {
        self.end_frame.saturating_sub(self.start_frame).max(1)
    }
}

/// Converts raw scene cut timestamps `(time_secs, optional_score)` into bounded,
/// contiguous, non-overlapping [`SceneSegment`]s respecting `min_scene_secs` and `max_scene_secs`.
pub fn plan_scenes_from_cuts(
    raw_cuts: &[(f64, Option<f64>)],
    start_time_secs: f64,
    duration_secs: f64,
    fps: f64,
    min_scene_secs: f64,
    max_scene_secs: f64,
) -> Vec<SceneSegment> {
    let origin = if start_time_secs.is_finite() {
        start_time_secs
    } else {
        0.0
    };
    let dur = if duration_secs.is_finite() && duration_secs > 0.05 {
        duration_secs
    } else {
        1.0
    };
    let end_origin = origin + dur;
    let fps = if fps.is_finite() && fps > 0.1 {
        fps
    } else {
        24.0
    };
    let min_dur = min_scene_secs.clamp(0.5, 30.0);
    let max_dur = max_scene_secs.clamp(min_dur + 0.5, 120.0);

    // 1. Collect sorted, strictly interior cuts.
    let mut interior: Vec<(f64, Option<f64>)> = raw_cuts
        .iter()
        .copied()
        .filter(|(t, _)| t.is_finite() && *t > origin + 0.05 && *t < end_origin - 0.05)
        .collect();
    interior.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 2. Build raw intervals and greedily filter out cuts that would create sub-min_dur shots.
    let mut boundaries: Vec<(f64, Option<f64>)> = vec![(origin, None)];
    for (t, score) in interior {
        let last_t = boundaries.last().unwrap().0;
        if t - last_t >= min_dur {
            boundaries.push((t, score));
        }
    }

    // If the final tail is shorter than min_dur and we have more than 1 scene, merge it into the previous scene.
    while boundaries.len() > 1 && (end_origin - boundaries.last().unwrap().0) < min_dur {
        boundaries.pop();
    }

    // 3. Subdivide any overly long scene (> max_dur) into balanced sub-segments.
    let mut final_segments: Vec<SceneSegment> = Vec::new();
    for i in 0..boundaries.len() {
        let seg_start = boundaries[i].0;
        let seg_score = boundaries[i].1;
        let seg_end = if i + 1 < boundaries.len() {
            boundaries[i + 1].0
        } else {
            end_origin
        };
        let span = (seg_end - seg_start).max(0.0);
        if span <= 0.0 {
            continue;
        }
        let pieces = if span > max_dur {
            (span / max_dur).ceil() as usize
        } else {
            1
        };
        let piece_dur = span / pieces as f64;
        for p in 0..pieces {
            let s = seg_start + p as f64 * piece_dur;
            let e = if p + 1 == pieces {
                seg_end
            } else {
                seg_start + (p + 1) as f64 * piece_dur
            };
            let start_frame = ((s - origin).max(0.0) * fps).round() as u64;
            let end_frame = ((e - origin).max(0.0) * fps)
                .round()
                .max((start_frame + 1) as f64) as u64;
            let idx = final_segments.len();
            final_segments.push(SceneSegment {
                index: idx,
                start_secs: s,
                end_secs: e,
                start_frame,
                end_frame,
                is_last: false,
                cut_score: if p == 0 { seg_score } else { None },
            });
        }
    }

    if final_segments.is_empty() {
        let total_frames = (dur * fps).round().max(1.0) as u64;
        final_segments.push(SceneSegment {
            index: 0,
            start_secs: origin,
            end_secs: end_origin,
            start_frame: 0,
            end_frame: total_frames,
            is_last: true,
            cut_score: None,
        });
    } else if let Some(last) = final_segments.last_mut() {
        last.is_last = true;
    }

    final_segments
}

// ---------------------------------------------------------------------------
// Quality Score Aggregation
// ---------------------------------------------------------------------------

/// Computes a percentile (0.0..=1.0) from a slice of finite scores using linear interpolation.
pub fn score_percentile(scores: &[f64], q: f64) -> Option<f64> {
    let mut vals: Vec<f64> = scores.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let q = q.clamp(0.0, 1.0);
    let pos = q * (vals.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        Some(vals[lo])
    } else {
        let frac = pos - lo as f64;
        Some(vals[lo] * (1.0 - frac) + vals[hi] * frac)
    }
}

/// Computes harmonic mean of positive scores (matches VMAF harmonic pooling).
pub fn score_harmonic_mean(scores: &[f64]) -> Option<f64> {
    let mut inv_sum = 0.0f64;
    let mut count = 0usize;
    for &v in scores {
        if v.is_finite() {
            // Clamp tiny/negative scores slightly above 0 (SSIMULACRA2 can dip below 0 on extreme distortion).
            let safe = v.max(0.01);
            inv_sum += 1.0 / safe;
            count += 1;
        }
    }
    if count == 0 || inv_sum <= 0.0 {
        None
    } else {
        Some(count as f64 / inv_sum)
    }
}

/// Aggregates per-frame metric samples according to the configured pooling mode.
pub fn aggregate_frame_scores(scores: &[f64], agg: QualityAggregation) -> Option<f64> {
    let vals: Vec<f64> = scores.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return None;
    }
    match agg {
        QualityAggregation::Mean => Some(vals.iter().sum::<f64>() / vals.len() as f64),
        QualityAggregation::Percentile5 => score_percentile(&vals, 0.05),
        QualityAggregation::HarmonicMean => score_harmonic_mean(&vals),
        QualityAggregation::Min => vals.into_iter().reduce(f64::min),
    }
}

// ---------------------------------------------------------------------------
// Per-Scene Adaptive CRF Solver (Secant / Interpolation + Binary Fallback)
// ---------------------------------------------------------------------------

/// One probe evaluation for a single scene at a specific CRF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneProbePoint {
    pub crf: u8,
    pub vmaf_mean: Option<f64>,
    pub vmaf_p5: Option<f64>,
    pub vmaf_min: Option<f64>,
    pub vmaf_harmonic: Option<f64>,
    pub ssim2_mean: Option<f64>,
    pub ssim2_p5: Option<f64>,
    pub ssim2_min: Option<f64>,
    pub encoded_bytes: u64,
    pub bitrate_bps: u64,
    pub probe_secs: f64,
}

impl SceneProbePoint {
    pub fn pooled_vmaf(&self, agg: QualityAggregation) -> Option<f64> {
        match agg {
            QualityAggregation::Percentile5 => self.vmaf_p5.or(self.vmaf_mean),
            QualityAggregation::Mean => self.vmaf_mean,
            QualityAggregation::HarmonicMean => self.vmaf_harmonic.or(self.vmaf_mean),
            QualityAggregation::Min => self.vmaf_min.or(self.vmaf_p5).or(self.vmaf_mean),
        }
    }

    pub fn pooled_ssim2(&self, agg: QualityAggregation) -> Option<f64> {
        match agg {
            QualityAggregation::Percentile5 => self.ssim2_p5.or(self.ssim2_mean),
            QualityAggregation::Mean => self.ssim2_mean,
            QualityAggregation::HarmonicMean => self.ssim2_mean,
            QualityAggregation::Min => self.ssim2_min.or(self.ssim2_p5).or(self.ssim2_mean),
        }
    }

    /// Returns signed margin above target (`>= 0.0` means target met).
    /// For `Dual`, normalizes SSIMULACRA2 (~2× steeper than VMAF) and returns the tighter constraint.
    pub fn target_margin(
        &self,
        metric: QualityMetricTarget,
        agg: QualityAggregation,
    ) -> Option<f64> {
        match metric {
            QualityMetricTarget::Vmaf { target } => self.pooled_vmaf(agg).map(|v| v - target),
            QualityMetricTarget::Ssimulacra2 { target } => {
                self.pooled_ssim2(agg).map(|s| s - target)
            }
            QualityMetricTarget::Dual {
                vmaf_target,
                ssimulacra2_target,
            } => {
                let vm = self.pooled_vmaf(agg).map(|v| v - vmaf_target);
                let sm = self
                    .pooled_ssim2(agg)
                    .map(|s| (s - ssimulacra2_target) * 0.5);
                match (vm, sm) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }
            }
        }
    }

    pub fn meets_target(&self, metric: QualityMetricTarget, agg: QualityAggregation) -> bool {
        self.target_margin(metric, agg).is_some_and(|m| m >= 0.0)
    }
}

/// Final chosen CRF from a scene's probe history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrfSelection {
    /// Optimal CRF found at the probe preset.
    pub chosen_probe_crf: u8,
    /// CRF applied to the final encode (includes `probe_crf_offset`, clamped to codec bounds).
    pub final_crf: u8,
    /// True if even `crf_min` could not meet the quality target.
    pub hit_floor: bool,
    /// True if even `crf_max` exceeded the quality target.
    pub hit_ceiling: bool,
    /// Index into `probes` of the winning probe point.
    pub best_probe_index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CrfSearchDecision {
    Probe(u8),
    Done(CrfSelection),
}

/// Pure, deterministic per-scene CRF search state machine.
///
/// Strategy:
/// 1. Probe 1 anchors at `config.reference_crf` (providing free measured A/B constant-CRF baseline).
/// 2. Probe 2 jumps via a codec-calibrated slope estimate toward the exact target margin.
/// 3. Probes 3..N use secant interpolation between the tightest passing & failing bracket
///    (falling back to binary midpoint if a duplicate or non-monotonic step occurs).
#[derive(Debug, Clone)]
pub struct CrfSearchState {
    config: SceneEncodeConfig,
    probes: Vec<SceneProbePoint>,
}

impl CrfSearchState {
    pub fn new(config: &SceneEncodeConfig) -> Self {
        Self {
            config: config.sanitized(),
            probes: Vec::new(),
        }
    }

    pub fn probes(&self) -> &[SceneProbePoint] {
        &self.probes
    }

    pub fn record_probe(&mut self, point: SceneProbePoint) {
        self.probes.push(point);
    }

    pub fn next_action(&self) -> CrfSearchDecision {
        let cmin = self.config.crf_min;
        let cmax = self.config.crf_max;
        let metric = self.config.metric;
        let agg = self.config.aggregation;

        if self.probes.is_empty() {
            // Probe 1 at reference_crf gives both a strong initial guess AND exact measured
            // constant-CRF bytes & quality for our optimization statistics.
            let first = self.config.reference_crf.clamp(cmin, cmax);
            return CrfSearchDecision::Probe(first);
        }

        // Compute tightest passing CRF (highest CRF that still meets target)
        // and tightest failing CRF (lowest CRF that missed target).
        let mut best_pass: Option<(usize, u8, f64)> = None;
        let mut worst_fail: Option<(usize, u8, f64)> = None;

        for (idx, p) in self.probes.iter().enumerate() {
            let Some(margin) = p.target_margin(metric, agg) else {
                continue;
            };
            if margin >= 0.0 {
                if best_pass.is_none_or(|(_, crf, _)| p.crf > crf) {
                    best_pass = Some((idx, p.crf, margin));
                }
            } else if worst_fail.is_none_or(|(_, crf, _)| p.crf < crf) {
                worst_fail = Some((idx, p.crf, margin));
            }
        }

        // Early stop conditions:
        // 1. Reached max probe budget
        if self.probes.len() >= self.config.max_probes as usize {
            return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail));
        }

        // 2. Passing probe is already within tight overshoot tolerance
        if let Some((_, crf, margin)) = best_pass
            && margin <= self.config.score_tolerance
        {
            // Only stop early if we wouldn't gain meaningfully by nudging +1 CRF, or we're at ceiling.
            if crf >= cmax || margin <= self.config.score_tolerance {
                return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail));
            }
        }

        // 3. Exact integer bracket converged: best_pass.crf + 1 == worst_fail.crf
        if let (Some((_, p_crf, _)), Some((_, f_crf, _))) = (best_pass, worst_fail)
            && p_crf + 1 >= f_crf
        {
            return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail));
        }

        // 4. Hit guardrail boundaries decisively
        if let Some((_, p_crf, _)) = best_pass
            && p_crf >= cmax
        {
            return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail));
        }
        if let Some((_, f_crf, _)) = worst_fail
            && f_crf <= cmin
        {
            return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail));
        }

        // Choose next candidate CRF
        let already_tested = |c: u8| self.probes.iter().any(|p| p.crf == c);

        let candidate = match (best_pass, worst_fail) {
            // Bracketed! Use secant interpolation between (p_crf, p_margin >= 0) and (f_crf, f_margin < 0).
            (Some((_, p_crf, p_m)), Some((_, f_crf, f_m))) if f_crf > p_crf + 1 => {
                let denom = p_m - f_m; // > 0
                let interp = if denom.abs() > 1e-6 {
                    let frac = (p_m / denom).clamp(0.15, 0.85);
                    (p_crf as f64 + frac * (f_crf - p_crf) as f64).round() as u8
                } else {
                    p_crf + (f_crf - p_crf) / 2
                };
                let clamped = interp.clamp(p_crf + 1, f_crf - 1);
                if already_tested(clamped) {
                    p_crf + (f_crf - p_crf) / 2
                } else {
                    clamped
                }
            }
            // Only passing probes so far -> push CRF higher to save more bits.
            (Some((_, p_crf, p_m)), None) => {
                let slope = self.estimate_slope_or_default();
                let step = (p_m / slope).round().clamp(1.0, (cmax - p_crf) as f64) as u8;
                (p_crf.saturating_add(step)).min(cmax)
            }
            // Only failing probes so far -> lower CRF to improve quality.
            (None, Some((_, f_crf, f_m))) => {
                let slope = self.estimate_slope_or_default();
                let step = ((-f_m) / slope)
                    .ceil()
                    .clamp(1.0, (f_crf - cmin) as f64) as u8;
                f_crf.saturating_sub(step).max(cmin)
            }
            // Non-monotonic edge case or missing scores -> stop cleanly.
            _ => return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail)),
        };

        if already_tested(candidate) {
            // Try nearest untested integer in the bracket if any exists
            if let (Some((_, p_crf, _)), Some((_, f_crf, _))) = (best_pass, worst_fail)
                && f_crf > p_crf + 1
            {
                for c in (p_crf + 1)..f_crf {
                    if !already_tested(c) {
                        return CrfSearchDecision::Probe(c);
                    }
                }
            }
            return CrfSearchDecision::Done(self.finalize(best_pass, worst_fail));
        }

        CrfSearchDecision::Probe(candidate)
    }

    /// Estimates quality points lost per +1 CRF increase from existing probes, or falls back to codec prior.
    fn estimate_slope_or_default(&self) -> f64 {
        let metric = self.config.metric;
        let agg = self.config.aggregation;
        let mut pts: Vec<(f64, f64)> = self
            .probes
            .iter()
            .filter_map(|p| p.target_margin(metric, agg).map(|m| (p.crf as f64, m)))
            .collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        if pts.len() >= 2 {
            let (x0, y0) = pts[0];
            let (x1, y1) = pts[pts.len() - 1];
            let dx = x1 - x0;
            if dx >= 1.0 {
                let slope = (y0 - y1) / dx;
                if slope.is_finite() && slope > 0.05 {
                    return slope.clamp(0.1, 6.0);
                }
            }
        }
        match metric {
            QualityMetricTarget::Vmaf { .. } => self.config.codec.approx_vmaf_per_crf(),
            QualityMetricTarget::Ssimulacra2 { .. } => self.config.codec.approx_ssim2_per_crf(),
            QualityMetricTarget::Dual { .. } => self.config.codec.approx_vmaf_per_crf(),
        }
    }

    fn finalize(
        &self,
        best_pass: Option<(usize, u8, f64)>,
        worst_fail: Option<(usize, u8, f64)>,
    ) -> CrfSelection {
        let (lo, hi) = self.config.codec.crf_bounds();
        let (best_idx, chosen_crf, hit_floor, hit_ceiling) = match best_pass {
            Some((idx, crf, _)) => (idx, crf, false, crf >= self.config.crf_max),
            None => {
                // None passed: pick the lowest-CRF (highest-quality) probe, clamping to crf_min.
                let fallback_idx = worst_fail.map(|(i, _, _)| i).unwrap_or(0);
                let lowest = self
                    .probes
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, p)| p.crf)
                    .map(|(i, _)| i)
                    .unwrap_or(fallback_idx);
                let crf = self
                    .probes
                    .get(lowest)
                    .map(|p| p.crf.min(self.config.crf_min))
                    .unwrap_or(self.config.crf_min);
                (lowest, crf, true, false)
            }
        };

        let adjusted = (chosen_crf as i16 + self.config.probe_crf_offset as i16)
            .clamp(lo as i16, hi as i16) as u8;

        CrfSelection {
            chosen_probe_crf: chosen_crf,
            final_crf: adjusted,
            hit_floor,
            hit_ceiling,
            best_probe_index: best_idx,
        }
    }
}

// ---------------------------------------------------------------------------
// Per-Shot & Whole-Movie Optimization Statistics
// ---------------------------------------------------------------------------

/// How the adaptive solver classified a shot relative to the constant-CRF baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SceneClassification {
    /// Easy shot: CRF increased by >= 3 above baseline (saved bitrate).
    Easy,
    /// Typical shot: CRF within ±2 of baseline.
    Typical,
    /// Complex shot: CRF lowered by >= 3 below baseline (boosted quality).
    Complex,
}

impl SceneClassification {
    pub fn from_crf_delta(delta: i16) -> Self {
        if delta >= 3 {
            Self::Easy
        } else if delta <= -3 {
            Self::Complex
        } else {
            Self::Typical
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Easy => "Easy (Saved Bits)",
            Self::Typical => "Balanced",
            Self::Complex => "Complex (Boosted)",
        }
    }
}

/// Complete telemetry & quality result for one encoded shot/scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneResult {
    pub index: usize,
    pub start_secs: f64,
    pub end_secs: f64,
    pub start_frame: u64,
    pub end_frame: u64,
    pub chosen_crf: u8,
    pub final_crf: u8,
    pub reference_crf: u8,
    /// `final_crf - reference_crf`: positive = saved bits, negative = protected quality.
    pub crf_delta: i16,
    pub classification: SceneClassification,
    pub probes: Vec<SceneProbePoint>,
    pub achieved_vmaf: Option<f64>,
    pub achieved_vmaf_mean: Option<f64>,
    pub achieved_vmaf_p5: Option<f64>,
    pub achieved_ssim2: Option<f64>,
    pub achieved_ssim2_mean: Option<f64>,
    pub achieved_ssim2_p5: Option<f64>,
    pub encoded_bytes: u64,
    pub bitrate_bps: u64,
    /// Measured bytes from Probe 1 at `reference_crf` (scaled if final preset differed).
    pub baseline_constant_crf_bytes: Option<u64>,
    /// Measured pooled score from Probe 1 at `reference_crf`.
    pub baseline_constant_crf_vmaf: Option<f64>,
    pub baseline_constant_crf_ssim2: Option<f64>,
    /// True if constant CRF missed the quality target while adaptive encoding met it.
    pub rescued_from_quality_dip: bool,
    pub met_target: bool,
    pub hit_crf_floor: bool,
    pub hit_crf_ceiling: bool,
    pub resumed_from_cache: bool,
    pub probe_duration_secs: f64,
    pub encode_duration_secs: f64,
}

impl SceneResult {
    pub fn duration_secs(&self) -> f64 {
        (self.end_secs - self.start_secs).max(0.0)
    }

    pub fn bytes_delta_vs_constant(&self) -> Option<i64> {
        let base = self.baseline_constant_crf_bytes?;
        Some(base as i64 - self.encoded_bytes as i64)
    }
}

/// One bin in the CRF distribution histogram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrfHistogramBin {
    pub crf: u8,
    pub scene_count: usize,
    pub duration_secs: f64,
    pub total_bytes: u64,
}

/// Comprehensive whole-movie optimization summary comparing adaptive per-scene encoding
/// against both the original source and a constant-CRF baseline.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneOptimizationStats {
    pub total_scenes: usize,
    pub completed_scenes: usize,
    pub resumed_scenes: usize,
    pub total_duration_secs: f64,

    // File-size savings vs source
    pub source_bytes: u64,
    pub output_bytes: u64,
    pub size_reduction_vs_source_pct: f64,

    // Measured A/B comparison vs constant CRF (anchored by Probe 1 at reference_crf)
    pub reference_crf: u8,
    pub adaptive_video_bytes: u64,
    pub baseline_constant_crf_video_bytes: u64,
    /// Positive = adaptive per-scene saved bytes vs constant CRF.
    pub saved_bytes_vs_constant_crf: i64,
    pub saved_pct_vs_constant_crf: f64,

    // Shot breakdown
    pub easy_scenes: usize,
    pub easy_duration_secs: f64,
    pub typical_scenes: usize,
    pub typical_duration_secs: f64,
    pub complex_scenes: usize,
    pub complex_duration_secs: f64,
    pub scenes_saved_bits: usize,
    pub scenes_boosted_quality: usize,
    pub scenes_rescued_from_dip: usize,
    pub scenes_meeting_target: usize,
    pub scenes_hit_floor: usize,
    pub scenes_hit_ceiling: usize,

    // CRF distribution
    pub crf_min_used: u8,
    pub crf_max_used: u8,
    pub crf_weighted_mean: f64,
    pub crf_histogram: Vec<CrfHistogramBin>,

    // Bitrate adaptation
    pub bitrate_min_bps: u64,
    pub bitrate_mean_bps: u64,
    pub bitrate_max_bps: u64,
    pub bitrate_dynamic_ratio: f64,

    // Quality lift
    pub weighted_vmaf: Option<f64>,
    pub worst_shot_vmaf: Option<f64>,
    pub best_shot_vmaf: Option<f64>,
    pub baseline_worst_shot_vmaf: Option<f64>,
    pub weighted_ssim2: Option<f64>,
    pub worst_shot_ssim2: Option<f64>,
    pub best_shot_ssim2: Option<f64>,
    pub baseline_worst_shot_ssim2: Option<f64>,

    // Performance
    pub total_probes: usize,
    pub avg_probes_per_scene: f64,
    pub wall_clock_secs: f64,
    pub workers_used: usize,
}

/// Computes full whole-movie optimization statistics from completed per-scene results.
pub fn compute_scene_optimization_stats(
    results: &[SceneResult],
    total_scenes: usize,
    source_bytes: u64,
    output_bytes: u64,
    config: &SceneEncodeConfig,
    wall_clock_secs: f64,
    workers_used: usize,
) -> SceneOptimizationStats {
    let mut stats = SceneOptimizationStats {
        total_scenes: total_scenes.max(results.len()),
        completed_scenes: results.len(),
        source_bytes,
        output_bytes,
        reference_crf: config.reference_crf,
        wall_clock_secs: wall_clock_secs.max(0.0),
        workers_used,
        ..Default::default()
    };

    if source_bytes > 0 && output_bytes > 0 {
        stats.size_reduction_vs_source_pct =
            (1.0 - (output_bytes as f64 / source_bytes as f64)) * 100.0;
    }

    if results.is_empty() {
        return stats;
    }

    let mut crf_bins: BTreeMap<u8, CrfHistogramBin> = BTreeMap::new();
    let mut crf_min = u8::MAX;
    let mut crf_max = 0u8;
    let mut crf_dur_sum = 0.0f64;

    let mut br_min = u64::MAX;
    let mut br_max = 0u64;

    let mut vmaf_dur_sum = 0.0f64;
    let mut vmaf_dur = 0.0f64;
    let mut vmaf_worst = f64::INFINITY;
    let mut vmaf_best = f64::NEG_INFINITY;
    let mut base_vmaf_worst = f64::INFINITY;

    let mut ssim_dur_sum = 0.0f64;
    let mut ssim_dur = 0.0f64;
    let mut ssim_worst = f64::INFINITY;
    let mut ssim_best = f64::NEG_INFINITY;
    let mut base_ssim_worst = f64::INFINITY;

    for r in results {
        let dur = r.duration_secs().max(0.001);
        stats.total_duration_secs += dur;
        if r.resumed_from_cache {
            stats.resumed_scenes += 1;
        }
        stats.adaptive_video_bytes = stats.adaptive_video_bytes.saturating_add(r.encoded_bytes);
        if let Some(base_b) = r.baseline_constant_crf_bytes {
            stats.baseline_constant_crf_video_bytes =
                stats.baseline_constant_crf_video_bytes.saturating_add(base_b);
        } else {
            stats.baseline_constant_crf_video_bytes = stats
                .baseline_constant_crf_video_bytes
                .saturating_add(r.encoded_bytes);
        }

        match r.classification {
            SceneClassification::Easy => {
                stats.easy_scenes += 1;
                stats.easy_duration_secs += dur;
            }
            SceneClassification::Typical => {
                stats.typical_scenes += 1;
                stats.typical_duration_secs += dur;
            }
            SceneClassification::Complex => {
                stats.complex_scenes += 1;
                stats.complex_duration_secs += dur;
            }
        }
        if r.final_crf > r.reference_crf {
            stats.scenes_saved_bits += 1;
        } else if r.final_crf < r.reference_crf {
            stats.scenes_boosted_quality += 1;
        }
        if r.rescued_from_quality_dip {
            stats.scenes_rescued_from_dip += 1;
        }
        if r.met_target {
            stats.scenes_meeting_target += 1;
        }
        if r.hit_crf_floor {
            stats.scenes_hit_floor += 1;
        }
        if r.hit_crf_ceiling {
            stats.scenes_hit_ceiling += 1;
        }

        crf_min = crf_min.min(r.final_crf);
        crf_max = crf_max.max(r.final_crf);
        crf_dur_sum += r.final_crf as f64 * dur;

        let bin = crf_bins.entry(r.final_crf).or_insert(CrfHistogramBin {
            crf: r.final_crf,
            scene_count: 0,
            duration_secs: 0.0,
            total_bytes: 0,
        });
        bin.scene_count += 1;
        bin.duration_secs += dur;
        bin.total_bytes = bin.total_bytes.saturating_add(r.encoded_bytes);

        if r.bitrate_bps > 0 {
            br_min = br_min.min(r.bitrate_bps);
            br_max = br_max.max(r.bitrate_bps);
        }

        if let Some(v) = r.achieved_vmaf {
            vmaf_dur_sum += v * dur;
            vmaf_dur += dur;
            vmaf_worst = vmaf_worst.min(v);
            vmaf_best = vmaf_best.max(v);
        }
        if let Some(bv) = r.baseline_constant_crf_vmaf {
            base_vmaf_worst = base_vmaf_worst.min(bv);
        }
        if let Some(s) = r.achieved_ssim2 {
            ssim_dur_sum += s * dur;
            ssim_dur += dur;
            ssim_worst = ssim_worst.min(s);
            ssim_best = ssim_best.max(s);
        }
        if let Some(bs) = r.baseline_constant_crf_ssim2 {
            base_ssim_worst = base_ssim_worst.min(bs);
        }

        stats.total_probes += r.probes.len();
    }

    stats.crf_min_used = if crf_min == u8::MAX { 0 } else { crf_min };
    stats.crf_max_used = crf_max;
    stats.crf_weighted_mean = if stats.total_duration_secs > 0.0 {
        crf_dur_sum / stats.total_duration_secs
    } else {
        0.0
    };
    stats.crf_histogram = crf_bins.into_values().collect();

    stats.bitrate_min_bps = if br_min == u64::MAX { 0 } else { br_min };
    stats.bitrate_max_bps = br_max;
    stats.bitrate_mean_bps = if stats.total_duration_secs > 0.0 {
        ((stats.adaptive_video_bytes as f64 * 8.0) / stats.total_duration_secs).round() as u64
    } else {
        0
    };
    stats.bitrate_dynamic_ratio = if stats.bitrate_min_bps > 0 {
        stats.bitrate_max_bps as f64 / stats.bitrate_min_bps as f64
    } else {
        1.0
    };

    if stats.baseline_constant_crf_video_bytes > 0 {
        stats.saved_bytes_vs_constant_crf = stats.baseline_constant_crf_video_bytes as i64
            - stats.adaptive_video_bytes as i64;
        stats.saved_pct_vs_constant_crf = (stats.saved_bytes_vs_constant_crf as f64
            / stats.baseline_constant_crf_video_bytes as f64)
            * 100.0;
    }

    if vmaf_dur > 0.0 {
        stats.weighted_vmaf = Some(vmaf_dur_sum / vmaf_dur);
        stats.worst_shot_vmaf = Some(vmaf_worst);
        stats.best_shot_vmaf = Some(vmaf_best);
    }
    if base_vmaf_worst.is_finite() {
        stats.baseline_worst_shot_vmaf = Some(base_vmaf_worst);
    }
    if ssim_dur > 0.0 {
        stats.weighted_ssim2 = Some(ssim_dur_sum / ssim_dur);
        stats.worst_shot_ssim2 = Some(ssim_worst);
        stats.best_shot_ssim2 = Some(ssim_best);
    }
    if base_ssim_worst.is_finite() {
        stats.baseline_worst_shot_ssim2 = Some(base_ssim_worst);
    }

    stats.avg_probes_per_scene = stats.total_probes as f64 / results.len() as f64;
    stats
}

/// Formats a human-readable Markdown optimization report for a completed movie.
pub fn format_scene_stats_markdown(
    title: &str,
    config: &SceneEncodeConfig,
    stats: &SceneOptimizationStats,
    scenes: &[SceneResult],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Per-Scene Optimization Report — {title}\n\n"));
    out.push_str(&format!(
        "- **Codec:** {} (probe `{}` → final `{}`)\n",
        config.codec.label(),
        config.probe_preset,
        config.final_preset
    ));
    out.push_str(&format!(
        "- **Target:** {} ({})\n",
        config.metric.label(),
        config.aggregation.label()
    ));
    out.push_str(&format!(
        "- **Scenes:** {} ({} easy / {} balanced / {} complex, {} rescued from quality dips)\n",
        stats.completed_scenes,
        stats.easy_scenes,
        stats.typical_scenes,
        stats.complex_scenes,
        stats.scenes_rescued_from_dip
    ));
    out.push_str(&format!(
        "- **CRF Spread:** {} – {} (weighted mean {:.1}, baseline CRF {})\n",
        stats.crf_min_used, stats.crf_max_used, stats.crf_weighted_mean, stats.reference_crf
    ));
    out.push_str(&format!(
        "- **Bitrate Adaptation:** {} – {} (avg {}, {:.1}× dynamic range)\n",
        format_bitrate(stats.bitrate_min_bps),
        format_bitrate(stats.bitrate_max_bps),
        format_bitrate(stats.bitrate_mean_bps),
        stats.bitrate_dynamic_ratio
    ));
    out.push_str(&format!(
        "- **vs Constant CRF {}:** {:+.1}% video size ({:+.2} MB)\n",
        stats.reference_crf,
        -stats.saved_pct_vs_constant_crf,
        -(stats.saved_bytes_vs_constant_crf as f64) / (1024.0 * 1024.0)
    ));
    if let Some(w_vmaf) = stats.weighted_vmaf {
        let worst = stats.worst_shot_vmaf.unwrap_or(w_vmaf);
        let lift = stats
            .baseline_worst_shot_vmaf
            .map(|b| format!(" (baseline worst: {b:.1} → {worst:.1})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- **VMAF:** weighted {w_vmaf:.2}, worst shot {worst:.2}{lift}\n"
        ));
    }
    if let Some(w_s2) = stats.weighted_ssim2 {
        let worst = stats.worst_shot_ssim2.unwrap_or(w_s2);
        let lift = stats
            .baseline_worst_shot_ssim2
            .map(|b| format!(" (baseline worst: {b:.1} → {worst:.1})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- **SSIMULACRA2:** weighted {w_s2:.2}, worst shot {worst:.2}{lift}\n"
        ));
    }
    out.push_str(&format!(
        "- **Performance:** {} total probes ({:.2}/scene), {} workers, {}\n\n",
        stats.total_probes,
        stats.avg_probes_per_scene,
        stats.workers_used,
        format_duration(stats.wall_clock_secs)
    ));

    out.push_str("| # | Start | Duration | CRF | ΔCRF | Class | Bitrate | VMAF | SSIM2 | Probes |\n");
    out.push_str("|---:|---:|---:|---:|---:|---|---:|---:|---:|---:|\n");
    for s in scenes {
        let vmaf_s = s
            .achieved_vmaf
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "—".into());
        let ssim_s = s
            .achieved_ssim2
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "—".into());
        out.push_str(&format!(
            "| {} | {} | {:.1}s | {} | {:+} | {} | {} | {} | {} | {} |\n",
            s.index + 1,
            format_duration(s.start_secs),
            s.duration_secs(),
            s.final_crf,
            s.crf_delta,
            s.classification.label(),
            format_bitrate(s.bitrate_bps),
            vmaf_s,
            ssim_s,
            s.probes.len()
        ));
    }
    out
}

/// Formats per-scene data as CSV for spreadsheet / plotting analysis.
pub fn format_scene_stats_csv(scenes: &[SceneResult]) -> String {
    let mut out = String::from(
        "scene_index,start_secs,end_secs,duration_secs,chosen_crf,final_crf,reference_crf,crf_delta,classification,encoded_bytes,baseline_bytes,bitrate_bps,vmaf,baseline_vmaf,ssimulacra2,baseline_ssimulacra2,rescued_dip,met_target,probes\n",
    );
    for s in scenes {
        out.push_str(&format!(
            "{},{:.3},{:.3},{:.3},{},{},{},{},{:?},{},{},{},{},{},{},{},{},{},{}\n",
            s.index + 1,
            s.start_secs,
            s.end_secs,
            s.duration_secs(),
            s.chosen_crf,
            s.final_crf,
            s.reference_crf,
            s.crf_delta,
            s.classification,
            s.encoded_bytes,
            s.baseline_constant_crf_bytes
                .map(|b| b.to_string())
                .unwrap_or_default(),
            s.bitrate_bps,
            s.achieved_vmaf
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            s.baseline_constant_crf_vmaf
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            s.achieved_ssim2
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            s.baseline_constant_crf_ssim2
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            s.rescued_from_quality_dip,
            s.met_target,
            s.probes.len()
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// FFmpeg Command Builders (Pure, Unit-Tested)
// ---------------------------------------------------------------------------

/// Builds FFmpeg args to extract one lossless intra-only FFV1 reference chunk
/// for exact half-open PTS range `[scene.start_secs, scene.end_secs)` using fast keyframe seek.
pub fn build_scene_extract_args(
    source: &Path,
    source_info: &SceneSourceInfo,
    scene: &SceneSegment,
    target_pix_fmt: &str,
    dest_mkv: &Path,
) -> Vec<String> {
    let mut args = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-nostdin".into(), "-y".into()];

    // Coarse fast seek ~3 seconds before scene start (relative to stream start) to avoid
    // decoding from the start of a multi-hour movie while still hitting a preceding keyframe.
    let rel_start = (scene.start_secs - source_info.start_time_secs).max(0.0);
    if rel_start > 3.5 {
        let coarse = (rel_start - 3.0).max(0.0);
        args.push("-ss".into());
        args.push(format!("{coarse:.6}"));
    }

    args.push("-copyts".into());
    args.push("-i".into());
    args.push(source.to_string_lossy().into_owned());

    let trim_filter = if scene.is_last {
        format!(
            "trim=start={:.6},setpts=PTS-STARTPTS,format={target_pix_fmt}",
            scene.start_secs
        )
    } else {
        format!(
            "trim=start={:.6}:end={:.6},setpts=PTS-STARTPTS,format={target_pix_fmt}",
            scene.start_secs, scene.end_secs
        )
    };

    args.extend([
        "-map".into(),
        "0:V:0".into(),
        "-an".into(),
        "-sn".into(),
        "-dn".into(),
        "-vf".into(),
        trim_filter,
        "-fps_mode".into(),
        "passthrough".into(),
        "-c:v".into(),
        "ffv1".into(),
        "-level".into(),
        "3".into(),
        "-g".into(),
        "1".into(),
        "-slices".into(),
        "4".into(),
        "-threads".into(),
        "2".into(),
        dest_mkv.to_string_lossy().into_owned(),
    ]);
    args
}

/// Builds FFmpeg args to encode a single reference chunk at a specific CRF and preset,
/// maintaining strictly identical sequence headers & HDR10 signaling across all chunks.
#[allow(clippy::too_many_arguments)]
pub fn build_scene_encode_args(
    ref_chunk: &Path,
    dest_chunk: &Path,
    config: &SceneEncodeConfig,
    source_info: &SceneSourceInfo,
    crf: u8,
    is_final_pass: bool,
    encoder_threads: usize,
) -> Vec<String> {
    let pix_fmt = config.codec.pixel_format(source_info.bit_depth);
    let preset = if is_final_pass {
        &config.final_preset
    } else {
        &config.probe_preset
    };
    let threads = encoder_threads.clamp(1, 16);

    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        ref_chunk.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-an".into(),
        "-sn".into(),
        "-dn".into(),
        "-pix_fmt".into(),
        pix_fmt.into(),
        "-c:v".into(),
        config.codec.ffmpeg_encoder().into(),
        "-crf".into(),
        crf.to_string(),
        "-preset".into(),
        preset.clone(),
    ];

    if config.preserve_hdr10 {
        args.extend(source_info.hdr.ffmpeg_color_args());
    }

    match config.codec {
        SceneCodec::SvtAv1 => {
            let mut params = vec![
                format!("lp={threads}"),
                "tune=0".into(),
                "enable-overlays=1".into(),
            ];
            if is_final_pass && config.film_grain > 0 {
                params.push(format!("film-grain={}", config.film_grain));
                params.push(format!(
                    "film-grain-denoise={}",
                    if config.film_grain_denoise { 1 } else { 0 }
                ));
            } else {
                params.push("film-grain=0".into());
            }
            if config.preserve_hdr10 {
                params.extend(source_info.hdr.svtav1_hdr_params());
            }
            args.push("-svtav1-params".into());
            args.push(params.join(":"));
        }
        SceneCodec::X265 => {
            let mut params = vec![
                "log-level=error".into(),
                format!("pools={threads}"),
                "open-gop=0".into(),
                "repeat-headers=1".into(),
            ];
            if config.preserve_hdr10 {
                params.extend(source_info.hdr.x265_hdr_params());
            }
            args.push("-x265-params".into());
            args.push(params.join(":"));
            args.push("-tag:v".into());
            args.push("hvc1".into());
        }
        SceneCodec::X264 => {
            args.push("-threads".into());
            args.push(threads.to_string());
            args.push("-x264-params".into());
            args.push("open-gop=0:stitchable=1".into());
        }
    }

    args.push(dest_chunk.to_string_lossy().into_owned());
    args
}

/// Builds FFmpeg `libvmaf` scoring args writing per-frame JSON for exact `p5` / harmonic / mean pooling.
pub fn build_scene_vmaf_args(
    distorted_chunk: &Path,
    ref_chunk: &Path,
    log_json_path: &Path,
    config: &SceneEncodeConfig,
    source_info: &SceneSourceInfo,
    vmaf_threads: usize,
) -> Vec<String> {
    let escaped_log = crate::escape_ffmpeg_filter_path(&log_json_path.to_string_lossy());
    let subsample = config.frame_subsample.clamp(1, 12);
    let threads = vmaf_threads.clamp(1, 8);
    let model = config
        .vmaf_model
        .resolve_model_version(source_info.width, source_info.height, config.vmaf_neg);

    let vmaf_opts = format!(
        "model=version={model}:log_fmt=json:log_path='{escaped_log}':n_subsample={subsample}:n_threads={threads}"
    );
    let graph = format!(
        "[0:v]settb=AVTB,setpts=PTS-STARTPTS[dist];\
         [1:v]settb=AVTB,setpts=PTS-STARTPTS[ref];\
         [dist][ref]libvmaf={vmaf_opts}"
    );

    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-i".into(),
        distorted_chunk.to_string_lossy().into_owned(),
        "-i".into(),
        ref_chunk.to_string_lossy().into_owned(),
        "-lavfi".into(),
        graph,
        "-f".into(),
        "null".into(),
        "-".into(),
    ]
}

/// Builds FFmpeg args to concatenate all encoded video chunks losslessly and remux audio,
/// subtitles, chapters, and attachments from the original source file.
pub fn build_scene_concat_mux_args(
    concat_list_path: &Path,
    original_source: &Path,
    output_path: &Path,
    config: &SceneEncodeConfig,
    source_info: &SceneSourceInfo,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        concat_list_path.to_string_lossy().into_owned(),
        "-i".into(),
        original_source.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-c:v".into(),
        "copy".into(),
    ];

    if source_info.has_audio {
        match config.audio_policy {
            SceneAudioPolicy::CopyAll => {
                args.extend(["-map".into(), "1:a?".into(), "-c:a".into(), "copy".into()]);
            }
            SceneAudioPolicy::Opus128 => {
                args.extend([
                    "-map".into(),
                    "1:a?".into(),
                    "-c:a".into(),
                    "libopus".into(),
                    "-b:a".into(),
                    "128k".into(),
                ]);
            }
            SceneAudioPolicy::Aac192 => {
                args.extend([
                    "-map".into(),
                    "1:a?".into(),
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    "192k".into(),
                ]);
            }
            SceneAudioPolicy::None => {
                args.push("-an".into());
            }
        }
    } else {
        args.push("-an".into());
    }

    if config.copy_subtitles && source_info.has_subtitles {
        match config.container {
            SceneContainer::Mkv => {
                args.extend(["-map".into(), "1:s?".into(), "-c:s".into(), "copy".into()]);
            }
            SceneContainer::Mp4 => {
                args.extend([
                    "-map".into(),
                    "1:s?".into(),
                    "-c:s".into(),
                    "mov_text".into(),
                ]);
            }
        }
    } else {
        args.push("-sn".into());
    }

    if config.copy_chapters {
        args.extend(["-map_chapters".into(), "1".into()]);
    } else {
        args.extend(["-map_chapters".into(), "-1".into()]);
    }
    args.extend(["-map_metadata".into(), "1".into()]);

    if config.container == SceneContainer::Mkv {
        // Preserve font attachments in MKV movie rips (e.g. ASS subtitle fonts).
        args.extend(["-map".into(), "1:t?".into()]);
    } else {
        args.extend(["-movflags".into(), "+faststart".into()]);
    }

    args.push(output_path.to_string_lossy().into_owned());
    args
}

// ---------------------------------------------------------------------------
// Batch Movie Queue Item Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SceneBatchStatus {
    Waiting,
    DetectingScenes,
    Encoding,
    Muxing,
    Done,
    Paused,
    Failed,
    Cancelled,
}

impl SceneBatchStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting",
            Self::DetectingScenes => "Detecting Scenes",
            Self::Encoding => "Optimizing Scenes",
            Self::Muxing => "Muxing",
            Self::Done => "Done",
            Self::Paused => "Paused (Resumable)",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// One movie in the Scene Optimizer batch queue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneBatchItem {
    pub id: Uuid,
    pub source_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub source_info: Option<SceneSourceInfo>,
    pub status: SceneBatchStatus,
    pub phase_message: String,
    pub progress: f32,
    pub planned_scenes: Vec<SceneSegment>,
    pub completed_scenes: Vec<SceneResult>,
    pub stats: Option<SceneOptimizationStats>,
    pub error_message: Option<String>,
}

impl SceneBatchItem {
    pub fn new(source_path: PathBuf) -> Self {
        Self {
            id: Uuid::new_v4(),
            source_path,
            output_path: None,
            source_info: None,
            status: SceneBatchStatus::Waiting,
            phase_message: "Ready".into(),
            progress: 0.0,
            planned_scenes: Vec::new(),
            completed_scenes: Vec::new(),
            stats: None,
            error_message: None,
        }
    }

    pub fn display_name(&self) -> String {
        self.source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video")
            .to_string()
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_scenes_with_min_merge_and_max_subdivision() {
        // 30s movie at 24fps with:
        // - a too-short cut at 0.8s (merged because < 2.0s)
        // - valid cut at 4.0s
        // - huge 26s scene from 4.0..30.0 (split into 2 balanced ~13s pieces since max=15s)
        let cuts = vec![(0.8, Some(22.0)), (4.0, Some(35.0)), (29.2, Some(18.0))];
        let scenes = plan_scenes_from_cuts(&cuts, 0.0, 30.0, 24.0, 2.0, 15.0);
        assert_eq!(scenes.len(), 3);
        assert!((scenes[0].start_secs - 0.0).abs() < 1e-6);
        assert!((scenes[0].end_secs - 4.0).abs() < 1e-6);
        assert!((scenes[1].start_secs - 4.0).abs() < 1e-6);
        assert!((scenes[1].end_secs - 17.0).abs() < 1e-6);
        assert!((scenes[2].start_secs - 17.0).abs() < 1e-6);
        assert!((scenes[2].end_secs - 30.0).abs() < 1e-6);
        assert!(!scenes[0].is_last);
        assert!(!scenes[1].is_last);
        assert!(scenes[2].is_last);
        assert_eq!(scenes[1].cut_score, Some(35.0));
        assert_eq!(scenes[2].cut_score, None);
    }

    #[test]
    fn plans_scenes_preserving_nonzero_pts_origin() {
        let cuts = vec![(15.0, Some(20.0))];
        let scenes = plan_scenes_from_cuts(&cuts, 10.0, 12.0, 25.0, 2.0, 15.0);
        assert_eq!(scenes.len(), 2);
        assert!((scenes[0].start_secs - 10.0).abs() < 1e-6);
        assert!((scenes[0].end_secs - 15.0).abs() < 1e-6);
        assert!((scenes[1].start_secs - 15.0).abs() < 1e-6);
        assert!((scenes[1].end_secs - 22.0).abs() < 1e-6);
        assert_eq!(scenes[0].start_frame, 0);
        assert_eq!(scenes[1].start_frame, 125);
    }

    #[test]
    fn crf_solver_converges_fast_for_easy_and_complex_scenes() {
        let cfg = SceneEncodeConfig {
            codec: SceneCodec::SvtAv1,
            metric: QualityMetricTarget::Vmaf { target: 94.0 },
            aggregation: QualityAggregation::Percentile5,
            crf_min: 18,
            crf_max: 44,
            reference_crf: 30,
            max_probes: 5,
            score_tolerance: 0.35,
            ..Default::default()
        };

        // Synthetic easy scene: VMAF(crf) = 100 - 0.15 * crf -> target 94.0 at CRF 40.
        let mut easy = CrfSearchState::new(&cfg);
        let mut easy_probes = 0;
        let easy_sel = loop {
            match easy.next_action() {
                CrfSearchDecision::Probe(crf) => {
                    easy_probes += 1;
                    let vmaf = 100.0 - 0.15 * crf as f64;
                    easy.record_probe(SceneProbePoint {
                        crf,
                        vmaf_mean: Some(vmaf + 0.5),
                        vmaf_p5: Some(vmaf),
                        vmaf_min: Some(vmaf - 0.5),
                        vmaf_harmonic: Some(vmaf + 0.3),
                        ssim2_mean: None,
                        ssim2_p5: None,
                        ssim2_min: None,
                        encoded_bytes: 100_000,
                        bitrate_bps: 100_000,
                        probe_secs: 0.5,
                    });
                }
                CrfSearchDecision::Done(sel) => break sel,
            }
        };
        assert!(easy_probes <= 4, "expected fast convergence, took {easy_probes}");
        assert!(
            (39..=40).contains(&easy_sel.final_crf),
            "expected CRF ~40 for easy scene, got {}",
            easy_sel.final_crf
        );
        assert!(!easy_sel.hit_floor);

        // Synthetic complex scene: VMAF(crf) = 104 - 0.5 * crf -> target 94.0 at CRF 20.
        let mut complex = CrfSearchState::new(&cfg);
        let complex_sel = loop {
            match complex.next_action() {
                CrfSearchDecision::Probe(crf) => {
                    let vmaf = 104.0 - 0.5 * crf as f64;
                    complex.record_probe(SceneProbePoint {
                        crf,
                        vmaf_mean: Some(vmaf + 1.0),
                        vmaf_p5: Some(vmaf),
                        vmaf_min: Some(vmaf - 1.0),
                        vmaf_harmonic: Some(vmaf + 0.8),
                        ssim2_mean: None,
                        ssim2_p5: None,
                        ssim2_min: None,
                        encoded_bytes: 500_000,
                        bitrate_bps: 500_000,
                        probe_secs: 0.5,
                    });
                }
                CrfSearchDecision::Done(sel) => break sel,
            }
        };
        assert!(
            (19..=20).contains(&complex_sel.final_crf),
            "expected CRF ~20 for complex scene, got {}",
            complex_sel.final_crf
        );
    }

    #[test]
    fn crf_solver_respects_dual_vmaf_and_ssim2_constraints() {
        let cfg = SceneEncodeConfig {
            codec: SceneCodec::SvtAv1,
            metric: QualityMetricTarget::Dual {
                vmaf_target: 94.0,
                ssimulacra2_target: 76.0,
            },
            aggregation: QualityAggregation::Percentile5,
            crf_min: 18,
            crf_max: 44,
            reference_crf: 30,
            max_probes: 6,
            score_tolerance: 0.3,
            ..Default::default()
        };

        // VMAF is easy (passes up to CRF 38), but SSIM2 is stricter (passes only up to CRF 24).
        let mut state = CrfSearchState::new(&cfg);
        let sel = loop {
            match state.next_action() {
                CrfSearchDecision::Probe(crf) => {
                    let vmaf = 102.0 - 0.2 * crf as f64;
                    let ssim2 = 100.0 - 1.0 * crf as f64;
                    state.record_probe(SceneProbePoint {
                        crf,
                        vmaf_mean: Some(vmaf),
                        vmaf_p5: Some(vmaf),
                        vmaf_min: Some(vmaf),
                        vmaf_harmonic: Some(vmaf),
                        ssim2_mean: Some(ssim2),
                        ssim2_p5: Some(ssim2),
                        ssim2_min: Some(ssim2),
                        encoded_bytes: 200_000,
                        bitrate_bps: 200_000,
                        probe_secs: 0.5,
                    });
                }
                CrfSearchDecision::Done(sel) => break sel,
            }
        };
        assert!(
            (23..=24).contains(&sel.final_crf),
            "Dual constraint should be governed by stricter SSIM2 at CRF ~24, got {}",
            sel.final_crf
        );
    }

    #[test]
    fn computes_whole_movie_stats_and_markdown_report() {
        let cfg = SceneEncodeConfig::from_preset(SceneEncodePreset::BalancedLibrary);
        let results = vec![
            SceneResult {
                index: 0,
                start_secs: 0.0,
                end_secs: 10.0,
                start_frame: 0,
                end_frame: 240,
                chosen_crf: 38,
                final_crf: 38,
                reference_crf: 30,
                crf_delta: 8,
                classification: SceneClassification::Easy,
                probes: vec![],
                achieved_vmaf: Some(94.5),
                achieved_vmaf_mean: Some(95.2),
                achieved_vmaf_p5: Some(94.5),
                achieved_ssim2: None,
                achieved_ssim2_mean: None,
                achieved_ssim2_p5: None,
                encoded_bytes: 1_000_000,
                bitrate_bps: 800_000,
                baseline_constant_crf_bytes: Some(2_500_000),
                baseline_constant_crf_vmaf: Some(97.5),
                baseline_constant_crf_ssim2: None,
                rescued_from_quality_dip: false,
                met_target: true,
                hit_crf_floor: false,
                hit_crf_ceiling: false,
                resumed_from_cache: false,
                probe_duration_secs: 2.0,
                encode_duration_secs: 3.0,
            },
            SceneResult {
                index: 1,
                start_secs: 10.0,
                end_secs: 15.0,
                start_frame: 240,
                end_frame: 360,
                chosen_crf: 22,
                final_crf: 22,
                reference_crf: 30,
                crf_delta: -8,
                classification: SceneClassification::Complex,
                probes: vec![],
                achieved_vmaf: Some(94.2),
                achieved_vmaf_mean: Some(95.1),
                achieved_vmaf_p5: Some(94.2),
                achieved_ssim2: None,
                achieved_ssim2_mean: None,
                achieved_ssim2_p5: None,
                encoded_bytes: 2_000_000,
                bitrate_bps: 3_200_000,
                baseline_constant_crf_bytes: Some(1_200_000),
                baseline_constant_crf_vmaf: Some(88.4),
                baseline_constant_crf_ssim2: None,
                rescued_from_quality_dip: true,
                met_target: true,
                hit_crf_floor: false,
                hit_crf_ceiling: false,
                resumed_from_cache: false,
                probe_duration_secs: 3.0,
                encode_duration_secs: 4.0,
            },
        ];

        let stats = compute_scene_optimization_stats(
            &results,
            2,
            10_000_000,
            3_500_000,
            &cfg,
            12.5,
            4,
        );
        assert_eq!(stats.easy_scenes, 1);
        assert_eq!(stats.complex_scenes, 1);
        assert_eq!(stats.scenes_rescued_from_dip, 1);
        assert_eq!(stats.saved_bytes_vs_constant_crf, 700_000);
        assert!((stats.bitrate_dynamic_ratio - 4.0).abs() < 1e-6);
        assert_eq!(stats.baseline_worst_shot_vmaf, Some(88.4));
        assert_eq!(stats.worst_shot_vmaf, Some(94.2));

        let md = format_scene_stats_markdown("TestMovie.mkv", &cfg, &stats, &results);
        assert!(md.contains("TestMovie.mkv"));
        assert!(md.contains("1 rescued from quality dips"));
        let csv = format_scene_stats_csv(&results);
        assert!(csv.lines().count() == 3);
    }

    #[test]
    fn hdr10_and_film_grain_args_apply_only_on_final_pass() {
        let mut cfg = SceneEncodeConfig::from_preset(SceneEncodePreset::BalancedLibrary);
        cfg.film_grain = 12;
        let info = SceneSourceInfo {
            width: 3840,
            height: 2160,
            fps_num: 24000,
            fps_den: 1001,
            duration_secs: 120.0,
            start_time_secs: 0.0,
            total_frames: Some(2877),
            bit_depth: Some(10),
            pix_fmt: Some("yuv420p10le".into()),
            source_bytes: 500_000_000,
            hdr: HdrColorParams {
                color_primaries: Some("bt2020".into()),
                color_trc: Some("smpte2084".into()),
                colorspace: Some("bt2020nc".into()),
                color_range: Some("tv".into()),
                master_display: Some("G(0.265,0.69)B(0.15,0.06)R(0.68,0.32)WP(0.3127,0.329)L(1000,0.0001)".into()),
                max_cll: Some("1000,400".into()),
            },
            has_audio: true,
            has_subtitles: true,
        };

        let probe_args = build_scene_encode_args(
            Path::new("/tmp/ref.mkv"),
            Path::new("/tmp/probe.mkv"),
            &cfg,
            &info,
            30,
            false,
            3,
        );
        let final_args = build_scene_encode_args(
            Path::new("/tmp/ref.mkv"),
            Path::new("/tmp/final.mkv"),
            &cfg,
            &info,
            26,
            true,
            3,
        );

        let probe_svt = probe_args
            .windows(2)
            .find(|w| w[0] == "-svtav1-params")
            .unwrap()[1]
            .clone();
        let final_svt = final_args
            .windows(2)
            .find(|w| w[0] == "-svtav1-params")
            .unwrap()[1]
            .clone();

        assert!(probe_svt.contains("film-grain=0"));
        assert!(probe_svt.contains("enable-hdr=1"));
        assert!(final_svt.contains("film-grain=12"));
        assert!(final_svt.contains("content-light=1000,400"));
        assert!(final_args.contains(&"smpte2084".to_string()));

        // VMAF auto-selects 4K model for 2160p
        let vmaf_args = build_scene_vmaf_args(
            Path::new("/tmp/probe.mkv"),
            Path::new("/tmp/ref.mkv"),
            Path::new("/tmp/vmaf.json"),
            &cfg,
            &info,
            2,
        );
        let lavfi = vmaf_args.windows(2).find(|w| w[0] == "-lavfi").unwrap()[1].clone();
        assert!(lavfi.contains("vmaf_4k_v0.6.1"));
    }
}

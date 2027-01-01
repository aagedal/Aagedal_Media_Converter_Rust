use crate::av2::Av2Settings;
use crate::cinema::{
    DcpResolution, DcpScalingMode, ImageSequenceFormat, ImfColorEncoding, ImfFrameRate, ImfProfile,
    ImfResolution,
};
use crate::loudness::LoudnessConfig;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExportPreset {
    VideoLoop,
    VideoLoopWithSound,
    H264,
    H265,
    Av1,
    Av2,
    Vp9,
    ProRes,
    DnxHr,
    CineForm,
    LosslessFfv1,
    TvHevc,
    TvAvcIntra,
    XdcamHd422,
    Proxy,
    StreamCopy,
    AudioOnly,
    AnimatedStill,
    WaveformVideo,
    ImageSequence,
    Dcp,
    Imf,
    Custom1,
    Custom2,
    Custom3,
    Custom4,
    Custom5,
    Custom6,
    Custom7,
    Custom8,
    Custom9,
    Custom10,
}

impl ExportPreset {
    pub const ALL: &'static [ExportPreset] = &[
        Self::VideoLoop,
        Self::VideoLoopWithSound,
        Self::H264,
        Self::H265,
        Self::Av1,
        Self::Av2,
        Self::Vp9,
        Self::ProRes,
        Self::DnxHr,
        Self::CineForm,
        Self::LosslessFfv1,
        Self::TvHevc,
        Self::TvAvcIntra,
        Self::XdcamHd422,
        Self::Proxy,
        Self::StreamCopy,
        Self::AudioOnly,
        Self::AnimatedStill,
        Self::WaveformVideo,
        Self::ImageSequence,
        Self::Dcp,
        Self::Imf,
        Self::Custom1,
        Self::Custom2,
        Self::Custom3,
        Self::Custom4,
        Self::Custom5,
        Self::Custom6,
        Self::Custom7,
        Self::Custom8,
        Self::Custom9,
        Self::Custom10,
    ];

    pub fn custom_slot_index(self) -> Option<usize> {
        match self {
            Self::Custom1 => Some(0),
            Self::Custom2 => Some(1),
            Self::Custom3 => Some(2),
            Self::Custom4 => Some(3),
            Self::Custom5 => Some(4),
            Self::Custom6 => Some(5),
            Self::Custom7 => Some(6),
            Self::Custom8 => Some(7),
            Self::Custom9 => Some(8),
            Self::Custom10 => Some(9),
            _ => None,
        }
    }

    /// Stable persistence key used for per-preset settings maps (e.g. metadata preservation).
    pub fn settings_key(self) -> &'static str {
        match self {
            Self::VideoLoop => "video_loop",
            Self::VideoLoopWithSound => "video_loop_with_sound",
            Self::H264 => "h264",
            Self::H265 => "h265",
            Self::Av1 => "av1",
            Self::Av2 => "av2",
            Self::Vp9 => "vp9",
            Self::ProRes => "prores",
            Self::DnxHr => "dnxhr",
            Self::CineForm => "cineform",
            Self::LosslessFfv1 => "lossless_ffv1",
            Self::TvHevc => "tv_hevc",
            Self::TvAvcIntra => "tv_avc_intra",
            Self::XdcamHd422 => "xdcam_hd422",
            Self::Proxy => "proxy",
            Self::StreamCopy => "stream_copy",
            Self::AudioOnly => "audio_only",
            Self::AnimatedStill => "animated_still",
            Self::WaveformVideo => "waveform_video",
            Self::ImageSequence => "image_sequence",
            Self::Dcp => "dcp",
            Self::Imf => "imf",
            Self::Custom1 => "custom_1",
            Self::Custom2 => "custom_2",
            Self::Custom3 => "custom_3",
            Self::Custom4 => "custom_4",
            Self::Custom5 => "custom_5",
            Self::Custom6 => "custom_6",
            Self::Custom7 => "custom_7",
            Self::Custom8 => "custom_8",
            Self::Custom9 => "custom_9",
            Self::Custom10 => "custom_10",
        }
    }

    /// Whether the preset can write a matte sidecar (Swift `supportsMatteSidecar`): single-file
    /// video outputs whose format may drop alpha. Packages, image sequences, stream copy, AV2,
    /// Waveform Video and formats that always keep alpha (FFV1) are left out.
    pub fn supports_matte_sidecar(self) -> bool {
        matches!(
            self,
            Self::VideoLoop
                | Self::VideoLoopWithSound
                | Self::H264
                | Self::H265
                | Self::Av1
                | Self::TvHevc
                | Self::TvAvcIntra
                | Self::ProRes
                | Self::Proxy
                | Self::DnxHr
                | Self::CineForm
                | Self::XdcamHd422
                | Self::Vp9
        ) || self.custom_slot_index().is_some()
    }

    /// Whether this preset supports multi-generation recursive re-encoding (Swift `supportsRecursiveEncoding`).
    pub fn supports_recursive_encoding(self) -> bool {
        matches!(
            self,
            Self::LosslessFfv1
                | Self::H264
                | Self::H265
                | Self::Av1
                | Self::ProRes
                | Self::Proxy
                | Self::TvHevc
                | Self::TvAvcIntra
                | Self::AudioOnly
                | Self::DnxHr
                | Self::CineForm
                | Self::XdcamHd422
                | Self::Vp9
        )
    }

    pub fn resolved_display_name(self, options: &PresetOptions) -> String {
        if let Some(idx) = self.custom_slot_index()
            && let Some(slot) = options.custom_slots.get(idx)
            && !slot.name.trim().is_empty()
        {
            return slot.name.trim().to_string();
        }
        self.display_name().to_string()
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::VideoLoop => "VideoLoop",
            Self::VideoLoopWithSound => "VideoLoop with sound",
            Self::H264 => "H.264 / AVC",
            Self::H265 => "H.265 / HEVC",
            Self::Av1 => "AV1 (SVT-AV1)",
            Self::Av2 => "AV2 (AVM Experimental)",
            Self::Vp9 => "VP9 / WebM",
            Self::ProRes => "ProRes",
            Self::DnxHr => "DNxHR",
            Self::CineForm => "CineForm",
            Self::LosslessFfv1 => "Lossless (FFV1)",
            Self::TvHevc => "TV (HEVC 10-bit 4:2:2)",
            Self::TvAvcIntra => "TV (AVC-Intra MXF)",
            Self::XdcamHd422 => "XDCAM HD422 (MXF)",
            Self::Proxy => "Proxy",
            Self::StreamCopy => "Stream Copy",
            Self::AudioOnly => "Audio Only",
            Self::AnimatedStill => "Animated Still",
            Self::WaveformVideo => "Waveform Video",
            Self::ImageSequence => "Image Sequence",
            Self::Dcp => "DCP (Cinema)",
            Self::Imf => "IMF Package",
            Self::Custom1 => "Custom 1",
            Self::Custom2 => "Custom 2",
            Self::Custom3 => "Custom 3",
            Self::Custom4 => "Custom 4",
            Self::Custom5 => "Custom 5",
            Self::Custom6 => "Custom 6",
            Self::Custom7 => "Custom 7",
            Self::Custom8 => "Custom 8",
            Self::Custom9 => "Custom 9",
            Self::Custom10 => "Custom 10",
        }
    }

    pub fn category(self) -> &'static str {
        match self {
            Self::VideoLoop
            | Self::VideoLoopWithSound
            | Self::AnimatedStill
            | Self::WaveformVideo => "Web & Loops",
            Self::H264 | Self::H265 | Self::Av1 | Self::Av2 | Self::Vp9 => "Delivery",
            Self::ProRes
            | Self::DnxHr
            | Self::CineForm
            | Self::LosslessFfv1
            | Self::Proxy
            | Self::ImageSequence => "Editing & Mastering",
            Self::Dcp | Self::Imf => "Cinema & Mastering",
            Self::TvHevc | Self::TvAvcIntra | Self::XdcamHd422 => "Broadcast",
            Self::StreamCopy | Self::AudioOnly => "Utility",
            Self::Custom1
            | Self::Custom2
            | Self::Custom3
            | Self::Custom4
            | Self::Custom5
            | Self::Custom6
            | Self::Custom7
            | Self::Custom8
            | Self::Custom9
            | Self::Custom10 => "Custom",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::VideoLoop => {
                "Muted H.264 1080p MP4 loop tuned for web playback (faststart, stripped SEI)."
            }
            Self::VideoLoopWithSound => {
                "H.264 1080p MP4 loop with 128 kbps AAC audio and faststart."
            }
            Self::H264 => "Versatile H.264 / AVC delivery preset with CRF quality or hardware accel.",
            Self::H265 => "10-bit H.265 / HEVC delivery with hvc1 tag for Apple & Linux playback.",
            Self::Av1 => "10-bit SVT-AV1 constant quality encoding for compact high-efficiency web video.",
            Self::Av2 => "Experimental next-gen AV2 encoding via avmenc (single or parallel chunked IVF/Matroska).",
            Self::Vp9 => "Royalty-free libvpx-vp9 + Opus in WebM or Matroska.",
            Self::ProRes => "Apple ProRes intermediate with 24-bit PCM audio in MOV.",
            Self::DnxHr => "Avid DNxHR editing/mastering intermediate with 24-bit PCM audio.",
            Self::CineForm => "GoPro CineForm 10-bit 4:2:2 intermediate in MOV.",
            Self::LosslessFfv1 => {
                "Lossless FFV1 video and 64-bit float PCM audio in Matroska (archival reference)."
            }
            Self::TvHevc => "Broadcast 10-bit 4:2:2 HEVC with 16:9 framing and 24-bit PCM audio.",
            Self::TvAvcIntra => "All-intra H.264 10-bit 4:2:2 broadcast MXF with 24-bit PCM audio.",
            Self::XdcamHd422 => "Sony XDCAM HD422 50 Mbps CBR MPEG-2 4:2:2 in MXF OP1a.",
            Self::Proxy => "Lightweight editing proxy (HEVC, ProRes Proxy, or DNxHR LB).",
            Self::StreamCopy => "Rewrap without re-encoding video or audio streams.",
            Self::AudioOnly => "Extract or transcode audio tracks only (WAV, FLAC, AAC, MP3, Opus).",
            Self::AnimatedStill => "Convert clip to looping AVIF, GIF, APNG, or WebP.",
            Self::WaveformVideo => {
                "Render an audio track into an animated waveform visualization MP4 video."
            }
            Self::ImageSequence => {
                "Export every video frame as numbered PNG, JPEG, TIFF, WebP, OpenEXR, or DPX stills."
            }
            Self::Dcp => {
                "Digital Cinema Package (2K/4K Flat/Scope, JPEG 2000 XYZ, 24-bit PCM MXF + SMPTE XML)."
            }
            Self::Imf => {
                "Interoperable Master Format package (App 2E JPEG 2000 or RDD 45 ProRes MXF + SMPTE XML)."
            }
            Self::Custom1
            | Self::Custom2
            | Self::Custom3
            | Self::Custom4
            | Self::Custom5
            | Self::Custom6
            | Self::Custom7
            | Self::Custom8
            | Self::Custom9
            | Self::Custom10 => {
                "User-defined FFmpeg argument slot (editable in Settings → Custom Presets)."
            }
        }
    }

    pub fn file_suffix(self, options: &PresetOptions) -> String {
        if let Some(idx) = self.custom_slot_index() {
            return options
                .custom_slots
                .get(idx)
                .map(|s| s.suffix.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("_custom{}", idx + 1));
        }
        match self {
            Self::VideoLoop => "_loop".to_string(),
            Self::VideoLoopWithSound => "_loop_audio".to_string(),
            Self::H264 => "_h264".to_string(),
            Self::H265 => "_h265".to_string(),
            Self::Av1 => "_av1".to_string(),
            Self::Av2 => "_av2".to_string(),
            Self::Vp9 => "_vp9".to_string(),
            Self::ProRes => "_prores".to_string(),
            Self::DnxHr => "_dnxhr".to_string(),
            Self::CineForm => "_cineform".to_string(),
            Self::LosslessFfv1 => "_lossless".to_string(),
            Self::TvHevc => "_tv".to_string(),
            Self::TvAvcIntra => "_avcintra".to_string(),
            Self::XdcamHd422 => "_xdcam".to_string(),
            Self::Proxy => "_proxy".to_string(),
            Self::StreamCopy => "_copy".to_string(),
            Self::AudioOnly => "_audio".to_string(),
            Self::AnimatedStill => format!("_{}", options.animated_still_format.extension()),
            Self::WaveformVideo => "_waveform".to_string(),
            Self::ImageSequence => "_seq".to_string(),
            Self::Dcp => "_DCP".to_string(),
            Self::Imf => "_IMF".to_string(),
            Self::Custom1
            | Self::Custom2
            | Self::Custom3
            | Self::Custom4
            | Self::Custom5
            | Self::Custom6
            | Self::Custom7
            | Self::Custom8
            | Self::Custom9
            | Self::Custom10 => "_custom".to_string(),
        }
    }

    pub fn is_video_loop(self) -> bool {
        matches!(self, Self::VideoLoop | Self::VideoLoopWithSound)
    }

    /// SwiftUI parity: warns when a VideoLoop clip/group exceeds 15 seconds for web autoplay rules.
    pub fn exceeds_video_loop_warning(self, duration_secs: f64) -> bool {
        self.is_video_loop() && duration_secs.is_finite() && duration_secs > 15.0
    }

    pub fn output_extension(self, options: &PresetOptions, source_path: Option<&Path>) -> String {
        if let Some(idx) = self.custom_slot_index() {
            return options
                .custom_slots
                .get(idx)
                .map(|s| s.extension.trim().trim_start_matches('.').to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "mp4".to_string());
        }
        match self {
            Self::VideoLoop | Self::VideoLoopWithSound => "mp4".to_string(),
            Self::H264 | Self::H265 | Self::Av1 => {
                options.web_codec(self).container.extension().to_string()
            }
            Self::Av2 => options.av2.container.extension().to_string(),
            Self::Vp9 => options.vp9_container.extension().to_string(),
            Self::ProRes | Self::CineForm | Self::TvHevc => "mov".to_string(),
            Self::DnxHr => options.dnxhr_container.extension().to_string(),
            Self::LosslessFfv1 => "mkv".to_string(),
            Self::TvAvcIntra | Self::XdcamHd422 => "mxf".to_string(),
            Self::Proxy => options.proxy_codec.extension().to_string(),
            Self::StreamCopy => options
                .stream_copy_container
                .extension()
                .map(str::to_string)
                .or_else(|| {
                    source_path
                        .and_then(|p| p.extension())
                        .and_then(|e| e.to_str())
                        .map(|e| e.to_ascii_lowercase())
                })
                .unwrap_or_else(|| "mp4".to_string()),
            Self::AudioOnly => options.audio_only_format.extension().to_string(),
            Self::AnimatedStill => options.animated_still_format.extension().to_string(),
            Self::WaveformVideo => {
                if options.waveform_transparent {
                    "mov".to_string()
                } else {
                    "mp4".to_string()
                }
            }
            Self::ImageSequence => options.image_sequence_format.extension().to_string(),
            Self::Dcp => "dcp".to_string(),
            Self::Imf => "imf".to_string(),
            Self::Custom1
            | Self::Custom2
            | Self::Custom3
            | Self::Custom4
            | Self::Custom5
            | Self::Custom6
            | Self::Custom7
            | Self::Custom8
            | Self::Custom9
            | Self::Custom10 => "mp4".to_string(),
        }
    }

    pub fn supports_video_filters(self) -> bool {
        !matches!(
            self,
            Self::StreamCopy
                | Self::AudioOnly
                | Self::WaveformVideo
                | Self::Dcp
                | Self::Imf
        )
    }

    /// Returns whether per-item crop filters should be injected for this preset,
    /// honoring `CustomPresetSlot::apply_crop` for custom slots.
    pub fn supports_crop(self, options: &PresetOptions) -> bool {
        if !self.supports_video_filters() {
            return false;
        }
        if let Some(idx) = self.custom_slot_index() {
            return options
                .custom_slots
                .get(idx)
                .is_some_and(|slot| slot.apply_crop);
        }
        true
    }

    /// Returns whether per-item audio routing should be applied for this preset,
    /// honoring `CustomPresetSlot::apply_audio_routing` for custom slots.
    pub fn supports_audio_routing(self, options: &PresetOptions) -> bool {
        if matches!(
            self,
            Self::VideoLoop
                | Self::AnimatedStill
                | Self::WaveformVideo
                | Self::ImageSequence
                | Self::Dcp
                | Self::Imf
                | Self::Av2
        ) {
            return false;
        }
        if let Some(idx) = self.custom_slot_index() {
            return options
                .custom_slots
                .get(idx)
                .is_some_and(|slot| slot.apply_audio_routing);
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[derive(Default)]
pub enum HardwareAccel {
    #[default]
    Software,
    VideoToolbox,
    Vaapi,
    Nvenc,
    Qsv,
    Amf,
}


impl HardwareAccel {
    pub fn all() -> &'static [HardwareAccel] {
        #[cfg(target_os = "macos")]
        {
            &[Self::Software, Self::VideoToolbox]
        }
        #[cfg(target_os = "windows")]
        {
            &[Self::Software, Self::Nvenc, Self::Qsv, Self::Amf]
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            &[Self::Software, Self::Nvenc, Self::Vaapi, Self::Qsv, Self::Amf]
        }
    }

    /// Resolves this preference to a hardware accelerator supported on the current OS,
    /// falling back to `Software` when a cross-machine synced config targets another OS.
    pub fn effective_for_current_platform(self) -> Self {
        #[cfg(target_os = "macos")]
        {
            match self {
                Self::VideoToolbox | Self::Software => self,
                Self::Vaapi | Self::Nvenc | Self::Qsv | Self::Amf => Self::Software,
            }
        }
        #[cfg(target_os = "windows")]
        {
            match self {
                Self::Software | Self::Nvenc | Self::Qsv | Self::Amf => self,
                Self::VideoToolbox | Self::Vaapi => Self::Software,
            }
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            match self {
                Self::Software | Self::Vaapi | Self::Nvenc | Self::Qsv | Self::Amf => self,
                Self::VideoToolbox => Self::Software,
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Software => "Software (CPU)",
            Self::VideoToolbox => "VideoToolbox",
            Self::Vaapi => "VA-API",
            Self::Nvenc => "NVENC",
            Self::Qsv => "Intel QSV",
            Self::Amf => "AMD AMF",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodecContainer {
    Mp4,
    Mov,
    Mkv,
}

impl CodecContainer {
    pub const ALL: &'static [Self] = &[Self::Mp4, Self::Mov, Self::Mkv];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mov => "MOV",
            Self::Mkv => "MKV",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodecResolutionLimit {
    Unlimited,
    R2160,
    R1440,
    R1080,
    R720,
}

impl CodecResolutionLimit {
    pub const ALL: &'static [Self] = &[
        Self::Unlimited,
        Self::R2160,
        Self::R1440,
        Self::R1080,
        Self::R720,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Unlimited => "Source",
            Self::R2160 => "4K",
            Self::R1440 => "1440p",
            Self::R1080 => "1080p",
            Self::R720 => "720p",
        }
    }

    pub fn max_short_edge(self) -> Option<u32> {
        match self {
            Self::Unlimited => None,
            Self::R2160 => Some(2160),
            Self::R1440 => Some(1440),
            Self::R1080 => Some(1080),
            Self::R720 => Some(720),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodecQualityLevel {
    High,
    Good,
    Balanced,
    Compact,
}

impl CodecQualityLevel {
    pub const ALL: &'static [Self] = &[Self::High, Self::Good, Self::Balanced, Self::Compact];

    pub fn label(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Good => "Good",
            Self::Balanced => "Balanced",
            Self::Compact => "Compact",
        }
    }

    pub fn h264_crf(self) -> u8 {
        match self {
            Self::High => 18,
            Self::Good => 20,
            Self::Balanced => 23,
            Self::Compact => 27,
        }
    }

    pub fn h265_crf(self) -> u8 {
        match self {
            Self::High => 20,
            Self::Good => 23,
            Self::Balanced => 26,
            Self::Compact => 30,
        }
    }

    pub fn av1_crf(self) -> u8 {
        match self {
            Self::High => 22,
            Self::Good => 28,
            Self::Balanced => 32,
            Self::Compact => 38,
        }
    }

    /// Constant-quality `-q:v` value for Apple VideoToolbox (`1..=100`, higher = better).
    pub fn videotoolbox_qv(self) -> u8 {
        match self {
            Self::High => 75,
            Self::Good => 65,
            Self::Balanced => 55,
            Self::Compact => 45,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncodingSpeed {
    Fast,
    Medium,
    Slow,
}

impl EncodingSpeed {
    pub const ALL: &'static [Self] = &[Self::Fast, Self::Medium, Self::Slow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Medium => "Medium",
            Self::Slow => "Slow",
        }
    }

    pub fn x26x_preset(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Medium => "medium",
            Self::Slow => "slow",
        }
    }

    pub fn nvenc_preset(self) -> &'static str {
        match self {
            Self::Fast => "p3",
            Self::Medium => "p5",
            Self::Slow => "p7",
        }
    }

    pub fn qsv_preset(self) -> &'static str {
        match self {
            Self::Fast => "faster",
            Self::Medium => "medium",
            Self::Slow => "veryslow",
        }
    }

    pub fn amf_quality(self) -> &'static str {
        match self {
            Self::Fast => "speed",
            Self::Medium => "balanced",
            Self::Slow => "quality",
        }
    }

    pub fn svtav1_preset(self) -> u8 {
        match self {
            Self::Fast => 8,
            Self::Medium => 6,
            Self::Slow => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodecAudioFormat {
    Aac,
    Opus,
    Pcm24,
    Copy,
}

impl CodecAudioFormat {
    pub const ALL: &'static [Self] = &[Self::Aac, Self::Opus, Self::Pcm24, Self::Copy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aac => "AAC",
            Self::Opus => "Opus",
            Self::Pcm24 => "PCM 24-bit",
            Self::Copy => "Copy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioBitrate {
    K128,
    K192,
    K256,
    K320,
}

impl AudioBitrate {
    pub const ALL: &'static [Self] = &[Self::K128, Self::K192, Self::K256, Self::K320];

    pub fn label(self) -> &'static str {
        match self {
            Self::K128 => "128k",
            Self::K192 => "192k",
            Self::K256 => "256k",
            Self::K320 => "320k",
        }
    }

    pub fn ffmpeg_value(self) -> &'static str {
        match self {
            Self::K128 => "128k",
            Self::K192 => "192k",
            Self::K256 => "256k",
            Self::K320 => "320k",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProResProfile {
    Proxy,
    Lt,
    Standard,
    Hq,
    FourFourFourFour,
    FourFourFourFourXq,
}

impl ProResProfile {
    pub const ALL: &'static [Self] = &[
        Self::Proxy,
        Self::Lt,
        Self::Standard,
        Self::Hq,
        Self::FourFourFourFour,
        Self::FourFourFourFourXq,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Proxy => "Proxy",
            Self::Lt => "LT",
            Self::Standard => "422",
            Self::Hq => "HQ",
            Self::FourFourFourFour => "4444",
            Self::FourFourFourFourXq => "4444 XQ",
        }
    }

    /// Numeric profile ID for `prores_ks` (`0`=proxy, `1`=lt, `2`=standard, `3`=hq, `4`=4444, `5`=4444xq)
    pub fn ks_profile_index(self) -> &'static str {
        match self {
            Self::Proxy => "0",
            Self::Lt => "1",
            Self::Standard => "2",
            Self::Hq => "3",
            Self::FourFourFourFour => "4",
            Self::FourFourFourFourXq => "5",
        }
    }

    pub fn videotoolbox_name(self) -> &'static str {
        match self {
            Self::Proxy => "proxy",
            Self::Lt => "lt",
            Self::Standard => "standard",
            Self::Hq => "hq",
            Self::FourFourFourFour => "4444",
            Self::FourFourFourFourXq => "xq",
        }
    }

    pub fn pixel_format(self) -> &'static str {
        self.pixel_format_for_alpha(true)
    }

    /// Returns `yuva444p10le` for ProRes 4444/XQ only when the source has an alpha channel,
    /// otherwise `yuv444p10le` (matching Swift `FFMPEGCommandBuilder` conditional alpha policy).
    pub fn pixel_format_for_alpha(self, source_has_alpha: bool) -> &'static str {
        match self {
            Self::FourFourFourFour | Self::FourFourFourFourXq => {
                if source_has_alpha {
                    "yuva444p10le"
                } else {
                    "yuv444p10le"
                }
            }
            _ => "yuv422p10le",
        }
    }

    /// VideoToolbox-supported pixel format (`prores_videotoolbox` does not accept planar
    /// `yuv422p10le`/`yuv444p10le`/`yuva444p10le`; it requires `p210le`/`p410le`/`ayuv64le`).
    pub fn videotoolbox_pixel_format(self) -> &'static str {
        self.videotoolbox_pixel_format_for_alpha(true)
    }

    /// VideoToolbox-supported pixel format with conditional alpha handling for ProRes 4444/XQ.
    pub fn videotoolbox_pixel_format_for_alpha(self, source_has_alpha: bool) -> &'static str {
        match self {
            Self::FourFourFourFour | Self::FourFourFourFourXq => {
                if source_has_alpha {
                    "ayuv64le"
                } else {
                    "p410le"
                }
            }
            _ => "p210le",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DnxHrProfile {
    Lb,
    Sq,
    Hq,
    Hqx,
    Dnx444,
}

impl DnxHrProfile {
    pub const ALL: &'static [Self] = &[Self::Lb, Self::Sq, Self::Hq, Self::Hqx, Self::Dnx444];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lb => "LB",
            Self::Sq => "SQ",
            Self::Hq => "HQ",
            Self::Hqx => "HQX (10-bit)",
            Self::Dnx444 => "444 (10-bit)",
        }
    }

    pub fn ffmpeg_profile(self) -> &'static str {
        match self {
            Self::Lb => "dnxhr_lb",
            Self::Sq => "dnxhr_sq",
            Self::Hq => "dnxhr_hq",
            Self::Hqx => "dnxhr_hqx",
            Self::Dnx444 => "dnxhr_444",
        }
    }

    pub fn pixel_format(self) -> &'static str {
        match self {
            Self::Lb | Self::Sq | Self::Hq => "yuv422p",
            Self::Hqx => "yuv422p10le",
            Self::Dnx444 => "yuv444p10le",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DnxHrContainer {
    Mov,
    Mxf,
}

impl DnxHrContainer {
    pub const ALL: &'static [Self] = &[Self::Mov, Self::Mxf];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mov => "MOV",
            Self::Mxf => "MXF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mov => "mov",
            Self::Mxf => "mxf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TvFramerateMode {
    Source,
    P25,
    P50,
    I50,
    P2997,
    P5994,
    I5994,
}

impl TvFramerateMode {
    pub const ALL: &'static [Self] = &[
        Self::Source,
        Self::P25,
        Self::P50,
        Self::I50,
        Self::P2997,
        Self::P5994,
        Self::I5994,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::P25 => "25p",
            Self::P50 => "50p",
            Self::I50 => "50i (TFF)",
            Self::P2997 => "29.97p",
            Self::P5994 => "59.94p",
            Self::I5994 => "59.94i (TFF)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TvResolutionLimit {
    R720,
    R1080,
    R2160,
    Unlimited,
}

impl TvResolutionLimit {
    pub const ALL: &'static [Self] = &[Self::R720, Self::R1080, Self::R2160, Self::Unlimited];

    pub fn label(self) -> &'static str {
        match self {
            Self::R720 => "720p",
            Self::R1080 => "1080p",
            Self::R2160 => "4K UHD",
            Self::Unlimited => "Source",
        }
    }

    pub fn dimensions(self) -> Option<(u32, u32)> {
        match self {
            Self::R720 => Some((1280, 720)),
            Self::R1080 => Some((1920, 1080)),
            Self::R2160 => Some((3840, 2160)),
            Self::Unlimited => None,
        }
    }

    pub fn bitrate(self) -> &'static str {
        match self {
            Self::R720 => "8M",
            Self::R1080 => "18M",
            Self::R2160 => "60M",
            Self::Unlimited => "100M",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyCodec {
    Hevc,
    ProRes,
    Dnxhd,
}

impl ProxyCodec {
    pub const ALL: &'static [Self] = &[Self::Hevc, Self::ProRes, Self::Dnxhd];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hevc => "HEVC",
            Self::ProRes => "ProRes",
            Self::Dnxhd => "DNxHR LB",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Hevc | Self::ProRes => "mov",
            Self::Dnxhd => "mxf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyResolutionLimit {
    R480,
    R720,
    R1080,
    Source,
}

impl ProxyResolutionLimit {
    pub const ALL: &'static [Self] = &[Self::R480, Self::R720, Self::R1080, Self::Source];

    pub fn label(self) -> &'static str {
        match self {
            Self::R480 => "480p",
            Self::R720 => "720p",
            Self::R1080 => "1080p",
            Self::Source => "Source",
        }
    }

    pub fn max_short_edge(self) -> Option<u32> {
        match self {
            Self::R480 => Some(480),
            Self::R720 => Some(720),
            Self::R1080 => Some(1080),
            Self::Source => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamCopyContainer {
    KeepCurrent,
    Mov,
    Mp4,
    Mkv,
}

impl StreamCopyContainer {
    pub const ALL: &'static [Self] = &[Self::KeepCurrent, Self::Mp4, Self::Mov, Self::Mkv];

    pub fn label(self) -> &'static str {
        match self {
            Self::KeepCurrent => "Keep Current",
            Self::Mov => "MOV",
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
        }
    }

    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::KeepCurrent => None,
            Self::Mov => Some("mov"),
            Self::Mp4 => Some("mp4"),
            Self::Mkv => Some("mkv"),
        }
    }
}

/// WAV PCM sample bit depth for Audio Only exports (Swift `AudioOnlySettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WavBitDepth {
    Bit16,
    #[default]
    Bit24,
    Float32,
}

impl WavBitDepth {
    pub const ALL: &'static [Self] = &[Self::Bit16, Self::Bit24, Self::Float32];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bit16 => "16-bit PCM",
            Self::Bit24 => "24-bit PCM",
            Self::Float32 => "32-bit Float",
        }
    }

    pub fn ffmpeg_codec(self) -> &'static str {
        match self {
            Self::Bit16 => "pcm_s16le",
            Self::Bit24 => "pcm_s24le",
            Self::Float32 => "pcm_f32le",
        }
    }
}

/// SVT-AV1 psychovisual tuning mode (Swift `CodecExportSettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Av1Tune {
    #[default]
    Vq,
    Psnr,
    Ssim,
}

impl Av1Tune {
    pub const ALL: &'static [Self] = &[Self::Vq, Self::Psnr, Self::Ssim];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vq => "VQ (Perceptual)",
            Self::Psnr => "PSNR",
            Self::Ssim => "SSIM",
        }
    }

    pub fn svtav1_value(self) -> u8 {
        match self {
            Self::Vq => 0,
            Self::Psnr => 1,
            Self::Ssim => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioOnlyFormat {
    Wav,
    Flac,
    Aac,
    Mp4Aac,
    Mp3,
    Opus,
}

impl AudioOnlyFormat {
    pub const ALL: &'static [Self] = &[
        Self::Wav,
        Self::Flac,
        Self::Aac,
        Self::Mp4Aac,
        Self::Mp3,
        Self::Opus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV (PCM)",
            Self::Flac => "FLAC",
            Self::Aac => "AAC (.m4a)",
            Self::Mp4Aac => "MP4 Audio",
            Self::Mp3 => "MP3",
            Self::Opus => "Opus",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Aac => "m4a",
            Self::Mp4Aac => "mp4",
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
        }
    }
}

/// Audio codec for the Audio Only preset's MP4 format (Swift `AudioOnlyMP4Codec`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AudioOnlyMp4Codec {
    #[default]
    Aac,
    Pcm16,
    Pcm24,
    Pcm32,
}

impl AudioOnlyMp4Codec {
    pub const ALL: &'static [Self] = &[Self::Aac, Self::Pcm16, Self::Pcm24, Self::Pcm32];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aac => "AAC",
            Self::Pcm16 => "PCM 16-bit",
            Self::Pcm24 => "PCM 24-bit",
            Self::Pcm32 => "PCM 32-bit",
        }
    }

    pub fn ffmpeg_codec(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Pcm16 => "pcm_s16le",
            Self::Pcm24 => "pcm_s24le",
            Self::Pcm32 => "pcm_s32le",
        }
    }

    pub fn requires_bitrate(self) -> bool {
        self == Self::Aac
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnimatedStillFormat {
    Avif,
    Gif,
    Apng,
    Webp,
}

/// Fine-grained animated still export controls shared across GIF, animated WebP (`libwebp_anim`),
/// APNG, and animated AVIF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimatedStillOptions {
    /// Target frame rate (`0` keeps source frame rate for non-GIF formats; default `15` fps).
    pub fps: u32,
    /// Encoder quality (`0..=100` for WebP; mapped to CRF for AVIF; default `75`).
    pub quality: u32,
    /// Enable lossless mode for animated WebP (`-lossless 1`).
    pub lossless: bool,
    /// Loop count (`0` = infinite loop).
    pub loop_count: u32,
    /// Maximum short-edge dimension in pixels (`0` = source resolution; default `900`, GIF default `480`).
    pub max_dimension: u32,
}

impl Default for AnimatedStillOptions {
    fn default() -> Self {
        Self {
            fps: 15,
            quality: 75,
            lossless: false,
            loop_count: 0,
            max_dimension: 900,
        }
    }
}

impl AnimatedStillFormat {
    pub const ALL: &'static [Self] = &[Self::Avif, Self::Gif, Self::Apng, Self::Webp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Avif => "AVIF",
            Self::Gif => "GIF",
            Self::Apng => "APNG",
            Self::Webp => "WebP",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Avif => "avif",
            Self::Gif => "gif",
            Self::Apng => "apng",
            Self::Webp => "webp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WaveformStyle {
    /// Native pure-Rust pill capsules spectrum visualizer (Swift `NativeWaveformVideoRenderer`).
    Capsules,
    /// Native pure-Rust vertical spectrum bars visualizer.
    Bars,
    /// Native pure-Rust smooth polyline spectrum wire visualizer.
    Wire,
    /// Native pure-Rust radial spokes around a breathing bass ring.
    Halo,
    /// Native pure-Rust rotating organic blob with peak outline & treble core.
    Orb,
    /// Native pure-Rust scrolling stacked perspective ridgeline spectra.
    Ridgeline,
    /// Native pure-Rust segmented LED level meters with falling peak-hold caps.
    LedMeter,
    /// Classic FFmpeg `showwaves` centered waveform.
    #[default]
    Cline,
    /// Classic FFmpeg `showwaves` line waveform.
    Line,
    /// Classic FFmpeg `showwaves` peak-to-peak waveform.
    P2p,
    /// Classic FFmpeg `showwaves` point/dots waveform.
    Point,
}

impl WaveformStyle {
    pub const ALL: &'static [Self] = &[
        Self::Capsules,
        Self::Bars,
        Self::Wire,
        Self::Halo,
        Self::Orb,
        Self::Ridgeline,
        Self::LedMeter,
        Self::Cline,
        Self::Line,
        Self::P2p,
        Self::Point,
    ];

    /// True when rendered by AMC's pure-Rust BGRA frequency-band renderer piped into FFmpeg.
    pub fn is_native(self) -> bool {
        matches!(
            self,
            Self::Capsules
                | Self::Bars
                | Self::Wire
                | Self::Halo
                | Self::Orb
                | Self::Ridgeline
                | Self::LedMeter
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Capsules => "Capsules (Native)",
            Self::Bars => "Bars (Native)",
            Self::Wire => "Wire (Native)",
            Self::Halo => "Halo (Native)",
            Self::Orb => "Orb (Native)",
            Self::Ridgeline => "Ridgeline (Native)",
            Self::LedMeter => "LED Meter (Native)",
            Self::Cline => "Centered (FFmpeg)",
            Self::Line => "Line (FFmpeg)",
            Self::P2p => "Peak-to-Peak (FFmpeg)",
            Self::Point => "Dots (FFmpeg)",
        }
    }

    pub fn ffmpeg_mode(self) -> &'static str {
        match self {
            Self::Line | Self::Wire | Self::Ridgeline => "line",
            Self::P2p | Self::Bars | Self::LedMeter => "p2p",
            Self::Point | Self::Halo | Self::Orb => "point",
            Self::Cline | Self::Capsules => "cline",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WaveformColor {
    #[default]
    Cyan,
    Amber,
    Emerald,
    Magenta,
    Violet,
    Coral,
    White,
}

impl WaveformColor {
    pub const ALL: &'static [Self] = &[
        Self::Cyan,
        Self::Amber,
        Self::Emerald,
        Self::Magenta,
        Self::Violet,
        Self::Coral,
        Self::White,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cyan => "Cyan",
            Self::Amber => "Amber",
            Self::Emerald => "Emerald",
            Self::Magenta => "Magenta",
            Self::Violet => "Violet",
            Self::Coral => "Coral",
            Self::White => "White",
        }
    }

    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Cyan => (0x38, 0xbd, 0xf8),
            Self::Amber => (0xf5, 0x9e, 0x0b),
            Self::Emerald => (0x34, 0xd3, 0x99),
            Self::Magenta => (0xf4, 0x3f, 0x5e),
            Self::Violet => (0xa7, 0x8b, 0xfa),
            Self::Coral => (0xfb, 0x71, 0x85),
            Self::White => (0xf8, 0xfa, 0xfc),
        }
    }

    pub fn ffmpeg_hex(self) -> &'static str {
        match self {
            Self::Cyan => "0x38bdf8",
            Self::Amber => "0xf59e0b",
            Self::Emerald => "0x34d399",
            Self::Magenta => "0xf43f5e",
            Self::Violet => "0xa78bfa",
            Self::Coral => "0xfb7185",
            Self::White => "0xf8fafc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WaveformResolution {
    #[default]
    Fhd1080p,
    Hd720p,
    Uhd4k,
    Square1080,
    Vertical1080,
}

impl WaveformResolution {
    pub const ALL: &'static [Self] = &[
        Self::Fhd1080p,
        Self::Hd720p,
        Self::Uhd4k,
        Self::Square1080,
        Self::Vertical1080,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fhd1080p => "1920×1080",
            Self::Hd720p => "1280×720",
            Self::Uhd4k => "3840×2160",
            Self::Square1080 => "1080×1080",
            Self::Vertical1080 => "1080×1920",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Fhd1080p => (1920, 1080),
            Self::Hd720p => (1280, 720),
            Self::Uhd4k => (3840, 2160),
            Self::Square1080 => (1080, 1080),
            Self::Vertical1080 => (1080, 1920),
        }
    }
}

/// Aspect ratio for a custom waveform video size (Swift `AspectRatio`, without Free).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WaveformAspectRatio {
    R21x9,
    #[default]
    R16x9,
    R3x2,
    R4x3,
    R1x1,
    R3x4,
    R2x3,
    R9x16,
}

impl WaveformAspectRatio {
    pub const ALL: &'static [Self] = &[
        Self::R21x9,
        Self::R16x9,
        Self::R3x2,
        Self::R4x3,
        Self::R1x1,
        Self::R3x4,
        Self::R2x3,
        Self::R9x16,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::R21x9 => "21:9",
            Self::R16x9 => "16:9",
            Self::R3x2 => "3:2",
            Self::R4x3 => "4:3",
            Self::R1x1 => "1:1 (Square)",
            Self::R3x4 => "3:4",
            Self::R2x3 => "2:3",
            Self::R9x16 => "9:16 (Vertical)",
        }
    }

    /// Width and height terms of the ratio.
    pub fn ratio(self) -> (u32, u32) {
        match self {
            Self::R21x9 => (21, 9),
            Self::R16x9 => (16, 9),
            Self::R3x2 => (3, 2),
            Self::R4x3 => (4, 3),
            Self::R1x1 => (1, 1),
            Self::R3x4 => (3, 4),
            Self::R2x3 => (2, 3),
            Self::R9x16 => (9, 16),
        }
    }

    /// Frame size for a short edge (Swift `AudioWaveformPreferences.computeResolution`):
    /// the short edge is the height for landscape/square and the width for portrait, and
    /// both sides are rounded down to even numbers for the video encoder.
    pub fn size_for_short_edge(self, short_edge: u32) -> (u32, u32) {
        let (w, h) = self.ratio();
        let short = u64::from(short_edge.max(2));
        let even = |v: u64| ((v / 2) * 2) as u32;
        let scaled = |num: u32, den: u32| (short * u64::from(num) + u64::from(den) / 2) / u64::from(den);
        if w >= h {
            (even(scaled(w, h)), even(short))
        } else {
            (even(short), even(scaled(h, w)))
        }
    }
}

/// Short-edge choices for a custom waveform video size (Swift `ShortEdgeResolution`).
pub const WAVEFORM_SHORT_EDGES: [u32; 4] = [2160, 1080, 720, 480];

fn default_waveform_short_edge() -> u32 {
    1080
}

fn default_slot_active() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomPresetSlot {
    pub name: String,
    pub suffix: String,
    pub extension: String,
    pub ffmpeg_args: String,
    /// Show this custom preset slot in the preset picker (`PresetSettingsView.customPresetSection`).
    #[serde(default = "default_slot_active")]
    pub active: bool,
    /// Apply per-clip crop configuration to this custom preset slot.
    #[serde(default)]
    pub apply_crop: bool,
    /// Apply per-clip audio routing configuration to this custom preset slot.
    #[serde(default)]
    pub apply_audio_routing: bool,
}

impl CustomPresetSlot {
    pub fn defaults() -> Vec<Self> {
        let mk = |name: &str, suffix: &str, extension: &str, ffmpeg_args: &str| Self {
            name: name.to_string(),
            suffix: suffix.to_string(),
            extension: extension.to_string(),
            ffmpeg_args: ffmpeg_args.to_string(),
            active: true,
            apply_crop: false,
            apply_audio_routing: false,
        };
        vec![
            mk(
                "Custom 1 (H.264 HQ)",
                "_custom1",
                "mp4",
                "-c:v libx264 -crf 18 -preset slow -pix_fmt yuv420p -c:a aac -b:a 256k -movflags +faststart",
            ),
            mk(
                "Custom 2",
                "_custom2",
                "mp4",
                "-c:v libx265 -crf 24 -pix_fmt yuv420p10le -c:a aac -b:a 192k",
            ),
            mk("Custom 3", "_custom3", "mkv", "-c:v copy -c:a flac"),
            mk(
                "Custom 4",
                "_custom4",
                "mov",
                "-c:v prores_ks -profile:v 2 -pix_fmt yuv422p10le -c:a pcm_s24le",
            ),
            mk(
                "Custom 5",
                "_custom5",
                "mp4",
                "-c:v libx264 -crf 23 -c:a aac -b:a 160k",
            ),
            mk(
                "Custom 6",
                "_custom6",
                "mp4",
                "-c:v libsvtav1 -crf 30 -preset 6 -c:a libopus -b:a 160k",
            ),
            mk(
                "Custom 7",
                "_custom7",
                "mov",
                "-c:v dnxhd -profile:v dnxhr_sq -pix_fmt yuv422p -c:a pcm_s24le",
            ),
            mk(
                "Custom 8",
                "_custom8",
                "webm",
                "-c:v libvpx-vp9 -crf 32 -b:v 0 -c:a libopus -b:a 128k",
            ),
            mk(
                "Custom 9",
                "_custom9",
                "mkv",
                "-c:v ffv1 -level 3 -c:a flac",
            ),
            mk(
                "Custom 10",
                "_custom10",
                "mp4",
                "-c:v libx264 -crf 20 -pix_fmt yuv420p -c:a aac -b:a 192k",
            ),
        ]
    }
}

/// Splits a shell-style FFmpeg argument string supporting single and double quotes.
pub fn parse_shell_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut has_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for ch in raw.chars() {
        if escape {
            if in_double && !matches!(ch, '"' | '\\' | '$' | '`') {
                cur.push('\\');
            }
            cur.push(ch);
            has_token = true;
            escape = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escape = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            has_token = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            has_token = true;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if has_token {
                args.push(std::mem::take(&mut cur));
                has_token = false;
            }
        } else {
            cur.push(ch);
            has_token = true;
        }
    }
    if escape {
        cur.push('\\');
        has_token = true;
    }
    if has_token {
        args.push(cur);
    }
    args
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MxfWrapperMode {
    /// Automatically rewrap broadcast MXF outputs with `bmxtranswrap` when bundled/available.
    #[default]
    AutoBmx,
    /// Use FFmpeg's built-in MXF muxer directly without running `bmxtranswrap`.
    FfmpegOnly,
    /// Force `bmxtranswrap -t op1a` (SMPTE OP1a).
    BmxOp1a,
    /// Force `bmxtranswrap -t rdd9` (Sony XDCAM / SMPTE RDD 9).
    BmxRdd9,
    /// Force `bmxtranswrap -t as11op1a` (AMWA AS-11 OP1a).
    BmxAs11Op1a,
    /// Force `bmxtranswrap -t avid` (Avid OP-Atom).
    BmxAvidOpAtom,
}

impl MxfWrapperMode {
    pub const ALL: &'static [Self] = &[
        Self::AutoBmx,
        Self::FfmpegOnly,
        Self::BmxOp1a,
        Self::BmxRdd9,
        Self::BmxAs11Op1a,
        Self::BmxAvidOpAtom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AutoBmx => "Auto (bmxtools)",
            Self::FfmpegOnly => "FFmpeg MXF",
            Self::BmxOp1a => "bmx OP1a",
            Self::BmxRdd9 => "bmx RDD 9",
            Self::BmxAs11Op1a => "bmx AS-11",
            Self::BmxAvidOpAtom => "bmx Avid OP-Atom",
        }
    }

    /// Resolves the `bmxtranswrap -t <type>` flavor for a given preset, or `None` for FFmpeg-only.
    pub fn bmx_type_for_preset(self, preset: ExportPreset) -> Option<&'static str> {
        match self {
            Self::FfmpegOnly => None,
            Self::BmxOp1a => Some("op1a"),
            Self::BmxRdd9 => Some("rdd9"),
            Self::BmxAs11Op1a => Some("as11op1a"),
            Self::BmxAvidOpAtom => Some("avid"),
            Self::AutoBmx => match preset {
                ExportPreset::XdcamHd422 => Some("rdd9"),
                ExportPreset::TvAvcIntra | ExportPreset::DnxHr => Some("op1a"),
                _ => None,
            },
        }
    }
}

fn default_dcp_fps() -> u32 {
    24
}

fn default_dcp_bitrate_mbps() -> u32 {
    200
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Vp9Container {
    #[default]
    WebM,
    Mkv,
}

impl Vp9Container {
    pub const ALL: &'static [Self] = &[Self::WebM, Self::Mkv];

    pub fn label(self) -> &'static str {
        match self {
            Self::WebM => "WebM",
            Self::Mkv => "MKV",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::WebM => "webm",
            Self::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Vp9BitDepth {
    #[default]
    Bit8,
    Bit10,
}

impl Vp9BitDepth {
    pub const ALL: &'static [Self] = &[Self::Bit8, Self::Bit10];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bit8 => "8-bit",
            Self::Bit10 => "10-bit",
        }
    }

    pub fn pixel_format(self) -> &'static str {
        match self {
            Self::Bit8 => "yuv420p",
            Self::Bit10 => "yuv420p10le",
        }
    }

    pub fn profile(self) -> &'static str {
        match self {
            Self::Bit8 => "0",
            Self::Bit10 => "2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Vp9Speed {
    Fast,
    #[default]
    Balanced,
    Slow,
}

impl Vp9Speed {
    pub const ALL: &'static [Self] = &[Self::Fast, Self::Balanced, Self::Slow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Balanced => "Balanced",
            Self::Slow => "Slow (Best)",
        }
    }

    pub fn ffmpeg_args(self) -> &'static [&'static str] {
        match self {
            Self::Fast => &["-cpu-used", "4"],
            Self::Balanced => &["-cpu-used", "2"],
            Self::Slow => &["-cpu-used", "0", "-deadline", "good"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CineFormProfile {
    #[default]
    Yuv422,
    Rgb444,
    Rgba4444,
}

impl CineFormProfile {
    pub const ALL: &'static [Self] = &[Self::Yuv422, Self::Rgb444, Self::Rgba4444];

    pub fn label(self) -> &'static str {
        match self {
            Self::Yuv422 => "10-bit 4:2:2 YUV",
            Self::Rgb444 => "12-bit 4:4:4 RGB",
            Self::Rgba4444 => "12-bit 4:4:4:4 RGBA",
        }
    }

    pub fn pixel_format(self) -> &'static str {
        match self {
            Self::Yuv422 => "yuv422p10le",
            Self::Rgb444 => "gbrp12le",
            Self::Rgba4444 => "gbrap12le",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CineFormQuality {
    Low,
    Medium,
    High,
    #[default]
    FilmScan1,
    FilmScan2,
    FilmScan3,
    FilmScan3Plus,
}

impl CineFormQuality {
    pub const ALL: &'static [Self] = &[
        Self::Low,
        Self::Medium,
        Self::High,
        Self::FilmScan1,
        Self::FilmScan2,
        Self::FilmScan3,
        Self::FilmScan3Plus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::FilmScan1 => "Film Scan 1",
            Self::FilmScan2 => "Film Scan 2",
            Self::FilmScan3 => "Film Scan 3",
            Self::FilmScan3Plus => "Film Scan 3+",
        }
    }

    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::FilmScan1 => "film1",
            Self::FilmScan2 => "film2",
            Self::FilmScan3 => "film3",
            Self::FilmScan3Plus => "film3+",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum XdcamFormat {
    #[default]
    I50_1080,
    P25_1080,
    I5994_1080,
    P2997_1080,
    P50_720,
    P5994_720,
}

impl XdcamFormat {
    pub const ALL: &'static [Self] = &[
        Self::I50_1080,
        Self::P25_1080,
        Self::I5994_1080,
        Self::P2997_1080,
        Self::P50_720,
        Self::P5994_720,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::I50_1080 => "1080i50",
            Self::P25_1080 => "1080p25",
            Self::I5994_1080 => "1080i59.94",
            Self::P2997_1080 => "1080p29.97",
            Self::P50_720 => "720p50",
            Self::P5994_720 => "720p59.94",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::P50_720 | Self::P5994_720 => (1280, 720),
            _ => (1920, 1080),
        }
    }

    pub fn frame_rate(self) -> &'static str {
        match self {
            Self::I50_1080 | Self::P25_1080 => "25",
            Self::I5994_1080 | Self::P2997_1080 => "30000/1001",
            Self::P50_720 => "50",
            Self::P5994_720 => "60000/1001",
        }
    }

    pub fn field_rate(self) -> Option<&'static str> {
        match self {
            Self::I50_1080 => Some("50"),
            Self::I5994_1080 => Some("60000/1001"),
            _ => None,
        }
    }

    pub fn is_interlaced(self) -> bool {
        self.field_rate().is_some()
    }

    pub fn gop_size(self) -> u32 {
        match self {
            Self::I50_1080 | Self::P25_1080 | Self::P50_720 => 12,
            Self::I5994_1080 | Self::P2997_1080 | Self::P5994_720 => 15,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AvcIntraClass {
    Class50,
    #[default]
    Class100,
    Class200,
}

impl AvcIntraClass {
    pub const ALL: &'static [Self] = &[Self::Class50, Self::Class100, Self::Class200];

    pub fn label(self) -> &'static str {
        match self {
            Self::Class50 => "AVC-Intra 50",
            Self::Class100 => "AVC-Intra 100",
            Self::Class200 => "AVC-Intra 200",
        }
    }

    pub fn class_number(self) -> u32 {
        match self {
            Self::Class50 => 50,
            Self::Class100 => 100,
            Self::Class200 => 200,
        }
    }

    pub fn bitrate(self) -> &'static str {
        match self {
            Self::Class50 => "50M",
            Self::Class100 => "100M",
            Self::Class200 => "200M",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AvcIntraAudioChannels {
    Ch4,
    #[default]
    Ch8,
    Ch16,
}

impl AvcIntraAudioChannels {
    pub const ALL: &'static [Self] = &[Self::Ch4, Self::Ch8, Self::Ch16];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ch4 => "4 ch PCM",
            Self::Ch8 => "8 ch PCM",
            Self::Ch16 => "16 ch PCM",
        }
    }

    pub fn count(self) -> u32 {
        match self {
            Self::Ch4 => 4,
            Self::Ch8 => 8,
            Self::Ch16 => 16,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum XdcamAudioChannels {
    Ch4,
    #[default]
    Ch8,
}

impl XdcamAudioChannels {
    pub const ALL: &'static [Self] = &[Self::Ch4, Self::Ch8];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ch4 => "4 ch PCM",
            Self::Ch8 => "8 ch PCM",
        }
    }

    pub fn count(self) -> u32 {
        match self {
            Self::Ch4 => 4,
            Self::Ch8 => 8,
        }
    }
}

/// Encoder settings that the H.264, H.265 and AV1 presets each keep for themselves
/// (Swift stores them per codec, `PresetSettingsView.swift:805-1240`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebCodecSettings {
    pub hardware_accel: HardwareAccel,
    pub container: CodecContainer,
    pub resolution_limit: CodecResolutionLimit,
    pub quality: CodecQualityLevel,
    pub speed: EncodingSpeed,
    pub audio_format: CodecAudioFormat,
    pub audio_bitrate: AudioBitrate,
}

impl Default for WebCodecSettings {
    fn default() -> Self {
        Self {
            hardware_accel: HardwareAccel::Software,
            container: CodecContainer::Mp4,
            resolution_limit: CodecResolutionLimit::Unlimited,
            quality: CodecQualityLevel::Good,
            speed: EncodingSpeed::Medium,
            audio_format: CodecAudioFormat::Aac,
            audio_bitrate: AudioBitrate::K192,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetOptions {
    /// Shared encoder fields. H.264, H.265 and AV1 read their own [`WebCodecSettings`]
    /// instead (see [`PresetOptions::web_codec`]); these still drive VP9 (quality,
    /// resolution limit, audio bitrate), the encoder for ProRes / HEVC Proxy / merge
    /// conformance, and seed the per-codec settings of older settings files.
    pub hardware_accel: HardwareAccel,
    pub container: CodecContainer,
    pub resolution_limit: CodecResolutionLimit,
    pub quality: CodecQualityLevel,
    pub speed: EncodingSpeed,
    pub audio_format: CodecAudioFormat,
    pub audio_bitrate: AudioBitrate,
    pub prores_profile: ProResProfile,
    pub dnxhr_profile: DnxHrProfile,
    pub dnxhr_container: DnxHrContainer,
    #[serde(default)]
    pub vp9_container: Vp9Container,
    #[serde(default)]
    pub vp9_bit_depth: Vp9BitDepth,
    #[serde(default)]
    pub vp9_speed: Vp9Speed,
    #[serde(default)]
    pub cineform_profile: CineFormProfile,
    #[serde(default)]
    pub cineform_quality: CineFormQuality,
    #[serde(default)]
    pub xdcam_format: XdcamFormat,
    #[serde(default)]
    pub xdcam_audio_channels: XdcamAudioChannels,
    #[serde(default)]
    pub avc_intra_class: AvcIntraClass,
    #[serde(default)]
    pub avc_intra_audio_channels: AvcIntraAudioChannels,
    pub tv_resolution: TvResolutionLimit,
    pub tv_framerate: TvFramerateMode,
    #[serde(default)]
    pub mxf_wrapper: MxfWrapperMode,
    pub proxy_codec: ProxyCodec,
    pub proxy_resolution: ProxyResolutionLimit,
    pub stream_copy_container: StreamCopyContainer,
    pub audio_only_format: AudioOnlyFormat,
    #[serde(default)]
    pub audio_only_wav_bit_depth: WavBitDepth,
    #[serde(default)]
    pub av1_tune: Av1Tune,
    /// SVT-AV1 film grain synthesis level (`0..=50`, `0` = off).
    #[serde(default)]
    pub av1_film_grain: u8,
    /// SVT-AV1 denoise before film grain synthesis (`film-grain-denoise=1`).
    #[serde(default)]
    pub av1_film_grain_denoise: bool,
    /// SVT-AV1 sharpness (`-7..=7`, `0` = default).
    #[serde(default)]
    pub av1_sharpness: i8,
    /// SVT-AV1 variance boost strength (`0` = off, `1..=4` = low..octile).
    #[serde(default)]
    pub av1_variance_boost: u8,
    /// SVT-AV1 variance boost curve (`0..=4`, default `0`).
    #[serde(default)]
    pub av1_variance_boost_curve: u8,
    /// SVT-AV1 fast-decode mode (`fast-decode=1`).
    #[serde(default)]
    pub av1_fast_decode: bool,
    pub animated_still_format: AnimatedStillFormat,
    #[serde(default)]
    pub animated_still: AnimatedStillOptions,
    pub preserve_metadata: bool,
    /// Optional per-preset metadata preservation overrides keyed by `ExportPreset::settings_key()`.
    #[serde(default)]
    pub preserve_metadata_overrides: BTreeMap<String, bool>,
    /// Presets (by `ExportPreset::settings_key()`) that write a `_matte` sidecar when the
    /// source's alpha would be lost (Swift `matteSidecar.<preset>`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub matte_sidecar_presets: BTreeSet<String>,
    #[serde(default = "CustomPresetSlot::defaults")]
    pub custom_slots: Vec<CustomPresetSlot>,
    #[serde(default)]
    pub loudness: LoudnessConfig,
    #[serde(default)]
    pub waveform_style: WaveformStyle,
    #[serde(default)]
    pub waveform_color: WaveformColor,
    #[serde(default)]
    pub waveform_gradient_color: Option<WaveformColor>,
    /// Optional custom 6-digit hex color (`#RRGGBB`) for waveform foreground.
    #[serde(default)]
    pub waveform_custom_fg_hex: Option<String>,
    /// Optional custom 6-digit hex color (`#RRGGBB`) for waveform foreground gradient end.
    #[serde(default)]
    pub waveform_custom_fg_gradient_hex: Option<String>,
    /// Optional custom 6-digit hex color (`#RRGGBB`) for waveform solid background.
    #[serde(default)]
    pub waveform_custom_bg_hex: Option<String>,
    /// Optional custom 6-digit hex color (`#RRGGBB`) for waveform background gradient end.
    #[serde(default)]
    pub waveform_custom_bg_gradient_hex: Option<String>,
    #[serde(default)]
    pub waveform_transparent: bool,
    #[serde(default)]
    pub waveform_resolution: WaveformResolution,
    #[serde(default = "default_waveform_opacity")]
    pub waveform_opacity: f32,
    #[serde(default = "default_waveform_fps")]
    pub waveform_fps: u32,
    #[serde(default = "default_waveform_bands")]
    pub waveform_bands: usize,
    /// How frequency ranges map to bands in native waveform videos (Swift default: Mel).
    #[serde(default)]
    pub waveform_frequency_distribution: crate::spectrum::FrequencyDistribution,
    #[serde(default)]
    pub waveform_normalize: bool,
    #[serde(default)]
    pub av2: Av2Settings,
    #[serde(default)]
    pub image_sequence_format: ImageSequenceFormat,
    /// JPEG quality for Image Sequence exports (`1..=31`, lower = higher quality, default `2`).
    #[serde(default = "default_img_seq_jpeg_q")]
    pub image_sequence_jpeg_quality: u8,
    /// Frame number zero-padding width (`4..=8`, default `5` -> `%05d`).
    #[serde(default = "default_img_seq_padding")]
    pub image_sequence_padding: u8,
    #[serde(default)]
    pub dcp_resolution: DcpResolution,
    #[serde(default = "default_dcp_fps")]
    pub dcp_fps: u32,
    #[serde(default = "default_dcp_bitrate_mbps")]
    pub dcp_max_bitrate_mbps: u32,
    /// Keep intermediate JP2 / PCM files alongside finished DCP package.
    #[serde(default)]
    pub dcp_keep_intermediate_files: bool,
    #[serde(default)]
    pub imf_profile: ImfProfile,
    /// Keep intermediate essence files alongside finished IMF package.
    #[serde(default)]
    pub imf_keep_intermediate_files: bool,
    /// H.264 preset settings. `None` only in settings written before codecs had their own
    /// settings; [`PresetOptions::migrate_web_codec_settings`] seeds it from the shared fields.
    /// Read through [`PresetOptions::web_codec`], which falls back to the shared fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h264: Option<WebCodecSettings>,
    /// H.265 preset settings (see `h264`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h265: Option<WebCodecSettings>,
    /// AV1 preset settings (see `h264`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub av1: Option<WebCodecSettings>,
    /// Audio Only bitrate for AAC, MP4 (AAC), MP3 and Opus. `None` in settings written when
    /// Audio Only used the shared `audio_bitrate`; seeded from it on load. Read it through
    /// [`PresetOptions::effective_audio_only_bitrate`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_only_bitrate: Option<AudioBitrate>,
    /// Audio codec for the Audio Only preset's MP4 format.
    #[serde(default)]
    pub audio_only_mp4_codec: AudioOnlyMp4Codec,
    /// How the picture is fitted into the DCP container.
    #[serde(default)]
    pub dcp_scaling_mode: DcpScalingMode,
    /// Keep the DCP picture's JPEG 2000 frames as an image sequence.
    #[serde(default)]
    pub dcp_keep_jp2_frames: bool,
    /// IMF raster; "Same as Source" keeps the source size.
    #[serde(default)]
    pub imf_resolution: ImfResolution,
    /// IMF frame rate; "Same as Source" keeps the source rate.
    #[serde(default)]
    pub imf_frame_rate: ImfFrameRate,
    /// IMF colour tags; "Same as Source" writes none.
    #[serde(default)]
    pub imf_color: ImfColorEncoding,
    /// IMF App 2E JPEG 2000 bitrate in Mb/s.
    #[serde(default = "default_imf_j2k_bitrate_mbps")]
    pub imf_j2k_bitrate_mbps: u32,
    /// Fit or Fill when `imf_resolution` changes the raster.
    #[serde(default)]
    pub imf_scaling_mode: DcpScalingMode,
    /// Size the waveform video from an aspect ratio and short edge instead of
    /// `waveform_resolution` (Swift's Output › Aspect ratio × Short edge).
    #[serde(default)]
    pub waveform_custom_size: bool,
    #[serde(default)]
    pub waveform_aspect_ratio: WaveformAspectRatio,
    #[serde(default = "default_waveform_short_edge")]
    pub waveform_short_edge: u32,
}

fn default_imf_j2k_bitrate_mbps() -> u32 {
    200
}

/// Parses a 6-digit hex RGB color string (`#RRGGBB` or `RRGGBB`) into `(r, g, b)`.
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
    let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
    let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
    Some((r, g, b))
}

impl PresetOptions {
    /// Returns whether original container/stream metadata should be preserved for `preset`.
    /// Checks per-preset override first, then falls back to global `preserve_metadata`.
    pub fn preserves_metadata_for(&self, preset: ExportPreset) -> bool {
        self.preserve_metadata_overrides
            .get(preset.settings_key())
            .copied()
            .unwrap_or(self.preserve_metadata)
    }

    /// Whether `preset` writes a matte sidecar when the source's alpha would be lost.
    pub fn exports_matte_sidecar_for(&self, preset: ExportPreset) -> bool {
        preset.supports_matte_sidecar() && self.matte_sidecar_presets.contains(preset.settings_key())
    }

    pub fn set_matte_sidecar_for(&mut self, preset: ExportPreset, enabled: bool) {
        let key = preset.settings_key().to_string();
        if enabled {
            self.matte_sidecar_presets.insert(key);
        } else {
            self.matte_sidecar_presets.remove(&key);
        }
    }

    /// Sets a per-preset metadata preservation override.
    pub fn set_preserve_metadata_for(&mut self, preset: ExportPreset, preserve: bool) {
        self.preserve_metadata_overrides
            .insert(preset.settings_key().to_string(), preserve);
    }

    /// Resolved foreground RGB color for Waveform Video (custom hex override or enum preset).
    pub fn effective_waveform_fg_rgb(&self) -> (u8, u8, u8) {
        self.waveform_custom_fg_hex
            .as_deref()
            .and_then(parse_hex_rgb)
            .unwrap_or_else(|| self.waveform_color.rgb())
    }

    /// Resolved optional foreground gradient end RGB color for Waveform Video.
    /// Waveform video frame size: the custom aspect ratio × short edge when enabled,
    /// otherwise the fixed `waveform_resolution` preset.
    pub fn waveform_dimensions(&self) -> (u32, u32) {
        if self.waveform_custom_size {
            self.waveform_aspect_ratio
                .size_for_short_edge(self.waveform_short_edge)
        } else {
            self.waveform_resolution.dimensions()
        }
    }

    pub fn effective_waveform_fg_gradient_rgb(&self) -> Option<(u8, u8, u8)> {
        self.waveform_custom_fg_gradient_hex
            .as_deref()
            .and_then(parse_hex_rgb)
            .or_else(|| self.waveform_gradient_color.map(WaveformColor::rgb))
    }

    /// Resolved background RGB color for Waveform Video (defaults to `#0A0B0F`).
    pub fn effective_waveform_bg_rgb(&self) -> (u8, u8, u8) {
        self.waveform_custom_bg_hex
            .as_deref()
            .and_then(parse_hex_rgb)
            .unwrap_or((10, 11, 15))
    }

    /// Resolved optional background gradient end RGB color for Waveform Video.
    pub fn effective_waveform_bg_gradient_rgb(&self) -> Option<(u8, u8, u8)> {
        self.waveform_custom_bg_gradient_hex
            .as_deref()
            .and_then(parse_hex_rgb)
    }

    /// Ensures all 10 custom preset slots exist (backwards compatibility for saved 5-slot configs).
    pub fn ensure_custom_slots(&mut self) {
        let defaults = CustomPresetSlot::defaults();
        while self.custom_slots.len() < defaults.len() {
            let idx = self.custom_slots.len();
            self.custom_slots.push(defaults[idx].clone());
        }
    }

    /// The shared encoder fields as a [`WebCodecSettings`] value.
    fn shared_web_codec(&self) -> WebCodecSettings {
        WebCodecSettings {
            hardware_accel: self.hardware_accel,
            container: self.container,
            resolution_limit: self.resolution_limit,
            quality: self.quality,
            speed: self.speed,
            audio_format: self.audio_format,
            audio_bitrate: self.audio_bitrate,
        }
    }

    fn set_shared_web_codec(&mut self, codec: WebCodecSettings) {
        self.hardware_accel = codec.hardware_accel;
        self.container = codec.container;
        self.resolution_limit = codec.resolution_limit;
        self.quality = codec.quality;
        self.speed = codec.speed;
        self.audio_format = codec.audio_format;
        self.audio_bitrate = codec.audio_bitrate;
    }

    fn web_codec_slot(&self, preset: ExportPreset) -> Option<&Option<WebCodecSettings>> {
        match preset {
            ExportPreset::H264 => Some(&self.h264),
            ExportPreset::H265 => Some(&self.h265),
            ExportPreset::Av1 => Some(&self.av1),
            _ => None,
        }
    }

    /// Encoder settings used by `preset`: its own settings for H.264, H.265 and AV1
    /// (falling back to the shared fields if they were never seeded), otherwise the shared fields.
    pub fn web_codec(&self, preset: ExportPreset) -> WebCodecSettings {
        self.web_codec_slot(preset)
            .copied()
            .flatten()
            .unwrap_or_else(|| self.shared_web_codec())
    }

    /// Mutable per-codec settings for H.264, H.265 or AV1; `None` for every other preset.
    pub fn web_codec_mut(&mut self, preset: ExportPreset) -> Option<&mut WebCodecSettings> {
        let shared = self.shared_web_codec();
        let slot = match preset {
            ExportPreset::H264 => &mut self.h264,
            ExportPreset::H265 => &mut self.h265,
            ExportPreset::Av1 => &mut self.av1,
            _ => return None,
        };
        Some(slot.get_or_insert(shared))
    }

    /// Applies `edit` to the shared fields and to the H.264, H.265 and AV1 settings, for
    /// one-off overrides (MCP, CLI) that should hold whichever of these presets is used.
    pub fn edit_all_web_codecs(&mut self, edit: impl Fn(&mut WebCodecSettings)) {
        let mut shared = self.shared_web_codec();
        edit(&mut shared);
        for preset in [ExportPreset::H264, ExportPreset::H265, ExportPreset::Av1] {
            if let Some(codec) = self.web_codec_mut(preset) {
                edit(codec);
            }
        }
        self.set_shared_web_codec(shared);
    }

    /// Post-load migrations for fields that used to fall back to the shared encoder fields.
    pub fn migrate_after_load(&mut self) {
        self.migrate_web_codec_settings();
        self.audio_only_bitrate.get_or_insert(self.audio_bitrate);
    }

    /// Audio Only bitrate, falling back to the shared bitrate it used before it had its own.
    pub fn effective_audio_only_bitrate(&self) -> AudioBitrate {
        self.audio_only_bitrate.unwrap_or(self.audio_bitrate)
    }

    /// Post-load migration: settings written before H.264, H.265 and AV1 had their own
    /// settings only have the shared fields, so seed each missing codec from them. Also
    /// resolves each codec's encoder to one available on this OS, as is done for the
    /// shared encoder, so a synced macOS VideoToolbox choice falls back to software.
    fn migrate_web_codec_settings(&mut self) {
        let shared = self.shared_web_codec();
        for slot in [&mut self.h264, &mut self.h265, &mut self.av1] {
            let codec = slot.get_or_insert(shared);
            codec.hardware_accel = codec.hardware_accel.effective_for_current_platform();
        }
        // There is no VideoToolbox AV1 encoder; the command builder already uses SVT-AV1
        // for it, so show that choice in the settings instead of an unlisted one.
        if let Some(av1) = &mut self.av1
            && av1.hardware_accel == HardwareAccel::VideoToolbox
        {
            av1.hardware_accel = HardwareAccel::Software;
        }
    }

    /// Copies the machine-local H.264, H.265 and AV1 encoder choices from `local`, so
    /// settings sync and backup import never switch this machine's hardware encoders.
    pub fn copy_web_codec_hardware_from(&mut self, local: &PresetOptions) {
        for preset in [ExportPreset::H264, ExportPreset::H265, ExportPreset::Av1] {
            let local_hw = local.web_codec(preset).hardware_accel;
            if let Some(codec) = self.web_codec_mut(preset) {
                codec.hardware_accel = local_hw;
            }
        }
    }

    /// Whose per-codec settings `preset` encodes with: its own for H.264, H.265 and AV1.
    /// Waveform Video (libx264 + AAC) and Stream Copy (AAC when audio must be re-encoded)
    /// use H.264's, and TV HEVC merges use H.265's, as they did while every codec shared
    /// one set of fields. VP9, ProRes and Proxy keep reading the shared fields.
    fn encoder_settings_preset(preset: ExportPreset) -> Option<ExportPreset> {
        match preset {
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 => Some(preset),
            ExportPreset::WaveformVideo | ExportPreset::StreamCopy => Some(ExportPreset::H264),
            ExportPreset::TvHevc => Some(ExportPreset::H265),
            _ => None,
        }
    }

    /// Returns options where the shared encoder fields hold the per-codec settings
    /// `preset` encodes with (see [`Self::encoder_settings_preset`]), so command builders
    /// and their helpers read the right codec's values. Borrows `self` unchanged for
    /// presets that use the shared fields.
    pub fn resolved_for(&self, preset: ExportPreset) -> Cow<'_, PresetOptions> {
        let slot = Self::encoder_settings_preset(preset).and_then(|p| self.web_codec_slot(p));
        match slot {
            Some(Some(codec)) if *codec != self.shared_web_codec() => {
                let mut resolved = self.clone();
                resolved.set_shared_web_codec(*codec);
                Cow::Owned(resolved)
            }
            _ => Cow::Borrowed(self),
        }
    }

    /// Returns a human-readable resolution tag (e.g. `"1080p"`, `"4K"`) for the active preset's
    /// configured resolution limit, for use in `{resolution}` filename templates.
    pub fn effective_resolution_label(&self, preset: ExportPreset) -> Option<String> {
        match preset {
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 | ExportPreset::Vp9 => self
                .web_codec(preset)
                .resolution_limit
                .max_short_edge()
                .map(|h| format!("{h}p")),
            ExportPreset::Av2 => self
                .av2
                .resolution_limit
                .max_short_edge()
                .map(|h| format!("{h}p")),
            ExportPreset::Proxy => self
                .proxy_resolution
                .max_short_edge()
                .map(|h| format!("{h}p")),
            ExportPreset::TvHevc | ExportPreset::TvAvcIntra => self
                .tv_resolution
                .dimensions()
                .map(|(_, h)| format!("{h}p")),
            ExportPreset::XdcamHd422 => Some(self.xdcam_format.label().to_string()),
            ExportPreset::WaveformVideo => {
                let (_, h) = self.waveform_dimensions();
                Some(format!("{h}p"))
            }
            ExportPreset::Dcp => Some(self.dcp_resolution.label().to_string()),
            ExportPreset::VideoLoop | ExportPreset::VideoLoopWithSound => Some("1080p".to_string()),
            _ => None,
        }
    }
}

/// Resolves a user-supplied preset name, alias, file suffix, or custom slot label into an
/// `ExportPreset`. Shared across CLI (`amc-app`), MCP (`amc-mcp`), and UI.
pub fn parse_preset_name(raw: &str, options: &PresetOptions) -> Option<ExportPreset> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed.to_ascii_lowercase().replace([' ', '-', '_'], "");
    for &p in ExportPreset::ALL {
        let disp = p
            .display_name()
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "");
        let resolved = p
            .resolved_display_name(options)
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "");
        let dbg = format!("{p:?}").to_ascii_lowercase();
        let suffix = p
            .file_suffix(options)
            .trim_start_matches('_')
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "");
        if norm == disp || norm == resolved || norm == dbg || (!suffix.is_empty() && norm == suffix)
        {
            return Some(p);
        }
    }
    match norm.as_str() {
        "hevc" | "x265" | "h.265" => Some(ExportPreset::H265),
        "x264" | "h.264" | "avc" => Some(ExportPreset::H264),
        "copy" | "remux" | "streamcopy" => Some(ExportPreset::StreamCopy),
        "audio" | "audioonly" => Some(ExportPreset::AudioOnly),
        "loop" | "videoloop" => Some(ExportPreset::VideoLoop),
        "loopaudio" | "loopsound" | "videoloopwithsound" => Some(ExportPreset::VideoLoopWithSound),
        "ffv1" | "lossless" => Some(ExportPreset::LosslessFfv1),
        "tv" | "tvhevc" => Some(ExportPreset::TvHevc),
        "avcintra" | "tvavcintra" => Some(ExportPreset::TvAvcIntra),
        "xdcam" | "xdcamhd" | "xdcamhd422" => Some(ExportPreset::XdcamHd422),
        "gif" | "webp" | "avif" | "apng" | "animatedstill" => Some(ExportPreset::AnimatedStill),
        "waveform" | "waveformvideo" => Some(ExportPreset::WaveformVideo),
        "sequence" | "imagesequence" | "imgseq" => Some(ExportPreset::ImageSequence),
        _ => None,
    }
}

impl Default for PresetOptions {
    fn default() -> Self {
        Self {
            hardware_accel: HardwareAccel::Software,
            container: CodecContainer::Mp4,
            resolution_limit: CodecResolutionLimit::Unlimited,
            quality: CodecQualityLevel::Good,
            speed: EncodingSpeed::Medium,
            audio_format: CodecAudioFormat::Aac,
            audio_bitrate: AudioBitrate::K192,
            prores_profile: ProResProfile::Standard,
            dnxhr_profile: DnxHrProfile::Hq,
            dnxhr_container: DnxHrContainer::Mov,
            vp9_container: Vp9Container::default(),
            vp9_bit_depth: Vp9BitDepth::default(),
            vp9_speed: Vp9Speed::default(),
            cineform_profile: CineFormProfile::default(),
            cineform_quality: CineFormQuality::default(),
            xdcam_format: XdcamFormat::default(),
            xdcam_audio_channels: XdcamAudioChannels::default(),
            avc_intra_class: AvcIntraClass::default(),
            avc_intra_audio_channels: AvcIntraAudioChannels::default(),
            tv_resolution: TvResolutionLimit::R1080,
            tv_framerate: TvFramerateMode::P50,
            mxf_wrapper: MxfWrapperMode::default(),
            proxy_codec: ProxyCodec::ProRes,
            proxy_resolution: ProxyResolutionLimit::R1080,
            stream_copy_container: StreamCopyContainer::KeepCurrent,
            audio_only_format: AudioOnlyFormat::Wav,
            audio_only_wav_bit_depth: WavBitDepth::Bit24,
            av1_tune: Av1Tune::Vq,
            av1_film_grain: 0,
            av1_film_grain_denoise: false,
            av1_sharpness: 0,
            av1_variance_boost: 0,
            av1_variance_boost_curve: 0,
            av1_fast_decode: false,
            animated_still_format: AnimatedStillFormat::Gif,
            animated_still: AnimatedStillOptions::default(),
            preserve_metadata: true,
            preserve_metadata_overrides: BTreeMap::new(),
            matte_sidecar_presets: BTreeSet::new(),
            custom_slots: CustomPresetSlot::defaults(),
            loudness: LoudnessConfig::default(),
            waveform_style: WaveformStyle::default(),
            waveform_color: WaveformColor::default(),
            waveform_gradient_color: None,
            waveform_custom_fg_hex: None,
            waveform_custom_fg_gradient_hex: None,
            waveform_custom_bg_hex: None,
            waveform_custom_bg_gradient_hex: None,
            waveform_transparent: false,
            waveform_resolution: WaveformResolution::default(),
            waveform_opacity: default_waveform_opacity(),
            waveform_fps: default_waveform_fps(),
            waveform_bands: default_waveform_bands(),
            waveform_frequency_distribution: Default::default(),
            waveform_normalize: false,
            av2: Av2Settings::default(),
            image_sequence_format: ImageSequenceFormat::default(),
            image_sequence_jpeg_quality: default_img_seq_jpeg_q(),
            image_sequence_padding: default_img_seq_padding(),
            dcp_resolution: DcpResolution::default(),
            dcp_fps: default_dcp_fps(),
            dcp_max_bitrate_mbps: default_dcp_bitrate_mbps(),
            dcp_keep_intermediate_files: false,
            imf_profile: ImfProfile::default(),
            imf_keep_intermediate_files: false,
            h264: Some(WebCodecSettings::default()),
            h265: Some(WebCodecSettings::default()),
            av1: Some(WebCodecSettings::default()),
            audio_only_bitrate: Some(AudioBitrate::K192),
            audio_only_mp4_codec: AudioOnlyMp4Codec::Aac,
            dcp_scaling_mode: DcpScalingMode::Fit,
            dcp_keep_jp2_frames: false,
            imf_resolution: ImfResolution::Source,
            imf_frame_rate: ImfFrameRate::Source,
            imf_color: ImfColorEncoding::Source,
            imf_j2k_bitrate_mbps: default_imf_j2k_bitrate_mbps(),
            imf_scaling_mode: DcpScalingMode::Fit,
            waveform_custom_size: false,
            waveform_aspect_ratio: WaveformAspectRatio::R16x9,
            waveform_short_edge: default_waveform_short_edge(),
        }
    }
}

fn default_waveform_opacity() -> f32 {
    1.0
}

fn default_waveform_fps() -> u32 {
    30
}

fn default_waveform_bands() -> usize {
    32
}

fn default_img_seq_jpeg_q() -> u8 {
    2
}

fn default_img_seq_padding() -> u8 {
    5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AppSettings;

    const WEB_CODECS: [ExportPreset; 3] = [ExportPreset::H264, ExportPreset::H265, ExportPreset::Av1];

    #[test]
    fn custom_waveform_size_follows_swift_short_edge_rules() {
        let opts = PresetOptions::default();
        assert!(!opts.waveform_custom_size);
        assert_eq!(opts.waveform_dimensions(), WaveformResolution::Fhd1080p.dimensions());
        let cases = [
            (WaveformAspectRatio::R16x9, 1080, (1920, 1080)),
            (WaveformAspectRatio::R9x16, 1080, (1080, 1920)),
            (WaveformAspectRatio::R21x9, 1080, (2520, 1080)),
            (WaveformAspectRatio::R4x3, 480, (640, 480)),
            (WaveformAspectRatio::R2x3, 720, (720, 1080)),
            (WaveformAspectRatio::R1x1, 2160, (2160, 2160)),
            (WaveformAspectRatio::R16x9, 480, (852, 480)),
        ];
        for (aspect, edge, expected) in cases {
            assert_eq!(aspect.size_for_short_edge(edge), expected, "{aspect:?} @ {edge}");
        }
        let custom = PresetOptions {
            waveform_custom_size: true,
            waveform_aspect_ratio: WaveformAspectRatio::R9x16,
            waveform_short_edge: 720,
            ..Default::default()
        };
        assert_eq!(custom.waveform_dimensions(), (720, 1280));
    }

    #[test]
    fn legacy_shared_codec_settings_seed_every_codec_on_load() {
        let legacy = r#"
[preset_options]
hardware_accel = "Nvenc"
container = "Mkv"
resolution_limit = "R1080"
quality = "High"
speed = "Slow"
audio_format = "Opus"
audio_bitrate = "K256"
"#;
        let mut settings: AppSettings = toml::from_str(legacy).expect("legacy TOML parses");
        let opts = &settings.preset_options;
        assert!(opts.h264.is_none() && opts.h265.is_none() && opts.av1.is_none());
        // Before migration, reads already fall back to the shared fields.
        assert_eq!(opts.web_codec(ExportPreset::H265).quality, CodecQualityLevel::High);

        settings.migrate_in_place();
        let opts = &settings.preset_options;
        let expected = WebCodecSettings {
            hardware_accel: HardwareAccel::Nvenc.effective_for_current_platform(),
            container: CodecContainer::Mkv,
            resolution_limit: CodecResolutionLimit::R1080,
            quality: CodecQualityLevel::High,
            speed: EncodingSpeed::Slow,
            audio_format: CodecAudioFormat::Opus,
            audio_bitrate: AudioBitrate::K256,
        };
        assert_eq!(opts.h264, Some(expected));
        assert_eq!(opts.h265, Some(expected));
        assert_eq!(opts.av1, Some(expected));
        // The shared fields are kept for VP9 and the other presets that use them.
        assert_eq!(opts.quality, CodecQualityLevel::High);
        assert_eq!(opts.resolution_limit, CodecResolutionLimit::R1080);
        // Audio Only used the shared bitrate before it had its own.
        assert_eq!(opts.audio_only_bitrate, Some(AudioBitrate::K256));
        assert_eq!(opts.audio_only_mp4_codec, AudioOnlyMp4Codec::Aac);
    }

    #[test]
    fn migration_keeps_existing_codec_settings_and_round_trips() {
        let mut opts = PresetOptions::default();
        opts.web_codec_mut(ExportPreset::H265).unwrap().quality = CodecQualityLevel::Compact;
        opts.web_codec_mut(ExportPreset::Av1).unwrap().container = CodecContainer::Mkv;
        let mut settings = AppSettings {
            preset_options: opts,
            ..Default::default()
        };
        let encoded = toml::to_string_pretty(&settings).expect("settings serialize");
        let mut loaded: AppSettings = toml::from_str(&encoded).expect("settings deserialize");
        loaded.migrate_in_place();
        settings.migrate_in_place();
        assert_eq!(loaded.preset_options, settings.preset_options);
        let opts = &loaded.preset_options;
        assert_eq!(opts.web_codec(ExportPreset::H265).quality, CodecQualityLevel::Compact);
        assert_eq!(opts.web_codec(ExportPreset::H264).quality, CodecQualityLevel::Good);
        assert_eq!(opts.web_codec(ExportPreset::Av1).container, CodecContainer::Mkv);
        assert_eq!(opts.web_codec(ExportPreset::H264).container, CodecContainer::Mp4);
    }

    #[test]
    fn editing_one_codec_leaves_the_others_and_shared_fields_alone() {
        let mut opts = PresetOptions::default();
        let before = opts.clone();
        let h265 = opts.web_codec_mut(ExportPreset::H265).unwrap();
        h265.quality = CodecQualityLevel::Compact;
        h265.speed = EncodingSpeed::Slow;
        assert_eq!(opts.web_codec(ExportPreset::H264), before.web_codec(ExportPreset::H264));
        assert_eq!(opts.web_codec(ExportPreset::Av1), before.web_codec(ExportPreset::Av1));
        assert_eq!(opts.web_codec(ExportPreset::Vp9), before.web_codec(ExportPreset::Vp9));
        assert!(opts.web_codec_mut(ExportPreset::Vp9).is_none());

        // A missing codec is seeded from the shared fields on first edit.
        opts.h264 = None;
        opts.quality = CodecQualityLevel::Balanced;
        opts.web_codec_mut(ExportPreset::H264).unwrap().speed = EncodingSpeed::Fast;
        let h264 = opts.web_codec(ExportPreset::H264);
        assert_eq!((h264.quality, h264.speed), (CodecQualityLevel::Balanced, EncodingSpeed::Fast));
    }

    #[test]
    fn resolved_for_copies_codec_settings_into_shared_fields() {
        let mut opts = PresetOptions::default();
        opts.web_codec_mut(ExportPreset::Av1).unwrap().audio_bitrate = AudioBitrate::K320;
        assert!(matches!(opts.resolved_for(ExportPreset::Vp9), Cow::Borrowed(_)));
        assert!(matches!(opts.resolved_for(ExportPreset::H264), Cow::Borrowed(_)));
        let resolved = opts.resolved_for(ExportPreset::Av1);
        assert_eq!(resolved.audio_bitrate, AudioBitrate::K320);
        assert_eq!(resolved.av1, opts.av1);
        assert_eq!(opts.audio_bitrate, AudioBitrate::K192);
    }

    #[test]
    fn presets_without_own_settings_borrow_h264_or_h265_not_vp9() {
        // VP9's pane edits the shared fields.
        let mut opts = PresetOptions {
            audio_bitrate: AudioBitrate::K320,
            quality: CodecQualityLevel::Compact,
            ..Default::default()
        };
        let h264 = opts.web_codec_mut(ExportPreset::H264).unwrap();
        h264.audio_bitrate = AudioBitrate::K128;
        h264.speed = EncodingSpeed::Slow;
        opts.web_codec_mut(ExportPreset::H265).unwrap().quality = CodecQualityLevel::High;

        for preset in [ExportPreset::WaveformVideo, ExportPreset::StreamCopy] {
            let resolved = opts.resolved_for(preset);
            assert_eq!(resolved.audio_bitrate, AudioBitrate::K128, "{preset:?}");
            assert_eq!(resolved.speed, EncodingSpeed::Slow, "{preset:?}");
        }
        assert_eq!(opts.resolved_for(ExportPreset::TvHevc).quality, CodecQualityLevel::High);
        // VP9 and the editing presets keep the shared fields.
        for preset in [ExportPreset::Vp9, ExportPreset::ProRes, ExportPreset::Proxy] {
            assert!(matches!(opts.resolved_for(preset), Cow::Borrowed(_)), "{preset:?}");
        }
    }

    #[test]
    fn edit_all_and_machine_local_hardware_cover_every_codec() {
        let mut opts = PresetOptions {
            h265: None,
            ..Default::default()
        };
        opts.edit_all_web_codecs(|c| c.quality = CodecQualityLevel::High);
        assert_eq!(opts.quality, CodecQualityLevel::High);
        for preset in WEB_CODECS {
            assert_eq!(opts.web_codec(preset).quality, CodecQualityLevel::High);
        }

        let mut local = PresetOptions::default();
        local.web_codec_mut(ExportPreset::H264).unwrap().hardware_accel = HardwareAccel::Qsv;
        let mut incoming = PresetOptions::default();
        incoming.edit_all_web_codecs(|c| c.hardware_accel = HardwareAccel::VideoToolbox);
        incoming.copy_web_codec_hardware_from(&local);
        assert_eq!(incoming.web_codec(ExportPreset::H264).hardware_accel, HardwareAccel::Qsv);
        assert_eq!(incoming.web_codec(ExportPreset::H265).hardware_accel, HardwareAccel::Software);
        assert_eq!(incoming.web_codec(ExportPreset::Av1).hardware_accel, HardwareAccel::Software);
    }
}

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImageSequenceFormat {
    #[default]
    Png,
    Jpeg,
    Tiff,
    Webp,
    Exr,
    Dpx,
    Bmp,
    Tga,
    Sgi,
    Jxl,
    J2k,
}

impl ImageSequenceFormat {
    pub const ALL: &'static [Self] = &[
        Self::Png,
        Self::Jpeg,
        Self::Tiff,
        Self::Webp,
        Self::Exr,
        Self::Dpx,
        Self::Bmp,
        Self::Tga,
        Self::Sgi,
        Self::Jxl,
        Self::J2k,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG (Lossless)",
            Self::Jpeg => "JPEG (HQ)",
            Self::Tiff => "TIFF (16-bit)",
            Self::Webp => "WebP",
            Self::Exr => "OpenEXR",
            Self::Dpx => "DPX (10-bit)",
            Self::Bmp => "BMP",
            Self::Tga => "TGA (Targa)",
            Self::Sgi => "SGI",
            Self::Jxl => "JPEG XL",
            Self::J2k => "JPEG 2000",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
            Self::Webp => "webp",
            Self::Exr => "exr",
            Self::Dpx => "dpx",
            Self::Bmp => "bmp",
            Self::Tga => "tga",
            Self::Sgi => "sgi",
            Self::Jxl => "jxl",
            Self::J2k => "jp2",
        }
    }

    pub fn ffmpeg_codec_args(self) -> Vec<String> {
        self.ffmpeg_codec_args_with_quality(2)
    }

    pub fn ffmpeg_codec_args_with_quality(self, jpeg_q: u8) -> Vec<String> {
        match self {
            Self::Png => vec!["-c:v".into(), "png".into()],
            Self::Jpeg => vec![
                "-c:v".into(),
                "mjpeg".into(),
                "-q:v".into(),
                jpeg_q.clamp(1, 31).to_string(),
            ],
            Self::Tiff => vec![
                "-c:v".into(),
                "tiff".into(),
                "-pix_fmt".into(),
                "rgb48le".into(),
            ],
            Self::Webp => vec!["-c:v".into(), "libwebp".into(), "-q:v".into(), "90".into()],
            Self::Exr => vec!["-c:v".into(), "exr".into()],
            Self::Dpx => vec![
                "-c:v".into(),
                "dpx".into(),
                "-pix_fmt".into(),
                "gbrp10be".into(),
            ],
            Self::Bmp => vec!["-c:v".into(), "bmp".into()],
            Self::Tga => vec!["-c:v".into(), "targa".into()],
            Self::Sgi => vec!["-c:v".into(), "sgi".into()],
            Self::Jxl => vec!["-c:v".into(), "libjxl".into()],
            Self::J2k => vec!["-c:v".into(), "libopenjpeg".into()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageSequenceImport {
    pub pattern_path: PathBuf,
    pub start_number: u32,
    #[serde(default)]
    pub end_number: u32,
    pub frame_count: usize,
    pub fps: u32,
    /// Optional fractional frame rate (e.g. `23.976`, `29.97`, `59.94`). Falls back to `fps` when `None`.
    #[serde(default)]
    pub fps_exact: Option<f64>,
    #[serde(default)]
    pub has_gaps: bool,
    #[serde(default)]
    pub total_size_bytes: u64,
    #[serde(default)]
    pub associated_audio_path: Option<PathBuf>,
    pub extension: String,
}

impl ImageSequenceImport {
    pub fn effective_fps(&self) -> f64 {
        self.fps_exact
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or_else(|| self.fps.max(1) as f64)
    }

    pub fn estimated_duration(&self) -> f64 {
        let fps = self.effective_fps();
        (self.frame_count as f64 / fps).max(0.1)
    }

    pub fn short_badge(&self) -> String {
        let fps = self.effective_fps();
        let fps_str = if (fps - fps.round()).abs() < 0.01 {
            format!("{}", fps.round() as u32)
        } else {
            format!("{fps:.3}")
        };
        let gap = if self.has_gaps { " ⚠gaps" } else { "" };
        format!("Seq {}f @ {fps_str}fps{gap}", self.frame_count)
    }

    /// Converts FFmpeg `%0Nd` pattern path into a libmpv `mf://` glob URL for image sequence playback.
    pub fn mpv_mf_url(&self) -> String {
        let raw = self.pattern_path.to_string_lossy();
        let mut glob = String::with_capacity(raw.len());
        let bytes = raw.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'd' {
                    glob.push('*');
                    i = j + 1;
                    continue;
                }
            }
            let ch = raw[i..].chars().next().unwrap_or_default();
            glob.push(ch);
            i += ch.len_utf8();
        }
        format!("mf://{glob}")
    }
}

const IMAGE_SEQ_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "tif", "tiff", "webp", "exr", "dpx", "bmp", "tga", "sgi", "jxl", "jp2",
    "j2k", "j2c",
];

/// Detects a numbered image sequence from any frame inside its directory (e.g. `shot_0001.png`).
pub fn detect_image_sequence(sample_frame: &Path) -> Option<ImageSequenceImport> {
    let raw_ext = sample_frame.extension().and_then(|e| e.to_str())?;
    let ext = raw_ext.to_ascii_lowercase();
    if !IMAGE_SEQ_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    let stem = sample_frame.file_stem()?.to_str()?;
    let digit_start = stem
        .char_indices()
        .rfind(|&(_, c)| !c.is_ascii_digit())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let prefix = &stem[..digit_start];
    let digits = &stem[digit_start..];
    if digits.is_empty() {
        return None;
    }
    let pad_width = digits.len();
    let dir = sample_frame.parent()?;

    let mut numbers: Vec<u32> = Vec::new();
    let mut total_size_bytes = 0u64;
    let mut associated_audio_path: Option<PathBuf> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(e) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        let e_lc = e.to_ascii_lowercase();
        if matches!(e_lc.as_str(), "wav" | "aif" | "aiff" | "flac" | "m4a" | "mp3")
            && associated_audio_path.is_none()
        {
            associated_audio_path = Some(path.clone());
        }
        #[cfg(unix)]
        if e != raw_ext {
            continue;
        }
        #[cfg(not(unix))]
        if !e.eq_ignore_ascii_case(&ext) {
            continue;
        }
        let Some(s) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(rest) = s.strip_prefix(prefix)
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit())
            && let Ok(n) = rest.parse::<u32>()
        {
            numbers.push(n);
            total_size_bytes = total_size_bytes
                .saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
        }
    }

    if numbers.is_empty() {
        return None;
    }
    numbers.sort_unstable();
    let start_number = numbers[0];
    let end_number = *numbers.last().unwrap_or(&start_number);
    let frame_count = numbers.len();
    let expected_span = (end_number as u64).saturating_sub(start_number as u64) + 1;
    let has_gaps = expected_span != frame_count as u64;
    let pattern_name = if pad_width > 1 {
        format!("{prefix}%0{pad_width}d.{raw_ext}")
    } else {
        format!("{prefix}%d.{raw_ext}")
    };

    Some(ImageSequenceImport {
        pattern_path: dir.join(pattern_name),
        start_number,
        end_number,
        frame_count,
        fps: 24,
        fps_exact: Some(24.0),
        has_gaps,
        total_size_bytes,
        associated_audio_path,
        extension: ext,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DcpResolution {
    #[default]
    Flat2K,
    Scope2K,
    Flat4K,
    Scope4K,
}

impl DcpResolution {
    pub const ALL: &'static [Self] = &[
        Self::Flat2K,
        Self::Scope2K,
        Self::Flat4K,
        Self::Scope4K,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat2K => "2K Flat (1998×1080)",
            Self::Scope2K => "2K Scope (2048×858)",
            Self::Flat4K => "4K Flat (3996×2160)",
            Self::Scope4K => "4K Scope (4096×1716)",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Flat2K => (1998, 1080),
            Self::Scope2K => (2048, 858),
            Self::Flat4K => (3996, 2160),
            Self::Scope4K => (4096, 1716),
        }
    }
}

fn default_package_kind() -> String {
    "feature".to_string()
}

fn default_package_issuer() -> String {
    "Aagedal Media Converter".to_string()
}

fn default_audio_language() -> String {
    "en".to_string()
}

/// SMPTE 429-7 DCP ContentKind values (mirrors Swift `DCPContentKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DcpContentKind {
    #[default]
    Feature,
    Trailer,
    Teaser,
    Test,
    Rating,
    Advertisement,
    Short,
    Transitional,
    Psa,
    Policy,
}

impl DcpContentKind {
    pub const ALL: &'static [Self] = &[
        Self::Feature,
        Self::Trailer,
        Self::Teaser,
        Self::Short,
        Self::Advertisement,
        Self::Test,
        Self::Rating,
        Self::Transitional,
        Self::Psa,
        Self::Policy,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Trailer => "trailer",
            Self::Teaser => "teaser",
            Self::Test => "test",
            Self::Rating => "rating",
            Self::Advertisement => "advertisement",
            Self::Short => "short",
            Self::Transitional => "transitional",
            Self::Psa => "psa",
            Self::Policy => "policy",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Feature => "Feature",
            Self::Trailer => "Trailer",
            Self::Teaser => "Teaser",
            Self::Test => "Test",
            Self::Rating => "Rating",
            Self::Advertisement => "Advertisement",
            Self::Short => "Short",
            Self::Transitional => "Transitional",
            Self::Psa => "PSA",
            Self::Policy => "Policy",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "trailer" => Self::Trailer,
            "teaser" => Self::Teaser,
            "test" => Self::Test,
            "rating" => Self::Rating,
            "advertisement" => Self::Advertisement,
            "short" => Self::Short,
            "transitional" => Self::Transitional,
            "psa" => Self::Psa,
            "policy" => Self::Policy,
            _ => Self::Feature,
        }
    }
}

/// Per-item SMPTE DCP metadata overrides (mirrors Swift `DCPItemMetadata` / `DCPMetadataView.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DcpItemMetadata {
    pub content_title: String,
    #[serde(default)]
    pub content_kind: DcpContentKind,
    #[serde(default)]
    pub annotation: String,
    #[serde(default)]
    pub rating_label: String,
    #[serde(default = "default_audio_language")]
    pub audio_language: String,
}

impl Default for DcpItemMetadata {
    fn default() -> Self {
        Self {
            content_title: String::new(),
            content_kind: DcpContentKind::Feature,
            annotation: String::new(),
            rating_label: String::new(),
            audio_language: default_audio_language(),
        }
    }
}

impl DcpItemMetadata {
    pub fn short_badge(&self) -> String {
        let mut parts = vec![format!("DCP: {}", self.content_kind.display_name())];
        if !self.rating_label.trim().is_empty() {
            parts.push(self.rating_label.trim().to_string());
        }
        if !self.audio_language.trim().is_empty() {
            parts.push(self.audio_language.trim().to_ascii_uppercase());
        }
        parts.join(" · ")
    }
}

/// SMPTE ST 2067-3 IMF ContentKind values (mirrors Swift `IMFContentKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImfContentKind {
    #[default]
    Feature,
    Trailer,
    Episode,
    Short,
    Teaser,
    Promo,
    Advertisement,
    Test,
}

impl ImfContentKind {
    pub const ALL: &'static [Self] = &[
        Self::Feature,
        Self::Episode,
        Self::Short,
        Self::Trailer,
        Self::Teaser,
        Self::Promo,
        Self::Advertisement,
        Self::Test,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Trailer => "trailer",
            Self::Episode => "episode",
            Self::Short => "short",
            Self::Teaser => "teaser",
            Self::Promo => "promo",
            Self::Advertisement => "advertisement",
            Self::Test => "test",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Feature => "Feature",
            Self::Trailer => "Trailer",
            Self::Episode => "Episode",
            Self::Short => "Short",
            Self::Teaser => "Teaser",
            Self::Promo => "Promo",
            Self::Advertisement => "Advertisement",
            Self::Test => "Test",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "trailer" => Self::Trailer,
            "episode" => Self::Episode,
            "short" => Self::Short,
            "teaser" => Self::Teaser,
            "promo" => Self::Promo,
            "advertisement" => Self::Advertisement,
            "test" => Self::Test,
            _ => Self::Feature,
        }
    }
}

/// Per-item SMPTE IMF metadata overrides (mirrors Swift `IMFItemMetadata` / `IMFMetadataView.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImfItemMetadata {
    pub content_title: String,
    #[serde(default)]
    pub content_kind: ImfContentKind,
    #[serde(default)]
    pub annotation: String,
    #[serde(default = "default_audio_language")]
    pub audio_language: String,
}

impl Default for ImfItemMetadata {
    fn default() -> Self {
        Self {
            content_title: String::new(),
            content_kind: ImfContentKind::Feature,
            annotation: String::new(),
            audio_language: default_audio_language(),
        }
    }
}

impl ImfItemMetadata {
    pub fn short_badge(&self) -> String {
        let mut parts = vec![format!("IMF: {}", self.content_kind.display_name())];
        if !self.audio_language.trim().is_empty() {
            parts.push(self.audio_language.trim().to_ascii_uppercase());
        }
        parts.join(" · ")
    }
}

/// How the source picture is fitted into the DCP container (Swift `DCPScalingMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DcpScalingMode {
    /// Letterbox or pillarbox to keep the whole picture.
    #[default]
    Fit,
    /// Crop to fill the whole container.
    Fill,
}

impl DcpScalingMode {
    pub const ALL: &'static [Self] = &[Self::Fit, Self::Fill];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit (letterbox/pillarbox)",
            Self::Fill => "Fill (crop to fill)",
        }
    }

    /// FFmpeg filter that scales the picture into a `w`×`h` container.
    pub fn scale_filter(self, w: u32, h: u32) -> String {
        match self {
            Self::Fit => format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black"
            ),
            Self::Fill => {
                format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DcpConfig {
    pub resolution: DcpResolution,
    pub fps: u32,
    pub max_bitrate_mbps: u32,
    pub content_title: String,
    #[serde(default = "default_package_kind")]
    pub content_kind: String,
    #[serde(default = "default_package_issuer")]
    pub issuer: String,
    #[serde(default)]
    pub annotation: String,
    #[serde(default)]
    pub rating_label: String,
    #[serde(default = "default_audio_language")]
    pub audio_language: String,
    #[serde(default)]
    pub keep_intermediate_files: bool,
    #[serde(default)]
    pub scaling_mode: DcpScalingMode,
    /// Also write the picture's JPEG 2000 frames to `jp2/frame_NNNNNN.j2c` in the package
    /// folder, for use as an image sequence.
    #[serde(default)]
    pub keep_jp2_frames: bool,
}

impl Default for DcpConfig {
    fn default() -> Self {
        Self {
            resolution: DcpResolution::Flat2K,
            fps: 24,
            max_bitrate_mbps: 200,
            content_title: "Aagedal_DCP".to_string(),
            content_kind: default_package_kind(),
            issuer: default_package_issuer(),
            annotation: String::new(),
            rating_label: String::new(),
            audio_language: default_audio_language(),
            keep_intermediate_files: false,
            scaling_mode: DcpScalingMode::Fit,
            keep_jp2_frames: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImfProfile {
    #[default]
    App2eJ2k,
    Rdd45ProResHq,
    Rdd45ProRes4444,
    Rdd45ProRes4444Xq,
}

impl ImfProfile {
    pub const ALL: &'static [Self] = &[
        Self::App2eJ2k,
        Self::Rdd45ProResHq,
        Self::Rdd45ProRes4444,
        Self::Rdd45ProRes4444Xq,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::App2eJ2k => "IMF App 2E (J2K)",
            Self::Rdd45ProResHq => "IMF RDD 45 (ProRes HQ)",
            Self::Rdd45ProRes4444 => "IMF RDD 45 (ProRes 4444)",
            Self::Rdd45ProRes4444Xq => "IMF RDD 45 (ProRes 4444 XQ)",
        }
    }

    pub fn is_prores(self) -> bool {
        self != Self::App2eJ2k
    }

    /// ProRes profile name shown in the separate ProRes picker (Swift `IMFProResProfile`).
    pub fn prores_label(self) -> Option<&'static str> {
        match self {
            Self::App2eJ2k => None,
            Self::Rdd45ProResHq => Some("ProRes 422 HQ"),
            Self::Rdd45ProRes4444 => Some("ProRes 4444"),
            Self::Rdd45ProRes4444Xq => Some("ProRes 4444 XQ"),
        }
    }
}

/// IMF output raster (Swift `IMFResolution`); `Source` keeps the source size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImfResolution {
    #[default]
    Source,
    Hd1080,
    Uhd2160,
}

impl ImfResolution {
    pub const ALL: &'static [Self] = &[Self::Source, Self::Hd1080, Self::Uhd2160];

    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Same as Source",
            Self::Hd1080 => "HD 1920×1080",
            Self::Uhd2160 => "UHD 3840×2160",
        }
    }

    pub fn dimensions(self) -> Option<(u32, u32)> {
        match self {
            Self::Source => None,
            Self::Hd1080 => Some((1920, 1080)),
            Self::Uhd2160 => Some((3840, 2160)),
        }
    }
}

/// IMF output frame rate (Swift `IMFFrameRate`); `Source` keeps the source rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImfFrameRate {
    #[default]
    Source,
    Fps23_976,
    Fps24,
    Fps25,
    Fps29_97,
    Fps30,
    Fps50,
    Fps59_94,
    Fps60,
}

impl ImfFrameRate {
    pub const ALL: &'static [Self] = &[
        Self::Source,
        Self::Fps23_976,
        Self::Fps24,
        Self::Fps25,
        Self::Fps29_97,
        Self::Fps30,
        Self::Fps50,
        Self::Fps59_94,
        Self::Fps60,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Same as Source",
            Self::Fps23_976 => "23.976",
            Self::Fps24 => "24",
            Self::Fps25 => "25",
            Self::Fps29_97 => "29.97",
            Self::Fps30 => "30",
            Self::Fps50 => "50",
            Self::Fps59_94 => "59.94",
            Self::Fps60 => "60",
        }
    }

    /// Value for FFmpeg's `-r`, or `None` to keep the source rate.
    pub fn ffmpeg_value(self) -> Option<&'static str> {
        match self {
            Self::Source => None,
            Self::Fps23_976 => Some("24000/1001"),
            Self::Fps24 => Some("24"),
            Self::Fps25 => Some("25"),
            Self::Fps29_97 => Some("30000/1001"),
            Self::Fps30 => Some("30"),
            Self::Fps50 => Some("50"),
            Self::Fps59_94 => Some("60000/1001"),
            Self::Fps60 => Some("60"),
        }
    }
}

/// Colour tagging for IMF essence (Swift `IMFColorEncoding`); `Source` writes no tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImfColorEncoding {
    #[default]
    Source,
    Rec709,
    Rec2020Sdr,
    Rec2020Pq,
    Rec2020Hlg,
}

impl ImfColorEncoding {
    pub const ALL: &'static [Self] = &[
        Self::Source,
        Self::Rec709,
        Self::Rec2020Sdr,
        Self::Rec2020Pq,
        Self::Rec2020Hlg,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Same as Source",
            Self::Rec709 => "Rec. 709 (HD SDR)",
            Self::Rec2020Sdr => "Rec. 2020 (UHD SDR)",
            Self::Rec2020Pq => "Rec. 2020 PQ (HDR10)",
            Self::Rec2020Hlg => "Rec. 2020 HLG",
        }
    }

    /// FFmpeg `-color_primaries`, `-color_trc` and `-colorspace` values.
    pub fn ffmpeg_tags(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Self::Source => None,
            Self::Rec709 => Some(("bt709", "bt709", "bt709")),
            Self::Rec2020Sdr => Some(("bt2020", "bt2020-10", "bt2020nc")),
            Self::Rec2020Pq => Some(("bt2020", "smpte2084", "bt2020nc")),
            Self::Rec2020Hlg => Some(("bt2020", "arib-std-b67", "bt2020nc")),
        }
    }
}

fn default_imf_j2k_bitrate_mbps() -> u32 {
    200
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImfConfig {
    pub profile: ImfProfile,
    pub content_title: String,
    #[serde(default = "default_package_kind")]
    pub content_kind: String,
    #[serde(default = "default_package_issuer")]
    pub issuer: String,
    #[serde(default)]
    pub annotation: String,
    #[serde(default = "default_audio_language")]
    pub audio_language: String,
    #[serde(default)]
    pub keep_intermediate_files: bool,
    #[serde(default)]
    pub resolution: ImfResolution,
    #[serde(default)]
    pub frame_rate: ImfFrameRate,
    #[serde(default)]
    pub color: ImfColorEncoding,
    /// JPEG 2000 video bitrate in Mb/s (App 2E only).
    #[serde(default = "default_imf_j2k_bitrate_mbps")]
    pub j2k_bitrate_mbps: u32,
    /// Fit or Fill when `resolution` changes the raster.
    #[serde(default)]
    pub scaling_mode: DcpScalingMode,
}

impl Default for ImfConfig {
    fn default() -> Self {
        Self {
            profile: ImfProfile::App2eJ2k,
            content_title: "Aagedal_IMF".to_string(),
            content_kind: default_package_kind(),
            issuer: default_package_issuer(),
            annotation: String::new(),
            audio_language: default_audio_language(),
            keep_intermediate_files: false,
            resolution: ImfResolution::Source,
            frame_rate: ImfFrameRate::Source,
            color: ImfColorEncoding::Source,
            j2k_bitrate_mbps: default_imf_j2k_bitrate_mbps(),
            scaling_mode: DcpScalingMode::Fit,
        }
    }
}

impl ImfConfig {
    /// Extra FFmpeg output arguments for the IMF video essence: scaling, frame rate and
    /// colour tags (Swift `IMFSettings.ffmpegArguments`). Empty when every option is "Same
    /// as Source", so the default export is unchanged.
    pub fn video_output_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some((w, h)) = self.resolution.dimensions() {
            args.push("-vf".to_string());
            args.push(format!(
                "scale=iw*sar:ih,setsar=1,{}",
                self.scaling_mode.scale_filter(w, h)
            ));
        }
        if let Some(rate) = self.frame_rate.ffmpeg_value() {
            args.push("-r".to_string());
            args.push(rate.to_string());
        }
        if let Some((primaries, trc, matrix)) = self.color.ffmpeg_tags() {
            args.extend([
                "-color_primaries".to_string(),
                primaries.to_string(),
                "-color_trc".to_string(),
                trc.to_string(),
                "-colorspace".to_string(),
                matrix.to_string(),
            ]);
        }
        args
    }
}

/// Streaming Pure-Rust SHA-1 (RFC 3174) hasher for SMPTE DCP/IMF PKL manifests.
/// Streams arbitrary-size MXF files in constant memory without buffering the entire asset in RAM.
#[derive(Debug, Clone)]
pub struct Sha1Hasher {
    state: [u32; 5],
    buffer: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Default for Sha1Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha1Hasher {
    pub fn new() -> Self {
        Self {
            state: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            buffer: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);

        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buffer;
                self.compress_block(&block);
                self.buf_len = 0;
            }
        }

        let (chunks, remainder) = data.as_chunks::<64>();
        for chunk in chunks {
            self.compress_block(chunk);
        }

        if !remainder.is_empty() {
            self.buffer[..remainder.len()].copy_from_slice(remainder);
            self.buf_len = remainder.len();
        }
    }

    pub fn finalize_bytes(mut self) -> [u8; 20] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            self.buffer[self.buf_len..64].fill(0);
            let block = self.buffer;
            self.compress_block(&block);
            self.buf_len = 0;
        }
        self.buffer[self.buf_len..56].fill(0);
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress_block(&block);

        let mut digest = [0u8; 20];
        for (i, word) in self.state.iter().enumerate() {
            digest[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        digest
    }

    pub fn finalize_base64(self) -> String {
        encode_base64(&self.finalize_bytes())
    }

    fn compress_block(&mut self, chunk: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let [mut a, mut b, mut c, mut d, mut e] = self.state;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
    }
}

/// Pure-Rust SHA-1 (RFC 3174) returning a Base64 digest for SMPTE DCP/IMF PKL manifests.
pub fn sha1_base64(data: &[u8]) -> String {
    let mut hasher = Sha1Hasher::new();
    hasher.update(data);
    hasher.finalize_base64()
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct SmptePackageAsset {
    pub uuid: Uuid,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha1_b64: String,
    pub is_packing_list: bool,
}

use crate::xml_escape;

/// Formats the current UTC wall-clock time as ISO-8601 (`YYYY-MM-DDTHH:MM:SS+00:00`) for SMPTE XML manifests.
fn current_utc_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}+00:00")
}

pub fn build_volindex_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<VolumeIndex xmlns="http://www.smpte-ra.org/schemas/429-9/2007/AM">
  <Index>1</Index>
</VolumeIndex>
"#
    .to_string()
}

pub fn build_assetmap_xml(map_uuid: Uuid, assets: &[SmptePackageAsset]) -> String {
    build_assetmap_xml_with_issuer(map_uuid, "Aagedal Media Converter", assets)
}

pub fn build_assetmap_xml_with_issuer(
    map_uuid: Uuid,
    issuer: &str,
    assets: &[SmptePackageAsset],
) -> String {
    let issue_date = current_utc_iso8601();
    let issuer_clean = if issuer.trim().is_empty() {
        "Aagedal Media Converter"
    } else {
        issuer.trim()
    };
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<AssetMap xmlns="http://www.smpte-ra.org/schemas/429-9/2007/AM">
  <Id>urn:uuid:{map_uuid}</Id>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <VolumeCount>1</VolumeCount>
  <IssueDate>{issue_date}</IssueDate>
  <Issuer>{}</Issuer>
  <AssetList>
"#,
        xml_escape(issuer_clean)
    );
    for a in assets {
        let pkl_tag = if a.is_packing_list {
            "      <PackingList>true</PackingList>\n"
        } else {
            ""
        };
        out.push_str(&format!(
            "    <Asset>\n      <Id>urn:uuid:{}</Id>\n{pkl_tag}      <ChunkList>\n        <Chunk>\n          <Path>{}</Path>\n          <VolumeIndex>1</VolumeIndex>\n          <Offset>0</Offset>\n          <Length>{}</Length>\n        </Chunk>\n      </ChunkList>\n    </Asset>\n",
            a.uuid,
            xml_escape(&a.filename),
            a.size_bytes
        ));
    }
    out.push_str("  </AssetList>\n</AssetMap>\n");
    out
}

pub fn build_pkl_xml(pkl_uuid: Uuid, title: &str, assets: &[SmptePackageAsset]) -> String {
    build_pkl_xml_with_metadata(pkl_uuid, title, "Aagedal Media Converter", None, assets)
}

pub fn build_pkl_xml_with_metadata(
    pkl_uuid: Uuid,
    title: &str,
    issuer: &str,
    annotation: Option<&str>,
    assets: &[SmptePackageAsset],
) -> String {
    let issue_date = current_utc_iso8601();
    let issuer_clean = if issuer.trim().is_empty() {
        "Aagedal Media Converter"
    } else {
        issuer.trim()
    };
    let ann = annotation
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(title);
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<PackingList xmlns="http://www.smpte-ra.org/schemas/429-8/2007/PKL">
  <Id>urn:uuid:{pkl_uuid}</Id>
  <AnnotationText>{}</AnnotationText>
  <IssueDate>{issue_date}</IssueDate>
  <Issuer>{}</Issuer>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <AssetList>
"#,
        xml_escape(ann),
        xml_escape(issuer_clean)
    );
    for a in assets.iter().filter(|a| !a.is_packing_list) {
        out.push_str(&format!(
            "    <Asset>\n      <Id>urn:uuid:{}</Id>\n      <Hash>{}</Hash>\n      <Size>{}</Size>\n      <Type>{}</Type>\n      <OriginalFileName>{}</OriginalFileName>\n    </Asset>\n",
            a.uuid,
            a.sha1_b64,
            a.size_bytes,
            a.mime_type,
            xml_escape(&a.filename)
        ));
    }
    out.push_str("  </AssetList>\n</PackingList>\n");
    out
}

pub fn build_cpl_xml(
    cpl_uuid: Uuid,
    title: &str,
    fps: u32,
    duration_frames: u64,
    video_uuid: Uuid,
    audio_uuid: Option<Uuid>,
) -> String {
    build_cpl_xml_with_metadata(
        cpl_uuid,
        title,
        "feature",
        "Aagedal Media Converter",
        None,
        fps,
        duration_frames,
        video_uuid,
        audio_uuid,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_cpl_xml_with_metadata(
    cpl_uuid: Uuid,
    title: &str,
    content_kind: &str,
    issuer: &str,
    annotation: Option<&str>,
    fps: u32,
    duration_frames: u64,
    video_uuid: Uuid,
    audio_uuid: Option<Uuid>,
) -> String {
    build_cpl_xml_full(
        cpl_uuid,
        title,
        content_kind,
        issuer,
        annotation,
        None,
        None,
        fps,
        duration_frames,
        video_uuid,
        audio_uuid,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_cpl_xml_full(
    cpl_uuid: Uuid,
    title: &str,
    content_kind: &str,
    issuer: &str,
    annotation: Option<&str>,
    rating_label: Option<&str>,
    audio_language: Option<&str>,
    fps: u32,
    duration_frames: u64,
    video_uuid: Uuid,
    audio_uuid: Option<Uuid>,
) -> String {
    build_cpl_xml_with_aspect(
        cpl_uuid,
        title,
        content_kind,
        issuer,
        annotation,
        rating_label,
        audio_language,
        fps,
        duration_frames,
        video_uuid,
        audio_uuid,
        (1998, 1080),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_cpl_xml_with_aspect(
    cpl_uuid: Uuid,
    title: &str,
    content_kind: &str,
    issuer: &str,
    annotation: Option<&str>,
    rating_label: Option<&str>,
    audio_language: Option<&str>,
    fps: u32,
    duration_frames: u64,
    video_uuid: Uuid,
    audio_uuid: Option<Uuid>,
    screen_aspect_ratio: (u32, u32),
) -> String {
    let reel_uuid = Uuid::new_v4();
    let (sar_w, sar_h) = (screen_aspect_ratio.0.max(1), screen_aspect_ratio.1.max(1));
    let issue_date = current_utc_iso8601();
    let kind_clean = if content_kind.trim().is_empty() {
        "feature"
    } else {
        content_kind.trim()
    };
    let issuer_clean = if issuer.trim().is_empty() {
        "Aagedal Media Converter"
    } else {
        issuer.trim()
    };
    let ann_clean = annotation
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(title);
    let rating_block = match rating_label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(lbl) => format!(
            "  <RatingList>\n    <Rating>\n      <Agency>http://www.mpaa.org/2003-ratings</Agency>\n      <Label>{}</Label>\n    </Rating>\n  </RatingList>\n",
            xml_escape(lbl)
        ),
        None => String::new(),
    };
    let lang_line = match audio_language.map(str::trim).filter(|s| !s.is_empty()) {
        Some(lang) => format!("            <Language>{}</Language>\n", xml_escape(lang)),
        None => String::new(),
    };
    let audio_block = match audio_uuid {
        Some(au) => format!(
            r#"          <MainSound>
            <Id>urn:uuid:{au}</Id>
            <EditRate>{fps} 1</EditRate>
            <IntrinsicDuration>{duration_frames}</IntrinsicDuration>
            <EntryPoint>0</EntryPoint>
            <Duration>{duration_frames}</Duration>
{lang_line}          </MainSound>
"#
        ),
        None => String::new(),
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<CompositionPlaylist xmlns="http://www.smpte-ra.org/schemas/429-7/2006/CPL">
  <Id>urn:uuid:{cpl_uuid}</Id>
  <AnnotationText>{ann}</AnnotationText>
  <IssueDate>{issue_date}</IssueDate>
  <Issuer>{issuer}</Issuer>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <ContentTitleText>{title}</ContentTitleText>
  <ContentKind>{kind}</ContentKind>
{rating_block}  <ReelList>
    <Reel>
      <Id>urn:uuid:{reel_uuid}</Id>
      <AssetList>
        <MainPicture>
          <Id>urn:uuid:{video_uuid}</Id>
          <EditRate>{fps} 1</EditRate>
          <IntrinsicDuration>{duration_frames}</IntrinsicDuration>
          <EntryPoint>0</EntryPoint>
          <Duration>{duration_frames}</Duration>
          <FrameRate>{fps} 1</FrameRate>
          <ScreenAspectRatio>{sar_w} {sar_h}</ScreenAspectRatio>
        </MainPicture>
{audio_block}      </AssetList>
    </Reel>
  </ReelList>
</CompositionPlaylist>
"#,
        ann = xml_escape(ann_clean),
        issuer = xml_escape(issuer_clean),
        title = xml_escape(title),
        kind = xml_escape(kind_clean)
    )
}

/// Parameters describing MXF essence descriptors and rational edit rates for a SMPTE ST 2067-3
/// IMF Composition Playlist (`CPL`).
#[derive(Debug, Clone)]
pub struct ImfCplParams {
    pub cpl_uuid: Uuid,
    pub title: String,
    pub content_kind: String,
    pub issuer: String,
    pub annotation: Option<String>,
    /// Rational edit rate `(numerator, denominator)`, e.g. `(24000, 1001)` or `(24, 1)`.
    pub edit_rate: (u32, u32),
    pub duration_frames: u64,
    pub video_track_uuid: Uuid,
    pub video_width: u32,
    pub video_height: u32,
    pub video_bit_depth: u32,
    pub video_profile: ImfProfile,
    pub audio_track_uuid: Option<Uuid>,
    pub audio_channels: u32,
    pub audio_sample_rate: u32,
    pub audio_bit_depth: u32,
    pub audio_language: Option<String>,
}

/// Generates a SMPTE ST 2067-3 compliant IMF Composition Playlist (`CPL`) with
/// `<EssenceDescriptorList>`, `<SegmentList>`/`<SequenceList>`, rational `<EditRate>`,
/// `<MainImageSequence>`, `<MainAudioSequence>`, and valid `<SourceEncoding>` →
/// `<EssenceDescriptor><Id>` UUID references.
pub fn build_imf_cpl_xml(params: &ImfCplParams) -> String {
    let issue_date = current_utc_iso8601();
    let kind_clean = if params.content_kind.trim().is_empty() {
        "feature"
    } else {
        params.content_kind.trim()
    };
    let issuer_clean = if params.issuer.trim().is_empty() {
        "Aagedal Media Converter"
    } else {
        params.issuer.trim()
    };
    let ann_clean = params
        .annotation
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&params.title);

    let (er_num, er_den) = (params.edit_rate.0.max(1), params.edit_rate.1.max(1));
    let video_ed_uuid = Uuid::new_v4();
    let audio_ed_uuid = params.audio_track_uuid.map(|_| Uuid::new_v4());
    let segment_uuid = Uuid::new_v4();
    let video_seq_uuid = Uuid::new_v4();
    let video_track_id = Uuid::new_v4();
    let video_res_uuid = Uuid::new_v4();

    let (app_id, codec_label) = match params.video_profile {
        ImfProfile::App2eJ2k => (
            "http://www.smpte-ra.org/ns/2067-21/2020",
            "urn:smpte:ul:060e2b34.04010107.04010202.03010104",
        ),
        ImfProfile::Rdd45ProResHq => (
            "http://www.smpte-ra.org/ns/2067-21/2020#RDD45",
            "urn:smpte:ul:060e2b34.0401010d.04010202.03060400",
        ),
        ImfProfile::Rdd45ProRes4444 => (
            "http://www.smpte-ra.org/ns/2067-21/2020#RDD45",
            "urn:smpte:ul:060e2b34.0401010d.04010202.03060500",
        ),
        ImfProfile::Rdd45ProRes4444Xq => (
            "http://www.smpte-ra.org/ns/2067-21/2020#RDD45",
            "urn:smpte:ul:060e2b34.0401010d.04010202.03060600",
        ),
    };

    let audio_sr = params.audio_sample_rate.max(48_000);
    let audio_samples = ((params.duration_frames as f64) * (er_den as f64) / (er_num as f64)
        * (audio_sr as f64))
        .round()
        .max(1.0) as u64;

    let audio_ed_xml = if let Some(ed_id) = audio_ed_uuid {
        let ch = params.audio_channels.max(1);
        let bits = params.audio_bit_depth.max(16);
        let lang_xml = match params
            .audio_language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(lang) => format!(
                "\n        <r1:RFC5646SpokenLanguage>{}</r1:RFC5646SpokenLanguage>",
                xml_escape(lang)
            ),
            None => String::new(),
        };
        format!(
            r#"    <EssenceDescriptor>
      <Id>urn:uuid:{ed_id}</Id>
      <r0:WAVEPCMDescriptor xmlns:r0="http://www.smpte-ra.org/reg/395/2014/13/1/aaf" xmlns:r1="http://www.smpte-ra.org/reg/335/2012">
        <r1:SampleRate>{audio_sr}/1</r1:SampleRate>
        <r1:EssenceLength>{audio_samples}</r1:EssenceLength>
        <r1:AudioSampleRate>{audio_sr}/1</r1:AudioSampleRate>
        <r1:Locked>True</r1:Locked>
        <r1:ChannelCount>{ch}</r1:ChannelCount>
        <r1:QuantizationBits>{bits}</r1:QuantizationBits>
        <r1:SoundCompression>urn:smpte:ul:060e2b34.04010101.04020201.01000000</r1:SoundCompression>{lang_xml}
      </r0:WAVEPCMDescriptor>
    </EssenceDescriptor>
"#
        )
    } else {
        String::new()
    };

    let audio_seq_xml = if let (Some(track_file_id), Some(ed_id)) =
        (params.audio_track_uuid, audio_ed_uuid)
    {
        let seq_uuid = Uuid::new_v4();
        let track_id = Uuid::new_v4();
        let res_uuid = Uuid::new_v4();
        format!(
            r#"        <cc:MainAudioSequence>
          <Id>urn:uuid:{seq_uuid}</Id>
          <TrackId>urn:uuid:{track_id}</TrackId>
          <ResourceList>
            <Resource xsi:type="TrackFileResourceType">
              <Id>urn:uuid:{res_uuid}</Id>
              <EditRate>{audio_sr} 1</EditRate>
              <IntrinsicDuration>{audio_samples}</IntrinsicDuration>
              <EntryPoint>0</EntryPoint>
              <SourceDuration>{audio_samples}</SourceDuration>
              <SourceEncoding>urn:uuid:{ed_id}</SourceEncoding>
              <TrackFileId>urn:uuid:{track_file_id}</TrackFileId>
            </Resource>
          </ResourceList>
        </cc:MainAudioSequence>
"#
        )
    } else {
        String::new()
    };

    let video_ed_tag = match params.video_profile {
        ImfProfile::Rdd45ProRes4444 | ImfProfile::Rdd45ProRes4444Xq => "RGBAEssenceDescriptor",
        ImfProfile::App2eJ2k | ImfProfile::Rdd45ProResHq => "CDCIEssenceDescriptor",
    };
    let bits = params.video_bit_depth.max(8);
    let video_pixel_fields = match params.video_profile {
        // Per SMPTE ST 377-1 / ST 2067-3 Reg-XML, `ComponentDepth` belongs exclusively to
        // `CDCIEssenceDescriptor`; `RGBAEssenceDescriptor` uses `ComponentMaxRef`/`ComponentMinRef`.
        ImfProfile::Rdd45ProRes4444 | ImfProfile::Rdd45ProRes4444Xq => {
            let max_ref = (1u32 << bits.min(16)).saturating_sub(1);
            format!(
                "        <r1:ComponentMaxRef>{max_ref}</r1:ComponentMaxRef>\n        <r1:ComponentMinRef>0</r1:ComponentMinRef>"
            )
        }
        ImfProfile::App2eJ2k | ImfProfile::Rdd45ProResHq => {
            format!("        <r1:ComponentDepth>{bits}</r1:ComponentDepth>")
        }
    };

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<CompositionPlaylist xmlns="http://www.smpte-ra.org/schemas/2067-3/2016" xmlns:cc="http://www.smpte-ra.org/schemas/2067-2/2016" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Id>urn:uuid:{cpl_uuid}</Id>
  <Annotation>{ann}</Annotation>
  <IssueDate>{issue_date}</IssueDate>
  <Issuer>{issuer}</Issuer>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <ContentTitle>{title}</ContentTitle>
  <ContentKind>{kind}</ContentKind>
  <EditRate>{er_num} {er_den}</EditRate>
  <ExtensionProperties>
    <cc:ApplicationIdentification>{app_id}</cc:ApplicationIdentification>
  </ExtensionProperties>
  <EssenceDescriptorList>
    <EssenceDescriptor>
      <Id>urn:uuid:{video_ed_uuid}</Id>
      <r0:{video_ed_tag} xmlns:r0="http://www.smpte-ra.org/reg/395/2014/13/1/aaf" xmlns:r1="http://www.smpte-ra.org/reg/335/2012">
        <r1:SampleRate>{er_num}/{er_den}</r1:SampleRate>
        <r1:EssenceLength>{dur}</r1:EssenceLength>
        <r1:StoredWidth>{w}</r1:StoredWidth>
        <r1:StoredHeight>{h}</r1:StoredHeight>
{video_pixel_fields}
        <r1:PictureCompression>{codec_label}</r1:PictureCompression>
      </r0:{video_ed_tag}>
    </EssenceDescriptor>
{audio_ed_xml}  </EssenceDescriptorList>
  <SegmentList>
    <Segment>
      <Id>urn:uuid:{segment_uuid}</Id>
      <SequenceList>
        <cc:MainImageSequence>
          <Id>urn:uuid:{video_seq_uuid}</Id>
          <TrackId>urn:uuid:{video_track_id}</TrackId>
          <ResourceList>
            <Resource xsi:type="TrackFileResourceType">
              <Id>urn:uuid:{video_res_uuid}</Id>
              <EditRate>{er_num} {er_den}</EditRate>
              <IntrinsicDuration>{dur}</IntrinsicDuration>
              <EntryPoint>0</EntryPoint>
              <SourceDuration>{dur}</SourceDuration>
              <SourceEncoding>urn:uuid:{video_ed_uuid}</SourceEncoding>
              <TrackFileId>urn:uuid:{v_track_file}</TrackFileId>
            </Resource>
          </ResourceList>
        </cc:MainImageSequence>
{audio_seq_xml}      </SequenceList>
    </Segment>
  </SegmentList>
</CompositionPlaylist>
"#,
        cpl_uuid = params.cpl_uuid,
        ann = xml_escape(ann_clean),
        issuer = xml_escape(issuer_clean),
        title = xml_escape(&params.title),
        kind = xml_escape(kind_clean),
        dur = params.duration_frames,
        w = params.video_width.max(16),
        h = params.video_height.max(16),
        v_track_file = params.video_track_uuid,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imf_defaults_add_no_video_args_and_options_map_to_ffmpeg() {
        let legacy: ImfConfig = serde_json::from_str(
            r#"{"profile":"App2eJ2k","content_title":"T"}"#,
        )
        .unwrap();
        assert_eq!(legacy.j2k_bitrate_mbps, 200);
        assert_eq!(legacy.resolution, ImfResolution::Source);
        assert!(legacy.video_output_args().is_empty());
        assert!(ImfConfig::default().video_output_args().is_empty());

        let cfg = ImfConfig {
            resolution: ImfResolution::Hd1080,
            frame_rate: ImfFrameRate::Fps29_97,
            color: ImfColorEncoding::Rec2020Pq,
            scaling_mode: DcpScalingMode::Fill,
            ..ImfConfig::default()
        };
        assert_eq!(
            cfg.video_output_args(),
            [
                "-vf",
                "scale=iw*sar:ih,setsar=1,scale=1920:1080:force_original_aspect_ratio=increase,crop=1920:1080",
                "-r",
                "30000/1001",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "smpte2084",
                "-colorspace",
                "bt2020nc",
            ]
        );
        assert!(ImfProfile::Rdd45ProRes4444Xq.is_prores());
        assert_eq!(ImfProfile::App2eJ2k.prores_label(), None);
    }

    #[test]
    fn dcp_fit_keeps_the_legacy_filter_and_fill_crops() {
        assert_eq!(DcpScalingMode::default(), DcpScalingMode::Fit);
        assert_eq!(
            DcpScalingMode::Fit.scale_filter(1998, 1080),
            "scale=1998:1080:force_original_aspect_ratio=decrease,pad=1998:1080:(ow-iw)/2:(oh-ih)/2:color=black"
        );
        assert_eq!(
            DcpScalingMode::Fill.scale_filter(2048, 858),
            "scale=2048:858:force_original_aspect_ratio=increase,crop=2048:858"
        );
        let legacy: DcpConfig = serde_json::from_str(
            r#"{"resolution":"Flat2K","fps":24,"max_bitrate_mbps":200,"content_title":"T"}"#,
        )
        .unwrap();
        assert_eq!(legacy.scaling_mode, DcpScalingMode::Fit);
        assert!(!legacy.keep_jp2_frames);
    }

    #[test]
    fn computes_rfc3174_sha1_base64() {
        // SHA-1("abc") = a9993e364706816aba3e25717850c26c9cd0d89d -> Base64 "qZk+NkcGgWq6PiVxeFDCbJzQ2J0="
        assert_eq!(sha1_base64(b"abc"), "qZk+NkcGgWq6PiVxeFDCbJzQ2J0=");

        // Streaming across arbitrary chunk boundaries matches one-shot SHA-1 (including >56-byte padding boundary)
        let payload: Vec<u8> = (0u8..=255).cycle().take(4099).collect();
        let one_shot = sha1_base64(&payload);
        let mut streamer = Sha1Hasher::new();
        for chunk in payload.chunks(17) {
            streamer.update(chunk);
        }
        assert_eq!(streamer.finalize_base64(), one_shot);
    }

    #[test]
    fn detects_numbered_image_sequence() {
        let dir = tempfile::tempdir().unwrap();
        for i in 1..=5 {
            std::fs::write(dir.path().join(format!("shot_{i:04}.png")), b"x").unwrap();
        }
        let seq = detect_image_sequence(&dir.path().join("shot_0003.png")).unwrap();
        assert_eq!(seq.start_number, 1);
        assert_eq!(seq.frame_count, 5);
        assert!(seq.pattern_path.ends_with("shot_%04d.png"));
    }

    #[test]
    fn dcp_and_imf_cpl_emit_rating_and_audio_language() {
        let cpl_id = Uuid::new_v4();
        let vid_id = Uuid::new_v4();
        let aud_id = Uuid::new_v4();
        let dcp_xml = build_cpl_xml_full(
            cpl_id,
            "My Feature",
            DcpContentKind::Trailer.as_str(),
            "Studio",
            Some("Festival Cut"),
            Some("PG-13"),
            Some("nb"),
            24,
            2400,
            vid_id,
            Some(aud_id),
        );
        assert!(dcp_xml.contains("<ContentKind>trailer</ContentKind>"));
        assert!(dcp_xml.contains("<Label>PG-13</Label>"));
        assert!(dcp_xml.contains("<Language>nb</Language>"));

        let imf_xml = build_imf_cpl_xml(&ImfCplParams {
            cpl_uuid: cpl_id,
            title: "Episode 1".into(),
            content_kind: ImfContentKind::Episode.as_str().into(),
            issuer: "Studio".into(),
            annotation: Some("Master".into()),
            edit_rate: (24000, 1001),
            duration_frames: 2400,
            video_track_uuid: vid_id,
            video_width: 1920,
            video_height: 1080,
            video_bit_depth: 10,
            video_profile: ImfProfile::App2eJ2k,
            audio_track_uuid: Some(aud_id),
            audio_channels: 2,
            audio_sample_rate: 48_000,
            audio_bit_depth: 24,
            audio_language: Some("fr".into()),
        });
        assert!(imf_xml.contains("<ContentKind>episode</ContentKind>"));
        assert!(imf_xml.contains("<r1:RFC5646SpokenLanguage>fr</r1:RFC5646SpokenLanguage>"));
        assert!(imf_xml.contains("<r0:CDCIEssenceDescriptor"));

        let imf_rgba = build_imf_cpl_xml(&ImfCplParams {
            cpl_uuid: cpl_id,
            title: "RGB Master".into(),
            content_kind: ImfContentKind::Feature.as_str().into(),
            issuer: "Studio".into(),
            annotation: None,
            edit_rate: (24, 1),
            duration_frames: 240,
            video_track_uuid: vid_id,
            video_width: 1920,
            video_height: 1080,
            video_bit_depth: 12,
            video_profile: ImfProfile::Rdd45ProRes4444,
            audio_track_uuid: None,
            audio_channels: 0,
            audio_sample_rate: 48_000,
            audio_bit_depth: 24,
            audio_language: None,
        });
        assert!(imf_rgba.contains("<r0:RGBAEssenceDescriptor"));
        assert!(!imf_rgba.contains("<r0:CDCIEssenceDescriptor"));
    }

    #[test]
    fn expanded_image_sequence_formats_and_gap_detection() {
        assert_eq!(ImageSequenceFormat::ALL.len(), 11);
        assert_eq!(ImageSequenceFormat::Jxl.extension(), "jxl");
        assert_eq!(ImageSequenceFormat::J2k.extension(), "jp2");
        assert_eq!(ImageSequenceFormat::Tga.extension(), "tga");
        assert_eq!(
            ImageSequenceFormat::Jpeg.ffmpeg_codec_args_with_quality(5),
            vec!["-c:v", "mjpeg", "-q:v", "5"]
        );

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shot_0001.png"), b"a").unwrap();
        std::fs::write(dir.path().join("shot_0002.png"), b"bb").unwrap();
        // Skip shot_0003.png to create a gap
        std::fs::write(dir.path().join("shot_0004.png"), b"ccc").unwrap();
        let seq = detect_image_sequence(&dir.path().join("shot_0001.png")).unwrap();
        assert_eq!(seq.frame_count, 3);
        assert_eq!(seq.start_number, 1);
        assert_eq!(seq.end_number, 4);
        assert!(seq.has_gaps);
        assert_eq!(seq.total_size_bytes, 6);

        // Non-ASCII multi-byte UTF-8 filename prefix before frame digits must not panic
        let utf8_dir = tempfile::tempdir().unwrap();
        std::fs::write(utf8_dir.path().join("fjord_ø0001.png"), b"a").unwrap();
        std::fs::write(utf8_dir.path().join("fjord_ø0002.png"), b"b").unwrap();
        let utf8_seq = detect_image_sequence(&utf8_dir.path().join("fjord_ø0001.png")).unwrap();
        assert_eq!(utf8_seq.frame_count, 2);
        assert_eq!(utf8_seq.start_number, 1);

        // Uppercase extensions must be preserved in pattern_path for case-sensitive filesystems
        let upper_dir = tempfile::tempdir().unwrap();
        std::fs::write(upper_dir.path().join("SHOT_0001.DPX"), b"1").unwrap();
        std::fs::write(upper_dir.path().join("SHOT_0002.DPX"), b"2").unwrap();
        let upper_seq = detect_image_sequence(&upper_dir.path().join("SHOT_0001.DPX")).unwrap();
        assert_eq!(upper_seq.frame_count, 2);
        assert_eq!(
            upper_seq.pattern_path.file_name().and_then(|s| s.to_str()),
            Some("SHOT_%04d.DPX")
        );
        assert_eq!(upper_seq.extension, "dpx");
    }
}

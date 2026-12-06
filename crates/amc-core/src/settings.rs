use crate::capture::CaptureSettings;
use crate::filename::DEFAULT_FILENAME_TEMPLATE;
use crate::metadata_edit::MetadataSidecarFormat;
use crate::preset::{ExportPreset, PresetOptions};
use crate::screenshot::ScreenshotSettings;
use crate::shortcuts::ShortcutMap;
use crate::transcription::{TranscriptFormat, WhisperModel};
use crate::upload::RcloneConfig;
use directories::{ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Browser cookie source for `yt-dlp --cookies-from-browser` (Swift `YTDLPCookieSource.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum YtDlpCookieSource {
    #[default]
    None,
    Firefox,
    Chrome,
    Chromium,
    Brave,
    Edge,
    Safari,
}

impl YtDlpCookieSource {
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::Firefox,
        Self::Chrome,
        Self::Chromium,
        Self::Brave,
        Self::Edge,
        Self::Safari,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Firefox => "Firefox",
            Self::Chrome => "Chrome",
            Self::Chromium => "Chromium",
            Self::Brave => "Brave",
            Self::Edge => "Edge",
            Self::Safari => "Safari",
        }
    }

    pub fn ytdlp_arg(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Firefox => Some("firefox"),
            Self::Chrome => Some("chrome"),
            Self::Chromium => Some("chromium"),
            Self::Brave => Some("brave"),
            Self::Edge => Some("edge"),
            Self::Safari => Some("safari"),
        }
    }
}

/// Comment formatting & optional date-tag injection settings (ported from Swift `CommentSettings.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentSettings {
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    #[serde(default = "default_comment_separator")]
    pub separator: String,
    #[serde(default = "default_date_tag_prefix")]
    pub date_tag_prefix: String,
    #[serde(default)]
    pub include_date_tag_by_default: bool,
}

fn default_comment_separator() -> String {
    " | ".to_string()
}

fn default_date_tag_prefix() -> String {
    "Date generated:".to_string()
}

impl Default for CommentSettings {
    fn default() -> Self {
        Self {
            prefix: String::new(),
            suffix: String::new(),
            separator: default_comment_separator(),
            date_tag_prefix: default_date_tag_prefix(),
            include_date_tag_by_default: false,
        }
    }
}

impl CommentSettings {
    /// Formats a clip's metadata comment with configured prefix, suffix, separator, and optional date tag.
    pub fn format_comment(
        &self,
        raw_comment: Option<&str>,
        include_date_tag: bool,
        date_ymd: &str,
    ) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        let pref = self.prefix.trim();
        if !pref.is_empty() {
            parts.push(pref.to_string());
        }
        if let Some(raw) = raw_comment.map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(raw.to_string());
        }
        if include_date_tag && !date_ymd.trim().is_empty() {
            let dp = self.date_tag_prefix.trim();
            if dp.is_empty() {
                parts.push(date_ymd.trim().to_string());
            } else {
                parts.push(format!("{dp} {}", date_ymd.trim()));
            }
        }
        let suff = self.suffix.trim();
        if !suff.is_empty() {
            parts.push(suff.to_string());
        }
        if parts.is_empty() {
            return None;
        }
        let sep = if self.separator.is_empty() {
            " "
        } else {
            &self.separator
        };
        Some(parts.join(sep))
    }
}

/// Strategy for trimming cached thumbnails, filmstrips, and waveform assets
/// (ported from Swift `PreviewCacheCleanupPolicy.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PreviewCacheCleanupPolicy {
    PurgeOnLaunch,
    Keep1Day,
    #[default]
    Keep3Days,
    Keep7Days,
    Manual,
}

impl PreviewCacheCleanupPolicy {
    pub const ALL: &'static [Self] = &[
        Self::PurgeOnLaunch,
        Self::Keep1Day,
        Self::Keep3Days,
        Self::Keep7Days,
        Self::Manual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PurgeOnLaunch => "Delete on launch",
            Self::Keep1Day => "Keep 1 day",
            Self::Keep3Days => "Keep 3 days",
            Self::Keep7Days => "Keep 7 days",
            Self::Manual => "Manual",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::PurgeOnLaunch => "Removes all cached preview assets every time the app launches.",
            Self::Keep1Day => "Removes preview cache items older than 24 hours on launch.",
            Self::Keep3Days => "Removes preview cache items older than 3 days on launch.",
            Self::Keep7Days => "Keeps preview cache items for up to 7 days.",
            Self::Manual => "Never cleans preview cache automatically; clear manually in Settings.",
        }
    }

    pub fn max_age_secs(self) -> Option<u64> {
        match self {
            Self::PurgeOnLaunch => Some(0),
            Self::Keep1Day => Some(86_400),
            Self::Keep3Days => Some(3 * 86_400),
            Self::Keep7Days => Some(7 * 86_400),
            Self::Manual => None,
        }
    }
}

/// Post-conversion automation settings (Swift `PostConversionSettings.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostConversionSettings {
    #[serde(default)]
    pub open_output_folder_on_complete: bool,
    #[serde(default)]
    pub generate_metadata_sidecar: bool,
    #[serde(default)]
    pub sidecar_format: MetadataSidecarFormat,
    #[serde(default = "default_true")]
    pub record_encode_history: bool,
    #[serde(default = "default_true")]
    pub auto_save_session: bool,
    #[serde(default = "default_true")]
    pub prevent_sleep_during_conversion: bool,
    #[serde(default = "default_true")]
    pub notify_on_complete: bool,
    #[serde(default = "default_true")]
    pub play_sound_on_success: bool,
    #[serde(default = "default_true")]
    pub play_sound_on_error: bool,
    #[serde(default)]
    pub auto_clear_completed: bool,
}

impl Default for PostConversionSettings {
    fn default() -> Self {
        Self {
            open_output_folder_on_complete: false,
            generate_metadata_sidecar: false,
            sidecar_format: MetadataSidecarFormat::Json,
            record_encode_history: true,
            auto_save_session: true,
            prevent_sleep_during_conversion: true,
            notify_on_complete: true,
            play_sound_on_success: true,
            play_sound_on_error: true,
            auto_clear_completed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum YtDlpQuality {
    #[default]
    Best,
    Best1080p,
    Best720p,
    AudioMp3,
    AudioM4a,
    AudioOpus,
}

impl YtDlpQuality {
    pub const ALL: &'static [Self] = &[
        Self::Best,
        Self::Best1080p,
        Self::Best720p,
        Self::AudioMp3,
        Self::AudioM4a,
        Self::AudioOpus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Best Video + Audio",
            Self::Best1080p => "1080p Max",
            Self::Best720p => "720p Max",
            Self::AudioMp3 => "Audio (MP3)",
            Self::AudioM4a => "Audio (M4A)",
            Self::AudioOpus => "Audio (Opus)",
        }
    }
}

/// Remembered DCP & IMF packaging metadata defaults (ported from Swift `PackageMetadataSettings.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageMetadataSettings {
    #[serde(default = "default_package_content_kind")]
    pub dcp_content_kind: String,
    #[serde(default = "default_package_content_kind")]
    pub imf_content_kind: String,
    #[serde(default = "default_package_issuer")]
    pub issuer: String,
    #[serde(default)]
    pub annotation: String,
}

fn default_package_content_kind() -> String {
    "feature".to_string()
}

fn default_package_issuer() -> String {
    "Aagedal Media Converter".to_string()
}

impl Default for PackageMetadataSettings {
    fn default() -> Self {
        Self {
            dcp_content_kind: default_package_content_kind(),
            imf_content_kind: default_package_content_kind(),
            issuer: default_package_issuer(),
            annotation: String::new(),
        }
    }
}

impl PackageMetadataSettings {
    pub const CONTENT_KINDS: &'static [&'static str] = &[
        "feature",
        "trailer",
        "teaser",
        "short",
        "test",
        "advertisement",
        "psa",
        "transitional",
    ];
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub output_dir: PathBuf,
    #[serde(default = "default_download_dir")]
    pub download_dir: PathBuf,
    #[serde(default = "default_filename_template")]
    pub filename_template: String,
    pub default_preset: ExportPreset,
    pub preset_options: PresetOptions,
    pub overwrite_existing: bool,
    #[serde(default)]
    pub watch_folder_path: Option<PathBuf>,
    #[serde(default)]
    pub watch_folder_enabled: bool,
    #[serde(default = "default_true")]
    pub watch_folder_auto_convert: bool,
    #[serde(default)]
    pub watch_folder_include_subfolders: bool,
    #[serde(default = "default_watch_ledger_retention_days")]
    pub watch_folder_ledger_retention_days: u32,
    #[serde(default)]
    pub output_cleanup_enabled: bool,
    #[serde(default = "default_output_cleanup_days")]
    pub output_cleanup_days: u32,
    #[serde(default)]
    pub ytdlp_quality: YtDlpQuality,
    #[serde(default)]
    pub ytdlp_cookie_source: YtDlpCookieSource,
    #[serde(default = "default_true")]
    pub ytdlp_auto_enqueue: bool,
    /// Prefer native `yt-dlp-rs` for supported sites with automatic fallback to `yt-dlp`.
    #[serde(default = "default_true")]
    pub prefer_ytdlp_rs: bool,
    /// Preserve source subtitle streams & Matroska font attachments when container supports them.
    #[serde(default)]
    pub keep_subtitles: bool,
    #[serde(default)]
    pub ffmpeg_path_override: Option<PathBuf>,
    #[serde(default)]
    pub ffprobe_path_override: Option<PathBuf>,
    #[serde(default)]
    pub mpv_path_override: Option<PathBuf>,
    #[serde(default)]
    pub raw2bmx_path_override: Option<PathBuf>,
    #[serde(default)]
    pub bmxtranswrap_path_override: Option<PathBuf>,
    #[serde(default)]
    pub mxf2raw_path_override: Option<PathBuf>,
    #[serde(default)]
    pub ytdlp_path_override: Option<PathBuf>,
    #[serde(default)]
    pub ytdlp_rs_path_override: Option<PathBuf>,
    #[serde(default)]
    pub whisper_path_override: Option<PathBuf>,
    #[serde(default)]
    pub whisper_model_path: Option<PathBuf>,
    #[serde(default)]
    pub whisper_model: WhisperModel,
    #[serde(default = "default_whisper_language")]
    pub whisper_language: String,
    #[serde(default)]
    pub whisper_format: TranscriptFormat,
    #[serde(default)]
    pub whisper_translate_to_english: bool,
    #[serde(default = "default_true")]
    pub whisper_vad_enabled: bool,
    #[serde(default)]
    pub silero_vad_model_override: Option<PathBuf>,
    #[serde(default = "default_vad_threshold")]
    pub whisper_vad_threshold: f32,
    #[serde(default)]
    pub wav2vec2_enabled: bool,
    #[serde(default)]
    pub wav2vec2_model_dir: Option<PathBuf>,
    #[serde(default)]
    pub rclone_path_override: Option<PathBuf>,
    #[serde(default)]
    pub tesseract_path_override: Option<PathBuf>,
    #[serde(default)]
    pub avmenc_path_override: Option<PathBuf>,
    #[serde(default)]
    pub avmdec_path_override: Option<PathBuf>,
    #[serde(default)]
    pub ssimulacra2_path_override: Option<PathBuf>,
    #[serde(default = "default_ocr_language")]
    pub ocr_language: String,
    #[serde(default)]
    pub rclone: RcloneConfig,
    #[serde(default)]
    pub capture: CaptureSettings,
    #[serde(default)]
    pub screenshot: ScreenshotSettings,
    #[serde(default)]
    pub post_conversion: PostConversionSettings,
    #[serde(default)]
    pub comment_settings: CommentSettings,
    #[serde(default)]
    pub preview_cache_policy: PreviewCacheCleanupPolicy,
    #[serde(default)]
    pub package_metadata: PackageMetadataSettings,
    #[serde(default)]
    pub shortcuts: ShortcutMap,
}

fn default_true() -> bool {
    true
}

fn default_watch_ledger_retention_days() -> u32 {
    7
}

fn default_output_cleanup_days() -> u32 {
    14
}

fn default_ocr_language() -> String {
    "eng".to_string()
}

fn default_whisper_language() -> String {
    "auto".to_string()
}

fn default_vad_threshold() -> f32 {
    0.5
}

fn default_filename_template() -> String {
    DEFAULT_FILENAME_TEMPLATE.to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            output_dir: default_output_dir(),
            download_dir: default_download_dir(),
            filename_template: default_filename_template(),
            default_preset: ExportPreset::H264,
            preset_options: PresetOptions::default(),
            overwrite_existing: false,
            watch_folder_path: None,
            watch_folder_enabled: false,
            watch_folder_auto_convert: true,
            watch_folder_include_subfolders: false,
            watch_folder_ledger_retention_days: default_watch_ledger_retention_days(),
            output_cleanup_enabled: false,
            output_cleanup_days: default_output_cleanup_days(),
            ytdlp_quality: YtDlpQuality::Best,
            ytdlp_cookie_source: YtDlpCookieSource::None,
            ytdlp_auto_enqueue: true,
            prefer_ytdlp_rs: true,
            keep_subtitles: false,
            ffmpeg_path_override: None,
            ffprobe_path_override: None,
            mpv_path_override: None,
            raw2bmx_path_override: None,
            bmxtranswrap_path_override: None,
            mxf2raw_path_override: None,
            ytdlp_path_override: None,
            ytdlp_rs_path_override: None,
            whisper_path_override: None,
            whisper_model_path: None,
            whisper_model: WhisperModel::default(),
            whisper_language: default_whisper_language(),
            whisper_format: TranscriptFormat::default(),
            whisper_translate_to_english: false,
            whisper_vad_enabled: true,
            silero_vad_model_override: None,
            whisper_vad_threshold: 0.5,
            wav2vec2_enabled: false,
            wav2vec2_model_dir: None,
            rclone_path_override: None,
            tesseract_path_override: None,
            avmenc_path_override: None,
            avmdec_path_override: None,
            ssimulacra2_path_override: None,
            ocr_language: default_ocr_language(),
            rclone: RcloneConfig::default(),
            capture: CaptureSettings::default(),
            screenshot: ScreenshotSettings::default(),
            post_conversion: PostConversionSettings::default(),
            comment_settings: CommentSettings::default(),
            preview_cache_policy: PreviewCacheCleanupPolicy::default(),
            package_metadata: PackageMetadataSettings::default(),
            shortcuts: ShortcutMap::default(),
        }
    }
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|dirs| dirs.config_dir().join("settings.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut settings: Self = toml::from_str(&raw).unwrap_or_default();
        settings.preset_options.ensure_custom_slots();
        settings
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        fs::write(path, encoded)
    }

    /// Exports a portable JSON settings snapshot (Swift `SettingsSnapshot.swift`).
    pub fn export_snapshot_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Imports a portable settings snapshot from JSON or TOML.
    pub fn import_snapshot(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let mut settings: Self = if trimmed.starts_with('{') {
            serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON settings snapshot: {e}"))?
        } else {
            toml::from_str(trimmed).map_err(|e| format!("Invalid TOML settings snapshot: {e}"))?
        };
        settings.preset_options.ensure_custom_slots();
        Ok(settings)
    }
}

pub fn default_output_dir() -> PathBuf {
    if let Some(user_dirs) = UserDirs::new() {
        if let Some(video_dir) = user_dirs.video_dir() {
            return video_dir.join("Aagedal Media Converter");
        }
        return user_dirs.home_dir().join("Aagedal Media Converter");
    }
    PathBuf::from("./output")
}

pub fn default_download_dir() -> PathBuf {
    if let Some(user_dirs) = UserDirs::new() {
        if let Some(dl_dir) = user_dirs.download_dir() {
            return dl_dir.join("Aagedal Media Converter");
        }
        return user_dirs.home_dir().join("Downloads");
    }
    PathBuf::from("./downloads")
}

pub fn default_capture_dir() -> PathBuf {
    if let Some(user_dirs) = UserDirs::new() {
        if let Some(video_dir) = user_dirs.video_dir() {
            return video_dir.join("Aagedal Screen Captures");
        }
        return user_dirs.home_dir().join("Aagedal Screen Captures");
    }
    PathBuf::from("./captures")
}

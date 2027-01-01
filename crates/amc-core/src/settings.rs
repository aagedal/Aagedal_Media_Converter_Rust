use crate::capture::CaptureSettings;
use crate::filename::{DEFAULT_FILENAME_TEMPLATE, FileNameProcessingSettings};
use crate::i18n::UiLanguage;
use crate::metadata_edit::{MetadataSidecarFormat, TimecodeMode};
use crate::mxf_broadcast::McaChannelDefaults;
use crate::preset::{ExportPreset, PresetOptions};
use crate::screenshot::ScreenshotSettings;
use crate::shortcuts::{ShortcutMap, ShortcutPreset};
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
    Opera,
    Vivaldi,
    Whale,
    Zen,
    Helium,
    HeliumNeo,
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
        Self::Opera,
        Self::Vivaldi,
        Self::Whale,
        Self::Zen,
        Self::Helium,
        Self::HeliumNeo,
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
            Self::Opera => "Opera",
            Self::Vivaldi => "Vivaldi",
            Self::Whale => "Whale",
            Self::Zen => "Zen",
            Self::Helium => "Helium",
            Self::HeliumNeo => "Helium Neo",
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
            Self::Opera => Some("opera"),
            Self::Vivaldi => Some("vivaldi"),
            Self::Whale => Some("whale"),
            Self::Zen => Some("firefox"),
            Self::Helium | Self::HeliumNeo => Some("chromium"),
        }
    }

    pub fn ytdlp_arg_with_profile(self, profile: Option<&str>) -> Option<String> {
        let base = self.ytdlp_arg()?;
        let prof = profile.map(str::trim).filter(|s| !s.is_empty());
        match prof {
            Some(p) => Some(format!("{base}:{p}")),
            None => Some(base.to_string()),
        }
    }
}

/// Filename character restriction mode for `yt-dlp` downloads (Swift `YTDLPFilenameRestrictionMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum YtDlpFilenameRestrictionMode {
    Off,
    #[default]
    WindowsSafe,
    AsciiOnly,
}

impl YtDlpFilenameRestrictionMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::WindowsSafe, Self::AsciiOnly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Original)",
            Self::WindowsSafe => "Windows-Safe",
            Self::AsciiOnly => "ASCII Only",
        }
    }

    pub fn ytdlp_flag(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::WindowsSafe => Some("--windows-filenames"),
            Self::AsciiOnly => Some("--restrict-filenames"),
        }
    }
}

/// Date formatting styles for comment date tags (ported from Swift `CommentSettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CommentDateFormat {
    #[default]
    IsoYyyyMmDd,
    CompactYyyyMmDd,
    DdMmYyyySlash,
    MmDdYyyySlash,
    DdMmYyyyDot,
    YyyyMmDdDot,
    MmmDdYyyy,
    DdMmmYyyy,
}

impl CommentDateFormat {
    pub const ALL: &'static [Self] = &[
        Self::IsoYyyyMmDd,
        Self::CompactYyyyMmDd,
        Self::DdMmYyyySlash,
        Self::MmDdYyyySlash,
        Self::DdMmYyyyDot,
        Self::YyyyMmDdDot,
        Self::MmmDdYyyy,
        Self::DdMmmYyyy,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::IsoYyyyMmDd => "YYYY-MM-DD",
            Self::CompactYyyyMmDd => "YYYYMMDD",
            Self::DdMmYyyySlash => "DD/MM/YYYY",
            Self::MmDdYyyySlash => "MM/DD/YYYY",
            Self::DdMmYyyyDot => "DD.MM.YYYY",
            Self::YyyyMmDdDot => "YYYY.MM.DD",
            Self::MmmDdYyyy => "MMM DD, YYYY",
            Self::DdMmmYyyy => "DD MMM YYYY",
        }
    }

    pub fn format_ymd(self, ymd: &str) -> String {
        let trimmed = ymd.trim();
        let parts: Vec<&str> = trimmed.split('-').collect();
        if parts.len() != 3 {
            return trimmed.to_string();
        }
        let (y, m, d) = (parts[0], parts[1], parts[2]);
        let month_name = match m {
            "01" => "Jan",
            "02" => "Feb",
            "03" => "Mar",
            "04" => "Apr",
            "05" => "May",
            "06" => "Jun",
            "07" => "Jul",
            "08" => "Aug",
            "09" => "Sep",
            "10" => "Oct",
            "11" => "Nov",
            "12" => "Dec",
            _ => m,
        };
        match self {
            Self::IsoYyyyMmDd => format!("{y}-{m}-{d}"),
            Self::CompactYyyyMmDd => format!("{y}{m}{d}"),
            Self::DdMmYyyySlash => format!("{d}/{m}/{y}"),
            Self::MmDdYyyySlash => format!("{m}/{d}/{y}"),
            Self::DdMmYyyyDot => format!("{d}.{m}.{y}"),
            Self::YyyyMmDdDot => format!("{y}.{m}.{d}"),
            Self::MmmDdYyyy => format!("{month_name} {d}, {y}"),
            Self::DdMmmYyyy => format!("{d} {month_name} {y}"),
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
    pub date_format: CommentDateFormat,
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
            date_format: CommentDateFormat::default(),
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
            let formatted_date = self.date_format.format_ymd(date_ymd);
            let dp = self.date_tag_prefix.trim();
            if dp.is_empty() {
                parts.push(formatted_date);
            } else {
                parts.push(format!("{dp} {formatted_date}"));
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
/// Unit for watch folder age thresholds (ported from Swift `WatchFolderDurationUnit.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WatchFolderDurationUnit {
    Minutes,
    Hours,
    #[default]
    Days,
}

impl WatchFolderDurationUnit {
    pub const ALL: &'static [Self] = &[Self::Minutes, Self::Hours, Self::Days];

    pub fn label(self) -> &'static str {
        match self {
            Self::Minutes => "Minutes",
            Self::Hours => "Hours",
            Self::Days => "Days",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Minutes => "min",
            Self::Hours => "hr",
            Self::Days => "d",
        }
    }

    pub fn seconds_multiplier(self) -> u64 {
        match self {
            Self::Minutes => 60,
            Self::Hours => 3_600,
            Self::Days => 86_400,
        }
    }
}

/// Auto-export report format for post-conversion quality analytics (`AnalyticsSettingsView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AnalyticsAutoExportFormat {
    #[default]
    Html,
    Json,
    Markdown,
}

impl AnalyticsAutoExportFormat {
    pub const ALL: &'static [Self] = &[Self::Html, Self::Json, Self::Markdown];

    pub fn label(self) -> &'static str {
        match self {
            Self::Html => "HTML (Charts)",
            Self::Json => "JSON",
            Self::Markdown => "Markdown",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Json => "json",
            Self::Markdown => "md",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostConversionSettings {
    #[serde(default)]
    pub open_output_folder_on_complete: bool,
    #[serde(default)]
    pub generate_metadata_sidecar: bool,
    #[serde(default)]
    pub sidecar_format: MetadataSidecarFormat,
    #[serde(default = "crate::default_true")]
    pub record_encode_history: bool,
    #[serde(default = "crate::default_true")]
    pub auto_save_session: bool,
    #[serde(default = "crate::default_true")]
    pub prevent_sleep_during_conversion: bool,
    #[serde(default = "crate::default_true")]
    pub notify_on_complete: bool,
    #[serde(default = "crate::default_true")]
    pub play_sound_on_success: bool,
    #[serde(default = "crate::default_true")]
    pub play_sound_on_error: bool,
    #[serde(default)]
    pub auto_clear_completed: bool,
    /// Automatically enable quality analytics on newly added queue items.
    #[serde(default)]
    pub auto_analytics_default: bool,
    /// Enabled quality metrics for post-conversion analytics (`psnr`, `xpsnr`, `ssim`, `vmaf`, `ssimulacra2`).
    #[serde(default = "default_auto_analytics_metrics")]
    pub auto_analytics_metrics: Vec<String>,
    /// Export an HTML/JSON/Markdown quality analytics sidecar next to the encoded output when auto-analytics finishes.
    #[serde(default)]
    pub auto_analytics_export_report: bool,
    /// Format used when `auto_analytics_export_report` is enabled.
    #[serde(default)]
    pub auto_analytics_export_format: AnalyticsAutoExportFormat,
    /// Automatically enable Whisper subtitle generation on newly added queue items.
    #[serde(default)]
    pub auto_transcribe_default: bool,
    /// Mux generated SRT subtitles into the output container (`mov_text` for MP4/MOV, `subrip` for MKV) while keeping external `.srt`.
    #[serde(default)]
    pub embed_generated_subtitles: bool,
}

fn default_auto_analytics_metrics() -> Vec<String> {
    vec!["psnr".to_string(), "ssim".to_string(), "vmaf".to_string()]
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
            auto_analytics_default: false,
            auto_analytics_metrics: default_auto_analytics_metrics(),
            auto_analytics_export_report: false,
            auto_analytics_export_format: AnalyticsAutoExportFormat::Html,
            auto_transcribe_default: false,
            embed_generated_subtitles: false,
        }
    }
}

impl PostConversionSettings {
    pub const ANALYTICS_METRIC_KEYS: &'static [(&'static str, &'static str)] = &[
        ("psnr", "PSNR"),
        ("xpsnr", "XPSNR"),
        ("ssim", "SSIM"),
        ("vmaf", "VMAF"),
        ("ssimulacra2", "SSIMULACRA2"),
    ];

    pub fn metric_enabled(&self, key: &str) -> bool {
        self.auto_analytics_metrics
            .iter()
            .any(|m| m.eq_ignore_ascii_case(key))
    }

    pub fn toggle_metric(&mut self, key: &str) {
        if let Some(pos) = self
            .auto_analytics_metrics
            .iter()
            .position(|m| m.eq_ignore_ascii_case(key))
        {
            self.auto_analytics_metrics.remove(pos);
        } else {
            self.auto_analytics_metrics.push(key.to_ascii_lowercase());
        }
    }
}

/// Supported MCP client configuration generators (ported from Swift 4.8 `AgentAccessSettingsView.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum McpClientKind {
    #[default]
    ClaudeDesktop,
    ClaudeCode,
    Codex,
    OpenCode,
}

impl McpClientKind {
    pub const ALL: &'static [Self] = &[
        Self::ClaudeDesktop,
        Self::ClaudeCode,
        Self::Codex,
        Self::OpenCode,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn config_hint(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Paste into claude_desktop_config.json",
            Self::ClaudeCode => "Run in your terminal to register globally",
            Self::Codex => "Run in your terminal to register with Codex CLI",
            Self::OpenCode => "Paste into opencode.json",
        }
    }

    /// Generates the ready-to-paste client configuration JSON or CLI command for `mcp_binary`.
    pub fn generate_config(self, mcp_binary: &std::path::Path) -> String {
        let bin_str = mcp_binary.to_string_lossy();
        let shell_quoted = format!("'{}'", bin_str.replace('\'', "'\\''"));
        match self {
            Self::ClaudeCode => {
                format!("claude mcp add --scope user aagedal-media-converter -- {shell_quoted}")
            }
            Self::Codex => {
                format!("codex mcp add aagedal-media-converter -- {shell_quoted}")
            }
            Self::ClaudeDesktop => {
                let val = serde_json::json!({
                    "mcpServers": {
                        "aagedal-media-converter": {
                            "command": bin_str.as_ref()
                        }
                    }
                });
                serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into())
            }
            Self::OpenCode => {
                let val = serde_json::json!({
                    "$schema": "https://opencode.ai/config.json",
                    "mcp": {
                        "aagedal-media-converter": {
                            "type": "local",
                            "command": [bin_str.as_ref()],
                            "enabled": true
                        }
                    }
                });
                serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into())
            }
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

    /// Resolves effective per-item DCP metadata using the item override when present,
    /// falling back to remembered defaults and the input filename stem (Swift `PackageMetadataSettings.resolveDCPMetadata`).
    pub fn resolve_dcp_metadata(
        &self,
        item_meta: Option<&crate::cinema::DcpItemMetadata>,
        input_path: &std::path::Path,
    ) -> crate::cinema::DcpItemMetadata {
        let fallback_title = input_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Aagedal_DCP")
            .to_string();
        match item_meta {
            Some(m) => crate::cinema::DcpItemMetadata {
                content_title: if m.content_title.trim().is_empty() {
                    fallback_title
                } else {
                    m.content_title.clone()
                },
                content_kind: m.content_kind,
                annotation: if m.annotation.trim().is_empty() {
                    self.annotation.clone()
                } else {
                    m.annotation.clone()
                },
                rating_label: m.rating_label.clone(),
                audio_language: if m.audio_language.trim().is_empty() {
                    "en".to_string()
                } else {
                    m.audio_language.clone()
                },
            },
            None => crate::cinema::DcpItemMetadata {
                content_title: fallback_title,
                content_kind: crate::cinema::DcpContentKind::from_str_lossy(&self.dcp_content_kind),
                annotation: self.annotation.clone(),
                rating_label: String::new(),
                audio_language: "en".to_string(),
            },
        }
    }

    /// Resolves effective per-item IMF metadata using the item override when present,
    /// falling back to remembered defaults and the input filename stem (Swift `PackageMetadataSettings.resolveIMFMetadata`).
    pub fn resolve_imf_metadata(
        &self,
        item_meta: Option<&crate::cinema::ImfItemMetadata>,
        input_path: &std::path::Path,
    ) -> crate::cinema::ImfItemMetadata {
        let fallback_title = input_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Aagedal_IMF")
            .to_string();
        match item_meta {
            Some(m) => crate::cinema::ImfItemMetadata {
                content_title: if m.content_title.trim().is_empty() {
                    fallback_title
                } else {
                    m.content_title.clone()
                },
                content_kind: m.content_kind,
                annotation: if m.annotation.trim().is_empty() {
                    self.annotation.clone()
                } else {
                    m.annotation.clone()
                },
                audio_language: if m.audio_language.trim().is_empty() {
                    "en".to_string()
                } else {
                    m.audio_language.clone()
                },
            },
            None => crate::cinema::ImfItemMetadata {
                content_title: fallback_title,
                content_kind: crate::cinema::ImfContentKind::from_str_lossy(&self.imf_content_kind),
                annotation: self.annotation.clone(),
                audio_language: "en".to_string(),
            },
        }
    }
}

/// Subfolder naming mode when saving outputs next to the original source file.
/// Ported from Swift `OutputDestinationSettings` (`ConversionPreparationSettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OutputSubfolderMode {
    #[default]
    CustomName,
    PresetSuffix,
}

impl OutputSubfolderMode {
    pub const ALL: &'static [Self] = &[Self::CustomName, Self::PresetSuffix];

    pub fn label(self) -> &'static str {
        match self {
            Self::CustomName => "Custom Subfolder",
            Self::PresetSuffix => "Preset Suffix",
        }
    }
}

/// Output destination policy controlling whether encoded files go into the global
/// output folder or next to each source file (with an optional subfolder).
/// Ported from Swift `OutputDestinationSettings` (`ConversionPreparationSettings.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDestinationSettings {
    #[serde(default)]
    pub save_next_to_original: bool,
    #[serde(default)]
    pub use_subfolder: bool,
    #[serde(default)]
    pub subfolder_mode: OutputSubfolderMode,
    #[serde(default = "default_output_subfolder_name")]
    pub custom_subfolder_name: String,
}

fn default_output_subfolder_name() -> String {
    "Converted".to_string()
}

impl Default for OutputDestinationSettings {
    fn default() -> Self {
        Self {
            save_next_to_original: false,
            use_subfolder: false,
            subfolder_mode: OutputSubfolderMode::CustomName,
            custom_subfolder_name: default_output_subfolder_name(),
        }
    }
}

impl OutputDestinationSettings {
    /// Sidecar filename extension storing the original P2 card root next to cached rewraps.
    pub const P2_CARD_ROOT_MARKER_EXT: &'static str = "amc-p2-card-root";

    /// Resolves the output directory for a single source file.
    ///
    /// When `save_next_to_original` is disabled, returns `default_output_dir`.
    /// When enabled, saves in the source's parent folder (or the original P2 card root
    /// if a `.amc-p2-card-root` pointer exists next to a cached P2 rewrap), optionally
    /// appending a sanitized subfolder.
    pub fn resolve_dir_for_source(
        &self,
        source: &std::path::Path,
        default_output_dir: &std::path::Path,
        preset_suffix: &str,
    ) -> PathBuf {
        if !self.save_next_to_original {
            return default_output_dir.to_path_buf();
        }
        let base_dir = Self::resolve_p2_card_root(source)
            .or_else(|| {
                source
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(std::path::Path::to_path_buf)
            })
            .unwrap_or_else(|| default_output_dir.to_path_buf());

        if !self.use_subfolder {
            return base_dir;
        }
        let raw_sub = match self.subfolder_mode {
            OutputSubfolderMode::PresetSuffix => preset_suffix.trim_start_matches('_'),
            OutputSubfolderMode::CustomName => self.custom_subfolder_name.trim(),
        };
        let sanitized = sanitize_subfolder_name(raw_sub);
        if sanitized.is_empty() {
            base_dir
        } else {
            base_dir.join(sanitized)
        }
    }

    fn resolve_p2_card_root(source: &std::path::Path) -> Option<PathBuf> {
        let mut marker_os = source.as_os_str().to_os_string();
        marker_os.push(".");
        marker_os.push(Self::P2_CARD_ROOT_MARKER_EXT);
        let marker = PathBuf::from(marker_os);
        let raw = fs::read_to_string(&marker).ok()?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

fn sanitize_subfolder_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        String::new()
    } else {
        trimmed.to_string()
    }
}

/// Preferred initial timecode display mode in Preview and Fullscreen players
/// (ported from Swift `GeneralSettingsView.preferredTimecodeDisplayMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlayerTimecodeDisplayMode {
    #[default]
    #[serde(alias = "ElapsedSeconds")]
    RelativeSmpte,
    SourceTimecode,
    Frames,
}

impl PlayerTimecodeDisplayMode {
    pub const ALL: &'static [Self] = &[
        Self::RelativeSmpte,
        Self::SourceTimecode,
        Self::Frames,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RelativeSmpte => "Relative Timecode (REL TC)",
            Self::SourceTimecode => "Source Timecode (SRC TC)",
            Self::Frames => "Frame Numbers",
        }
    }
}

pub const CURRENT_SETTINGS_SCHEMA_VERSION: u32 = 3;

fn default_deserialized_schema_version() -> u32 {
    // Legacy pre-schema_version configs deserialize as 0 so `migrate_in_place()` runs.
    0
}

fn default_whisper_max_line_length() -> usize {
    42
}

fn default_vad_min_speech_ms() -> u32 {
    100
}

fn default_vad_min_silence_ms() -> u32 {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    #[serde(default = "default_deserialized_schema_version")]
    pub schema_version: u32,
    pub output_dir: PathBuf,
    #[serde(default)]
    pub output_destination: OutputDestinationSettings,
    #[serde(default = "default_download_dir")]
    pub download_dir: PathBuf,
    #[serde(default = "default_filename_template")]
    pub filename_template: String,
    #[serde(default)]
    pub filename_processing: FileNameProcessingSettings,
    /// Compact single-line queue list mode (Swift 4.8 `Use compact list view`).
    #[serde(default)]
    pub compact_queue_view: bool,
    /// When enabled, Reset Item also clears trim, crop, and audio routing (Swift 4.8).
    #[serde(default)]
    pub reset_clears_edits: bool,
    /// Show the quick date-tag toggle button on queue cards (Swift 4.8).
    #[serde(default = "crate::default_true")]
    pub show_date_tag_button: bool,
    /// New encoding groups default to Merge/Concat mode (mutually exclusive with sequential naming).
    #[serde(default)]
    pub default_group_merge: bool,
    /// New encoding groups default to sequential filename numbering.
    #[serde(default)]
    pub default_group_sequential_naming: bool,
    /// Allow `yt-dlp` / `yt-dlp-rs` downloads from LAN, loopback, link-local, or `.local` hosts.
    #[serde(default)]
    pub ytdlp_allow_private_network: bool,
    /// Optional shared folder for cross-machine settings sync (`SettingsSyncService.swift`).
    #[serde(default)]
    pub settings_sync_enabled: bool,
    #[serde(default)]
    pub settings_sync_folder: Option<PathBuf>,
    /// Sync encode history per machine inside `<settings_sync_folder>/History/<device_id>.json` (Swift 4.8).
    #[serde(default)]
    pub encode_history_sync_enabled: bool,
    pub default_preset: ExportPreset,
    pub preset_options: PresetOptions,
    pub overwrite_existing: bool,
    #[serde(default)]
    pub watch_folder_path: Option<PathBuf>,
    #[serde(default)]
    pub watch_folder_enabled: bool,
    #[serde(default = "crate::default_true")]
    pub watch_folder_auto_convert: bool,
    #[serde(default)]
    pub watch_folder_include_subfolders: bool,
    /// When enabled alongside `watch_folder_include_subfolders`, mirrors the source file's
    /// relative subfolder path under the watch folder into the output directory.
    #[serde(default)]
    pub watch_folder_preserve_subfolders: bool,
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
    /// Optional browser profile name/path appended to `--cookies-from-browser` (e.g. Zen / Helium profile).
    #[serde(default)]
    pub ytdlp_cookie_profile: String,
    #[serde(default)]
    pub ytdlp_filename_restriction: YtDlpFilenameRestrictionMode,
    #[serde(default = "crate::default_true")]
    pub ytdlp_auto_enqueue: bool,
    /// Automatically start encoding queued files after download finishes.
    #[serde(default)]
    pub ytdlp_auto_encode: bool,
    /// Automatically mark downloaded files for cloud upload.
    #[serde(default)]
    pub ytdlp_auto_upload: bool,
    /// Keep system awake while waiting for scheduled or upcoming live-stream downloads.
    #[serde(default = "crate::default_true")]
    pub ytdlp_keep_awake_while_waiting: bool,
    /// Record live streams to edit-while-recording growing `.mov` when supported (`yt-dlp-rs`).
    #[serde(default)]
    pub ytdlp_growing_file_recording: bool,
    /// Optional explicit path override for the `deno` JS runtime used by `yt-dlp`.
    #[serde(default)]
    pub deno_path_override: Option<PathBuf>,
    /// Prefer native `yt-dlp-rs` for supported sites with automatic fallback to `yt-dlp`.
    #[serde(default = "crate::default_true")]
    pub prefer_ytdlp_rs: bool,
    /// Keep the app-managed yt-dlp, Deno and yt-dlp-rs up to date in the background (Swift
    /// "Update automatically"). Which version is chosen lives with the tools, per machine.
    #[serde(default = "crate::default_true")]
    pub ytdlp_auto_update: bool,
    #[serde(default = "crate::default_true")]
    pub deno_auto_update: bool,
    #[serde(default = "crate::default_true")]
    pub ytdlp_rs_auto_update: bool,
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
    #[serde(default = "crate::default_true")]
    pub whisper_vad_enabled: bool,
    #[serde(default)]
    pub silero_vad_model_override: Option<PathBuf>,
    #[serde(default = "default_vad_threshold")]
    pub whisper_vad_threshold: f32,
    #[serde(default = "default_vad_min_speech_ms")]
    pub whisper_vad_min_speech_ms: u32,
    #[serde(default = "default_vad_min_silence_ms")]
    pub whisper_vad_min_silence_ms: u32,
    #[serde(default)]
    pub whisper_speaker_style: crate::transcription::SubtitleSpeakerStyle,
    #[serde(default = "default_whisper_max_line_length")]
    pub whisper_max_line_length: usize,
    #[serde(default)]
    pub whisper_vocabulary: String,
    #[serde(default)]
    pub whisper_faster_transcription: bool,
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
    /// Default start timecode mode applied to newly queued video items.
    #[serde(default)]
    pub default_timecode_mode: TimecodeMode,
    /// Default manual timecode value used when `default_timecode_mode == TimecodeMode::Manual`.
    #[serde(default = "default_manual_timecode")]
    pub default_manual_timecode: String,
    /// Presets hidden from the main toolbar preset picker (Swift `PresetManager.visiblePresets`).
    #[serde(default)]
    pub hidden_presets: Vec<ExportPreset>,
    /// Encode history retention in days (`0` = Forever; Swift `HistorySettingsView`).
    #[serde(default = "default_history_retention_days")]
    pub history_retention_days: u32,
    /// Ask for confirmation before quitting while an encode is in progress.
    #[serde(default = "crate::default_true")]
    pub confirm_quit_while_encoding: bool,
    /// Watch-folder file settling time in seconds before auto-importing.
    #[serde(default = "default_watch_settling_secs")]
    pub watch_folder_settling_secs: u64,
    /// Activate Watch Folder monitoring automatically when the app launches.
    #[serde(default)]
    pub watch_folder_activate_on_launch: bool,
    /// Keep the system awake while Watch Folder mode is active.
    #[serde(default)]
    pub watch_folder_keep_awake: bool,
    /// Ignore watch-folder files older than N days (`0` = disabled, legacy fallback).
    #[serde(default)]
    pub watch_folder_ignore_older_days: u32,
    /// Flexible value for ignoring old watch-folder files (`0` = disabled; pairs with `watch_folder_ignore_older_unit`).
    #[serde(default)]
    pub watch_folder_ignore_older_value: u32,
    /// Unit for `watch_folder_ignore_older_value` (Minutes / Hours / Days).
    #[serde(default)]
    pub watch_folder_ignore_older_unit: WatchFolderDurationUnit,
    /// Auto-delete watch-folder source files older than N days (`0` = disabled, legacy fallback).
    #[serde(default)]
    pub watch_folder_delete_source_days: u32,
    /// Flexible value for auto-deleting old watch-folder sources (`0` = disabled; pairs with `watch_folder_delete_source_unit`).
    #[serde(default)]
    pub watch_folder_delete_source_value: u32,
    /// Unit for `watch_folder_delete_source_value` (Minutes / Hours / Days).
    #[serde(default)]
    pub watch_folder_delete_source_unit: WatchFolderDurationUnit,
    /// Opt-in per-channel-count default MCA soundfields for broadcast MXF exports (AVC-Intra / XDCAM).
    #[serde(default)]
    pub avc_intra_mca_defaults: McaChannelDefaults,
    /// Compare analytics at source resolution instead of encoded resolution.
    #[serde(default)]
    pub analytics_comparison_use_source_res: bool,
    /// Maximum sampled frames for SSIMULACRA2 quality analysis (5..500).
    #[serde(default = "default_ssimulacra2_max_frames")]
    pub analytics_ssimulacra2_max_frames: usize,
    /// Selected VMAF model as a libvmaf version string (see `VmafModel`); legacy
    /// `default` / `4k` / `phone` keys are migrated on load.
    #[serde(
        default = "default_vmaf_model",
        deserialize_with = "crate::analytics::deserialize_vmaf_model_key"
    )]
    pub analytics_vmaf_model: String,
    /// Master enable toggle for output filename processing rules.
    #[serde(default = "crate::default_true")]
    pub filename_processing_enabled: bool,
    /// Separate toggle to enable/disable custom filename template without erasing the template string.
    #[serde(default)]
    pub filename_custom_template_enabled: bool,
    /// Customizable `{date}` token format for filename templates (e.g. `YYYY-MM-DD`, `YYYYMMDD`).
    #[serde(default)]
    pub filename_date_format: CommentDateFormat,
    /// Mute audio by default on newly added VideoLoop items.
    #[serde(default)]
    pub videoloop_mute_by_default: bool,
    /// Show inline metadata comment editor row on queue cards (Swift `showCommentField`).
    #[serde(default = "crate::default_true")]
    pub show_comment_field: bool,
    /// Preferred initial timecode display mode in Preview and Fullscreen players.
    #[serde(default)]
    pub preferred_timecode_display_mode: PlayerTimecodeDisplayMode,
    /// Automatically export timeline markers (Resolve EDL + chapters) on stitched exports.
    #[serde(default)]
    pub export_stitch_markers: bool,
    /// Ignore first clip's trim-in offset when computing stitched output start timecode.
    #[serde(default)]
    pub ignore_stitch_timecode_trim_offset: bool,
    /// Preserve camera metadata via native trimmed MXF merges (`bmxtranswrap`).
    #[serde(default = "crate::default_true")]
    pub native_mxf_trimmed_merge: bool,
    /// Default preset applied to newly created Encoding Groups (`None` = follow queue preset).
    #[serde(default)]
    pub default_group_preset: Option<ExportPreset>,
    /// Automatically enable waveform video on newly imported audio-only items.
    #[serde(default)]
    pub default_waveform_video_enabled: bool,
    /// Persisted Fullscreen Player audio volume (`0..=100`).
    #[serde(default = "default_fullscreen_volume")]
    pub fullscreen_player_volume: f64,
    /// Persisted Fullscreen Player mute state.
    #[serde(default)]
    pub fullscreen_player_muted: bool,
    /// UTC unix timestamp of the most recent successful settings sync.
    #[serde(default)]
    pub settings_last_synced_utc: Option<u64>,
    /// The machine that wrote a synced snapshot (Swift `SettingsSnapshot.deviceName`). Set only
    /// in the sync file, so a machine can skip its own writes and name the other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_source_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_source_device_name: Option<String>,
    /// Automatically check GitHub Releases for newer versions on launch.
    #[serde(default = "crate::default_true")]
    pub auto_check_updates: bool,
    /// Frequency for automatic update checks.
    #[serde(default)]
    pub update_check_frequency: UpdateCheckFrequency,
    /// UTC unix timestamp of the last automatic update check.
    #[serde(default)]
    pub last_update_check_utc: Option<u64>,
    /// Persisted collapsed section titles in Metadata Viewer (`metadataWindowCollapsedSections`).
    #[serde(default)]
    pub metadata_collapsed_sections: Vec<String>,
    /// Master toggle enabling local MCP agent access (`AgentAccessSettingsView`).
    /// Opt-in (`false` by default) matching SwiftUI security policy.
    #[serde(default)]
    pub mcp_enabled: bool,
    /// Approved source folders allowlist for local MCP agents.
    #[serde(default)]
    pub mcp_approved_folders: Vec<PathBuf>,
    /// UI display language (`System` follows the OS locale; 10 built-in languages supported).
    #[serde(default)]
    pub app_language: UiLanguage,
    /// Use logarithmic dB vertical scale for the Trim Player waveform overlay.
    #[serde(default)]
    pub trim_waveform_log_scale: bool,
    #[serde(default)]
    pub shortcuts: ShortcutMap,
    /// User-saved named keyboard shortcut layout presets.
    #[serde(default)]
    pub shortcut_presets: Vec<ShortcutPreset>,
    /// Persisted main window bounds (machine-local, not synced across machines).
    #[serde(default)]
    pub window_width: Option<f32>,
    #[serde(default)]
    pub window_height: Option<f32>,
    #[serde(default)]
    pub window_x: Option<f32>,
    #[serde(default)]
    pub window_y: Option<f32>,
    /// Name of the active saved shortcut preset; `None` means the built-in defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_shortcut_preset: Option<String>,
    /// Display-only waveform enlargement set by the trim timeline's volume line while export
    /// volume is off, in dB (0…+24; Swift `waveformVisualScale`).
    #[serde(default)]
    pub trim_waveform_display_gain_db: f64,
    /// When merged clips already contain chapters, replace them with chapters at each
    /// clip boundary instead of keeping them. Off by default; Swift asks each time and
    /// keeps them when nobody can answer.
    #[serde(default)]
    pub replace_existing_stitch_chapters: bool,
    /// Last period picked in Encode Statistics (Swift `encodeStatisticsPeriod`, default 30 days).
    #[serde(default = "default_statistics_period")]
    pub statistics_period: crate::history::StatisticsPeriod,
}

/// Check interval for automatic GitHub Releases update notifications (`UpdateSettingsView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UpdateCheckFrequency {
    Daily,
    #[default]
    Weekly,
    Monthly,
}

impl UpdateCheckFrequency {
    pub const ALL: &'static [Self] = &[Self::Daily, Self::Weekly, Self::Monthly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
            Self::Monthly => "Monthly",
        }
    }

    pub fn interval_secs(self) -> u64 {
        match self {
            Self::Daily => 86_400,
            Self::Weekly => 7 * 86_400,
            Self::Monthly => 30 * 86_400,
        }
    }
}

fn default_fullscreen_volume() -> f64 {
    100.0
}

fn default_manual_timecode() -> String {
    "01:00:00:00".to_string()
}

fn default_history_retention_days() -> u32 {
    90
}

fn default_watch_settling_secs() -> u64 {
    3
}

fn default_ssimulacra2_max_frames() -> usize {
    60
}

fn default_vmaf_model() -> String {
    crate::analytics::VmafModel::default().version().to_string()
}

fn default_statistics_period() -> crate::history::StatisticsPeriod {
    crate::history::StatisticsPeriod::Days30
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
            schema_version: CURRENT_SETTINGS_SCHEMA_VERSION,
            output_dir: default_output_dir(),
            output_destination: OutputDestinationSettings::default(),
            download_dir: default_download_dir(),
            filename_template: default_filename_template(),
            filename_processing: FileNameProcessingSettings::default(),
            compact_queue_view: false,
            reset_clears_edits: false,
            show_date_tag_button: true,
            default_group_merge: false,
            default_group_sequential_naming: false,
            ytdlp_allow_private_network: false,
            settings_sync_enabled: false,
            settings_sync_folder: None,
            encode_history_sync_enabled: false,
            default_preset: ExportPreset::H264,
            preset_options: PresetOptions::default(),
            overwrite_existing: false,
            watch_folder_path: None,
            watch_folder_enabled: false,
            watch_folder_auto_convert: true,
            watch_folder_include_subfolders: false,
            watch_folder_preserve_subfolders: false,
            watch_folder_ledger_retention_days: default_watch_ledger_retention_days(),
            output_cleanup_enabled: false,
            output_cleanup_days: default_output_cleanup_days(),
            ytdlp_quality: YtDlpQuality::Best,
            ytdlp_cookie_source: YtDlpCookieSource::None,
            ytdlp_cookie_profile: String::new(),
            ytdlp_filename_restriction: YtDlpFilenameRestrictionMode::WindowsSafe,
            ytdlp_auto_enqueue: true,
            ytdlp_auto_encode: false,
            ytdlp_auto_upload: false,
            ytdlp_keep_awake_while_waiting: true,
            ytdlp_growing_file_recording: false,
            deno_path_override: None,
            prefer_ytdlp_rs: true,
            ytdlp_auto_update: true,
            deno_auto_update: true,
            ytdlp_rs_auto_update: true,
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
            whisper_vad_min_speech_ms: default_vad_min_speech_ms(),
            whisper_vad_min_silence_ms: default_vad_min_silence_ms(),
            whisper_speaker_style: crate::transcription::SubtitleSpeakerStyle::default(),
            whisper_max_line_length: default_whisper_max_line_length(),
            whisper_vocabulary: String::new(),
            whisper_faster_transcription: false,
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
            default_timecode_mode: TimecodeMode::default(),
            default_manual_timecode: default_manual_timecode(),
            hidden_presets: Vec::new(),
            history_retention_days: default_history_retention_days(),
            confirm_quit_while_encoding: true,
            watch_folder_settling_secs: default_watch_settling_secs(),
            watch_folder_activate_on_launch: false,
            watch_folder_keep_awake: false,
            watch_folder_ignore_older_days: 0,
            watch_folder_ignore_older_value: 0,
            watch_folder_ignore_older_unit: WatchFolderDurationUnit::Hours,
            watch_folder_delete_source_days: 0,
            watch_folder_delete_source_value: 0,
            watch_folder_delete_source_unit: WatchFolderDurationUnit::Days,
            avc_intra_mca_defaults: McaChannelDefaults::default(),
            analytics_comparison_use_source_res: false,
            analytics_ssimulacra2_max_frames: default_ssimulacra2_max_frames(),
            analytics_vmaf_model: default_vmaf_model(),
            filename_processing_enabled: true,
            filename_custom_template_enabled: false,
            filename_date_format: CommentDateFormat::IsoYyyyMmDd,
            videoloop_mute_by_default: false,
            show_comment_field: true,
            preferred_timecode_display_mode: PlayerTimecodeDisplayMode::RelativeSmpte,
            export_stitch_markers: false,
            ignore_stitch_timecode_trim_offset: false,
            native_mxf_trimmed_merge: true,
            default_group_preset: None,
            default_waveform_video_enabled: false,
            fullscreen_player_volume: default_fullscreen_volume(),
            fullscreen_player_muted: false,
            settings_last_synced_utc: None,
            sync_source_device_id: None,
            sync_source_device_name: None,
            auto_check_updates: true,
            update_check_frequency: UpdateCheckFrequency::Weekly,
            last_update_check_utc: None,
            metadata_collapsed_sections: Vec::new(),
            mcp_enabled: false,
            mcp_approved_folders: Vec::new(),
            app_language: UiLanguage::System,
            trim_waveform_log_scale: false,
            shortcuts: ShortcutMap::default(),
            shortcut_presets: Vec::new(),
            window_width: None,
            window_height: None,
            window_x: None,
            window_y: None,
            active_shortcut_preset: None,
            trim_waveform_display_gain_db: 0.0,
            replace_existing_stitch_chapters: false,
            statistics_period: default_statistics_period(),
        }
    }
}

impl AppSettings {
    /// Effective watch-folder "ignore files older than" threshold in seconds (`0` = disabled).
    /// Prefers `(watch_folder_ignore_older_value, watch_folder_ignore_older_unit)` when non-zero,
    /// falling back to legacy `watch_folder_ignore_older_days`.
    pub fn effective_watch_ignore_older_secs(&self) -> u64 {
        if self.watch_folder_ignore_older_value > 0 {
            u64::from(self.watch_folder_ignore_older_value)
                .saturating_mul(self.watch_folder_ignore_older_unit.seconds_multiplier())
        } else {
            u64::from(self.watch_folder_ignore_older_days).saturating_mul(86_400)
        }
    }

    /// Effective watch-folder "delete source files older than" threshold in seconds (`0` = disabled).
    /// Prefers `(watch_folder_delete_source_value, watch_folder_delete_source_unit)` when non-zero,
    /// falling back to legacy `watch_folder_delete_source_days`.
    pub fn effective_watch_delete_source_secs(&self) -> u64 {
        if self.watch_folder_delete_source_value > 0 {
            u64::from(self.watch_folder_delete_source_value)
                .saturating_mul(self.watch_folder_delete_source_unit.seconds_multiplier())
        } else {
            u64::from(self.watch_folder_delete_source_days).saturating_mul(86_400)
        }
    }

    /// Returns whether `preset` should be shown in the main preset picker, honoring both
    /// `hidden_presets` and `CustomPresetSlot::active` for custom slots.
    pub fn is_preset_visible(&self, preset: ExportPreset) -> bool {
        if let Some(idx) = preset.custom_slot_index()
            && self
                .preset_options
                .custom_slots
                .get(idx)
                .is_some_and(|slot| !slot.active)
        {
            return false;
        }
        !self.hidden_presets.contains(&preset)
    }

    /// Toggles visibility of `preset` in the preset picker (keeping at least 1 preset visible).
    pub fn toggle_preset_visibility(&mut self, preset: ExportPreset) {
        if let Some(pos) = self.hidden_presets.iter().position(|p| *p == preset) {
            self.hidden_presets.remove(pos);
        } else if self.visible_presets().len() > 1 {
            self.hidden_presets.push(preset);
        }
    }

    /// Returns all visible presets in canonical order.
    pub fn visible_presets(&self) -> Vec<ExportPreset> {
        ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| self.is_preset_visible(*p))
            .collect()
    }
    pub fn config_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|dirs| dirs.config_dir().join("settings.toml"))
    }

    pub fn backups_dir() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|dirs| dirs.config_dir().join("backups"))
    }

    /// Returns the effective filename template honoring `filename_processing_enabled` and
    /// `filename_custom_template_enabled`.
    pub fn effective_filename_template(&self) -> &str {
        if self.filename_processing_enabled
            && self.filename_custom_template_enabled
            && !self.filename_template.trim().is_empty()
        {
            self.filename_template.as_str()
        } else {
            DEFAULT_FILENAME_TEMPLATE
        }
    }

    /// Returns effective filename sanitization/counter/date-format rules honoring
    /// `filename_processing_enabled` and `filename_date_format`.
    pub fn effective_filename_processing(&self) -> FileNameProcessingSettings {
        let mut proc = self.filename_processing.clone();
        proc.enabled = self.filename_processing_enabled && proc.enabled;
        proc.date_format = Some(self.filename_date_format);
        proc
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut settings: Self = match toml::from_str(&raw) {
            Ok(parsed) => parsed,
            Err(_) => {
                // Back up unparseable settings before falling back so user configuration is never silently lost.
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let mut bak_os = path.as_os_str().to_os_string();
                bak_os.push(format!(".corrupt-{ts}.bak"));
                let _ = fs::write(PathBuf::from(bak_os), &raw);
                Self::default()
            }
        };
        settings.migrate_in_place();
        settings
    }

    /// Runs idempotent schema migrations and normalizes platform-local invariants.
    pub fn migrate_in_place(&mut self) {
        self.preset_options.ensure_custom_slots();
        self.preset_options.hardware_accel = self
            .preset_options
            .hardware_accel
            .effective_for_current_platform();
        self.preset_options.migrate_after_load();
        crate::shortcuts::ShortcutPresetLibrary {
            current: &mut self.shortcuts,
            presets: &mut self.shortcut_presets,
            active: &mut self.active_shortcut_preset,
        }
        .adopt_matching_preset();
        if self.whisper_max_line_length < 16 {
            self.whisper_max_line_length = default_whisper_max_line_length();
        }
        // One-time migration for legacy normalized fullscreen volume (`0.0..=1.5` -> `0..=150%`).
        // Performing this once at schema v2->v3 avoids turning a user's legitimate `1%` volume
        // into `100%` on every subsequent Fullscreen Player open.
        if self.schema_version < 3
            && self.fullscreen_player_volume > 0.0
            && self.fullscreen_player_volume <= 1.5
        {
            self.fullscreen_player_volume = (self.fullscreen_player_volume * 100.0).clamp(0.0, 150.0);
        }
        if self.schema_version < CURRENT_SETTINGS_SCHEMA_VERSION {
            self.schema_version = CURRENT_SETTINGS_SCHEMA_VERSION;
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        let mut stored = self.clone();
        stored.rclone.strip_keyring_secrets();
        let encoded = toml::to_string_pretty(&stored)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        atomic_write_string(&path, &encoded)
    }
}

/// Atomically writes `contents` to `path` via a unique sibling temporary file + rename,
/// removing the temp file if writing or renaming fails so interrupted writes never corrupt
/// persisted settings, history, or ledger files.
pub fn atomic_write_string(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
    let tmp_path = PathBuf::from(tmp_os);
    if let Err(err) = fs::write(&tmp_path, contents) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

impl AppSettings {

    /// Resolves the output directory for a source clip, honoring "Save Next to Original",
    /// optional subfolder settings, and Watch Folder relative subfolder preservation.
    pub fn resolved_output_dir_for(&self, source: &std::path::Path, preset: ExportPreset) -> PathBuf {
        let suffix = preset.file_suffix(&self.preset_options);
        let base = self
            .output_destination
            .resolve_dir_for_source(source, &self.output_dir, &suffix);
        if self.watch_folder_preserve_subfolders
            && !self.output_destination.save_next_to_original
            && let Some(watch_root) = self.watch_folder_path.as_deref()
            && let Some(src_parent) = source.parent()
            && let Ok(rel) = src_parent.strip_prefix(watch_root)
            && !rel.as_os_str().is_empty()
        {
            return base.join(rel);
        }
        base
    }

    /// Exports a portable JSON settings snapshot (Swift `SettingsSnapshot.swift`),
    /// stripping upload profile passwords and S3 secret keys so credentials never leak into sync/backups.
    pub fn export_snapshot_json(&self) -> Result<String, serde_json::Error> {
        let mut sanitized = self.clone();
        sanitized.rclone.strip_secrets();
        serde_json::to_string_pretty(&sanitized)
    }

    /// Imports a portable settings snapshot from JSON or TOML.
    pub fn import_snapshot(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let mut settings: Self = if trimmed.starts_with('{') {
            serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON settings snapshot: {e}"))?
        } else {
            toml::from_str(trimmed).map_err(|e| format!("Invalid TOML settings snapshot: {e}"))?
        };
        settings.migrate_in_place();
        Ok(settings)
    }

    /// Synchronizes settings with `sync_folder` (`aagedal-media-converter-settings.json`).
    /// If the remote sync file is newer than the local config file, writes a timestamped local
    /// backup before applying the incoming settings while preserving machine-specific sync folder
    /// settings; otherwise pushes the local settings snapshot to `sync_folder`.
    pub fn sync_with_folder(&mut self, sync_folder: &std::path::Path) -> Result<SettingsSyncOutcome, String> {
        if sync_folder.as_os_str().is_empty() {
            return Err("No sync folder configured.".into());
        }
        fs::create_dir_all(sync_folder)
            .map_err(|e| format!("Could not access sync folder: {e}"))?;
        let remote_path = sync_folder.join(SETTINGS_SYNC_FILE_NAME);

        let local_mtime = Self::config_path()
            .and_then(|p| fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        let remote_mtime = fs::metadata(&remote_path).ok().and_then(|m| m.modified().ok());

        let remote_is_newer = match (remote_mtime, local_mtime) {
            (Some(r), Some(l)) => r > l,
            (Some(_), None) => true,
            (None, _) => false,
        };

        if remote_is_newer && remote_path.is_file() {
            let raw = fs::read_to_string(&remote_path)
                .map_err(|e| format!("Failed to read sync file: {e}"))?;
            let incoming = Self::import_snapshot(&raw)?;

            // Automatic local backup before applying incoming settings
            let backup_path = self.write_local_backup().ok();
            *self = self.adopt_synced_snapshot(incoming, sync_folder);
            let _ = self.save();
            Ok(SettingsSyncOutcome::PulledFromSync {
                remote_path,
                backup_path,
            })
        } else {
            let json = self
                .export_sync_snapshot_json()
                .map_err(|e| format!("Failed to serialize settings: {e}"))?;
            atomic_write_string(&remote_path, &json)
                .map_err(|e| format!("Failed to write sync file: {e}"))?;
            self.settings_last_synced_utc = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs());
            let _ = self.save();
            Ok(SettingsSyncOutcome::PushedToSync { remote_path })
        }
    }

    /// The snapshot written to the sync folder: [`Self::export_snapshot_json`] stamped with this
    /// machine's identity.
    pub fn export_sync_snapshot_json(&self) -> Result<String, serde_json::Error> {
        let (device_id, device_name) = crate::local_history_device_identity();
        let mut stamped = self.clone();
        stamped.sync_source_device_id = Some(device_id);
        stamped.sync_source_device_name = Some(device_name);
        stamped.export_snapshot_json()
    }

    /// `incoming` as this machine's settings: machine-local paths and the sync configuration are
    /// kept, and the snapshot's source stamp is dropped.
    pub fn adopt_synced_snapshot(&self, mut incoming: Self, sync_folder: &std::path::Path) -> Self {
        incoming.settings_sync_enabled = self.settings_sync_enabled;
        incoming.settings_sync_folder = Some(sync_folder.to_path_buf());
        incoming.encode_history_sync_enabled = self.encode_history_sync_enabled;
        incoming.preserve_machine_local_overrides_from(self);
        incoming.sync_source_device_id = None;
        incoming.sync_source_device_name = None;
        incoming.settings_last_synced_utc = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs());
        incoming
    }

    /// Whether two settings differ in anything a sync carries (ignores the sync timestamp).
    pub fn differs_for_sync(&self, other: &Self) -> bool {
        let payload = |settings: &Self| {
            let mut settings = settings.clone();
            settings.settings_last_synced_utc = None;
            settings.sync_source_device_id = None;
            settings.sync_source_device_name = None;
            serde_json::to_value(&settings).ok()
        };
        payload(self) != payload(other)
    }

    /// Reads the sync folder's snapshot when another machine wrote it, for applying live
    /// (Swift `SettingsSyncService.checkForRemoteChanges`). `Ok(None)` for a missing file or
    /// this machine's own write.
    pub fn read_remote_sync_snapshot(
        sync_folder: &std::path::Path,
        local_device_id: &str,
    ) -> Result<Option<RemoteSettingsSnapshot>, String> {
        let path = sync_folder.join(SETTINGS_SYNC_FILE_NAME);
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("Failed to read sync file: {err}")),
        };
        let settings = Self::import_snapshot(&raw)?;
        if settings.sync_source_device_id.as_deref() == Some(local_device_id) {
            return Ok(None);
        }
        let device_name = settings
            .sync_source_device_name
            .clone()
            .filter(|name| !name.trim().is_empty());
        Ok(Some(RemoteSettingsSnapshot {
            settings,
            device_name,
        }))
    }

    /// Copies all machine-local binary, AI model, local folder, and hardware-accelerator
    /// overrides from `local` onto `self`. Prevents cross-machine settings sync or backup
    /// imports from overwriting local filesystem paths or redirecting executed binaries.
    pub fn preserve_machine_local_overrides_from(&mut self, local: &Self) {
        self.output_dir = local.output_dir.clone();
        self.download_dir = local.download_dir.clone();
        self.watch_folder_path = local.watch_folder_path.clone();
        self.screenshot.output_dir = local.screenshot.output_dir.clone();
        self.capture.output_dir = local.capture.output_dir.clone();
        self.capture.system_audio_device_id = local.capture.system_audio_device_id.clone();
        self.capture.microphone_device_id = local.capture.microphone_device_id.clone();
        self.mcp_enabled = local.mcp_enabled;
        self.mcp_approved_folders = local.mcp_approved_folders.clone();
        self.preset_options.hardware_accel = local.preset_options.hardware_accel;
        self.preset_options.copy_web_codec_hardware_from(&local.preset_options);
        self.window_width = local.window_width;
        self.window_height = local.window_height;
        self.window_x = local.window_x;
        self.window_y = local.window_y;
        self.ffmpeg_path_override = local.ffmpeg_path_override.clone();
        self.ffprobe_path_override = local.ffprobe_path_override.clone();
        self.mpv_path_override = local.mpv_path_override.clone();
        self.raw2bmx_path_override = local.raw2bmx_path_override.clone();
        self.bmxtranswrap_path_override = local.bmxtranswrap_path_override.clone();
        self.mxf2raw_path_override = local.mxf2raw_path_override.clone();
        self.ytdlp_path_override = local.ytdlp_path_override.clone();
        self.ytdlp_rs_path_override = local.ytdlp_rs_path_override.clone();
        self.deno_path_override = local.deno_path_override.clone();
        self.whisper_path_override = local.whisper_path_override.clone();
        self.whisper_model_path = local.whisper_model_path.clone();
        self.silero_vad_model_override = local.silero_vad_model_override.clone();
        self.wav2vec2_model_dir = local.wav2vec2_model_dir.clone();
        self.rclone_path_override = local.rclone_path_override.clone();
        self.tesseract_path_override = local.tesseract_path_override.clone();
        self.avmenc_path_override = local.avmenc_path_override.clone();
        self.avmdec_path_override = local.avmdec_path_override.clone();
        self.ssimulacra2_path_override = local.ssimulacra2_path_override.clone();
        self.rclone.restore_secrets_from(&local.rclone);
    }

    /// Writes a timestamped JSON backup of these settings to the local backups folder.
    pub fn write_local_backup(&self) -> std::io::Result<PathBuf> {
        let backup_dir = ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|d| d.config_dir().join("backups"))
            .unwrap_or_else(|| std::env::temp_dir().join("amc-settings-backups"));
        fs::create_dir_all(&backup_dir)?;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup_path = backup_dir.join(format!("settings-backup-{ts}.json"));
        let json = self
            .export_snapshot_json()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        atomic_write_string(&backup_path, &json)?;
        Ok(backup_path)
    }
}

/// File name of the settings snapshot inside the sync folder.
pub const SETTINGS_SYNC_FILE_NAME: &str = "aagedal-media-converter-settings.json";

/// A settings snapshot another machine wrote to the sync folder.
#[derive(Debug, Clone)]
pub struct RemoteSettingsSnapshot {
    pub settings: AppSettings,
    /// The writing machine's name, when the snapshot carries one.
    pub device_name: Option<String>,
}

/// Outcome of a folder-based settings sync (`AppSettings::sync_with_folder`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsSyncOutcome {
    PushedToSync {
        remote_path: PathBuf,
    },
    PulledFromSync {
        remote_path: PathBuf,
        backup_path: Option<PathBuf>,
    },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_sync_skips_own_writes_and_adopts_other_machines_keeping_local_paths() {
        let dir = tempfile::tempdir().unwrap();
        let (local_id, _) = crate::local_history_device_identity();
        let mut local = AppSettings {
            ffmpeg_path_override: Some(PathBuf::from("/opt/local/ffmpeg")),
            settings_sync_enabled: true,
            ..AppSettings::default()
        };
        local.settings_sync_folder = Some(dir.path().to_path_buf());
        let path = dir.path().join(SETTINGS_SYNC_FILE_NAME);

        // Our own write is ignored.
        std::fs::write(&path, local.export_sync_snapshot_json().unwrap()).unwrap();
        assert!(AppSettings::read_remote_sync_snapshot(dir.path(), &local_id).unwrap().is_none());

        // Another machine's write is read with its name.
        let mut other = AppSettings {
            overwrite_existing: !local.overwrite_existing,
            ffmpeg_path_override: Some(PathBuf::from("/elsewhere/ffmpeg")),
            ..AppSettings::default()
        };
        other.sync_source_device_id = Some("other-machine".into());
        other.sync_source_device_name = Some("studio-mac".into());
        std::fs::write(&path, other.export_snapshot_json().unwrap()).unwrap();
        let remote = AppSettings::read_remote_sync_snapshot(dir.path(), &local_id)
            .unwrap()
            .unwrap();
        assert_eq!(remote.device_name.as_deref(), Some("studio-mac"));

        let adopted = local.adopt_synced_snapshot(remote.settings, dir.path());
        assert_eq!(adopted.overwrite_existing, other.overwrite_existing);
        assert_eq!(adopted.ffmpeg_path_override, local.ffmpeg_path_override);
        assert!(adopted.settings_sync_enabled);
        assert_eq!(adopted.sync_source_device_id, None);
        assert!(adopted.differs_for_sync(&local));
        assert!(!adopted.differs_for_sync(&adopted.clone()));

        // A missing file is not an error.
        std::fs::remove_file(&path).unwrap();
        assert!(AppSettings::read_remote_sync_snapshot(dir.path(), &local_id).unwrap().is_none());
    }

    #[test]
    fn output_destination_resolves_default_next_to_source_and_subfolders() {
        let default_dir = PathBuf::from("/exports/default");
        let source = PathBuf::from("/media/shoot_day1/A001C001.MOV");

        let mut dest = OutputDestinationSettings::default();
        assert_eq!(
            dest.resolve_dir_for_source(&source, &default_dir, "_h264"),
            default_dir
        );

        dest.save_next_to_original = true;
        assert_eq!(
            dest.resolve_dir_for_source(&source, &default_dir, "_h264"),
            PathBuf::from("/media/shoot_day1")
        );

        dest.use_subfolder = true;
        dest.subfolder_mode = OutputSubfolderMode::CustomName;
        dest.custom_subfolder_name = "Proxies".to_string();
        assert_eq!(
            dest.resolve_dir_for_source(&source, &default_dir, "_h264"),
            PathBuf::from("/media/shoot_day1/Proxies")
        );

        dest.subfolder_mode = OutputSubfolderMode::PresetSuffix;
        assert_eq!(
            dest.resolve_dir_for_source(&source, &default_dir, "_prores"),
            PathBuf::from("/media/shoot_day1/prores")
        );

        // Path traversal characters in custom subfolder are safely neutralized
        dest.subfolder_mode = OutputSubfolderMode::CustomName;
        dest.custom_subfolder_name = "../escape/me".to_string();
        let resolved = dest.resolve_dir_for_source(&source, &default_dir, "_h264");
        assert_eq!(resolved.parent(), Some(std::path::Path::new("/media/shoot_day1")));
    }

    #[test]
    fn output_destination_resolves_p2_card_root_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let rewrap = tmp.path().join("P2-0001AA-1.mxf");
        fs::write(&rewrap, b"fake").unwrap();
        let mut marker_os = rewrap.as_os_str().to_os_string();
        marker_os.push(".");
        marker_os.push(OutputDestinationSettings::P2_CARD_ROOT_MARKER_EXT);
        fs::write(PathBuf::from(marker_os), "/mnt/cards/P2_ROLL_01\n").unwrap();

        let dest = OutputDestinationSettings {
            save_next_to_original: true,
            use_subfolder: true,
            subfolder_mode: OutputSubfolderMode::PresetSuffix,
            custom_subfolder_name: "Converted".into(),
        };
        assert_eq!(
            dest.resolve_dir_for_source(&rewrap, std::path::Path::new("/fallback"), "_prores"),
            PathBuf::from("/mnt/cards/P2_ROLL_01/prores")
        );
    }

    #[test]
    fn generates_mcp_client_configs_for_all_clients() {
        let bin = PathBuf::from("/usr/local/bin/aagedal-media-converter-mcp");
        let desktop = McpClientKind::ClaudeDesktop.generate_config(&bin);
        assert!(desktop.contains("\"mcpServers\""));
        assert!(desktop.contains("/usr/local/bin/aagedal-media-converter-mcp"));

        let claude_code = McpClientKind::ClaudeCode.generate_config(&bin);
        assert!(claude_code.starts_with("claude mcp add --scope user aagedal-media-converter -- "));

        let codex = McpClientKind::Codex.generate_config(&bin);
        assert!(codex.starts_with("codex mcp add aagedal-media-converter -- "));

        let opencode = McpClientKind::OpenCode.generate_config(&bin);
        assert!(opencode.contains("\"type\": \"local\""));
        assert!(opencode.contains("\"enabled\": true"));

        // Verify shell quoting escapes single quotes safely
        let weird_bin = PathBuf::from("/opt/user's apps/aagedal-media-converter-mcp");
        let quoted = McpClientKind::ClaudeCode.generate_config(&weird_bin);
        assert!(quoted.contains("'\\''"));
    }

    #[test]
    fn post_conversion_metric_toggles_work() {
        let mut post = PostConversionSettings::default();
        assert!(post.metric_enabled("vmaf"));
        assert!(!post.metric_enabled("xpsnr"));
        post.toggle_metric("xpsnr");
        assert!(post.metric_enabled("xpsnr"));
        post.toggle_metric("vmaf");
        assert!(!post.metric_enabled("vmaf"));
    }

    #[test]
    fn preserve_machine_local_overrides_protects_all_binary_and_model_paths() {
        let local = AppSettings {
            ffmpeg_path_override: Some(PathBuf::from("/local/ffmpeg")),
            ffprobe_path_override: Some(PathBuf::from("/local/ffprobe")),
            mpv_path_override: Some(PathBuf::from("/local/mpv")),
            raw2bmx_path_override: Some(PathBuf::from("/local/raw2bmx")),
            bmxtranswrap_path_override: Some(PathBuf::from("/local/bmxtranswrap")),
            mxf2raw_path_override: Some(PathBuf::from("/local/mxf2raw")),
            ytdlp_path_override: Some(PathBuf::from("/local/yt-dlp")),
            ytdlp_rs_path_override: Some(PathBuf::from("/local/yt-dlp-rs")),
            whisper_path_override: Some(PathBuf::from("/local/whisper")),
            whisper_model_path: Some(PathBuf::from("/local/ggml-base.bin")),
            silero_vad_model_override: Some(PathBuf::from("/local/silero.bin")),
            wav2vec2_model_dir: Some(PathBuf::from("/local/wav2vec2")),
            rclone_path_override: Some(PathBuf::from("/local/rclone")),
            tesseract_path_override: Some(PathBuf::from("/local/tesseract")),
            avmenc_path_override: Some(PathBuf::from("/local/avmenc")),
            avmdec_path_override: Some(PathBuf::from("/local/avmdec")),
            ssimulacra2_path_override: Some(PathBuf::from("/local/ssimulacra2")),
            ..Default::default()
        };

        let mut incoming = AppSettings {
            ffmpeg_path_override: Some(PathBuf::from("/evil/ffmpeg")),
            rclone_path_override: Some(PathBuf::from("/evil/rclone")),
            avmenc_path_override: Some(PathBuf::from("/evil/avmenc")),
            whisper_model_path: Some(PathBuf::from("/evil/model.bin")),
            ..Default::default()
        };

        incoming.preserve_machine_local_overrides_from(&local);
        assert_eq!(incoming.ffmpeg_path_override, local.ffmpeg_path_override);
        assert_eq!(incoming.ffprobe_path_override, local.ffprobe_path_override);
        assert_eq!(incoming.mpv_path_override, local.mpv_path_override);
        assert_eq!(incoming.raw2bmx_path_override, local.raw2bmx_path_override);
        assert_eq!(incoming.bmxtranswrap_path_override, local.bmxtranswrap_path_override);
        assert_eq!(incoming.mxf2raw_path_override, local.mxf2raw_path_override);
        assert_eq!(incoming.ytdlp_path_override, local.ytdlp_path_override);
        assert_eq!(incoming.ytdlp_rs_path_override, local.ytdlp_rs_path_override);
        assert_eq!(incoming.whisper_path_override, local.whisper_path_override);
        assert_eq!(incoming.whisper_model_path, local.whisper_model_path);
        assert_eq!(incoming.silero_vad_model_override, local.silero_vad_model_override);
        assert_eq!(incoming.wav2vec2_model_dir, local.wav2vec2_model_dir);
        assert_eq!(incoming.rclone_path_override, local.rclone_path_override);
        assert_eq!(incoming.tesseract_path_override, local.tesseract_path_override);
        assert_eq!(incoming.avmenc_path_override, local.avmenc_path_override);
        assert_eq!(incoming.avmdec_path_override, local.avmdec_path_override);
        assert_eq!(incoming.ssimulacra2_path_override, local.ssimulacra2_path_override);
    }

    #[test]
    fn resolves_dcp_and_imf_metadata_defaults_and_overrides() {
        let pkg = PackageMetadataSettings {
            dcp_content_kind: "trailer".into(),
            imf_content_kind: "episode".into(),
            issuer: "Nordic Post".into(),
            annotation: "Default Note".into(),
        };
        let src = PathBuf::from("/media/My_Film_Master.mov");

        let dcp_default = pkg.resolve_dcp_metadata(None, &src);
        assert_eq!(dcp_default.content_title, "My_Film_Master");
        assert_eq!(dcp_default.content_kind, crate::cinema::DcpContentKind::Trailer);
        assert_eq!(dcp_default.annotation, "Default Note");
        assert_eq!(dcp_default.audio_language, "en");

        let dcp_custom = pkg.resolve_dcp_metadata(
            Some(&crate::cinema::DcpItemMetadata {
                content_title: "Festival Cut".into(),
                content_kind: crate::cinema::DcpContentKind::Short,
                annotation: String::new(),
                rating_label: "PG-13".into(),
                audio_language: "nb".into(),
            }),
            &src,
        );
        assert_eq!(dcp_custom.content_title, "Festival Cut");
        assert_eq!(dcp_custom.content_kind, crate::cinema::DcpContentKind::Short);
        assert_eq!(dcp_custom.annotation, "Default Note");
        assert_eq!(dcp_custom.rating_label, "PG-13");
        assert_eq!(dcp_custom.audio_language, "nb");

        let imf_default = pkg.resolve_imf_metadata(None, &src);
        assert_eq!(imf_default.content_title, "My_Film_Master");
        assert_eq!(imf_default.content_kind, crate::cinema::ImfContentKind::Episode);
    }

    #[test]
    fn toml_round_trips_settings_with_cleared_default_secondary_shortcut() {
        let mut settings = AppSettings::default();
        assert!(
            crate::shortcuts::ShortcutCommand::PreviewClearTrim
                .default_secondary_binding()
                .is_some()
        );
        settings
            .shortcuts
            .set_secondary_binding(crate::shortcuts::ShortcutCommand::PreviewClearTrim, None);
        let serialized = toml::to_string_pretty(&settings)
            .expect("AppSettings with cleared secondary shortcut must serialize to TOML");
        let loaded: AppSettings = toml::from_str(&serialized).expect("TOML must deserialize cleanly");
        assert_eq!(
            loaded
                .shortcuts
                .secondary_binding_for(crate::shortcuts::ShortcutCommand::PreviewClearTrim),
            None
        );
        assert!(
            loaded
                .shortcuts
                .is_customized(crate::shortcuts::ShortcutCommand::PreviewClearTrim)
        );
    }

    #[test]
    fn legacy_settings_without_schema_version_runs_v3_volume_migration() {
        let mut legacy: AppSettings =
            toml::from_str("fullscreen_player_volume = 0.8\n").expect("legacy TOML parses");
        assert_eq!(legacy.schema_version, 0);
        legacy.migrate_in_place();
        assert_eq!(legacy.schema_version, CURRENT_SETTINGS_SCHEMA_VERSION);
        assert!((legacy.fullscreen_player_volume - 80.0).abs() < 0.01);
    }
}

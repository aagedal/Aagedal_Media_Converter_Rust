mod general;
mod managed_tools;
mod presets;
mod shortcuts;
mod tools_agent;
mod transcription;
mod waveform;
mod word_aligners;
mod workflows;

use crate::design;
use crate::history_view::{HistorySubTab, HistoryView};
use crate::icons::{AmcIcon, icon};
use crate::mpv_preview::mpv_frame_to_render_image;
use amc_core::{
    AnimatedStillFormat, AppSettings, AudioBitrate, AudioOnlyFormat, Av1Tune, Av2AudioCodec,
    Av2BitDepth, Av2Container, Av2RateControl, AvcIntraAudioChannels, AvcIntraClass,
    CaptureFrameRate, CapturePreset, CineFormProfile, CineFormQuality, CodecAudioFormat,
    CodecContainer, CodecQualityLevel, CodecResolutionLimit, CommentDateFormat, CustomPresetSlot,
    DcpResolution, DnxHrContainer, DnxHrProfile, EncodingSpeed, ExportPreset, HardwareAccel,
    ImageSequenceFormat, ImfProfile, KeyBinding, LoudnessConfig, LoudnessTarget, McpClientKind,
    MxfWrapperMode, NativeWaveformRenderConfig, OutputSubfolderMode, PackageMetadataSettings,
    PlayerTimecodeDisplayMode, PostConversionSettings, ProResProfile, ProxyCodec,
    ProxyResolutionLimit, Rgb, ScreenshotAlphaHandling, ScreenshotFormat, SettingsSyncOutcome,
    ShortcutCommand, ShortcutMap, ShortcutPresetLibrary, ShortcutScope, ShortcutSlot,
    SpecialCharRemovalMode, StreamCopyContainer,
    SubtitleSpeakerStyle, TimecodeMode, TranscriptFormat, TvFramerateMode, TvResolutionLimit,
    UiKey, UiLanguage, UpdateCheckFrequency, UploadBackendType, UploadProfile, UploadSidecarKind,
    Vp9BitDepth, Vp9Container, Vp9Speed, WHISPER_LANGUAGES, WavBitDepth, WaveformAnimationState,
    WaveformColor, WaveformResolution, WaveformStyle, WhisperModel, XdcamAudioChannels,
    XdcamFormat, YtDlpCookieSource, YtDlpFilenameRestrictionMode, YtDlpQuality, format_bytes,
    FileZillaImportStatus, FileZillaSite, format_utc_timestamp, is_non_text_tesseract_model,
    parse_filezilla_sites,
    render_filename_stem_full, render_simulated_waveform_preview_rgba, step_timecode,
    tesseract_language_display_name, tr,
};
use amc_media::{
    CancelFlag, CaptureCapabilities, FfmpegCapabilities, ManagedTool, McpSelfTestReport,
    MediaBinaries, ModelDiagnostic, ReleaseUpdateCheck, ToolDiagnostic, WhisperModelStatus,
    available_disk_bytes, check_latest_github_release, delete_all_whisper_models,
    delete_whisper_model, download_managed_tool, download_whisper_model, ffmpeg_supports_filter,
    remove_managed_tool,
    ffmpeg_supports_whisper, find_local_wav2vec2_model, find_tesseract_tessdata_dir,
    format_diagnostics_report, list_installed_whisper_models, list_tesseract_languages,
    probe_ffmpeg_capabilities, probe_mcp_server, probe_tool_version, run_model_diagnostics,
    run_tool_diagnostics, test_rclone_connection, user_tesseract_tessdata_dir, whisper_models_dir,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Label for buttons that open a folder in the platform file manager.
const REVEAL_FOLDER_LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(target_os = "windows") {
    "Show in Explorer"
} else {
    "Show in File Manager"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    EncodingGroups,
    History,
    Statistics,
    FileNames,
    Metadata,
    Presets,
    Screenshots,
    ScreenCapture,
    AudioWaveform,
    WatchFolder,
    Downloads,
    Upload,
    Transcription,
    Ocr,
    Analytics,
    Sync,
    Updates,
    Shortcuts,
    AgentAccess,
    ToolDiagnostics,
}

impl SettingsTab {
    pub const ALL: &'static [Self] = &[
        Self::General,
        Self::EncodingGroups,
        Self::History,
        Self::Statistics,
        Self::FileNames,
        Self::Metadata,
        Self::Presets,
        Self::Screenshots,
        Self::ScreenCapture,
        Self::AudioWaveform,
        Self::WatchFolder,
        Self::Downloads,
        Self::Upload,
        Self::Transcription,
        Self::Ocr,
        Self::Analytics,
        Self::Sync,
        Self::Updates,
        Self::Shortcuts,
        Self::AgentAccess,
        Self::ToolDiagnostics,
    ];

    pub fn icon(self) -> AmcIcon {
        match self {
            Self::General => AmcIcon::Settings,
            Self::EncodingGroups => AmcIcon::EncodingGroups,
            Self::History => AmcIcon::History,
            Self::Statistics => AmcIcon::BarChartOutline,
            Self::FileNames => AmcIcon::FileNames,
            Self::Metadata => AmcIcon::Info,
            Self::Presets => AmcIcon::Sliders,
            Self::Screenshots => AmcIcon::CameraOnRectangle,
            Self::ScreenCapture => AmcIcon::RecordCircle,
            Self::AudioWaveform => AmcIcon::Waveform,
            Self::WatchFolder => AmcIcon::EyeFill,
            Self::Downloads => AmcIcon::DownloadCircle,
            Self::Upload => AmcIcon::CloudUpload,
            Self::Transcription => AmcIcon::CaptionsBubble,
            Self::Ocr => AmcIcon::Ocr,
            Self::Analytics => AmcIcon::BarChartFill,
            Self::Sync => AmcIcon::CloudSync,
            Self::Updates => AmcIcon::Updates,
            Self::Shortcuts => AmcIcon::Keyboard,
            Self::AgentAccess => AmcIcon::Globe,
            Self::ToolDiagnostics => AmcIcon::Stethoscope,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::EncodingGroups => "Encoding Groups",
            Self::History => "History",
            Self::Statistics => "Statistics",
            Self::FileNames => "File Names",
            Self::Metadata => "Metadata",
            Self::Presets => "Presets",
            Self::Screenshots => "Screenshots",
            Self::ScreenCapture => "Screen Capture",
            Self::AudioWaveform => "Audio Waveform",
            Self::WatchFolder => "Watch Folder",
            Self::Downloads => "Downloads",
            Self::Upload => "Upload",
            Self::Transcription => "Transcription",
            Self::Ocr => "OCR",
            Self::Analytics => "Analytics",
            Self::Sync => "Sync",
            Self::Updates => "Updates",
            Self::Shortcuts => "Shortcuts",
            Self::AgentAccess => "Agent Access",
            Self::ToolDiagnostics => "Tool Diagnostics",
        }
    }

    /// Tab reached by Swift's Settings window shortcuts: ⌃1…⌃9 and ⌃0 for the main
    /// tabs, ⌃A for Updates and ⌃K for Shortcuts (`SettingsView.swift`).
    pub fn for_quick_jump_key(key: &str) -> Option<Self> {
        Some(match key.to_ascii_lowercase().as_str() {
            "1" => Self::General,
            "2" => Self::Metadata,
            "3" => Self::Presets,
            "4" => Self::ScreenCapture,
            "5" => Self::AudioWaveform,
            "6" => Self::WatchFolder,
            "7" => Self::Downloads,
            "8" => Self::Upload,
            "9" => Self::Transcription,
            "0" => Self::Analytics,
            "a" => Self::Updates,
            "k" => Self::Shortcuts,
            _ => return None,
        })
    }

    pub fn label_for(self, lang: UiLanguage) -> &'static str {
        match self {
            Self::General => tr(lang, UiKey::SettingsTabGeneral),
            Self::EncodingGroups => tr(lang, UiKey::SettingsTabEncodingGroups),
            Self::History => tr(lang, UiKey::SettingsTabHistory),
            Self::Statistics => tr(lang, UiKey::SettingsTabStatistics),
            Self::FileNames => tr(lang, UiKey::SettingsTabFileNames),
            Self::Metadata => tr(lang, UiKey::SettingsTabMetadata),
            Self::Presets => tr(lang, UiKey::SettingsTabPresets),
            Self::Screenshots => tr(lang, UiKey::SettingsTabScreenshots),
            Self::ScreenCapture => tr(lang, UiKey::SettingsTabScreenCapture),
            Self::AudioWaveform => tr(lang, UiKey::SettingsTabAudioWaveform),
            Self::WatchFolder => tr(lang, UiKey::SettingsTabWatchFolder),
            Self::Downloads => tr(lang, UiKey::SettingsTabDownloads),
            Self::Upload => tr(lang, UiKey::SettingsTabUpload),
            Self::Transcription => tr(lang, UiKey::SettingsTabTranscription),
            Self::Ocr => tr(lang, UiKey::SettingsTabOcr),
            Self::Analytics => tr(lang, UiKey::SettingsTabAnalytics),
            Self::Sync => tr(lang, UiKey::SettingsTabSync),
            Self::Updates => tr(lang, UiKey::SettingsTabUpdates),
            Self::Shortcuts => tr(lang, UiKey::SettingsTabShortcuts),
            Self::AgentAccess => tr(lang, UiKey::SettingsTabAgent),
            Self::ToolDiagnostics => tr(lang, UiKey::SettingsTabTools),
        }
    }

    pub fn search_terms(self) -> &'static [&'static str] {
        match self {
            Self::General => &[
                "language",
                "locale",
                "translation",
                "i18n",
                "norsk",
                "deutsch",
                "español",
                "français",
                "italiano",
                "japanese",
                "korean",
                "português",
                "chinese",
                "output folder",
                "subfolder",
                "next to original",
                "compact list",
                "reset clears edits",
                "preview cache",
                "overwrite",
                "sleep",
                "notification",
                "sound",
                "timecode display",
                "auto-clear",
                "quit while encoding",
                "delete old encodes",
                "cleanup old outputs",
                "Output Location",
                "Save encoded files next to original",
                "Place in subfolder",
                "Default Output Folder",
                "Existing Files",
                "Auto-Number",
                "Automatically delete old encodes",
                "Delete files older than",
                "Retry Cleanup",
                "Queue Display",
                "Use compact list view",
                "Show inline comment field on queue items",
                "Show Date Tag toggle button",
                "Default timecode mode",
                "Sounds & Notifications",
                "Play sound when encoding completes",
                "Play sound when an error occurs",
                "Show desktop notification on completion",
                "Reset Behavior",
                "Reset also clears trim, crop, and audio routing",
                "Conversion & System",
                "Prevent system sleep during conversion",
                "Confirm before quitting while encoding",
                "Open output folder when batch completes",
                "Auto-clear completed items from queue",
                "Auto-save queue for Last Session restore",
                "Clear Preview Cache Now",
                "Cache Cleanup",
                "Default Startup Export Preset",
                "Show in File Manager",
            ],
            Self::EncodingGroups => &[
                "encoding group",
                "merge default",
                "sequential naming",
                "stitch",
                "chapter markers",
                "mxf merge",
                "trim offset",
                "group preset",
                "Encoding Group Defaults",
                "Timeline Stitch & MXF Merge",
                "Default Group Preset",
            ],
            Self::History => &[
                "history",
                "encode history",
                "retention",
                "last session",
                "session restore",
                "requeue",
                "History Preferences",
                "Encode History Retention",
            ],
            Self::Statistics => &[
                "statistics",
                "stats",
                "charts",
                "savings",
                "compression ratio",
                "total encoded",
            ],
            Self::FileNames => &[
                "filename",
                "file name",
                "template",
                "scandinavian",
                "underscores",
                "special chars",
                "counter",
                "preset suffix",
                "sanitization",
                "date format",
                "Filename Template & Sanitization",
                "Available variables",
                "Counter Padding",
                "Next Counter",
                "Reset to 1",
                "{date} Token Format",
                "Custom Date Pattern",
                "Preview",
            ],
            Self::Metadata => &[
                "metadata",
                "preserve",
                "strip",
                "sidecar",
                "date tag",
                "comment prefix",
                "comment suffix",
                "separator",
                "start timecode",
                "manual timecode",
                "dcp issuer",
                "imf issuer",
                "package annotation",
                "Metadata Preservation & Sidecars",
                "Source Metadata",
                "Source Subtitles & Fonts",
                "Cinema Package Metadata (DCP / IMF)",
                "DCP Kind",
                "IMF Kind",
                "DCP/IMF Issuer",
                "Comment Date Tags & Default Start Timecode",
                "Date Prefix",
                "Date Format",
                "Default Start Timecode (New Files)",
                "Default Manual Timecode",
            ],
            Self::Presets => &[
                "preset",
                "hardware accel",
                "vaapi",
                "nvenc",
                "videotoolbox",
                "qsv",
                "h264",
                "h265",
                "av1",
                "av2",
                "prores",
                "dnxhr",
                "mxf",
                "bmx",
                "loudness",
                "lufs",
                "ebu r128",
                "dcp",
                "imf",
                "image sequence",
                "keep subtitles",
                "custom preset",
                "ffmpeg args",
                "custom slot",
                "Built-in Presets",
                "Custom Presets",
                "Set as Default",
                "Original Metadata",
                "Target Standard",
                "Pass Mode",
                "Integrated LUFS",
                "LRA (LU)",
                "True Peak dBTP",
                "Encoder",
                "Quality (CRF)",
                "Encoding Speed",
                "Container",
                "Resolution Limit",
                "Audio Codec",
                "Audio Bitrate",
                "SVT-AV1 Tune",
                "Film Grain Synthesis",
                "Film Grain Denoise",
                "Sharpness",
                "Variance Boost",
                "Fast Decode",
                "Bit Depth",
                "Rate Control",
                "Quality (QP)",
                "Target Bitrate",
                "Recovery Cache",
                "Parallel Chunks",
                "Tile Columns",
                "Tile Rows",
                "ProRes Profile",
                "DNxHR Profile",
                "CineForm Profile",
                "Framerate Mode",
                "Resolution",
                "Frame Rate",
                "AVC-Intra Class",
                "Audio Channels",
                "Default MCA Labels",
                "MXF Wrapper",
                "Broadcast Format",
                "Proxy Codec",
                "Target Container",
                "Audio Format",
                "WAV Bit Depth",
                "Bitrate",
                "Animated Format",
                "Max Dimension",
                "Quality & Loop",
                "Image Format",
                "JPEG Quality",
                "Frame Number Padding",
                "DCP Container",
                "Max Bitrate",
                "Intermediate Files",
                "Scaling",
                "JPEG 2000 Frames",
                "IMF Profile",
                "Default Loop Audio",
                "Custom FFmpeg Preset Slots",
                "Display Name",
                "File Suffix",
                "Extension",
                "FFmpeg Output Arguments",
                "Export Slot",
                "Import Slot",
            ],
            Self::Screenshots => &[
                "screenshot",
                "still frame",
                "png",
                "jpeg",
                "jxl",
                "tiff",
                "alpha channel",
                "10-bit",
                "12-bit",
                "Preview Still-Frame Screenshots",
                "Screenshot Output Folder",
                "Use Output Folder",
                "8-bit Source",
                "10-bit Source",
                "12-bit+ Source",
            ],
            Self::ScreenCapture => &[
                "screen capture",
                "recording",
                "microphone",
                "system audio",
                "hdr",
                "cursor",
                "auto-stop",
                "Screen Capture Defaults",
                "Output Folder",
                "Capture Output Folder",
                "Default Capture Preset",
                "Default Frame Rate",
                "Color Space",
                "Audio Codec",
                "Default Auto-Stop",
            ],
            Self::AudioWaveform => &[
                "waveform",
                "audio visualizer",
                "visualizer",
                "spectrum",
                "capsules",
                "bars",
                "wire",
                "halo",
                "orb",
                "ridgeline",
                "led meter",
                "transparent",
                "prores 4444",
                "bands",
                "gradient",
                "hex color",
                "log scale",
                "Live Audio Visualizer Preview",
                "Visualizer Style & Appearance",
                "Visualizer Style",
                "Foreground Color",
                "Gradient Color",
                "Background Theme",
                "Custom Hex Colors",
                "Alpha Output",
                "Resolution, Motion & Behavior",
                "Resolution",
                "Frame Rate",
                "Opacity",
                "Frequency Bands",
                "Distribution",
                "frequency distribution",
                "mel scale",
                "Trim Player Waveform",
                "Reset Waveform Defaults",
            ],
            Self::WatchFolder => &[
                "watch folder",
                "auto encode",
                "ignore patterns",
                "stability delay",
                "delete source",
                "Automated Watch Folder",
                "Watched Directory",
                "File Settling Time",
                "Ignore Files Older Than",
                "Auto-Delete Source After",
                "Import Ledger Retention",
                "Forget Imported Files",
            ],
            Self::Downloads => &[
                "yt-dlp",
                "yt-dlp-rs",
                "download",
                "cookies",
                "private network",
                "lan",
                "deno",
                "growing file",
                "Download Location",
                "Web Downloads Folder",
                "Web Downloader (yt-dlp)",
                "Default Quality",
                "Browser Cookies",
                "Browser Profile",
                "Filename Safety",
                "Behavior & Safety",
                "yt-dlp Binary",
                "Deno JS Runtime",
            ],
            Self::Upload => &[
                "rclone",
                "cloud upload",
                "ftp",
                "sftp",
                "smb",
                "s3",
                "webdav",
                "filezilla",
                "bandwidth",
                "sidecar",
                "Cloud Delivery & Upload Profiles",
                "Active Profile",
                "Profile Name",
                "Remote & Folder",
                "Remote Path",
                "Default rclone Remote",
                "SFTP Auth",
                "SSH Key File",
                "Password",
                "Retry Attempts",
                "Bandwidth Cap",
                "Transfer Options",
                "Checksum Verify",
                "Sidecar Categories",
                "Import FileZilla XML",
                "Delete Profile",
            ],
            Self::Transcription => &[
                "whisper",
                "transcription",
                "subtitles",
                "diarization",
                "wav2vec2",
                "silero vad",
                "srt",
                "vocabulary",
                "embed srt",
                "Post-Conversion Transcription & Subtitle Embedding",
                "Default Language",
                "Translate → EN",
                "Speaker Style & Speed",
                "Output Format",
                "Max Subtitle Line Length",
                "Custom Vocabulary",
                "Local Whisper Model Manager",
                "Standard Models (Multilingual)",
                "Regional Models",
                "NB-Whisper",
                "KB-Whisper",
                "VAD Timing",
                "Min Speech",
                "Min Silence",
                "wav2vec2 Alignment",
                "Whisper GGML Model File",
                "MMS Model Folder",
                "Reveal Models Folder",
                "Delete All Models",
            ],
            Self::Ocr => &[
                "ocr",
                "tesseract",
                "bitmap subtitle",
                "pgs",
                "vobsub",
                "tessdata",
                "Bitmap Subtitle OCR (Tesseract)",
                "Default OCR Language",
                "Reveal Tessdata Folder",
            ],
            Self::Analytics => &[
                "analytics",
                "vmaf",
                "psnr",
                "xpsnr",
                "ssim",
                "ssimulacra2",
                "quality report",
                "reference resolution",
                "Quality Analytics",
                "Follow-Up Metrics",
                "Comparison Resolution",
                "SSIMULACRA2 Frames",
                "VMAF Model",
            ],
            Self::Sync => &[
                "sync",
                "settings sync",
                "shared folder",
                "cloud folder",
                "export settings",
                "import settings",
                "history sync",
                "backup",
                "Settings Folder Sync",
                "Sync Folder",
                "Sync Now",
                "Sync History Now",
                "Manual Backup",
                "Export Settings…",
                "Import Settings…",
                "Reveal Backups",
            ],
            Self::Updates => &[
                "updates",
                "release",
                "auto-update",
                "github",
                "version",
                "Application Updates",
                "Auto-Check",
                "GitHub Releases",
                "Download Release",
            ],
            Self::Shortcuts => &[
                "keyboard",
                "hotkey",
                "keybinding",
                "shortcut",
                "azerty",
                "player keys",
                "queue keys",
                "amckeys",
                "Keyboard Shortcuts",
                "Built-in Reference",
                "Import .amckeys",
                "Export .amckeys",
                "Category",
                "Customized",
                "Preset",
                "Modified",
                "Save As",
                "Rename",
                "Revert to Saved Preset",
                "Restore Defaults",
                "Keyboard Map Layer",
                "Reassign & Swap",
            ],
            Self::AgentAccess => &[
                "mcp",
                "claude",
                "cursor",
                "codex",
                "opencode",
                "agent",
                "self test",
                "json-rpc",
                "approved folders",
                "Local MCP Server (AI Agent Integration)",
                "MCP Client Setup Snippets",
                "Agent Access Policy & Approved Source Folders",
                "Local MCP Access",
                "Copy Configuration",
                "Add Folder",
            ],
            Self::ToolDiagnostics => &[
                "binaries",
                "ffmpeg path",
                "ffprobe",
                "mpv",
                "bmxtranswrap",
                "avmenc",
                "ssimulacra2",
                "xpsnr",
                "diagnostics",
                "versions",
                "models",
                "Bundled & System Media Tools",
                "Custom Path",
                "Copy Diagnostics",
                "Re-Detect Binaries",
                "Binary Architecture & Health Diagnostics",
                "Local AI / Speech Model Diagnostics",
                "FFmpeg Encoder & Filter Capabilities",
            ],
        }
    }

    pub fn matches_query(self, query: &str) -> Option<Option<&'static str>> {
        self.matches_query_for_lang(query, UiLanguage::English)
    }

    pub fn matches_query_for_lang(self, query: &str, lang: UiLanguage) -> Option<Option<&'static str>> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Some(None);
        }
        if self.label().to_lowercase().contains(&q)
            || self.label_for(lang).to_lowercase().contains(&q)
        {
            return Some(None);
        }
        for &term in self.search_terms() {
            if term.to_lowercase().contains(&q) {
                return Some(Some(term));
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    Updated(Box<AppSettings>),
    RedetectBinaries,
    ForgetWatchLedger,
    CleanupOutputs,
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct ToolVersions {
    pub ffmpeg: Option<String>,
    pub ffprobe: Option<String>,
    pub raw2bmx: Option<String>,
    pub bmxtranswrap: Option<String>,
    pub mxf2raw: Option<String>,
    pub ytdlp: Option<String>,
    pub ytdlp_rs: Option<String>,
    pub deno: Option<String>,
    pub mpv: Option<String>,
    pub whisper: Option<String>,
    pub rclone: Option<String>,
    pub tesseract: Option<String>,
    pub avmenc: Option<String>,
    pub avmdec: Option<String>,
    pub ssimulacra2: Option<String>,
    pub ffmpeg_whisper_ok: bool,
    pub ffmpeg_vmaf_ok: bool,
    pub ffmpeg_caps: FfmpegCapabilities,
}

#[derive(Clone, Copy)]
enum BinaryOverrideTarget {
    Ffmpeg,
    Ffprobe,
    Mpv,
    Raw2bmx,
    Bmxtranswrap,
    Mxf2raw,
    YtDlp,
    YtDlpRs,
    Deno,
    Whisper,
    Rclone,
    Tesseract,
    Avmenc,
    Avmdec,
    Ssimulacra2,
    WhisperModel,
    SileroVad,
}

const WHISPER_LANGS: &[(&str, &str)] = &[
    ("auto", "Auto"),
    ("en", "English"),
    ("nb", "Norwegian"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("ja", "Japanese"),
];

const OCR_LANGS: &[(&str, &str)] = &[
    ("eng", "English"),
    ("nor", "Norwegian"),
    ("deu", "German"),
    ("fra", "French"),
    ("spa", "Spanish"),
    ("swe", "Swedish"),
    ("dan", "Danish"),
    ("jpn", "Japanese"),
];

/// Drag payload for dragging a shortcut command row onto a visual keyboard keycap.
#[derive(Clone)]
struct DraggedShortcutCommand(ShortcutCommand);

struct DragShortcutPill(&'static str);

impl Render for DragShortcutPill {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1()
            .rounded(design::radius::SM)
            .bg(rgb(0x1d4ed8))
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xf8fafc))
            .child(self.0)
    }
}

pub struct SettingsView {
    focus_handle: FocusHandle,
    tab: SettingsTab,
    selected_preset: ExportPreset,
    search_query: String,
    search_input: Entity<InputState>,
    settings: AppSettings,
    binaries: MediaBinaries,
    history_view: Option<Entity<HistoryView>>,
    libmpv_ok: bool,
    versions: ToolVersions,
    tool_diagnostics: Vec<ToolDiagnostic>,
    model_diagnostics: Vec<ModelDiagnostic>,
    cached_preview_cache_bytes: u64,
    cached_capture_caps: Option<CaptureCapabilities>,
    cached_w2v_model: Option<PathBuf>,
    cached_silero_size_kb: Option<u64>,
    cached_tesseract_langs: Vec<String>,
    cached_temp_free_bytes: Option<u64>,
    // Whisper Model Manager state (Swift `WhisperSettingsView` parity)
    whisper_models: Vec<WhisperModelStatus>,
    whisper_dl_model: Option<WhisperModel>,
    whisper_dl_progress: f64,
    whisper_dl_bytes: (u64, u64),
    whisper_dl_cancel: Option<CancelFlag>,
    whisper_dl_error: Option<String>,
    confirm_delete_all_whisper: bool,
    word_aligners: word_aligners::WordAlignerState,
    // Managed tool auto-download state (`yt-dlp` / `deno`)
    tool_dl_active: Option<ManagedTool>,
    managed_tool_snapshots: std::collections::HashMap<ManagedTool, amc_media::ManagedToolSnapshot>,
    tool_dl_status: Option<String>,
    tool_dl_cancel: Option<CancelFlag>,
    tool_dl_error: Option<String>,
    // Live animated waveform preview state (Swift `WaveformSettingsView` parity)
    waveform_preview_frame: Option<Arc<RenderImage>>,
    waveform_preview_state: WaveformAnimationState,
    waveform_preview_time: f32,
    waveform_preview_paused: bool,
    page_visible: bool,
    wf_fg_hex_input: Entity<InputState>,
    wf_grad_hex_input: Entity<InputState>,
    /// Custom hex for the foreground gradient end (`waveform_custom_fg_gradient_hex`).
    wf_fg_grad_hex_input: Entity<InputState>,
    wf_bg_hex_input: Entity<InputState>,
    default_tc_input: Entity<InputState>,
    _waveform_timer_task: Option<Task<()>>,
    // Release Update Checker state (Swift `UpdateSettingsView` parity)
    update_check_running: bool,
    update_check_result: Option<Result<ReleaseUpdateCheck, String>>,
    synced_history_devices: Vec<amc_core::SyncedHistoryDevice>,
    whisper_show_all_langs: bool,
    show_builtin_shortcuts: bool,
    shortcut_customized_only: bool,
    shortcut_search_query: String,
    shortcut_search_input: Entity<InputState>,
    shortcut_preset_name_input: Entity<InputState>,
    shortcut_conflict: Option<(ShortcutCommand, ShortcutSlot, ShortcutCommand, KeyBinding)>,
    rclone_test_status: Option<Result<String, String>>,
    rclone_testing: bool,
    pending_sync_inputs: bool,
    confirm_reset_all: bool,
    confirm_cleanup_outputs: bool,
    /// An old-encode cleanup run is in progress (the app reports back via `finish_output_cleanup`).
    output_cleanup_running: bool,
    /// Error from the last old-encode cleanup run, shown under General › Output Location.
    output_cleanup_error: Option<String>,
    /// Sidebar shows icons only (Swift's "Hide Sidebar" button).
    sidebar_collapsed: bool,
    /// Parsed FileZilla sites awaiting per-site selection (Settings › Upload import sheet).
    filezilla_review_sites: Option<Vec<FileZillaSite>>,
    filezilla_selected_ids: std::collections::HashSet<uuid::Uuid>,
    /// Shortcuts tab: category filter (Swift's Category picker).
    shortcut_category_filter: Option<amc_core::ShortcutCategory>,
    /// Shortcuts tab: open Save As / Rename name prompt.
    shortcut_name_prompt: Option<ShortcutNamePrompt>,
    /// Shortcuts tab: preset switch waiting for "Discard Changes".
    pending_shortcut_discard: Option<ShortcutPresetAction>,
    /// Shortcuts tab: "Delete preset?" confirmation is showing.
    confirm_delete_shortcut_preset: bool,
    active_slot: usize,
    syncing_inputs: bool,
    watch_warning: Option<String>,
    recording_command: Option<ShortcutCommand>,
    recording_slot: ShortcutSlot,
    inspected_key: Option<KeyBinding>,
    shortcut_scope_filter: Option<ShortcutScope>,
    shortcut_notice: Option<String>,
    kb_mod_primary: bool,
    kb_mod_alt: bool,
    kb_mod_shift: bool,
    settings_notice: Option<String>,
    selected_mcp_client: McpClientKind,
    mcp_test_report: Option<McpSelfTestReport>,
    mcp_test_running: bool,
    filename_template_input: Entity<InputState>,
    filename_date_pattern_input: Entity<InputState>,
    filename_counter_input: Entity<InputState>,
    output_subfolder_input: Entity<InputState>,
    comment_prefix_input: Entity<InputState>,
    comment_suffix_input: Entity<InputState>,
    comment_date_prefix_input: Entity<InputState>,
    comment_separator_input: Entity<InputState>,
    pkg_issuer_input: Entity<InputState>,
    pkg_annotation_input: Entity<InputState>,
    custom_name_input: Entity<InputState>,
    custom_suffix_input: Entity<InputState>,
    custom_ext_input: Entity<InputState>,
    custom_args_input: Entity<InputState>,
    loud_lufs_input: Entity<InputState>,
    loud_lra_input: Entity<InputState>,
    loud_tp_input: Entity<InputState>,
    rclone_remote_input: Entity<InputState>,
    rclone_path_input: Entity<InputState>,
    rc_prof_name_input: Entity<InputState>,
    rc_prof_server_input: Entity<InputState>,
    rc_prof_port_input: Entity<InputState>,
    rc_prof_user_input: Entity<InputState>,
    rc_prof_pass_input: Entity<InputState>,
    rc_prof_path_input: Entity<InputState>,
    rc_prof_extra_input: Entity<InputState>,
    whisper_vocab_input: Entity<InputState>,
    ytdlp_cookie_profile_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for SettingsView {
    fn drop(&mut self) {
        if let Some(flag) = &self.whisper_dl_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(flag) = &self.tool_dl_cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        settings: AppSettings,
        binaries: MediaBinaries,
        libmpv_ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_placeholder = tr(settings.app_language, UiKey::SettingsSearchPlaceholder);
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder));
        let filename_template_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("{name}{suffix}");
            s.set_value(settings.filename_template.clone(), window, cx);
            s
        });
        let filename_date_pattern_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Custom pattern, e.g. yyyyMMdd_HHmm");
            s.set_value(
                settings.filename_processing.date_pattern.clone().unwrap_or_default(),
                window,
                cx,
            );
            s
        });
        let filename_counter_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("1");
            s.set_value(settings.filename_processing.next_counter.to_string(), window, cx);
            s
        });
        let output_subfolder_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Converted");
            s.set_value(
                settings.output_destination.custom_subfolder_name.clone(),
                window,
                cx,
            );
            s
        });
        let comment_prefix_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Optional prefix");
            s.set_value(settings.comment_settings.prefix.clone(), window, cx);
            s
        });
        let comment_suffix_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Optional suffix");
            s.set_value(settings.comment_settings.suffix.clone(), window, cx);
            s
        });
        let comment_date_prefix_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Date: ");
            s.set_value(
                settings.comment_settings.date_tag_prefix.clone(),
                window,
                cx,
            );
            s
        });
        let comment_separator_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(" | ");
            s.set_value(settings.comment_settings.separator.clone(), window, cx);
            s
        });
        let pkg_issuer_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Aagedal Media Converter");
            s.set_value(settings.package_metadata.issuer.clone(), window, cx);
            s
        });
        let pkg_annotation_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Optional package annotation");
            s.set_value(settings.package_metadata.annotation.clone(), window, cx);
            s
        });

        let slot0 = settings
            .preset_options
            .custom_slots
            .first()
            .cloned()
            .unwrap_or_else(|| CustomPresetSlot::defaults().remove(0));

        let custom_name_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Preset display name");
            s.set_value(slot0.name.clone(), window, cx);
            s
        });
        let custom_suffix_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("_custom1");
            s.set_value(slot0.suffix.clone(), window, cx);
            s
        });
        let custom_ext_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("mp4");
            s.set_value(slot0.extension.clone(), window, cx);
            s
        });
        let custom_args_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("-c:v libx264 -crf 20 -c:a aac -b:a 192k");
            s.set_value(slot0.ffmpeg_args.clone(), window, cx);
            s
        });

        let loud_lufs_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("-16.0");
            s.set_value(format!("{:.1}", settings.preset_options.loudness.target_lufs), window, cx);
            s
        });
        let loud_lra_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("9.0");
            s.set_value(format!("{:.1}", settings.preset_options.loudness.target_lra), window, cx);
            s
        });
        let loud_tp_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("-1.0");
            s.set_value(format!("{:.1}", settings.preset_options.loudness.target_tp), window, cx);
            s
        });

        let rclone_remote_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Remote name (e.g. s3, gdrive)");
            s.set_value(settings.rclone.remote_name.clone(), window, cx);
            s
        });
        let rclone_path_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Remote folder (e.g. deliveries)");
            s.set_value(settings.rclone.remote_path.clone(), window, cx);
            s
        });
        let init_prof = settings.rclone.active_profile().cloned();
        let rc_prof_name_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Profile name");
            if let Some(p) = &init_prof {
                s.set_value(p.name.clone(), window, cx);
            }
            s
        });
        let rc_prof_server_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Host / Remote / Bucket");
            if let Some(p) = &init_prof {
                let v = match p.backend {
                    UploadBackendType::S3 => p.s3_bucket.clone().unwrap_or_default(),
                    UploadBackendType::RcloneRemote => p.remote_name.clone(),
                    _ => p.server.clone(),
                };
                s.set_value(v, window, cx);
            }
            s
        });
        let rc_prof_port_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Port / Region");
            if let Some(p) = &init_prof {
                let v = if p.backend == UploadBackendType::S3 {
                    p.s3_region.clone().unwrap_or_default()
                } else {
                    p.port.to_string()
                };
                s.set_value(v, window, cx);
            }
            s
        });
        let rc_prof_user_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Username / Access Key ID");
            if let Some(p) = &init_prof {
                let v = if p.backend == UploadBackendType::S3 {
                    p.s3_access_key_id.clone().unwrap_or_default()
                } else {
                    p.username.clone()
                };
                s.set_value(v, window, cx);
            }
            s
        });
        let rc_prof_pass_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("Password / Secret Access Key")
                .masked(true);
            if let Some(p) = &init_prof {
                let v = if p.backend == UploadBackendType::S3 {
                    p.s3_secret_access_key.clone().unwrap_or_default()
                } else {
                    p.password.clone().unwrap_or_default()
                };
                s.set_value(v, window, cx);
            }
            s
        });
        let rc_prof_path_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Remote path (e.g. /deliveries)");
            if let Some(p) = &init_prof {
                s.set_value(p.remote_path.clone(), window, cx);
            }
            s
        });
        let rc_prof_extra_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("SSH key / SMB share / S3 endpoint");
            if let Some(p) = &init_prof {
                let v = match p.backend {
                    UploadBackendType::Sftp => p.sftp_key_file.clone().unwrap_or_default(),
                    UploadBackendType::Smb => p.smb_share.clone().unwrap_or_default(),
                    UploadBackendType::S3 => p.s3_endpoint.clone().unwrap_or_default(),
                    UploadBackendType::Ftp
                    | UploadBackendType::RcloneRemote
                    | UploadBackendType::WebDav => String::new(),
                };
                s.set_value(v, window, cx);
            }
            s
        });

        let shortcut_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search commands or keys…")
        });
        let shortcut_preset_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Preset name (e.g. DaVinci, Premiere)…")
        });
        let sub_shortcut_preset_name = cx.subscribe_in(
            &shortcut_preset_name_input,
            window,
            |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_shortcut_name_prompt(cx);
                }
            },
        );
        let sub_shortcut_search =
            cx.subscribe_in(&shortcut_search_input, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.shortcut_search_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            });

        let sub_search = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                let lang = this.settings.app_language.resolve();
                if this
                    .tab
                    .matches_query_for_lang(&this.search_query, lang)
                    .is_none()
                    && let Some(first_match) = SettingsTab::ALL
                        .iter()
                        .copied()
                        .find(|t| t.matches_query_for_lang(&this.search_query, lang).is_some())
                {
                    this.tab = first_match;
                    this.sync_embedded_history_tab(cx);
                    if first_match == SettingsTab::AudioWaveform {
                        this.render_waveform_preview_frame();
                    }
                }
                cx.notify();
            }
        });
        let sub_tpl = cx.subscribe_in(
            &filename_template_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    let val = state.read(cx).value().to_string();
                    if val.trim() != amc_core::DEFAULT_FILENAME_TEMPLATE && !val.trim().is_empty() {
                        this.settings.filename_custom_template_enabled = true;
                    }
                    this.settings.filename_template = val;
                    this.commit(cx);
                }
            },
        );
        let sub_fn_date_pattern = cx.subscribe_in(
            &filename_date_pattern_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().to_string();
                this.settings.filename_processing.date_pattern =
                    (!val.trim().is_empty()).then_some(val);
                this.commit(cx);
            },
        );
        let sub_fn_counter = cx.subscribe_in(
            &filename_counter_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs || !matches!(event, InputEvent::Change) {
                    return;
                }
                // Ignore partial or invalid input; the field resyncs from settings later.
                if let Ok(next) = state.read(cx).value().trim().parse::<u64>()
                    && next >= 1
                    && next != this.settings.filename_processing.next_counter
                {
                    this.settings.filename_processing.next_counter = next;
                    this.commit(cx);
                }
            },
        );
        let sub_out_sub = cx.subscribe_in(
            &output_subfolder_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.output_destination.custom_subfolder_name =
                        state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_c_prefix = cx.subscribe_in(
            &comment_prefix_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.comment_settings.prefix = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_c_suffix = cx.subscribe_in(
            &comment_suffix_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.comment_settings.suffix = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_comment_prefix = cx.subscribe_in(
            &comment_date_prefix_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.comment_settings.date_tag_prefix =
                        state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_comment_sep = cx.subscribe_in(
            &comment_separator_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.comment_settings.separator = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_pkg_issuer = cx.subscribe_in(
            &pkg_issuer_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.package_metadata.issuer = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_pkg_ann = cx.subscribe_in(
            &pkg_annotation_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.package_metadata.annotation = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_name = cx.subscribe_in(&custom_name_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                this.ensure_slots();
                this.settings.preset_options.custom_slots[this.active_slot].name = v;
                this.commit(cx);
            }
        });
        let sub_suffix = cx.subscribe_in(
            &custom_suffix_input,
            window,
            |this, state, event, _, cx| {
                if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                    let v = state.read(cx).value().to_string();
                    this.ensure_slots();
                    this.settings.preset_options.custom_slots[this.active_slot].suffix = v;
                    this.commit(cx);
                }
            },
        );
        let sub_ext = cx.subscribe_in(&custom_ext_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                this.ensure_slots();
                this.settings.preset_options.custom_slots[this.active_slot].extension = v;
                this.commit(cx);
            }
        });
        let sub_args = cx.subscribe_in(&custom_args_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                this.ensure_slots();
                this.settings.preset_options.custom_slots[this.active_slot].ffmpeg_args = v;
                this.commit(cx);
            }
        });
        let sub_lufs = cx.subscribe_in(&loud_lufs_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs
                && matches!(event, InputEvent::Change)
                && let Ok(v) = state.read(cx).value().trim().parse::<f64>()
                && v.is_finite()
            {
                this.settings.preset_options.loudness.target = LoudnessTarget::Custom;
                this.settings.preset_options.loudness.target_lufs = v.clamp(-70.0, -5.0);
                this.commit(cx);
            }
        });
        let sub_lra = cx.subscribe_in(&loud_lra_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs
                && matches!(event, InputEvent::Change)
                && let Ok(v) = state.read(cx).value().trim().parse::<f64>()
                && v.is_finite()
            {
                this.settings.preset_options.loudness.target = LoudnessTarget::Custom;
                this.settings.preset_options.loudness.target_lra = v.clamp(1.0, 50.0);
                this.commit(cx);
            }
        });
        let sub_tp = cx.subscribe_in(&loud_tp_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs
                && matches!(event, InputEvent::Change)
                && let Ok(v) = state.read(cx).value().trim().parse::<f64>()
                && v.is_finite()
            {
                this.settings.preset_options.loudness.target = LoudnessTarget::Custom;
                this.settings.preset_options.loudness.target_tp = v.clamp(-9.0, 0.0);
                this.commit(cx);
            }
        });
        let sub_rc_rem =
            cx.subscribe_in(&rclone_remote_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                    this.settings.rclone.remote_name = state.read(cx).value().trim().to_string();
                    this.commit(cx);
                }
            });
        let sub_rc_path =
            cx.subscribe_in(&rclone_path_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                    this.settings.rclone.remote_path = state.read(cx).value().trim().to_string();
                    this.commit(cx);
                }
            });
        let sub_rcp_name =
            cx.subscribe_in(&rc_prof_name_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    p.name = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            });
        let sub_rcp_server =
            cx.subscribe_in(&rc_prof_server_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    let val = state.read(cx).value().trim().to_string();
                    match p.backend {
                        UploadBackendType::S3 => {
                            p.s3_bucket = (!val.is_empty()).then_some(val);
                        }
                        UploadBackendType::RcloneRemote => {
                            p.remote_name = val;
                        }
                        _ => {
                            p.server = val;
                        }
                    }
                    this.commit(cx);
                }
            });
        let sub_rcp_port =
            cx.subscribe_in(&rc_prof_port_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    let val = state.read(cx).value().trim().to_string();
                    if p.backend == UploadBackendType::S3 {
                        p.s3_region = (!val.is_empty()).then_some(val);
                    } else if let Ok(port) = val.parse::<u16>() {
                        p.port = port;
                    }
                    this.commit(cx);
                }
            });
        let sub_rcp_user =
            cx.subscribe_in(&rc_prof_user_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    let val = state.read(cx).value().trim().to_string();
                    if p.backend == UploadBackendType::S3 {
                        p.s3_access_key_id = (!val.is_empty()).then_some(val);
                    } else {
                        p.username = val;
                    }
                    this.commit(cx);
                }
            });
        let sub_rcp_pass =
            cx.subscribe_in(&rc_prof_pass_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    let val = state.read(cx).value().to_string();
                    if p.backend == UploadBackendType::S3 {
                        p.s3_secret_access_key = (!val.is_empty()).then_some(val);
                    } else {
                        p.password = (!val.is_empty()).then_some(val);
                    }
                    this.commit(cx);
                }
            });
        let sub_rcp_path =
            cx.subscribe_in(&rc_prof_path_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    p.remote_path = state.read(cx).value().trim().to_string();
                    this.commit(cx);
                }
            });
        let sub_rcp_extra =
            cx.subscribe_in(&rc_prof_extra_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs
                    && matches!(event, InputEvent::Change)
                    && let Some(p) = this.settings.rclone.active_profile_mut()
                {
                    let val = state.read(cx).value().trim().to_string();
                    let opt = (!val.is_empty()).then_some(val);
                    match p.backend {
                        UploadBackendType::Sftp => p.sftp_key_file = opt,
                        UploadBackendType::Smb => p.smb_share = opt,
                        UploadBackendType::S3 => p.s3_endpoint = opt,
                        UploadBackendType::Ftp
                        | UploadBackendType::RcloneRemote
                        | UploadBackendType::WebDav => {}
                    }
                    this.commit(cx);
                }
            });
        let whisper_vocab_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("Optional names, acronyms, domain terms (prompt)…");
            s.set_value(settings.whisper_vocabulary.clone(), window, cx);
            s
        });
        let sub_whisper_vocab =
            cx.subscribe_in(&whisper_vocab_input, window, |this, state, event, _, cx| {
                if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                    this.settings.whisper_vocabulary = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            });
        let ytdlp_cookie_profile_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("Optional browser profile (e.g. Default, Profile 1)");
            s.set_value(settings.ytdlp_cookie_profile.clone(), window, cx);
            s
        });
        let sub_ytdlp_prof = cx.subscribe_in(
            &ytdlp_cookie_profile_input,
            window,
            |this, state, event, _, cx| {
                if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                    this.settings.ytdlp_cookie_profile = state.read(cx).value().trim().to_string();
                    this.commit(cx);
                }
            },
        );

        let wf_fg_hex_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("#38BDF8 (optional)");
            s.set_value(
                settings
                    .preset_options
                    .waveform_custom_fg_hex
                    .clone()
                    .unwrap_or_default(),
                window,
                cx,
            );
            s
        });
        let wf_fg_grad_hex_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("#A78BFA (optional)");
            s.set_value(
                settings
                    .preset_options
                    .waveform_custom_fg_gradient_hex
                    .clone()
                    .unwrap_or_default(),
                window,
                cx,
            );
            s
        });
        let wf_grad_hex_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("#818CF8 (optional)");
            s.set_value(
                settings
                    .preset_options
                    .waveform_custom_bg_gradient_hex
                    .clone()
                    .unwrap_or_default(),
                window,
                cx,
            );
            s
        });
        let wf_bg_hex_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("#0F172A (optional)");
            s.set_value(
                settings
                    .preset_options
                    .waveform_custom_bg_hex
                    .clone()
                    .unwrap_or_default(),
                window,
                cx,
            );
            s
        });
        let default_tc_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("01:00:00:00");
            s.set_value(settings.default_manual_timecode.clone(), window, cx);
            s
        });

        let initial_preset = if settings.default_preset.custom_slot_index().is_some() {
            ExportPreset::H265
        } else {
            settings.default_preset
        };
        let mut view = Self {
            focus_handle: cx.focus_handle(),
            tab: SettingsTab::General,
            selected_preset: initial_preset,
            search_query: String::new(),
            search_input,
            settings,
            binaries,
            history_view: None,
            libmpv_ok,
            versions: ToolVersions::default(),
            tool_diagnostics: Vec::new(),
            model_diagnostics: Vec::new(),
            cached_preview_cache_bytes: 0,
            cached_capture_caps: None,
            cached_w2v_model: None,
            cached_silero_size_kb: None,
            cached_tesseract_langs: Vec::new(),
            cached_temp_free_bytes: None,
            whisper_models: Vec::new(),
            whisper_dl_model: None,
            whisper_dl_progress: 0.0,
            whisper_dl_bytes: (0, 0),
            whisper_dl_cancel: None,
            whisper_dl_error: None,
            confirm_delete_all_whisper: false,
            word_aligners: Default::default(),
            tool_dl_active: None,
            managed_tool_snapshots: Default::default(),
            tool_dl_status: None,
            tool_dl_cancel: None,
            tool_dl_error: None,
            waveform_preview_frame: None,
            waveform_preview_state: WaveformAnimationState::new(32),
            waveform_preview_time: 0.0,
            waveform_preview_paused: false,
            page_visible: false,
            wf_fg_hex_input,
            wf_grad_hex_input,
            wf_fg_grad_hex_input,
            wf_bg_hex_input,
            default_tc_input,
            _waveform_timer_task: None,
            update_check_running: false,
            update_check_result: None,
            synced_history_devices: Vec::new(),
            whisper_show_all_langs: false,
            show_builtin_shortcuts: false,
            shortcut_customized_only: false,
            shortcut_search_query: String::new(),
            shortcut_search_input,
            shortcut_preset_name_input,
            shortcut_conflict: None,
            rclone_test_status: None,
            rclone_testing: false,
            pending_sync_inputs: false,
            confirm_reset_all: false,
            confirm_cleanup_outputs: false,
            output_cleanup_running: false,
            output_cleanup_error: None,
            sidebar_collapsed: false,
            filezilla_review_sites: None,
            filezilla_selected_ids: Default::default(),
            shortcut_category_filter: None,
            shortcut_name_prompt: None,
            pending_shortcut_discard: None,
            confirm_delete_shortcut_preset: false,
            active_slot: 0,
            syncing_inputs: false,
            watch_warning: None,
            recording_command: None,
            recording_slot: ShortcutSlot::Primary,
            inspected_key: None,
            shortcut_scope_filter: None,
            shortcut_notice: None,
            kb_mod_primary: false,
            kb_mod_alt: false,
            kb_mod_shift: false,
            settings_notice: None,
            selected_mcp_client: McpClientKind::ClaudeDesktop,
            mcp_test_report: None,
            mcp_test_running: false,
            filename_template_input,
            filename_date_pattern_input,
            filename_counter_input,
            output_subfolder_input,
            comment_prefix_input,
            comment_suffix_input,
            comment_date_prefix_input,
            comment_separator_input,
            pkg_issuer_input,
            pkg_annotation_input,
            custom_name_input,
            custom_suffix_input,
            custom_ext_input,
            custom_args_input,
            loud_lufs_input,
            loud_lra_input,
            loud_tp_input,
            rclone_remote_input,
            rclone_path_input,
            rc_prof_name_input,
            rc_prof_server_input,
            rc_prof_port_input,
            rc_prof_user_input,
            rc_prof_pass_input,
            rc_prof_path_input,
            rc_prof_extra_input,
            whisper_vocab_input,
            ytdlp_cookie_profile_input,
            _subscriptions: vec![
                sub_search,
                sub_shortcut_search,
                sub_shortcut_preset_name,
                sub_tpl,
                sub_fn_date_pattern,
                sub_fn_counter,
                sub_out_sub,
                sub_c_prefix,
                sub_c_suffix,
                sub_comment_prefix,
                sub_comment_sep,
                sub_pkg_issuer,
                sub_pkg_ann,
                sub_name,
                sub_suffix,
                sub_ext,
                sub_args,
                sub_lufs,
                sub_lra,
                sub_whisper_vocab,
                sub_ytdlp_prof,
                sub_tp,
                sub_rc_rem,
                sub_rc_path,
                sub_rcp_name,
                sub_rcp_server,
                sub_rcp_port,
                sub_rcp_user,
                sub_rcp_pass,
                sub_rcp_path,
                sub_rcp_extra,
            ],
        };
        view.refresh_versions(cx);
        view.refresh_synced_history_devices();
        view.start_waveform_preview_loop(cx);
        view
    }

    /// Asks the app to run an old-encode cleanup, unless one is already running. The app
    /// schedules the automatic runs (at launch and hourly) itself.
    fn request_output_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.output_cleanup_running {
            return;
        }
        self.output_cleanup_running = true;
        self.output_cleanup_error = None;
        cx.emit(SettingsEvent::CleanupOutputs);
        cx.notify();
    }

    /// Records that a cleanup run started, whether from here or from the app's schedule.
    pub fn begin_output_cleanup(&mut self, cx: &mut Context<Self>) {
        self.output_cleanup_running = true;
        self.output_cleanup_error = None;
        cx.notify();
    }

    /// Records the result of a cleanup run requested with `SettingsEvent::CleanupOutputs`.
    pub fn finish_output_cleanup(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.output_cleanup_running = false;
        self.output_cleanup_error = error;
        cx.notify();
    }

    fn refresh_synced_history_devices(&mut self) {
        if let Some(folder) = self.settings.settings_sync_folder.as_deref()
            && self.settings.encode_history_sync_enabled
        {
            let store = amc_core::EncodeHistoryStore::load();
            let (dev_id, host) = amc_core::local_history_device_identity();
            if let Ok((_, devices)) = store.sync_with_folder(folder, &dev_id, &host) {
                self.synced_history_devices = devices;
                return;
            }
        }
        self.synced_history_devices.clear();
    }

    pub fn set_history_view(&mut self, hv: Entity<HistoryView>) {
        self.history_view = Some(hv);
    }

    fn sync_embedded_history_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(hv) = &self.history_view {
            match self.tab {
                SettingsTab::History => {
                    hv.update(cx, |v, cx| v.set_embedded_tab(Some(HistorySubTab::History), cx));
                }
                SettingsTab::Statistics => {
                    hv.update(cx, |v, cx| {
                        v.set_embedded_tab(Some(HistorySubTab::Statistics), cx)
                    });
                }
                _ => {}
            }
        }
    }

    pub fn set_page_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.page_visible == visible {
            return;
        }
        self.page_visible = visible;
        if visible {
            if self._waveform_timer_task.is_none() {
                self.start_waveform_preview_loop(cx);
            }
        } else {
            self._waveform_timer_task = None;
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
        });
    }

    pub fn sync_from_app(
        &mut self,
        settings: AppSettings,
        binaries: MediaBinaries,
        libmpv_ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = settings;
        self.binaries = binaries;
        self.libmpv_ok = libmpv_ok;
        self.sync_inputs_from_settings(window, cx);
        self.load_slot_into_inputs(self.active_slot, window, cx);
        self.refresh_versions(cx);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Jump directly to a specific Settings tab (clearing any active search filter).
    pub fn open_tab(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording_command = None;
        if !self.search_query.is_empty() {
            self.search_query.clear();
            self.search_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
        }
        self.tab = tab;
        self.sync_embedded_history_tab(cx);
        if tab == SettingsTab::AudioWaveform {
            self.render_waveform_preview_frame();
        }
        cx.notify();
    }

    /// Set the next `{counter}` value from a button and mirror it in the counter field.
    fn set_next_filename_counter(&mut self, next: u64, window: &mut Window, cx: &mut Context<Self>) {
        let next = next.max(1);
        self.settings.filename_processing.next_counter = next;
        self.filename_counter_input.update(cx, |i, cx| {
            i.set_value(next.to_string(), window, cx);
        });
        self.commit(cx);
    }

    /// Use one of the built-in `{date}` formats, clearing any custom pattern.
    fn set_filename_date_format(
        &mut self,
        format: amc_core::CommentDateFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.filename_date_format = format;
        self.settings.filename_processing.date_pattern = None;
        self.filename_date_pattern_input.update(cx, |i, cx| {
            i.set_value(String::new(), window, cx);
        });
        self.commit(cx);
    }

    /// Collapse the sidebar to icons only, or expand it again. Collapsing clears the
    /// search filter, because the search field is hidden while collapsed.
    fn set_sidebar_collapsed(
        &mut self,
        collapsed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_collapsed = collapsed;
        if collapsed && !self.search_query.is_empty() {
            self.search_query.clear();
            self.search_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
        }
        cx.notify();
    }

    /// Expand the sidebar and put the cursor in the settings search field (⌘F / Ctrl+F).
    pub(super) fn focus_settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_collapsed = false;
        self.search_input.update(cx, |inp, cx| inp.focus(window, cx));
        cx.notify();
    }

    /// Jump directly to the Presets tab (or Audio Waveform tab for WaveformVideo)
    /// with the requested preset focused.
    pub fn open_preset_settings(
        &mut self,
        preset: ExportPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording_command = None;
        if !self.search_query.is_empty() {
            self.search_query.clear();
            self.search_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
        }
        if preset == ExportPreset::WaveformVideo {
            self.tab = SettingsTab::AudioWaveform;
            self.render_waveform_preview_frame();
        } else if let Some(slot_idx) = preset.custom_slot_index() {
            self.tab = SettingsTab::Presets;
            self.selected_preset = preset;
            self.active_slot = slot_idx;
            self.load_slot_into_inputs(slot_idx, window, cx);
        } else {
            self.tab = SettingsTab::Presets;
            self.selected_preset = preset;
        }
        cx.notify();
    }

    fn sync_inputs_from_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_inputs = true;
        let tpl = self.settings.filename_template.clone();
        self.filename_template_input.update(cx, |i, cx| {
            i.set_value(tpl, window, cx);
        });
        let date_pattern = self
            .settings
            .filename_processing
            .date_pattern
            .clone()
            .unwrap_or_default();
        self.filename_date_pattern_input.update(cx, |i, cx| {
            i.set_value(date_pattern, window, cx);
        });
        let next_counter = self.settings.filename_processing.next_counter.to_string();
        self.filename_counter_input.update(cx, |i, cx| {
            i.set_value(next_counter, window, cx);
        });
        let sub_name = self.settings.output_destination.custom_subfolder_name.clone();
        self.output_subfolder_input.update(cx, |i, cx| {
            i.set_value(sub_name, window, cx);
        });
        let c_pre = self.settings.comment_settings.prefix.clone();
        self.comment_prefix_input
            .update(cx, |i, cx| i.set_value(c_pre, window, cx));
        let c_suf = self.settings.comment_settings.suffix.clone();
        self.comment_suffix_input
            .update(cx, |i, cx| i.set_value(c_suf, window, cx));
        let c_prefix = self.settings.comment_settings.date_tag_prefix.clone();
        self.comment_date_prefix_input
            .update(cx, |i, cx| i.set_value(c_prefix, window, cx));
        let c_sep = self.settings.comment_settings.separator.clone();
        self.comment_separator_input
            .update(cx, |i, cx| i.set_value(c_sep, window, cx));
        let p_issuer = self.settings.package_metadata.issuer.clone();
        self.pkg_issuer_input
            .update(cx, |i, cx| i.set_value(p_issuer, window, cx));
        let p_ann = self.settings.package_metadata.annotation.clone();
        self.pkg_annotation_input
            .update(cx, |i, cx| i.set_value(p_ann, window, cx));
        let loud = &self.settings.preset_options.loudness;
        let lufs_s = format!("{:.1}", loud.target_lufs);
        let lra_s = format!("{:.1}", loud.target_lra);
        let tp_s = format!("{:.1}", loud.target_tp);
        self.loud_lufs_input
            .update(cx, |i, cx| i.set_value(lufs_s, window, cx));
        self.loud_lra_input
            .update(cx, |i, cx| i.set_value(lra_s, window, cx));
        self.loud_tp_input
            .update(cx, |i, cx| i.set_value(tp_s, window, cx));
        let rc_rem = self.settings.rclone.remote_name.clone();
        let rc_path = self.settings.rclone.remote_path.clone();
        self.rclone_remote_input
            .update(cx, |i, cx| i.set_value(rc_rem, window, cx));
        self.rclone_path_input
            .update(cx, |i, cx| i.set_value(rc_path, window, cx));
        if let Some(p) = self.settings.rclone.active_profile().cloned() {
            let (srv, port_s, usr, pwd, extra) = match p.backend {
                UploadBackendType::S3 => (
                    p.s3_bucket.unwrap_or_default(),
                    p.s3_region.unwrap_or_default(),
                    p.s3_access_key_id.unwrap_or_default(),
                    p.s3_secret_access_key.unwrap_or_default(),
                    p.s3_endpoint.unwrap_or_default(),
                ),
                UploadBackendType::RcloneRemote => (
                    p.remote_name,
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ),
                UploadBackendType::Sftp => (
                    p.server,
                    p.port.to_string(),
                    p.username,
                    p.password.unwrap_or_default(),
                    p.sftp_key_file.unwrap_or_default(),
                ),
                UploadBackendType::Smb => (
                    p.server,
                    p.port.to_string(),
                    p.username,
                    p.password.unwrap_or_default(),
                    p.smb_share.unwrap_or_default(),
                ),
                UploadBackendType::Ftp | UploadBackendType::WebDav => (
                    p.server,
                    p.port.to_string(),
                    p.username,
                    p.password.unwrap_or_default(),
                    String::new(),
                ),
            };
            self.rc_prof_name_input
                .update(cx, |i, cx| i.set_value(p.name, window, cx));
            self.rc_prof_server_input
                .update(cx, |i, cx| i.set_value(srv, window, cx));
            self.rc_prof_port_input
                .update(cx, |i, cx| i.set_value(port_s, window, cx));
            self.rc_prof_user_input
                .update(cx, |i, cx| i.set_value(usr, window, cx));
            self.rc_prof_pass_input
                .update(cx, |i, cx| i.set_value(pwd, window, cx));
            self.rc_prof_path_input
                .update(cx, |i, cx| i.set_value(p.remote_path, window, cx));
            self.rc_prof_extra_input
                .update(cx, |i, cx| i.set_value(extra, window, cx));
        }
        let w_vocab = self.settings.whisper_vocabulary.clone();
        self.whisper_vocab_input
            .update(cx, |i, cx| i.set_value(w_vocab, window, cx));
        let yt_prof = self.settings.ytdlp_cookie_profile.clone();
        self.ytdlp_cookie_profile_input
            .update(cx, |i, cx| i.set_value(yt_prof, window, cx));
        let wf_fg = self
            .settings
            .preset_options
            .waveform_custom_fg_hex
            .clone()
            .unwrap_or_default();
        self.wf_fg_hex_input
            .update(cx, |i, cx| i.set_value(wf_fg, window, cx));
        let wf_grad = self
            .settings
            .preset_options
            .waveform_custom_bg_gradient_hex
            .clone()
            .unwrap_or_default();
        self.wf_grad_hex_input
            .update(cx, |i, cx| i.set_value(wf_grad, window, cx));
        let wf_fg_grad = self
            .settings
            .preset_options
            .waveform_custom_fg_gradient_hex
            .clone()
            .unwrap_or_default();
        self.wf_fg_grad_hex_input
            .update(cx, |i, cx| i.set_value(wf_fg_grad, window, cx));
        let wf_bg = self
            .settings
            .preset_options
            .waveform_custom_bg_hex
            .clone()
            .unwrap_or_default();
        self.wf_bg_hex_input
            .update(cx, |i, cx| i.set_value(wf_bg, window, cx));
        let default_tc = self.settings.default_manual_timecode.clone();
        self.default_tc_input
            .update(cx, |i, cx| i.set_value(default_tc, window, cx));
        self.syncing_inputs = false;
    }

    fn ensure_slots(&mut self) {
        self.settings.preset_options.ensure_custom_slots();
    }

    fn load_slot_into_inputs(
        &mut self,
        slot_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_slots();
        self.active_slot = slot_idx.min(self.settings.preset_options.custom_slots.len().saturating_sub(1));
        let slot = self.settings.preset_options.custom_slots[self.active_slot].clone();
        self.syncing_inputs = true;
        self.custom_name_input
            .update(cx, |i, cx| i.set_value(slot.name, window, cx));
        self.custom_suffix_input
            .update(cx, |i, cx| i.set_value(slot.suffix, window, cx));
        self.custom_ext_input
            .update(cx, |i, cx| i.set_value(slot.extension, window, cx));
        self.custom_args_input
            .update(cx, |i, cx| i.set_value(slot.ffmpeg_args, window, cx));
        self.syncing_inputs = false;
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.settings.settings_sync_enabled
            && let Some(sync_folder) = self.settings.settings_sync_folder.clone()
            && let Ok(json) = self.settings.export_sync_snapshot_json()
        {
            cx.background_executor()
                .spawn(async move {
                    let _ = std::fs::create_dir_all(&sync_folder);
                    let _ = amc_core::atomic_write_string(
                        &sync_folder.join(amc_core::SETTINGS_SYNC_FILE_NAME),
                        &json,
                    );
                })
                .detach();
        }
        cx.emit(SettingsEvent::Updated(Box::new(self.settings.clone())));
        cx.notify();
    }

    /// Takes where upload secrets live, and secrets loaded from the keyring.
    pub fn merge_upload_keyring_state(&mut self, rclone: &amc_core::RcloneConfig, cx: &mut Context<Self>) {
        let before = self.settings.rclone.secret_fingerprint();
        self.settings.rclone.merge_keyring_state_from(rclone);
        // Only refill the inputs when the keyring supplied a secret, not mid-typing.
        if self.settings.rclone.secret_fingerprint() != before {
            self.pending_sync_inputs = true;
            cx.notify();
        }
    }

    /// Takes settings another machine synced. They aren't written back to the sync folder.
    pub fn apply_synced_settings(&mut self, settings: AppSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        self.pending_sync_inputs = true;
        self.commit_and_redetect(cx);
    }

    fn commit_and_redetect(&mut self, cx: &mut Context<Self>) {
        self.binaries = MediaBinaries::discover_from_settings(&self.settings);
        // `SettingsEvent::Updated` saves safely (preserving CLI --output-dir) and syncs child views.
        cx.emit(SettingsEvent::Updated(Box::new(self.settings.clone())));
        self.refresh_versions(cx);
        cx.notify();
    }

    /// Screen capture output folder, resolving "not set" to the default as the Capture page does.
    fn capture_output_dir(&self) -> PathBuf {
        self.settings
            .capture
            .output_dir
            .clone()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(amc_core::default_capture_dir)
    }

    /// Opens `dir` in the platform file manager. A missing folder is created first, as the
    /// app would on first use anyway.
    fn reveal_folder(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) {
        match std::fs::create_dir_all(dir) {
            Ok(()) => crate::reveal_path_on_disk(dir),
            Err(err) => {
                self.settings_notice = Some(format!("Couldn't open {}: {err}", dir.display()));
                cx.notify();
            }
        }
    }

    fn pick_folder(&mut self, title: &'static str, target: FolderTarget, cx: &mut Context<Self>) {
        let initial = match target {
            FolderTarget::Output => Some(self.settings.output_dir.clone()),
            FolderTarget::Download => Some(self.settings.download_dir.clone()),
            FolderTarget::Watch => self.settings.watch_folder_path.clone(),
            FolderTarget::Wav2Vec2Model => self.settings.wav2vec2_model_dir.clone(),
            FolderTarget::Screenshot => self
                .settings
                .screenshot
                .output_dir
                .clone()
                .or_else(|| Some(self.settings.output_dir.clone())),
            FolderTarget::SettingsSync => self.settings.settings_sync_folder.clone(),
            FolderTarget::Capture => Some(self.capture_output_dir()),
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut d = rfd::FileDialog::new().set_title(title);
                    if let Some(dir) = initial
                        && dir.is_dir()
                    {
                        d = d.set_directory(&dir);
                    }
                    d.pick_folder()
                })
                .await;

            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    match target {
                        FolderTarget::Output => {
                            if view.settings.watch_folder_path.as_deref() == Some(dir.as_path()) {
                                view.watch_warning = Some(
                                    "Output folder matched Watch Folder — paused watch mode to prevent an encode loop."
                                        .into(),
                                );
                                view.settings.watch_folder_enabled = false;
                            } else {
                                view.watch_warning = None;
                            }
                            view.settings.output_dir = dir;
                        }
                        FolderTarget::Download => view.settings.download_dir = dir,
                        FolderTarget::Watch => {
                            if dir == view.settings.output_dir {
                                view.watch_warning = Some(
                                    "Watch folder cannot match the output folder (would loop)."
                                        .into(),
                                );
                                view.settings.watch_folder_enabled = false;
                            } else {
                                view.watch_warning = None;
                            }
                            view.settings.watch_folder_path = Some(dir);
                        }
                        FolderTarget::Wav2Vec2Model => {
                            view.settings.wav2vec2_model_dir = Some(dir);
                        }
                        FolderTarget::Screenshot => {
                            view.settings.screenshot.output_dir = Some(dir);
                        }
                        FolderTarget::SettingsSync => {
                            view.settings.settings_sync_folder = Some(dir);
                        }
                        FolderTarget::Capture => {
                            view.settings.capture.output_dir = Some(dir);
                        }
                    }
                    view.commit(cx);
                });
            }
        })
        .detach();
    }

    fn pick_binary_override(
        &mut self,
        title: &'static str,
        target: BinaryOverrideTarget,
        cx: &mut Context<Self>,
    ) {
        let is_model = matches!(
            target,
            BinaryOverrideTarget::WhisperModel | BinaryOverrideTarget::SileroVad
        );
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut d = rfd::FileDialog::new().set_title(title);
                    if is_model {
                        d = d.add_filter("Whisper GGML Model", &["bin"]);
                    }
                    d.pick_file()
                })
                .await;

            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.set_binary_override(target, Some(path), cx);
                });
            }
        })
        .detach();
    }

    fn set_binary_override(
        &mut self,
        target: BinaryOverrideTarget,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        match target {
            BinaryOverrideTarget::Ffmpeg => self.settings.ffmpeg_path_override = path,
            BinaryOverrideTarget::Ffprobe => self.settings.ffprobe_path_override = path,
            BinaryOverrideTarget::Mpv => self.settings.mpv_path_override = path,
            BinaryOverrideTarget::Raw2bmx => self.settings.raw2bmx_path_override = path,
            BinaryOverrideTarget::Bmxtranswrap => self.settings.bmxtranswrap_path_override = path,
            BinaryOverrideTarget::Mxf2raw => self.settings.mxf2raw_path_override = path,
            BinaryOverrideTarget::YtDlp => self.settings.ytdlp_path_override = path,
            BinaryOverrideTarget::YtDlpRs => self.settings.ytdlp_rs_path_override = path,
            BinaryOverrideTarget::Deno => self.settings.deno_path_override = path,
            BinaryOverrideTarget::Whisper => self.settings.whisper_path_override = path,
            BinaryOverrideTarget::Rclone => self.settings.rclone_path_override = path,
            BinaryOverrideTarget::Tesseract => self.settings.tesseract_path_override = path,
            BinaryOverrideTarget::Avmenc => self.settings.avmenc_path_override = path,
            BinaryOverrideTarget::Avmdec => self.settings.avmdec_path_override = path,
            BinaryOverrideTarget::Ssimulacra2 => self.settings.ssimulacra2_path_override = path,
            BinaryOverrideTarget::WhisperModel => self.settings.whisper_model_path = path,
            BinaryOverrideTarget::SileroVad => self.settings.silero_vad_model_override = path,
        }
        self.commit_and_redetect(cx);
    }

    fn section_box(&self, title: &str, content: AnyElement, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .p_4()
            .rounded(design::radius::LG)
            .bg(design::surface::CARD)
            .border(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
            .shadow(design::shadow::card())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(title.to_uppercase()),
            )
            .child(content)
            .into_any_element()
    }

    fn pill_row(&self, label: &'static str, btns: Vec<AnyElement>, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(div().w(px(150.0)).text_xs().text_color(muted).child(label))
            .children(btns)
            .into_any_element()
    }

}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShortcutNamePrompt {
    SaveAs,
    Rename,
}

/// A preset change that replaces the current shortcuts (Swift `PresetAction`).
#[derive(Clone)]
enum ShortcutPresetAction {
    /// Switch to a saved preset; `None` is the built-in defaults.
    SwitchTo(Option<String>),
    Import(String, ShortcutMap),
}

enum FolderTarget {
    Output,
    Download,
    Watch,
    Wav2Vec2Model,
    Screenshot,
    SettingsSync,
    Capture,
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_sync_inputs {
            self.pending_sync_inputs = false;
            self.sync_inputs_from_settings(window, cx);
            self.load_slot_into_inputs(self.active_slot, window, cx);
        }
        let fg = cx.theme().foreground;

        let is_presets_tab = self.tab == SettingsTab::Presets;
        let body = match self.tab {
            SettingsTab::General => self.render_general_tab(cx),
            SettingsTab::EncodingGroups => self.render_encoding_groups_tab(cx),
            SettingsTab::History => self.render_history_tab(cx),
            SettingsTab::Statistics => self.render_statistics_tab(cx),
            SettingsTab::FileNames => self.render_file_names_tab(cx),
            SettingsTab::Metadata => self.render_metadata_tab(cx),
            SettingsTab::Presets => self.render_presets_master_detail(cx),
            SettingsTab::Screenshots => self.render_screenshots_tab(cx),
            SettingsTab::ScreenCapture => self.render_screen_capture_tab(cx),
            SettingsTab::AudioWaveform => self.render_audio_waveform_tab(cx),
            SettingsTab::WatchFolder => self.render_watch_tab(cx),
            SettingsTab::Downloads => self.render_downloads_tab(cx),
            SettingsTab::Upload => self.render_upload_tab(cx),
            SettingsTab::Transcription => self.render_transcription_tab(cx),
            SettingsTab::Ocr => self.render_ocr_tab(cx),
            SettingsTab::Analytics => self.render_analytics_tab(cx),
            SettingsTab::Sync => self.render_sync_tab(cx),
            SettingsTab::Updates => self.render_updates_tab(cx),
            SettingsTab::Shortcuts => self.render_shortcuts_tab(cx),
            SettingsTab::AgentAccess => self.render_agent_tab(cx),
            SettingsTab::ToolDiagnostics => self.render_tools_tab(cx),
        };

        div()
            .size_full()
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_shortcut_record_key))
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            // Header
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(tr(self.settings.app_language, UiKey::NavSettings)),
                    )
                    .child(
                        Button::new("settings-close")
                            .ghost()
                            .xsmall()
                            .label(format!(
                                "{} · {}",
                                tr(self.settings.app_language, UiKey::CommonBack),
                                tr(self.settings.app_language, UiKey::NavQueue)
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recording_command = None;
                                cx.emit(SettingsEvent::Close);
                            })),
                    ),
            )
            // Sidebar + content
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child({
                        let muted = cx.theme().muted_foreground;
                        let lang = self.settings.app_language.resolve();
                        let filtered_tabs: Vec<(SettingsTab, Option<&'static str>)> =
                            SettingsTab::ALL
                                .iter()
                                .copied()
                                .filter_map(|t| {
                                    t.matches_query_for_lang(&self.search_query, lang)
                                        .map(|hit| (t, hit))
                                })
                                .collect();
                        let has_query = !self.search_query.trim().is_empty();
                        let collapsed = self.sidebar_collapsed;
                        div()
                            .w(if collapsed { px(52.0) } else { px(224.0) })
                            .flex_shrink_0()
                            .h_full()
                            .bg(design::surface::PANEL)
                            .border_r(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::plane_right())
                            .flex()
                            .flex_col()
                            .when(!collapsed, |el| {
                                el.child(
                                    div()
                                        .px_2p5()
                                        .pt_2p5()
                                        .pb_2()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex_1()
                                                .child(Input::new(&self.search_input).small()),
                                        )
                                        .when(has_query, |el| {
                                            el.child(
                                                Button::new("settings-search-clear")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("×")
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.search_query.clear();
                                                            this.search_input.update(
                                                                cx,
                                                                |inp, cx| {
                                                                    inp.set_value(
                                                                        String::new(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            );
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .id("settings-sidebar-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .px_2()
                                    .when(collapsed, |el| el.pt_2p5())
                                    .pb_3()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .when(filtered_tabs.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py_2()
                                                .text_xs()
                                                .text_color(muted)
                                                .child("No matching settings."),
                                        )
                                    })
                                    .children(filtered_tabs.into_iter().map(|(t, matched_term)| {
                                        let active = self.tab == t;
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("stab-{t:?}")))
                                                    .w_full()
                                                    .px_2p5()
                                                    .py(px(6.0))
                                                    .rounded(design::radius::MD)
                                                    .bg(if active {
                                                        design::surface::CAPSULE_HOVER
                                                    } else {
                                                        rgba(0x00000000)
                                                    })
                                                    .when(!active, |el| {
                                                        el.hover(|s| {
                                                            s.bg(design::surface::CARD_HOVER)
                                                        })
                                                    })
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .when(collapsed, |el| {
                                                        el.justify_center().tooltip(
                                                            design::tooltip(t.label_for(
                                                                self.settings.app_language,
                                                            )),
                                                        )
                                                    })
                                                    .when(!collapsed, |el| el.justify_start())
                                                    .gap_2p5()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if this.tab != t {
                                                            this.recording_command = None;
                                                        }
                                                        this.tab = t;
                                                        this.sync_embedded_history_tab(cx);
                                                        if t == SettingsTab::AudioWaveform {
                                                            this.render_waveform_preview_frame();
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(icon(t.icon(), 16.0, rgb(0x3b82f6)))
                                                    .when(!collapsed, |el| {
                                                        el.child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_xs()
                                                                .font_weight(if active {
                                                                    FontWeight::SEMIBOLD
                                                                } else {
                                                                    FontWeight::MEDIUM
                                                                })
                                                                .text_color(fg)
                                                                .truncate()
                                                                .child(t.label_for(
                                                                    self.settings.app_language,
                                                                )),
                                                        )
                                                    }),
                                            )
                                            .when_some(matched_term.filter(|_| !collapsed), |el, term| {
                                                el.child(
                                                    div()
                                                        .pl_7()
                                                        .pr_2()
                                                        .pb_1()
                                                        .text_xs()
                                                        .text_color(rgb(0x93c5fd))
                                                        .child(format!("↳ {term}")),
                                                )
                                            })
                                    })),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_1p5()
                                    .border_t(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .flex()
                                    .when(collapsed, |el| el.justify_center())
                                    .child(
                                        Button::new("settings-sidebar-toggle")
                                            .ghost()
                                            .xsmall()
                                            .label(if collapsed { "»" } else { "«" })
                                            .tooltip(if collapsed {
                                                "Show Sidebar"
                                            } else {
                                                "Hide Sidebar"
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.set_sidebar_collapsed(!collapsed, window, cx);
                                            })),
                                    ),
                            )
                    })
                    .child(if is_presets_tab {
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(body)
                            .into_any_element()
                    } else {
                        let active_tab = self.tab;
                        let active_title = active_tab.label_for(self.settings.app_language);
                        let muted = cx.theme().muted_foreground;
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .w_full()
                                    .px_5()
                                    .py_3()
                                    .border_b(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon(active_tab.icon(), 16.0, muted))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .child(active_title),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .child(body),
                            )
                            .into_any_element()
                    }),
            )
            .when_some(self.filezilla_review_sites.clone(), |el, sites| {
                el.child(self.render_filezilla_import_sheet(&sites, cx))
            })
            .when(self.show_builtin_shortcuts, |el| {
                let muted = cx.theme().muted_foreground;
                let mono = cx.theme().mono_font_family.clone();
                let builtins: &[(&str, &str, &str)] = &[
                    ("Preview & Fullscreen", "J / K / L", "Shuttle reverse / pause / forward"),
                    ("Preview & Fullscreen", "Shift+J / Alt+L", "Slow shuttle (−0.5× / +0.5×)"),
                    ("Preview & Fullscreen", "Left / Right", "Step −1 / +1 frame"),
                    ("Preview & Fullscreen", "Up / Down / Shift+←/→", "Jump ±10 frames"),
                    ("Preview & Fullscreen", "0–9, +, -, :, ;, .", "Direct timecode jump (Enter to seek)"),
                    ("Preview & Fullscreen", "Alt + Drag Timeline", "10× precision timeline scrub"),
                    ("Preview & Fullscreen", "Shift+I / Shift+O", "Jump to Trim In / Trim Out"),
                    ("Preview & Fullscreen", "Alt+I / Alt+O / Shift+X", "Clear In / Clear Out / Clear Trim"),
                    ("Preview & Fullscreen", "T", "Cycle Timecode Display Mode"),
                    ("Preview & Fullscreen", "Ctrl/Cmd+A", "Toggle Live Stereo Audio Meter"),
                    ("Fullscreen Player", "A / Ctrl+L", "Toggle Auto-Next / Loop Queue"),
                    ("Fullscreen Player", "Ctrl+B / Ctrl+N", "Previous / Next Clip in Playlist"),
                    ("Fullscreen Player", "H / Double-click", "Toggle HUD / Exit Fullscreen"),
                    ("Crop Canvas", "Ctrl/Cmd+1..7 / Ctrl+0", "Aspect presets (16:9..2.39:1) / Reset"),
                    ("Queue", "Ctrl/Cmd+P / Ctrl/Cmd+D", "Preset Quick-Select / Quick Download URL Overlay"),
                    ("Queue", "Ctrl/Cmd+F", "Open Queue Filter, Search & Sort Overlay"),
                    ("Queue", "Ctrl/Cmd+↑ / ↓", "Move Selected Queue Items Up / Down"),
                    ("Queue", "Ctrl+S (macOS) / Alt+S", "Cycle Queue Sort Mode"),
                    ("Queue", "Ctrl/Cmd+Shift+I", "Import Memory Card"),
                    ("Queue", "Alt+D (Ctrl+D on macOS)", "Toggle Date Tag on Selected Clip"),
                    ("Settings", "Ctrl/Cmd+F", "Show Sidebar and Search Settings"),
                    ("Settings", "Ctrl+1…9 / Ctrl+0", "General, Metadata, Presets, Screen Capture, Waveform, Watch Folder, Downloads, Upload, Transcription / Analytics"),
                    ("Settings", "Ctrl+A / Ctrl+K", "Updates / Shortcuts"),
                ];
                el.child(
                    div()
                        .id("settings-builtin-sc-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(rgba(0x00000099))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.show_builtin_shortcuts = false;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .id("settings-builtin-sc-card")
                                .w(px(620.0))
                                .max_h(px(540.0))
                                .p_4()
                                .rounded(design::radius::LG)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .flex_col()
                                .gap_3()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child("Built-in Keyboard Shortcuts Reference"),
                                        )
                                        .child(
                                            Button::new("sc-builtin-close")
                                                .ghost()
                                                .xsmall()
                                                .label("Close")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_builtin_shortcuts = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("sc-builtin-list")
                                        .flex_1()
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(builtins.iter().map(|(scope, keys, desc)| {
                                            div()
                                                .px_2()
                                                .py_1()
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::SUBSURFACE)
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(muted)
                                                                .w(px(130.0))
                                                                .child(*scope),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(fg)
                                                                .child(*desc),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(1.0))
                                                        .rounded(design::radius::XS)
                                                        .bg(design::surface::CARD_HOVER)
                                                        .text_xs()
                                                        .font_family(mono.clone())
                                                        .text_color(rgb(0x93c5fd))
                                                        .child(*keys),
                                                )
                                        })),
                                ),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn waveform_reset_clears_the_custom_size() {
        let mut opts = amc_core::PresetOptions {
            waveform_custom_size: true,
            waveform_short_edge: 1234,
            waveform_custom_fg_hex: Some("#ff0000".into()),
            waveform_normalize: !amc_core::PresetOptions::default().waveform_normalize,
            ..Default::default()
        };
        opts.waveform_aspect_ratio = amc_core::WaveformAspectRatio::ALL
            .iter()
            .copied()
            .find(|r| *r != opts.waveform_aspect_ratio)
            .unwrap();
        waveform::reset_waveform_options(&mut opts);
        assert_eq!(opts, amc_core::PresetOptions::default());
    }

    #[::core::prelude::v1::test]
    fn quick_jump_keys_match_the_swift_settings_shortcuts() {
        let expected = [
            ("1", SettingsTab::General),
            ("2", SettingsTab::Metadata),
            ("3", SettingsTab::Presets),
            ("4", SettingsTab::ScreenCapture),
            ("5", SettingsTab::AudioWaveform),
            ("6", SettingsTab::WatchFolder),
            ("7", SettingsTab::Downloads),
            ("8", SettingsTab::Upload),
            ("9", SettingsTab::Transcription),
            ("0", SettingsTab::Analytics),
            ("a", SettingsTab::Updates),
            ("K", SettingsTab::Shortcuts),
        ];
        for (key, tab) in expected {
            assert_eq!(SettingsTab::for_quick_jump_key(key), Some(tab), "key {key}");
        }
        assert_eq!(SettingsTab::for_quick_jump_key("b"), None);
        assert_eq!(SettingsTab::for_quick_jump_key("10"), None);
    }

    #[::core::prelude::v1::test]
    fn settings_tab_search_matches_relevant_tabs() {
        assert_eq!(SettingsTab::ALL.len(), 21);
        assert!(SettingsTab::AgentAccess.matches_query("mcp").is_some());
        assert!(SettingsTab::Shortcuts.matches_query("azerty").is_some());
        assert!(SettingsTab::Presets.matches_query("av2").is_some());
        assert!(SettingsTab::AudioWaveform.matches_query("visualizer").is_some());
        assert!(SettingsTab::Analytics.matches_query("vmaf").is_some());
        assert!(SettingsTab::ToolDiagnostics.matches_query("xpsnr").is_some());
        // Individual setting labels from each pane are searchable too (Swift parity).
        assert_eq!(
            SettingsTab::General.matches_query("delete old encodes"),
            Some(Some("delete old encodes"))
        );
        assert!(SettingsTab::General.matches_query("prevent system sleep").is_some());
        assert!(SettingsTab::Presets.matches_query("film grain").is_some());
        assert!(SettingsTab::FileNames.matches_query("custom date pattern").is_some());
        assert!(SettingsTab::Upload.matches_query("bandwidth cap").is_some());
        assert!(SettingsTab::AudioWaveform.matches_query("frequency bands").is_some());
        assert!(SettingsTab::Shortcuts.matches_query("restore defaults").is_some());
        assert!(
            SettingsTab::General
                .matches_query("nonexistent_xyz_setting")
                .is_none()
        );
    }
}

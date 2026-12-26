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
    ShortcutCommand, ShortcutMap, ShortcutPreset, ShortcutScope, ShortcutSlot,
    SpecialCharRemovalMode, StreamCopyContainer,
    SubtitleSpeakerStyle, TimecodeMode, TranscriptFormat, TvFramerateMode, TvResolutionLimit,
    UiKey, UiLanguage, UpdateCheckFrequency, UploadBackendType, UploadProfile, UploadSidecarKind,
    Vp9BitDepth, Vp9Container, Vp9Speed, WHISPER_LANGUAGES, WavBitDepth, WaveformAnimationState,
    WaveformColor, WaveformResolution, WaveformStyle, WhisperModel, XdcamAudioChannels,
    XdcamFormat, YtDlpCookieSource, YtDlpFilenameRestrictionMode, YtDlpQuality, format_bytes,
    format_utc_timestamp, is_non_text_tesseract_model, parse_filezilla_sites,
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
            ],
            Self::History => &[
                "history",
                "encode history",
                "retention",
                "last session",
                "session restore",
                "requeue",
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
            ],
            Self::ScreenCapture => &[
                "screen capture",
                "recording",
                "microphone",
                "system audio",
                "hdr",
                "cursor",
                "auto-stop",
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
            ],
            Self::WatchFolder => &[
                "watch folder",
                "auto encode",
                "ignore patterns",
                "stability delay",
                "delete source",
                "cleanup old outputs",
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
            ],
            Self::Ocr => &[
                "ocr",
                "tesseract",
                "bitmap subtitle",
                "pgs",
                "vobsub",
                "tessdata",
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
            ],
            Self::Sync => &[
                "sync",
                "settings sync",
                "shared folder",
                "cloud folder",
                "export settings",
                "import settings",
                "history sync",
            ],
            Self::Updates => &[
                "updates",
                "release",
                "auto-update",
                "github",
                "version",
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
    // Managed tool auto-download state (`yt-dlp` / `deno`)
    tool_dl_active: Option<ManagedTool>,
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
            tool_dl_active: None,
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
                sub_tpl,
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

    fn start_waveform_preview_loop(&mut self, cx: &mut Context<Self>) {
        self.render_waveform_preview_frame();
        self._waveform_timer_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(66))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        let visible = view.page_visible
                            && (view.tab == SettingsTab::AudioWaveform
                                || (view.tab == SettingsTab::Presets
                                    && view.selected_preset == ExportPreset::WaveformVideo))
                            && !view.waveform_preview_paused;
                        if visible {
                            view.waveform_preview_time += 0.066;
                            view.render_waveform_preview_frame();
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn render_waveform_preview_frame(&mut self) {
        let opts = &self.settings.preset_options;
        let (src_w, src_h) = opts.waveform_resolution.dimensions();
        // Scale preview nicely inside a compact 320x180 max viewport while preserving aspect ratio
        let (pw, ph) = if src_w > src_h {
            (320u32, 180u32)
        } else if src_h > src_w {
            (108u32, 192u32)
        } else {
            (180u32, 180u32)
        };
        let (fg_r, fg_g, fg_b) = opts.effective_waveform_fg_rgb();
        let (bg_r, bg_g, bg_b) = opts.effective_waveform_bg_rgb();
        let cfg = NativeWaveformRenderConfig {
            style: opts.waveform_style,
            width: pw,
            height: ph,
            fps: opts.waveform_fps.clamp(15, 60),
            band_count: opts.waveform_bands.clamp(8, 128),
            normalize: opts.waveform_normalize,
            foreground: Rgb::new(fg_r, fg_g, fg_b),
            foreground_gradient_end: opts
                .effective_waveform_fg_gradient_rgb()
                .map(|(r, g, b)| Rgb::new(r, g, b)),
            background: Rgb::new(bg_r, bg_g, bg_b),
            background_gradient_end: opts
                .effective_waveform_bg_gradient_rgb()
                .map(|(r, g, b)| Rgb::new(r, g, b))
                .or(Some(Rgb::new(0x11, 0x18, 0x27))),
            transparent_background: opts.waveform_transparent,
            opacity: opts.waveform_opacity.clamp(0.1, 1.0),
        };
        let rgba = render_simulated_waveform_preview_rgba(
            &cfg,
            &mut self.waveform_preview_state,
            opts.waveform_bands,
            self.waveform_preview_time,
        );
        self.waveform_preview_frame = mpv_frame_to_render_image(amc_media::MpvFrame {
            width: pw,
            height: ph,
            rgba,
        });
    }

    fn refresh_whisper_models(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let models = cx
                .background_executor()
                .spawn(async move { list_installed_whisper_models() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.whisper_models = models;
                cx.notify();
            });
        })
        .detach();
    }

    fn start_whisper_model_download(&mut self, model: WhisperModel, cx: &mut Context<Self>) {
        if self.whisper_dl_model.is_some() {
            return;
        }
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        self.whisper_dl_model = Some(model);
        self.whisper_dl_progress = 0.0;
        self.whisper_dl_bytes = (0, model.approx_bytes());
        self.whisper_dl_cancel = Some(cancel.clone());
        self.whisper_dl_error = None;
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel::<(f64, u64, u64)>();
        let cancel_bg = cancel.clone();
        let bg = cx.background_executor().spawn(async move {
            download_whisper_model(model, cancel_bg, move |frac, got, total| {
                let _ = tx.send((frac, got, total));
            })
        });

        cx.spawn(async move |this, cx| {
            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx2| {
                loop {
                    cx2.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    while let Ok(msg) = rx.try_recv() {
                        latest = Some(msg);
                    }
                    let alive = poll_this
                        .update(cx2, |view, cx| {
                            if let Some((f, got, tot)) = latest {
                                view.whisper_dl_progress = f;
                                view.whisper_dl_bytes = (got, tot);
                                cx.notify();
                            }
                            view.whisper_dl_model == Some(model)
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            });

            let res = bg.await;
            drop(poll_task);
            let _ = this.update(cx, |view, cx| {
                view.whisper_dl_model = None;
                view.whisper_dl_cancel = None;
                view.whisper_dl_progress = 0.0;
                match res {
                    Ok(path) => {
                        view.whisper_dl_error = None;
                        view.settings.whisper_model = model;
                        view.settings.whisper_model_path = None;
                        view.settings_notice = Some(format!(
                            "Downloaded {} ({})",
                            model.label(),
                            path.display()
                        ));
                        view.refresh_whisper_models(cx);
                        view.refresh_versions(cx);
                        view.commit(cx);
                    }
                    Err(amc_media::TranscriptionError::Cancelled) => {
                        view.whisper_dl_error = Some("Download cancelled.".into());
                        cx.notify();
                    }
                    Err(err) => {
                        view.whisper_dl_error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_check_running {
            return;
        }
        self.update_check_running = true;
        self.update_check_result = None;
        cx.notify();
        let current = env!("CARGO_PKG_VERSION").to_string();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { check_latest_github_release(&current) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.update_check_running = false;
                if res.is_ok() {
                    view.settings.last_update_check_utc = Some(amc_core::now_utc_secs());
                    view.commit(cx);
                }
                view.update_check_result = Some(res);
                cx.notify();
            });
        })
        .detach();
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

    /// Returns `true` when the user is currently recording a keyboard shortcut in Settings → Shortcuts.
    pub fn is_recording_shortcut(&self) -> bool {
        self.recording_command.is_some()
    }

    /// Cancels any active keyboard shortcut recording session (called when pressing Escape or leaving Settings).
    pub fn cancel_shortcut_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording_command.take().is_some() {
            cx.notify();
        }
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.settings.settings_sync_enabled
            && let Some(sync_folder) = self.settings.settings_sync_folder.clone()
            && let Ok(json) = self.settings.export_snapshot_json()
        {
            cx.background_executor()
                .spawn(async move {
                    let _ = std::fs::create_dir_all(&sync_folder);
                    let _ = amc_core::atomic_write_string(
                        &sync_folder.join("aagedal-media-converter-settings.json"),
                        &json,
                    );
                })
                .detach();
        }
        cx.emit(SettingsEvent::Updated(Box::new(self.settings.clone())));
        cx.notify();
    }

    fn commit_and_redetect(&mut self, cx: &mut Context<Self>) {
        self.binaries = MediaBinaries::discover_from_settings(&self.settings);
        // `SettingsEvent::Updated` saves safely (preserving CLI --output-dir) and syncs child views.
        cx.emit(SettingsEvent::Updated(Box::new(self.settings.clone())));
        self.refresh_versions(cx);
        cx.notify();
    }

    fn refresh_versions(&mut self, cx: &mut Context<Self>) {
        let bins = self.binaries.clone();
        let settings_snap = self.settings.clone();
        cx.spawn(async move |this, cx| {
            let (
                versions,
                tool_diags,
                model_diags,
                cache_bytes,
                cap_caps,
                w2v_model,
                silero_kb,
                tess_langs,
                temp_free_bytes,
                whisper_models,
            ) = cx
                .background_executor()
                .spawn(async move {
                    let ffmpeg_caps = bins
                        .ffmpeg
                        .as_deref()
                        .map(probe_ffmpeg_capabilities)
                        .unwrap_or_default();
                    let ffmpeg_whisper_ok = ffmpeg_caps.whisper_filter
                        || bins
                            .ffmpeg
                            .as_deref()
                            .is_some_and(ffmpeg_supports_whisper);
                    let ffmpeg_vmaf_ok = ffmpeg_caps.libvmaf
                        || bins
                            .ffmpeg
                            .as_deref()
                            .is_some_and(|ff| ffmpeg_supports_filter(ff, "libvmaf"));
                    let tool_diags = run_tool_diagnostics(&bins);
                    let model_diags = run_model_diagnostics(&settings_snap, &bins);
                    let cache_bytes = amc_media::measure_preview_cache_bytes();
                    let cap_caps = CaptureCapabilities::discover(&bins);
                    let w2v_model =
                        find_local_wav2vec2_model(settings_snap.wav2vec2_model_dir.as_deref());
                    let silero_kb = bins
                        .silero_vad
                        .as_ref()
                        .and_then(|p| std::fs::metadata(p).ok())
                        .map(|m| m.len() / 1024);
                    let tess_langs: Vec<String> = bins
                        .tesseract
                        .as_deref()
                        .map(list_tesseract_languages)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|code| !is_non_text_tesseract_model(code))
                        .collect();
                    let diag_detail = |id: &str| -> Option<String> {
                        tool_diags
                            .iter()
                            .find(|d| d.id == id)
                            .and_then(|d| {
                                d.version
                                    .clone()
                                    .or_else(|| d.note.clone())
                                    .or_else(|| d.failure.clone())
                            })
                    };
                    let versions = ToolVersions {
                        ffmpeg: diag_detail("ffmpeg"),
                        ffprobe: diag_detail("ffprobe"),
                        raw2bmx: diag_detail("raw2bmx"),
                        bmxtranswrap: diag_detail("bmxtranswrap"),
                        mxf2raw: diag_detail("mxf2raw"),
                        ytdlp: diag_detail("yt-dlp"),
                        ytdlp_rs: diag_detail("yt-dlp-rs"),
                        deno: diag_detail("deno"),
                        mpv: diag_detail("mpv"),
                        whisper: bins
                            .whisper
                            .as_deref()
                            .and_then(|p| probe_tool_version(p, "--version"))
                            .or_else(|| diag_detail("whisper")),
                        rclone: diag_detail("rclone"),
                        tesseract: diag_detail("tesseract"),
                        avmenc: diag_detail("avmenc"),
                        avmdec: diag_detail("avmdec"),
                        ssimulacra2: diag_detail("ssimulacra2"),
                        ffmpeg_whisper_ok,
                        ffmpeg_vmaf_ok,
                        ffmpeg_caps,
                    };
                    let temp_free_bytes = available_disk_bytes(&std::env::temp_dir());
                    let whisper_models = list_installed_whisper_models();
                    (
                        versions,
                        tool_diags,
                        model_diags,
                        cache_bytes,
                        cap_caps,
                        w2v_model,
                        silero_kb,
                        tess_langs,
                        temp_free_bytes,
                        whisper_models,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.versions = versions;
                view.tool_diagnostics = tool_diags;
                view.model_diagnostics = model_diags;
                view.cached_preview_cache_bytes = cache_bytes;
                view.cached_capture_caps = Some(cap_caps);
                view.cached_w2v_model = w2v_model;
                view.cached_silero_size_kb = silero_kb;
                view.cached_tesseract_langs = tess_langs;
                view.cached_temp_free_bytes = temp_free_bytes;
                view.whisper_models = whisper_models;
                cx.notify();
            });
        })
        .detach();
    }

    fn start_managed_tool_download(&mut self, tool: ManagedTool, cx: &mut Context<Self>) {
        if self.tool_dl_active.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tool_dl_active = Some(tool);
        self.tool_dl_status = Some(format!("Downloading {}…", tool.display_name()));
        self.tool_dl_cancel = Some(Arc::clone(&cancel));
        self.tool_dl_error = None;
        cx.notify();

        enum ManagedToolMsg {
            Stage(String),
            Done(Result<amc_media::ManagedToolInstallResult, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<ManagedToolMsg>();
        let tx_bg = tx.clone();
        cx.background_executor()
            .spawn(async move {
                let res = download_managed_tool(tool, cancel, |prog| {
                    let pct = (prog.fraction * 100.0).round() as u32;
                    let _ = tx_bg.send(ManagedToolMsg::Stage(format!("{} ({pct}%)", prog.stage)));
                })
                .map_err(|e| e.to_string());
                let _ = tx_bg.send(ManagedToolMsg::Done(res));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            loop {
                let mut finished = false;
                loop {
                    match rx.try_recv() {
                        Ok(ManagedToolMsg::Stage(stage)) => {
                            if this
                                .update(cx, |view, cx| {
                                    view.tool_dl_status = Some(stage);
                                    cx.notify();
                                })
                                .is_err()
                            {
                                finished = true;
                                break;
                            }
                        }
                        Ok(ManagedToolMsg::Done(res)) => {
                            let _ = this.update(cx, |view, cx| {
                                view.tool_dl_active = None;
                                view.tool_dl_cancel = None;
                                match res {
                                    Ok(installed) => {
                                        let ver_suffix = installed
                                            .version
                                            .as_deref()
                                            .map(|v| format!(" ({v})"))
                                            .unwrap_or_default();
                                        view.tool_dl_status = Some(format!(
                                            "Installed {}{ver_suffix} to {}",
                                            installed.tool.display_name(),
                                            installed.path.display()
                                        ));
                                        view.tool_dl_error = None;
                                        view.binaries =
                                            MediaBinaries::discover_from_settings(&view.settings);
                                        cx.emit(SettingsEvent::RedetectBinaries);
                                        view.refresh_versions(cx);
                                    }
                                    Err(err) => {
                                        view.tool_dl_status = None;
                                        view.tool_dl_error = Some(err);
                                    }
                                }
                                cx.notify();
                            });
                            finished = true;
                            break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update(cx, |view, cx| {
                                view.tool_dl_active = None;
                                view.tool_dl_cancel = None;
                                view.tool_dl_status = None;
                                view.tool_dl_error = Some("Tool download stopped unexpectedly.".into());
                                cx.notify();
                            });
                            finished = true;
                            break;
                        }
                    }
                }
                if finished || this.upgrade().is_none() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(120)).await;
            }
        })
        .detach();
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

    fn render_general_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        type SettingsToggleCb = Box<dyn Fn(&mut SettingsView, &mut Context<SettingsView>)>;
        let switch_row = |id: &'static str,
                          title: &'static str,
                          subtitle: Option<&'static str>,
                          enabled: bool,
                          on_toggle: SettingsToggleCb,
                          cx: &mut Context<Self>| {
            div()
                .w_full()
                .py(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .child(title),
                        )
                        .when_some(subtitle, |el, sub| {
                            el.child(div().text_xs().text_color(muted).child(sub))
                        }),
                )
                .child(
                    div()
                        .id(id)
                        .w(px(40.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .px(px(2.0))
                        .rounded(design::radius::PILL)
                        .bg(if enabled {
                            rgb(0x2563eb)
                        } else {
                            design::surface::PILL_NEUTRAL
                        })
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .when(enabled, |el| el.justify_end())
                        .when(!enabled, |el| el.justify_start())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_toggle(this, cx);
                        }))
                        .child(
                            div()
                                .w(px(17.0))
                                .h(px(17.0))
                                .rounded(design::radius::PILL)
                                .bg(rgb(0xffffff)),
                        ),
                )
        };

        let dest = &self.settings.output_destination;
        let save_next = dest.save_next_to_original;
        let use_sub = dest.use_subfolder;
        let sub_mode = dest.subfolder_mode;
        let overwrite = self.settings.overwrite_existing;
        let output_location_card = self.section_box(
            "Output Location",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(switch_row(
                    "set-save-next-orig",
                    "Save encoded files next to original",
                    Some(if save_next {
                        "Encoded files will be saved in the same folder as the source file (P2 clips resolve to card root)."
                    } else {
                        "Encoded files will be saved in the default output folder below."
                    }),
                    save_next,
                    Box::new(|this, cx| {
                        this.settings.output_destination.save_next_to_original =
                            !this.settings.output_destination.save_next_to_original;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .when(save_next, |el| {
                    el.child(design::divider_h())
                        .child(switch_row(
                            "set-save-next-sub",
                            "Place in subfolder",
                            None,
                            use_sub,
                            Box::new(|this, cx| {
                                this.settings.output_destination.use_subfolder =
                                    !this.settings.output_destination.use_subfolder;
                                this.commit(cx);
                            }),
                            cx,
                        ))
                        .when(use_sub, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(OutputSubfolderMode::ALL.iter().copied().map(|mode| {
                                        let active = sub_mode == mode;
                                        let b = Button::new(SharedString::from(format!(
                                            "set-submode-{mode:?}"
                                        )))
                                        .xsmall()
                                        .label(mode.label());
                                        let b = if active { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.output_destination.subfolder_mode = mode;
                                            this.commit(cx);
                                        }))
                                    }))
                                    .when(sub_mode == OutputSubfolderMode::CustomName, |el| {
                                        el.child(
                                            div()
                                                .w(px(180.0))
                                                .child(Input::new(&self.output_subfolder_input).xsmall()),
                                        )
                                    }),
                            )
                        })
                        .child({
                            let sample_dir = self.settings.resolved_output_dir_for(
                                std::path::Path::new("/media/Project/A001_C004.MOV"),
                                self.settings.default_preset,
                            );
                            div()
                                .text_xs()
                                .text_color(muted)
                                .font_family(mono.clone())
                                .child(format!("Example: {}", sample_dir.display()))
                        })
                })
                .child(design::divider_h())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().text_xs().text_color(muted).child("Default Output Folder"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(self.settings.output_dir.display().to_string()),
                                ),
                        )
                        .child(
                            Button::new("set-out-dir")
                                .outline()
                                .xsmall()
                                .label("Choose…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_folder(
                                        "Select Default Output Folder",
                                        FolderTarget::Output,
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(design::divider_h())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().text_color(fg).child("Existing Files"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let b = Button::new("s-ov-num")
                                        .xsmall()
                                        .label("Auto-Number (_1)");
                                    let b = if !overwrite { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.overwrite_existing = false;
                                        this.commit(cx);
                                    }))
                                })
                                .child({
                                    let b = Button::new("s-ov-yes").xsmall().label("Overwrite");
                                    let b = if overwrite { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.overwrite_existing = true;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let queue_display_card = self.section_box(
            "Queue Display",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-compact-queue",
                    "Use compact list view",
                    Some("Compact mode hides comment fields, file sizes, and duration to show more items at once. Action buttons appear in a row under each filename."),
                    self.settings.compact_queue_view,
                    Box::new(|this, cx| {
                        this.settings.compact_queue_view = !this.settings.compact_queue_view;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-show-comment-field",
                    "Show inline comment field on queue items",
                    Some("Display the quick metadata comment editor row beneath each queue card."),
                    self.settings.show_comment_field,
                    Box::new(|this, cx| {
                        this.settings.show_comment_field = !this.settings.show_comment_field;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-show-dt-btn",
                    "Show Date Tag toggle button",
                    Some("Display the quick date-tag toggle button on queue cards and inspector."),
                    self.settings.show_date_tag_button,
                    Box::new(|this, cx| {
                        this.settings.show_date_tag_button = !this.settings.show_date_tag_button;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let timecode_display_card = self.section_box(
            "Timecode Display",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Default timecode mode",
                    PlayerTimecodeDisplayMode::ALL
                        .iter()
                        .copied()
                        .map(|mode| {
                            let active = self.settings.preferred_timecode_display_mode == mode;
                            let b = Button::new(SharedString::from(format!("s-ptc-{mode:?}")))
                                .xsmall()
                                .label(mode.label());
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preferred_timecode_display_mode = mode;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Sets the initial timecode display mode when opening the trim view or fullscreen player. You can toggle modes during playback by pressing T."),
                )
                .into_any_element(),
            cx,
        );

        let post = &self.settings.post_conversion;
        let sounds_card = self.section_box(
            "Sounds & Notifications",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-post-sound-ok",
                    "Play sound when encoding completes",
                    None,
                    post.play_sound_on_success,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.play_sound_on_success =
                            !this.settings.post_conversion.play_sound_on_success;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-sound-err",
                    "Play sound when an error occurs",
                    None,
                    post.play_sound_on_error,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.play_sound_on_error =
                            !this.settings.post_conversion.play_sound_on_error;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-notify",
                    "Show desktop notification on completion",
                    None,
                    post.notify_on_complete,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.notify_on_complete =
                            !this.settings.post_conversion.notify_on_complete;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let reset_behavior_card = self.section_box(
            "Reset Behavior",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-reset-edits",
                    "Reset also clears trim, crop, and audio routing",
                    Some("Alt+Click Reset in the toolbar to invert this setting for a single reset."),
                    self.settings.reset_clears_edits,
                    Box::new(|this, cx| {
                        this.settings.reset_clears_edits = !this.settings.reset_clears_edits;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pt_1()
                        .child(
                            Button::new("s-reset-all")
                                .ghost()
                                .xsmall()
                                .label(if self.confirm_reset_all {
                                    "Click Again to Confirm Reset All Settings"
                                } else {
                                    "Reset All Settings to Defaults"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if !this.confirm_reset_all {
                                        this.confirm_reset_all = true;
                                        cx.notify();
                                        return;
                                    }
                                    this.confirm_reset_all = false;
                                    this.settings = AppSettings::default();
                                    this.watch_warning = None;
                                    this.sync_inputs_from_settings(window, cx);
                                    this.load_slot_into_inputs(0, window, cx);
                                    this.settings_notice =
                                        Some("All settings reset to defaults.".to_string());
                                    this.commit_and_redetect(cx);
                                })),
                        )
                        .when(self.confirm_reset_all, |el| {
                            el.child(
                                Button::new("s-reset-all-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_reset_all = false;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
            cx,
        );

        let system_card = self.section_box(
            "Conversion & System",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-post-sleep",
                    "Prevent system sleep during conversion",
                    None,
                    post.prevent_sleep_during_conversion,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.prevent_sleep_during_conversion =
                            !this.settings.post_conversion.prevent_sleep_during_conversion;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-confirm-quit",
                    "Confirm before quitting while encoding",
                    None,
                    self.settings.confirm_quit_while_encoding,
                    Box::new(|this, cx| {
                        this.settings.confirm_quit_while_encoding =
                            !this.settings.confirm_quit_while_encoding;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-open",
                    "Open output folder when batch completes",
                    None,
                    post.open_output_folder_on_complete,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.open_output_folder_on_complete =
                            !this.settings.post_conversion.open_output_folder_on_complete;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-autoclear",
                    "Auto-clear completed items from queue",
                    None,
                    post.auto_clear_completed,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.auto_clear_completed =
                            !this.settings.post_conversion.auto_clear_completed;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-sess",
                    "Auto-save queue for Last Session restore",
                    None,
                    post.auto_save_session,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.auto_save_session =
                            !this.settings.post_conversion.auto_save_session;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let cache_policy = self.settings.preview_cache_policy;
        let cache_bytes = self.cached_preview_cache_bytes;
        let preview_cache_card = self.section_box(
            "Preview Cache",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .w(px(110.0))
                                .text_xs()
                                .text_color(muted)
                                .child("Cache Cleanup:"),
                        )
                        .children(
                            amc_core::PreviewCacheCleanupPolicy::ALL
                                .iter()
                                .copied()
                                .enumerate()
                                .map(|(i, policy)| {
                                    let b = Button::new(("s-cache-pol", i))
                                        .xsmall()
                                        .label(policy.label());
                                    let b = if cache_policy == policy {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preview_cache_policy = policy;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!(
                                    "{} · Current cache size: {}",
                                    cache_policy.description(),
                                    amc_core::format_bytes(cache_bytes)
                                )),
                        )
                        .child(
                            Button::new("s-clear-preview-cache")
                                .ghost()
                                .xsmall()
                                .label("Clear Preview Cache Now")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.spawn(async move |this, cx| {
                                        let (rep, remaining) = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let rep = amc_media::clear_preview_cache();
                                                let rem = amc_media::measure_preview_cache_bytes();
                                                (rep, rem)
                                            })
                                            .await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.cached_preview_cache_bytes = remaining;
                                            view.settings_notice = Some(format!(
                                                "Cleared {} cached file(s) ({} reclaimed).",
                                                rep.removed_files,
                                                amc_core::format_bytes(rep.reclaimed_bytes)
                                            ));
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let default_preset_card = self.section_box(
            "Default Startup Export Preset",
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(
                    ExportPreset::ALL
                        .iter()
                        .copied()
                        .filter(|preset| {
                            self.settings.is_preset_visible(*preset)
                                || *preset == self.settings.default_preset
                        })
                        .map(|preset| {
                            let active = self.settings.default_preset == preset;
                            let label = preset.resolved_display_name(&self.settings.preset_options);
                            let btn = Button::new(SharedString::from(format!("s-defp-{preset:?}")))
                                .xsmall()
                                .label(label);
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.default_preset = preset;
                                this.commit(cx);
                            }))
                        }),
                )
                .into_any_element(),
            cx,
        );

        let current_lang = self.settings.app_language;
        let resolved_lang = current_lang.resolve();
        let language_card = self.section_box(
            tr(current_lang, UiKey::SettingsLanguageTitle),
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if current_lang == UiLanguage::System {
                            format!(
                                "{} (Active OS locale: {} [{}])",
                                tr(current_lang, UiKey::SettingsLanguageSubtitle),
                                resolved_lang.native_name(),
                                resolved_lang.bcp47()
                            )
                        } else {
                            tr(current_lang, UiKey::SettingsLanguageSubtitle).to_string()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(UiLanguage::ALL.iter().copied().map(|lang| {
                            let active = current_lang == lang;
                            let label = if lang == UiLanguage::System {
                                format!("{} ({})", lang.native_name(), resolved_lang.bcp47())
                            } else {
                                format!("{} [{}]", lang.native_name(), lang.bcp47())
                            };
                            let btn = Button::new(SharedString::from(format!("s-lang-{lang:?}")))
                                .xsmall()
                                .label(label);
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.app_language = lang;
                                this.commit(cx);
                            }))
                        })),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.settings_notice.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(rgba(0x16a34a22))
                        .border_1()
                        .border_color(rgba(0x22c55e55))
                        .text_xs()
                        .text_color(rgb(0x86efac))
                        .child(note),
                )
            })
            .child(output_location_card)
            .child(queue_display_card)
            .child(timecode_display_card)
            .child(sounds_card)
            .child(reset_behavior_card)
            .child(system_card)
            .child(preview_cache_card)
            .child(default_preset_card)
            .child(language_card)
            .into_any_element()
    }

    fn render_encoding_groups_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let def_merge = self.settings.default_group_merge;
        let def_seq = self.settings.default_group_sequential_naming;

        let groups_card = self.section_box(
            "Encoding Group Defaults",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let b = Button::new("eg-grp-merge").xsmall().label(if def_merge {
                                "Merge New Groups by Default: On"
                            } else {
                                "Merge New Groups by Default: Off"
                            });
                            let b = if def_merge { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.default_group_merge =
                                    !this.settings.default_group_merge;
                                if this.settings.default_group_merge {
                                    this.settings.default_group_sequential_naming = false;
                                }
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("eg-grp-seq").xsmall().label(if def_seq {
                                "Sequential Numbering (_001, _002): On"
                            } else {
                                "Sequential Numbering (_001, _002): Off"
                            });
                            let b = if def_seq { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.default_group_sequential_naming =
                                    !this.settings.default_group_sequential_naming;
                                if this.settings.default_group_sequential_naming {
                                    this.settings.default_group_merge = false;
                                }
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Merge into Single File and Sequential Numbering are mutually exclusive defaults applied when creating new encoding groups."),
                )
                .child(self.pill_row(
                    "Default Group Preset",
                    [
                        None,
                        Some(ExportPreset::H264),
                        Some(ExportPreset::H265),
                        Some(ExportPreset::Av1),
                        Some(ExportPreset::ProRes),
                        Some(ExportPreset::DnxHr),
                        Some(ExportPreset::Proxy),
                        Some(ExportPreset::StreamCopy),
                    ]
                    .into_iter()
                    .map(|opt_p| {
                        let active = self.settings.default_group_preset == opt_p;
                        let lbl = opt_p
                            .map(|p| p.display_name())
                            .unwrap_or("Global Default");
                        let b = Button::new(SharedString::from(format!("eg-defp-{opt_p:?}")))
                            .xsmall()
                            .label(lbl);
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.default_group_preset = opt_p;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .collect(),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let stitch_card = self.section_box(
            "Timeline Stitch & MXF Merge",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = self.settings.export_stitch_markers;
                            let b = Button::new("s-stitch-markers").xsmall().label(if on {
                                "Export Stitch Chapter Markers: On"
                            } else {
                                "Export Stitch Chapter Markers: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.export_stitch_markers =
                                    !this.settings.export_stitch_markers;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = self.settings.ignore_stitch_timecode_trim_offset;
                            let b = Button::new("s-stitch-tc-ignore").xsmall().label(if on {
                                "Ignore Stitch Trim TC Offset: On"
                            } else {
                                "Ignore Stitch Trim TC Offset: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ignore_stitch_timecode_trim_offset =
                                    !this.settings.ignore_stitch_timecode_trim_offset;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = self.settings.native_mxf_trimmed_merge;
                            let b = Button::new("s-mxf-trim-merge").xsmall().label(if on {
                                "Native MXF Trimmed Merge: On"
                            } else {
                                "Native MXF Trimmed Merge: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.native_mxf_trimmed_merge =
                                    !this.settings.native_mxf_trimmed_merge;
                                this.commit(cx);
                            }))
                        }),
                )
                .when_some(self.cached_temp_free_bytes, |el, free_bytes| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(fg)
                            .child(format!(
                                "Available temporary disk space: {}",
                                format_bytes(free_bytes)
                            )),
                    )
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(groups_card)
            .child(stitch_card)
            .into_any_element()
    }

    fn render_history_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let post = &self.settings.post_conversion;
        let hist_ret = self.settings.history_retention_days;

        let history_prefs = self.section_box(
            "History Preferences",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = post.record_encode_history;
                            let b = Button::new("s-post-hist")
                                .xsmall()
                                .label(if on {
                                    "Record Encode History: On"
                                } else {
                                    "Record Encode History: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.record_encode_history =
                                    !this.settings.post_conversion.record_encode_history;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = post.auto_save_session;
                            let b = Button::new("s-hist-autosave")
                                .xsmall()
                                .label(if on {
                                    "Auto-Save Last Session: On"
                                } else {
                                    "Auto-Save Last Session: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_save_session =
                                    !this.settings.post_conversion.auto_save_session;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Encode History Retention:"),
                        )
                        .children(
                            [
                                (7u32, "7d"),
                                (30, "30d"),
                                (90, "90d"),
                                (180, "180d"),
                                (365, "1y"),
                                (0, "Forever"),
                            ]
                            .into_iter()
                            .map(|(days, lbl)| {
                                let b = Button::new(SharedString::from(format!("s-hret-{days}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if hist_ret == days {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.history_retention_days = days;
                                    this.commit(cx);
                                }))
                            }),
                        ),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(history_prefs)
            .when_some(self.history_view.clone(), |el, hv| el.child(hv))
            .into_any_element()
    }

    fn render_statistics_tab(&self, _cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.history_view.clone(), |el, hv| el.child(hv))
            .into_any_element()
    }

    fn render_file_names_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let suffix = self
            .settings
            .default_preset
            .file_suffix(&self.settings.preset_options);
        let ext = self
            .settings
            .default_preset
            .output_extension(&self.settings.preset_options, None);
        let eff_proc = self.settings.effective_filename_processing();
        let eff_tpl = self.settings.effective_filename_template();
        let sample_stem = if eff_proc.enabled
            && (eff_proc.replace_spaces_with_underscores
                || eff_proc.convert_scandinavian_chars
                || eff_proc.effective_special_char_mode() != SpecialCharRemovalMode::Off)
        {
            "Ålesund Båt (Øst)!"
        } else {
            "A001_C004"
        };
        let preview_name = format!(
            "{}.{ext}",
            render_filename_stem_full(
                eff_tpl,
                sample_stem,
                &suffix,
                suffix.trim_start_matches('_'),
                Some("1080p"),
                Some("25p"),
                Some("Note"),
                Some(eff_proc.next_counter),
                &eff_proc,
            )
        );

        let proc_enabled = self.settings.filename_processing_enabled;
        let custom_tpl_on = self.settings.filename_custom_template_enabled;
        let fn_date_fmt = self.settings.filename_date_format;
        let proc_spaces = self.settings.filename_processing.replace_spaces_with_underscores;
        let proc_scandi = self.settings.filename_processing.convert_scandinavian_chars;
        let proc_suffix = self.settings.filename_processing.include_preset_suffix;
        let proc_pad = self.settings.filename_processing.counter_padding;
        let proc_next = self.settings.filename_processing.next_counter;
        let naming_card = self.section_box(
            "Filename Template & Sanitization",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child({
                            let b = Button::new("s-fn-master").xsmall().label(if proc_enabled {
                                "Filename Processing: On"
                            } else {
                                "Filename Processing: Off"
                            });
                            let b = if proc_enabled { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing_enabled =
                                    !this.settings.filename_processing_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-fn-custom-tpl").xsmall().label(if custom_tpl_on {
                                "Custom Template: On"
                            } else {
                                "Custom Template: Off"
                            });
                            let b = if custom_tpl_on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_custom_template_enabled =
                                    !this.settings.filename_custom_template_enabled;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(Input::new(&self.filename_template_input).small())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .text_color(muted)
                                .child("Tokens: {name}  {suffix}  {preset}  {resolution}  {framerate}  {counter}  {date}  {comment}"),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!("Preview: {preview_name}")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child({
                            let b = Button::new("s-fn-spaces")
                                .xsmall()
                                .label(if proc_spaces {
                                    "Spaces → _: On"
                                } else {
                                    "Spaces → _: Off"
                                });
                            let b = if proc_spaces { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing.replace_spaces_with_underscores =
                                    !this.settings.filename_processing.replace_spaces_with_underscores;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-fn-scandi")
                                .xsmall()
                                .label(if proc_scandi {
                                    "Scandinavian (æøå → ae/o/aa): On"
                                } else {
                                    "Scandinavian (æøå → ae/o/aa): Off"
                                });
                            let b = if proc_scandi { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing.convert_scandinavian_chars =
                                    !this.settings.filename_processing.convert_scandinavian_chars;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let mode = self.settings.filename_processing.effective_special_char_mode();
                            let b = Button::new("s-fn-special")
                                .xsmall()
                                .label(format!("Special Chars: {}", mode.label()));
                            let b = if mode != SpecialCharRemovalMode::Off {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let next = this
                                    .settings
                                    .filename_processing
                                    .effective_special_char_mode()
                                    .next();
                                this.settings.filename_processing.special_char_mode = next;
                                this.settings.filename_processing.remove_special_chars =
                                    next != SpecialCharRemovalMode::Off;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-fn-suffix")
                                .xsmall()
                                .label(if proc_suffix {
                                    "Preset Suffix: On"
                                } else {
                                    "Preset Suffix: Off"
                                });
                            let b = if proc_suffix { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing.include_preset_suffix =
                                    !this.settings.filename_processing.include_preset_suffix;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Counter Padding:"),
                        )
                        .children([1u8, 2, 3, 4, 5, 6].into_iter().map(|digits| {
                            let b = Button::new(SharedString::from(format!("s-fn-pad-{digits}")))
                                .xsmall()
                                .label(format!("{digits}d"));
                            let b = if proc_pad == digits {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.filename_processing.counter_padding = digits;
                                this.commit(cx);
                            }))
                        }))
                        .child(
                            Button::new("s-fn-cnt-dec")
                                .outline()
                                .xsmall()
                                .label("−1")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.filename_processing.next_counter =
                                        this.settings.filename_processing.next_counter.saturating_sub(1).max(1);
                                    this.commit(cx);
                                })),
                        )
                        .child(
                            Button::new("s-fn-cnt-inc")
                                .outline()
                                .xsmall()
                                .label("+1")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.filename_processing.next_counter =
                                        this.settings.filename_processing.next_counter.saturating_add(1);
                                    this.commit(cx);
                                })),
                        )
                        .child(
                            Button::new("s-fn-cnt-inc10")
                                .outline()
                                .xsmall()
                                .label("+10")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.filename_processing.next_counter =
                                        this.settings.filename_processing.next_counter.saturating_add(10);
                                    this.commit(cx);
                                })),
                        )
                        .child(
                            Button::new("s-fn-reset-counter")
                                .ghost()
                                .xsmall()
                                .label(format!("Reset Counter (next: {proc_next})"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.filename_processing.next_counter = 1;
                                    this.commit(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child("{date} Token Format:"))
                        .children(CommentDateFormat::ALL.iter().copied().map(|df| {
                            let b = Button::new(SharedString::from(format!("s-fndf-{df:?}")))
                                .xsmall()
                                .label(df.label());
                            let b = if fn_date_fmt == df { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.filename_date_format = df;
                                this.commit(cx);
                            }))
                        })),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(naming_card).into_any_element()
    }

    fn render_metadata_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let preserve = self.settings.preset_options.preserve_metadata;
        let keep_subs = self.settings.keep_subtitles;
        let post = &self.settings.post_conversion;
        let default_date_tag = self.settings.comment_settings.include_date_tag_by_default;

        let metadata_policy_card = self.section_box(
            "Metadata Preservation & Sidecars",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(muted).child("Source Metadata:"))
                                .child({
                                    let b = Button::new("s-meta-keep").xsmall().label("Preserve");
                                    let b = if preserve { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.preserve_metadata = true;
                                        this.commit(cx);
                                    }))
                                })
                                .child({
                                    let b = Button::new("s-meta-strip").xsmall().label("Strip");
                                    let b = if !preserve { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.preserve_metadata = false;
                                        this.commit(cx);
                                    }))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Source Subtitles & Fonts:"),
                                )
                                .child({
                                    let b = Button::new("s-keep-subs-on")
                                        .xsmall()
                                        .label("Preserve (MKV/MP4/MOV)");
                                    let b = if keep_subs { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.keep_subtitles = true;
                                        this.commit(cx);
                                    }))
                                })
                                .child({
                                    let b = Button::new("s-keep-subs-off").xsmall().label("Omit");
                                    let b = if !keep_subs { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.keep_subtitles = false;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = post.generate_metadata_sidecar;
                            let b = Button::new("s-post-sidecar")
                                .xsmall()
                                .label(if on {
                                    "Write Metadata Sidecar: On"
                                } else {
                                    "Write Metadata Sidecar: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.generate_metadata_sidecar =
                                    !this.settings.post_conversion.generate_metadata_sidecar;
                                this.commit(cx);
                            }))
                        })
                        .when(post.generate_metadata_sidecar, |el| {
                            let cur_fmt = post.sidecar_format;
                            el.children(
                                amc_core::MetadataSidecarFormat::ALL
                                    .iter()
                                    .copied()
                                    .enumerate()
                                    .map(|(i, fmt)| {
                                        let active = cur_fmt == fmt;
                                        let b = Button::new(("s-sidecar-fmt", i))
                                            .xsmall()
                                            .label(fmt.label());
                                        let b = if active { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.post_conversion.sidecar_format = fmt;
                                            this.commit(cx);
                                        }))
                                    }),
                            )
                        }),
                )
                .into_any_element(),
            cx,
        );

        let package_meta_card = self.section_box(
            "Cinema Package Metadata (DCP / IMF)",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child({
                    let dcp_kind = self.settings.package_metadata.dcp_content_kind.clone();
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .child(div().text_xs().text_color(muted).child("DCP Kind:"))
                        .children(PackageMetadataSettings::CONTENT_KINDS.iter().map(|&kind| {
                            let active = dcp_kind == kind;
                            let b = Button::new(SharedString::from(format!("s-dcp-kind-{kind}")))
                                .xsmall()
                                .label(kind);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.package_metadata.dcp_content_kind = kind.to_string();
                                this.commit(cx);
                            }))
                        }))
                })
                .child({
                    let imf_kind = self.settings.package_metadata.imf_content_kind.clone();
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .child(div().text_xs().text_color(muted).child("IMF Kind:"))
                        .children(PackageMetadataSettings::CONTENT_KINDS.iter().map(|&kind| {
                            let active = imf_kind == kind;
                            let b = Button::new(SharedString::from(format!("s-imf-kind-{kind}")))
                                .xsmall()
                                .label(kind);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.package_metadata.imf_content_kind = kind.to_string();
                                this.commit(cx);
                            }))
                        }))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .w(px(190.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("DCP/IMF Issuer:"))
                                .child(Input::new(&self.pkg_issuer_input).small()),
                        )
                        .child(
                            div()
                                .w(px(220.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Package Annotation:"))
                                .child(Input::new(&self.pkg_annotation_input).small()),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let comments_and_tc_card = self.section_box(
            "Comment Date Tags & Default Start Timecode",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let b = Button::new("s-comment-datetag")
                                .xsmall()
                                .label(if default_date_tag {
                                    "Date Tag on New Clips (Ctrl+D): On"
                                } else {
                                    "Date Tag on New Clips (Ctrl+D): Off"
                                });
                            let b = if default_date_tag {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.comment_settings.include_date_tag_by_default =
                                    !this.settings.comment_settings.include_date_tag_by_default;
                                this.commit(cx);
                            }))
                        })
                        .child(
                            div()
                                .w(px(165.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Date Prefix:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_date_prefix_input).small()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(120.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Sep:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_separator_input).small()),
                                ),
                        )
                        .children(
                            [(" | ", "|"), (" - ", "-"), (": ", ":"), (", ", ","), (" ", "␣")]
                                .into_iter()
                                .map(|(sep, lbl)| {
                                    let active = self.settings.comment_settings.separator == sep;
                                    let b = Button::new(SharedString::from(format!("s-csep-{lbl}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if active { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(move |this, _, window, cx| {
                                        this.settings.comment_settings.separator = sep.to_string();
                                        this.syncing_inputs = true;
                                        this.comment_separator_input.update(cx, |i, cx| {
                                            i.set_value(sep.to_string(), window, cx);
                                        });
                                        this.syncing_inputs = false;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(210.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Comment Prefix:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_prefix_input).small()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(210.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Comment Suffix:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_suffix_input).small()),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!(
                                    "Preview: {}",
                                    self.settings
                                        .comment_settings
                                        .format_comment(Some("Take 2"), true, "2026-12-07")
                                        .unwrap_or_else(|| "Take 2".into())
                                )),
                        ),
                )
                .child({
                    let active_df = self.settings.comment_settings.date_format;
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child("Date Format:"))
                        .children(CommentDateFormat::ALL.iter().copied().map(|df| {
                            let b = Button::new(SharedString::from(format!("s-cdf-{df:?}")))
                                .xsmall()
                                .label(df.label());
                            let b = if active_df == df { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.comment_settings.date_format = df;
                                this.commit(cx);
                            }))
                        }))
                })
                .child(design::divider_h())
                .child({
                    let active_tc = self.settings.default_timecode_mode;
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Default Start Timecode (New Files):"),
                                )
                                .children(TimecodeMode::ALL.iter().copied().map(|tm| {
                                    let b = Button::new(SharedString::from(format!("s-dtc-{tm:?}")))
                                        .xsmall()
                                        .label(tm.label());
                                    let b = if active_tc == tm { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.default_timecode_mode = tm;
                                        this.commit(cx);
                                    }))
                                })),
                        )
                        .when(active_tc == TimecodeMode::Manual, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Default Manual Timecode:"),
                                    )
                                    .child(
                                        div()
                                            .w(px(110.0))
                                            .child(Input::new(&self.default_tc_input).xsmall()),
                                    )
                                    .child(
                                        Button::new("s-mtc-apply")
                                            .xsmall()
                                            .outline()
                                            .label("Apply")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let val = this
                                                    .default_tc_input
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                if amc_core::validate_timecode(&val) {
                                                    this.settings.default_manual_timecode = val;
                                                    this.settings_notice = None;
                                                    this.commit(cx);
                                                } else {
                                                    this.settings_notice = Some(
                                                        "Invalid timecode format. Expected HH:MM:SS:FF or HH:MM:SS;FF."
                                                            .into(),
                                                    );
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .children(
                                        [(-250i64, "-10s"), (-25, "-1s"), (-1, "-1f"), (1, "+1f"), (25, "+1s"), (250, "+10s")]
                                            .into_iter()
                                            .map(|(delta, lbl)| {
                                                Button::new(SharedString::from(format!(
                                                    "s-mtc-{lbl}"
                                                )))
                                                .xsmall()
                                                .ghost()
                                                .label(lbl)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if let Some(next) = step_timecode(
                                                        &this.settings.default_manual_timecode,
                                                        delta,
                                                        25.0,
                                                    ) {
                                                        this.settings.default_manual_timecode =
                                                            next.clone();
                                                        this.default_tc_input.update(cx, |i, cx| {
                                                            i.set_value(next, window, cx)
                                                        });
                                                        this.commit(cx);
                                                    }
                                                }))
                                            }),
                                    )
                                    .child(
                                        Button::new("s-mtc-reset")
                                            .xsmall()
                                            .ghost()
                                            .label("01:00:00:00")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let tc = "01:00:00:00".to_string();
                                                this.settings.default_manual_timecode = tc.clone();
                                                this.default_tc_input.update(cx, |i, cx| {
                                                    i.set_value(tc, window, cx)
                                                });
                                                this.commit(cx);
                                            })),
                                    ),
                            )
                        })
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.settings_notice.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(rgba(0x16a34a22))
                        .border_1()
                        .border_color(rgba(0x22c55e55))
                        .text_xs()
                        .text_color(rgb(0x86efac))
                        .child(note),
                )
            })
            .child(metadata_policy_card)
            .child(comments_and_tc_card)
            .child(package_meta_card)
            .into_any_element()
    }

    fn render_analytics_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let post = &self.settings.post_conversion;
        let use_src = self.settings.analytics_comparison_use_source_res;
        let ssim2_max = self.settings.analytics_ssimulacra2_max_frames;
        let vmaf_m = self.settings.analytics_vmaf_model.clone();

        let analytics_card = self.section_box(
            "Quality Analytics (PSNR / XPSNR / SSIM / VMAF / SSIMULACRA2)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = post.auto_analytics_default;
                            let b = Button::new("s-post-auto-analytics")
                                .xsmall()
                                .label(if on {
                                    "Auto Quality Analytics (Default): On"
                                } else {
                                    "Auto Quality Analytics (Default): Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_analytics_default =
                                    !this.settings.post_conversion.auto_analytics_default;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = post.auto_analytics_export_report;
                            let b = Button::new("s-post-analytics-export")
                                .xsmall()
                                .label(if on {
                                    "Save Analytics Sidecar: On"
                                } else {
                                    "Save Analytics Sidecar: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_analytics_export_report =
                                    !this.settings.post_conversion.auto_analytics_export_report;
                                this.commit(cx);
                            }))
                        })
                        .when(post.auto_analytics_export_report, |row| {
                            let cur_fmt = post.auto_analytics_export_format;
                            row.children(
                                amc_core::AnalyticsAutoExportFormat::ALL
                                    .iter()
                                    .copied()
                                    .map(|fmt| {
                                        let b = Button::new(SharedString::from(format!(
                                            "s-post-anfmt-{fmt:?}"
                                        )))
                                        .xsmall()
                                        .label(fmt.label());
                                        let b = if cur_fmt == fmt {
                                            b.primary()
                                        } else {
                                            b.outline()
                                        };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings
                                                .post_conversion
                                                .auto_analytics_export_format = fmt;
                                            this.commit(cx);
                                        }))
                                    }),
                            )
                        }),
                )
                .child(self.pill_row(
                    "Follow-Up Metrics",
                    PostConversionSettings::ANALYTICS_METRIC_KEYS
                        .iter()
                        .enumerate()
                        .map(|(i, &(key, label))| {
                            let active = post.metric_enabled(key);
                            let b = Button::new(("s-post-metric", i))
                                .xsmall()
                                .label(label);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.post_conversion.toggle_metric(key);
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Comparison Resolution",
                    vec![
                        {
                            let b = Button::new("s-ana-res-enc").xsmall().label("Encoded");
                            let b = if !use_src { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.analytics_comparison_use_source_res = false;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let b = Button::new("s-ana-res-src").xsmall().label("Source");
                            let b = if use_src { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.analytics_comparison_use_source_res = true;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                .child(self.pill_row(
                    "SSIMULACRA2 Frames",
                    [15usize, 30, 60, 120, 240]
                        .into_iter()
                        .map(|n| {
                            let b = Button::new(SharedString::from(format!("s-ssim2-{n}")))
                                .xsmall()
                                .label(format!("{n}"));
                            let b = if ssim2_max == n { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.analytics_ssimulacra2_max_frames = n;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "VMAF Model",
                    [("default", "HD (1080p)"), ("4k", "4K UHD"), ("phone", "Phone")]
                        .into_iter()
                        .map(|(k, lbl)| {
                            let active = vmaf_m == k;
                            let b = Button::new(SharedString::from(format!("s-vmaf-{k}")))
                                .xsmall()
                                .label(lbl);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.analytics_vmaf_model = k.to_string();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!(
                            "FFmpeg libvmaf: {}  ·  ssimulacra2 CLI: {}",
                            if self.versions.ffmpeg_vmaf_ok { "available" } else { "not found" },
                            if self.binaries.ssimulacra2.is_some() { "available" } else { "not found" }
                        )),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(analytics_card).into_any_element()
    }

    fn render_audio_waveform_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;
        let (wf_w, wf_h) = opts.waveform_resolution.dimensions();
        let (box_w, box_h) = if wf_w > wf_h {
            (320.0f32, 180.0f32)
        } else if wf_h > wf_w {
            (108.0f32, 192.0f32)
        } else {
            (180.0f32, 180.0f32)
        };
        let is_native_wf = opts.waveform_style.is_native();

        let preview_card = self.section_box(
            "Live Audio Visualizer Preview",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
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
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(design::radius::XS)
                                        .bg(design::chip::BLUE.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::chip::BLUE.border)
                                        .text_xs()
                                        .text_color(design::chip::BLUE.fg)
                                        .child(format!(
                                            "{} · {wf_w}×{wf_h} · {} fps",
                                            opts.waveform_style.label(),
                                            opts.waveform_fps
                                        )),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(design::radius::XS)
                                        .bg(design::chip::NEUTRAL.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::chip::NEUTRAL.border)
                                        .text_xs()
                                        .text_color(muted)
                                        .child(if is_native_wf {
                                            "Native Rust Renderer"
                                        } else {
                                            "FFmpeg showwaves"
                                        }),
                                ),
                        )
                        .child({
                            let paused = self.waveform_preview_paused;
                            Button::new("aw-wf-preview-toggle")
                                .ghost()
                                .xsmall()
                                .label(if paused { "Resume" } else { "Pause" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.waveform_preview_paused = !this.waveform_preview_paused;
                                    cx.notify();
                                }))
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .py_2()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(box_w))
                                .h(px(box_h))
                                .rounded(design::radius::MD)
                                .overflow_hidden()
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .bg(rgb(0x0b0f17))
                                .when_some(self.waveform_preview_frame.clone(), |el, frame| {
                                    el.child(
                                        img(frame)
                                            .w_full()
                                            .h_full()
                                            .object_fit(ObjectFit::Contain),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if opts.waveform_transparent {
                            "Animated with simulated audio over studio checkerboard. Exports with real audio and ProRes 4444 alpha transparency."
                        } else {
                            "Animated with simulated audio. Exported videos follow the real audio frequency spectrum."
                        }),
                )
                .into_any_element(),
            cx,
        );

        let appearance_card = self.section_box(
            "Visualizer Style & Appearance",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(self.pill_row(
                    "Visualizer Style",
                    WaveformStyle::ALL
                        .iter()
                        .copied()
                        .map(|st| {
                            let b = Button::new(SharedString::from(format!("aw-wfs-{st:?}")))
                                .xsmall()
                                .label(st.label());
                            let b = if opts.waveform_style == st {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_style = st;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Foreground Color",
                    WaveformColor::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let b = Button::new(SharedString::from(format!("aw-wfc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let b = if opts.waveform_color == c {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_color = c;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Gradient Color",
                    std::iter::once(None)
                        .chain(WaveformColor::ALL.iter().copied().map(Some))
                        .map(|gc| {
                            let lbl = gc.map(|c| c.label()).unwrap_or("Solid");
                            let b = Button::new(SharedString::from(format!("aw-wfg-{gc:?}")))
                                .xsmall()
                                .label(lbl);
                            let b = if opts.waveform_gradient_color == gc {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_gradient_color = gc;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Background Theme",
                    [
                        ("Obsidian", None, None),
                        ("Midnight", Some("#0F172A"), Some("#1E293B")),
                        ("Deep Teal", Some("#042F2E"), Some("#0F172A")),
                        ("Studio Carbon", Some("#18181B"), Some("#27272A")),
                        ("Pure Black", Some("#000000"), None),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (lbl, bg_hex, grad_hex))| {
                        let active = opts.waveform_custom_bg_hex.as_deref() == bg_hex
                            && opts.waveform_custom_bg_gradient_hex.as_deref() == grad_hex;
                        let b = Button::new(("aw-wfbg-theme", i)).xsmall().label(lbl);
                        let b = if active { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.preset_options.waveform_custom_bg_hex =
                                bg_hex.map(str::to_string);
                            this.settings.preset_options.waveform_custom_bg_gradient_hex =
                                grad_hex.map(str::to_string);
                            this.render_waveform_preview_frame();
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Custom Hex Colors",
                    vec![
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child("FG"))
                            .child(div().w(px(92.0)).child(Input::new(&self.wf_fg_hex_input).xsmall()))
                            .child(div().text_xs().text_color(muted).child("BG"))
                            .child(div().w(px(92.0)).child(Input::new(&self.wf_bg_hex_input).xsmall()))
                            .child(div().text_xs().text_color(muted).child("Grad"))
                            .child(div().w(px(92.0)).child(Input::new(&self.wf_grad_hex_input).xsmall()))
                            .child(
                                Button::new("aw-wf-hex-apply")
                                    .outline()
                                    .xsmall()
                                    .label("Apply Hex")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let parse_opt = |s: &str| {
                                            let t = s.trim();
                                            if t.is_empty() {
                                                None
                                            } else if amc_core::parse_hex_rgb(t).is_some() {
                                                Some(t.to_string())
                                            } else {
                                                None
                                            }
                                        };
                                        let fg_raw =
                                            this.wf_fg_hex_input.read(cx).value().to_string();
                                        let bg_raw =
                                            this.wf_bg_hex_input.read(cx).value().to_string();
                                        let gr_raw =
                                            this.wf_grad_hex_input.read(cx).value().to_string();
                                        this.settings.preset_options.waveform_custom_fg_hex =
                                            parse_opt(&fg_raw);
                                        this.settings.preset_options.waveform_custom_bg_hex =
                                            parse_opt(&bg_raw);
                                        this.settings
                                            .preset_options
                                            .waveform_custom_bg_gradient_hex =
                                            parse_opt(&gr_raw);
                                        this.render_waveform_preview_frame();
                                        this.commit(cx);
                                    })),
                            )
                            .child(
                                Button::new("aw-wf-hex-clear")
                                    .ghost()
                                    .xsmall()
                                    .label("Clear")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.settings.preset_options.waveform_custom_fg_hex = None;
                                        this.settings.preset_options.waveform_custom_bg_hex = None;
                                        this.settings
                                            .preset_options
                                            .waveform_custom_bg_gradient_hex = None;
                                        this.wf_fg_hex_input.update(cx, |i, cx| {
                                            i.set_value(String::new(), window, cx)
                                        });
                                        this.wf_bg_hex_input.update(cx, |i, cx| {
                                            i.set_value(String::new(), window, cx)
                                        });
                                        this.wf_grad_hex_input.update(cx, |i, cx| {
                                            i.set_value(String::new(), window, cx)
                                        });
                                        this.render_waveform_preview_frame();
                                        this.commit(cx);
                                    })),
                            )
                            .into_any_element(),
                    ],
                    cx,
                ))
                .child(self.pill_row(
                    "Alpha Output",
                    [(false, "Dark MP4"), (true, "Transparent ProRes 4444")]
                        .into_iter()
                        .map(|(alpha, lbl)| {
                            let b = Button::new(SharedString::from(format!("aw-wfa-{alpha}")))
                                .xsmall()
                                .label(lbl);
                            let b = if opts.waveform_transparent == alpha {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_transparent = alpha;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let output_card = self.section_box(
            "Resolution, Motion & Behavior",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(self.pill_row(
                    "Resolution",
                    WaveformResolution::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let b = Button::new(SharedString::from(format!("aw-wfr-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let b = if opts.waveform_resolution == r {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_resolution = r;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Frame Rate",
                    [15u32, 24, 30, 60]
                        .into_iter()
                        .map(|fps| {
                            let b = Button::new(SharedString::from(format!("aw-wffps-{fps}")))
                                .xsmall()
                                .label(format!("{fps} fps"));
                            let b = if opts.waveform_fps == fps {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_fps = fps;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Opacity",
                    [0.25f32, 0.5, 0.75, 1.0]
                        .into_iter()
                        .map(|op| {
                            let pct = (op * 100.0).round() as u32;
                            let b = Button::new(SharedString::from(format!("aw-wfop-{pct}")))
                                .xsmall()
                                .label(format!("{pct}%"));
                            let b = if (opts.waveform_opacity - op).abs() < 0.05 {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_opacity = op;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Frequency Bands",
                    [16usize, 32, 64, 96, 128]
                        .into_iter()
                        .map(|bands| {
                            let b = Button::new(SharedString::from(format!("aw-wfb-{bands}")))
                                .xsmall()
                                .label(format!("{bands} bands"));
                            let b = if opts.waveform_bands == bands {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_bands = bands;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Trim Player Waveform",
                    [(false, "Linear Amplitude"), (true, "Logarithmic (dB)")]
                        .into_iter()
                        .map(|(log_sc, lbl)| {
                            let b = Button::new(SharedString::from(format!("aw-trim-log-{log_sc}")))
                                .xsmall()
                                .label(lbl);
                            let b = if self.settings.trim_waveform_log_scale == log_sc {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.trim_waveform_log_scale = log_sc;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .pt_1()
                        .child({
                            let norm = opts.waveform_normalize;
                            let b = Button::new("aw-wfnorm").xsmall().label(if norm {
                                "Normalize Audio: On"
                            } else {
                                "Normalize Audio: Off"
                            });
                            let b = if norm { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.waveform_normalize =
                                    !this.settings.preset_options.waveform_normalize;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let def_on = self.settings.default_waveform_video_enabled;
                            let b = Button::new("aw-wfdef").xsmall().label(if def_on {
                                "Auto-Enable on Audio-Only: On"
                            } else {
                                "Auto-Enable on Audio-Only: Off"
                            });
                            let b = if def_on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.default_waveform_video_enabled =
                                    !this.settings.default_waveform_video_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child(
                            Button::new("aw-wfreset")
                                .ghost()
                                .xsmall()
                                .label("Reset Waveform Defaults")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let d = amc_core::PresetOptions::default();
                                    this.settings.preset_options.waveform_style = d.waveform_style;
                                    this.settings.preset_options.waveform_color = d.waveform_color;
                                    this.settings.preset_options.waveform_gradient_color =
                                        d.waveform_gradient_color;
                                    this.settings.preset_options.waveform_custom_fg_hex = None;
                                    this.settings.preset_options.waveform_custom_fg_gradient_hex =
                                        None;
                                    this.settings.preset_options.waveform_custom_bg_hex = None;
                                    this.settings.preset_options.waveform_custom_bg_gradient_hex =
                                        None;
                                    this.settings.preset_options.waveform_resolution =
                                        d.waveform_resolution;
                                    this.settings.preset_options.waveform_transparent =
                                        d.waveform_transparent;
                                    this.settings.preset_options.waveform_opacity =
                                        d.waveform_opacity;
                                    this.settings.preset_options.waveform_fps = d.waveform_fps;
                                    this.settings.preset_options.waveform_bands = d.waveform_bands;
                                    this.settings.preset_options.waveform_normalize =
                                        d.waveform_normalize;
                                    this.syncing_inputs = true;
                                    this.wf_fg_hex_input.update(cx, |i, cx| {
                                        i.set_value(String::new(), window, cx)
                                    });
                                    this.wf_bg_hex_input.update(cx, |i, cx| {
                                        i.set_value(String::new(), window, cx)
                                    });
                                    this.wf_grad_hex_input.update(cx, |i, cx| {
                                        i.set_value(String::new(), window, cx)
                                    });
                                    this.syncing_inputs = false;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(fg)
                        .child("Tip: Drop any image onto an audio-only queue card to set a custom per-clip visualizer background."),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(preview_card)
            .child(appearance_card)
            .child(output_card)
            .into_any_element()
    }

    fn render_screenshots_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let shot = &self.settings.screenshot;
        let shot_8 = shot.eight_bit_format;
        let shot_10 = shot.ten_bit_format;
        let shot_hi = shot.high_bit_format;
        let shot_alpha = shot.alpha_handling;
        let screenshot_card = self.section_box(
            "Preview Still-Frame Screenshots",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("8-bit Source:"))
                        .children(ScreenshotFormat::ALL.iter().copied().enumerate().map(|(i, fmt)| {
                            let b = Button::new(("s-shot8", i)).xsmall().label(fmt.label());
                            let b = if shot_8 == fmt { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.eight_bit_format = fmt;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("10-bit Source:"))
                        .children(ScreenshotFormat::ALL.iter().copied().enumerate().map(|(i, fmt)| {
                            let b = Button::new(("s-shot10", i)).xsmall().label(fmt.label());
                            let b = if shot_10 == fmt { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.ten_bit_format = fmt;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("12-bit+ Source:"))
                        .children(ScreenshotFormat::ALL.iter().copied().enumerate().map(|(i, fmt)| {
                            let b = Button::new(("s-shothi", i)).xsmall().label(fmt.label());
                            let b = if shot_hi == fmt { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.high_bit_format = fmt;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("Alpha Channel:"))
                        .children(ScreenshotAlphaHandling::ALL.iter().copied().enumerate().map(|(i, mode)| {
                            let b = Button::new(("s-shotalpha", i)).xsmall().label(mode.label());
                            let b = if shot_alpha == mode { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.alpha_handling = mode;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .pt_1()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Screenshot Output Folder"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(
                                            self.settings
                                                .screenshot
                                                .output_dir
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_else(|| {
                                                    format!(
                                                        "Default ({})",
                                                        self.settings.output_dir.display()
                                                    )
                                                }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("s-shot-dir-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder(
                                                "Select Screenshot Folder",
                                                FolderTarget::Screenshot,
                                                cx,
                                            );
                                        })),
                                )
                                .when(self.settings.screenshot.output_dir.is_some(), |el| {
                                    el.child(
                                        Button::new("s-shot-dir-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Use Output Folder")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.screenshot.output_dir = None;
                                                this.commit(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(screenshot_card).into_any_element()
    }

    fn render_sync_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let sync_enabled = self.settings.settings_sync_enabled;
        let hist_sync_enabled = self.settings.encode_history_sync_enabled;
        let has_sync_folder = self.settings.settings_sync_folder.is_some();
        let sync_card = self.section_box(
            "Settings Folder Sync (Cloud / Shared Folder)",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().text_xs().text_color(muted).child("Sync Folder"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(
                                            self.settings
                                                .settings_sync_folder
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_else(|| "Not configured".into()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("s-sync-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose Folder…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder(
                                                "Select Settings Sync Folder",
                                                FolderTarget::SettingsSync,
                                                cx,
                                            );
                                        })),
                                )
                                .when(has_sync_folder, |el| {
                                    el.child(
                                        Button::new("s-sync-now")
                                            .primary()
                                            .xsmall()
                                            .label("Sync Now")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let Some(folder) =
                                                    this.settings.settings_sync_folder.clone()
                                                else {
                                                    return;
                                                };
                                                match this.settings.sync_with_folder(&folder) {
                                                    Ok(SettingsSyncOutcome::PushedToSync {
                                                        remote_path,
                                                    }) => {
                                                        this.settings_notice = Some(format!(
                                                            "Exported settings to {}",
                                                            remote_path.display()
                                                        ));
                                                        this.commit(cx);
                                                    }
                                                    Ok(SettingsSyncOutcome::PulledFromSync {
                                                        remote_path,
                                                        backup_path,
                                                    }) => {
                                                        this.pending_sync_inputs = true;
                                                        let bak_note = backup_path
                                                            .map(|b| {
                                                                format!(
                                                                    " (backup: {})",
                                                                    b.display()
                                                                )
                                                            })
                                                            .unwrap_or_default();
                                                        this.settings_notice = Some(format!(
                                                            "Imported newer settings from {}{}",
                                                            remote_path.display(),
                                                            bak_note
                                                        ));
                                                        this.commit_and_redetect(cx);
                                                    }
                                                    Err(err) => {
                                                        this.settings_notice =
                                                            Some(format!("Settings sync failed: {err}"));
                                                        cx.notify();
                                                    }
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("s-sync-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.settings_sync_folder = None;
                                                this.settings.settings_sync_enabled = false;
                                                this.commit(cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("s-sync-backups")
                                        .ghost()
                                        .xsmall()
                                        .label("Reveal Backups")
                                        .on_click(|_, _, _| {
                                            if let Some(backup_dir) = AppSettings::backups_dir() {
                                                let _ = std::fs::create_dir_all(&backup_dir);
                                                crate::reveal_path_on_disk(&backup_dir);
                                            }
                                        }),
                                ),
                        ),
                )
                .when_some(self.settings.settings_last_synced_utc, |el, ts| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Last synced: {}", format_utc_timestamp(ts))),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child({
                            let b = Button::new("s-sync-toggle").xsmall().label(if sync_enabled {
                                "Auto-Sync Enabled: On"
                            } else {
                                "Auto-Sync Enabled: Off"
                            });
                            let b = if sync_enabled { b.primary() } else { b.ghost() };
                            b.disabled(!has_sync_folder).on_click(cx.listener(|this, _, _, cx| {
                                this.settings.settings_sync_enabled =
                                    !this.settings.settings_sync_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("gen-hist-sync-toggle").xsmall().label(
                                if hist_sync_enabled {
                                    "Sync Encode History: On"
                                } else {
                                    "Sync Encode History: Off"
                                },
                            );
                            let b = if hist_sync_enabled {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.disabled(!has_sync_folder).on_click(cx.listener(|this, _, _, cx| {
                                this.settings.encode_history_sync_enabled =
                                    !this.settings.encode_history_sync_enabled;
                                this.refresh_synced_history_devices();
                                this.commit(cx);
                            }))
                        })
                        .when(has_sync_folder && hist_sync_enabled, |el| {
                            el.child(
                                Button::new("gen-hist-sync-now")
                                    .outline()
                                    .xsmall()
                                    .label("Sync History Now")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(folder) =
                                            this.settings.settings_sync_folder.clone()
                                        {
                                            let store = amc_core::EncodeHistoryStore::load();
                                            let (dev_id, host) =
                                                amc_core::local_history_device_identity();
                                            match store.sync_with_folder(&folder, &dev_id, &host) {
                                                Ok((_, devices)) => {
                                                    this.synced_history_devices = devices;
                                                    this.settings_notice = Some(format!(
                                                        "Synced encode history ({} device(s)).",
                                                        this.synced_history_devices.len()
                                                    ));
                                                }
                                                Err(err) => {
                                                    this.settings_notice = Some(format!(
                                                        "Encode history sync failed: {err}"
                                                    ));
                                                }
                                            }
                                            cx.notify();
                                        }
                                    })),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Syncs settings.json with a shared folder (iCloud/Dropbox/Syncthing) using newest modification time and automatic local backup."),
                        ),
                )
                // Synced Encode History Devices management (Swift `HistorySettingsView` parity)
                .when(hist_sync_enabled && !self.synced_history_devices.is_empty(), |el| {
                    let devices = self.synced_history_devices.clone();
                    el.child(
                        div()
                            .p_2()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(format!("Synced History Devices ({})", devices.len())),
                            )
                            .children(devices.into_iter().enumerate().map(|(didx, dev)| {
                                let dev_id = dev.device_id.clone();
                                let dev_name = dev.machine_name.clone();
                                let detail = format!(
                                    "{} encodes · updated {}",
                                    dev.entry_count,
                                    format_utc_timestamp(dev.updated_at_utc)
                                );
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(fg)
                                                    .child(if dev.is_local {
                                                        format!("{dev_name} (This Machine)")
                                                    } else {
                                                        dev_name.clone()
                                                    }),
                                            )
                                            .child(div().text_color(muted).child(detail)),
                                    )
                                    .when(!dev.is_local, |row| {
                                        row.child(
                                            Button::new(("s-hist-rm-dev", didx))
                                                .ghost()
                                                .xsmall()
                                                .label("Remove")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(folder) =
                                                        this.settings.settings_sync_folder.clone()
                                                        && let Ok(removed) =
                                                            amc_core::EncodeHistoryStore::remove_synced_device(
                                                                &folder, &dev_id,
                                                            )
                                                    {
                                                        this.settings_notice = Some(if removed {
                                                            format!(
                                                                "Removed synced device \"{dev_name}\" from sync folder."
                                                            )
                                                        } else {
                                                            format!(
                                                                "Device \"{dev_name}\" was already removed."
                                                            )
                                                        });
                                                        this.refresh_synced_history_devices();
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                    })
                            })),
                    )
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.settings_notice.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(rgba(0x16a34a22))
                        .border_1()
                        .border_color(rgba(0x22c55e55))
                        .text_xs()
                        .text_color(rgb(0x86efac))
                        .child(note),
                )
            })
            .child(sync_card)
            .into_any_element()
    }

    fn render_screen_capture_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        // Screen Capture Defaults Card (Swift ScreenCaptureSettingsView parity)
        let cap_preset = self.settings.capture.preset;
        let cap_fps = self.settings.capture.frame_rate;
        let cap_cs = self.settings.capture.color_space;
        let cap_ac = self.settings.capture.audio_codec;
        let cap_sys_audio = self.settings.capture.include_system_audio;
        let cap_mic = self.settings.capture.include_microphone;
        let cap_auto_stop = self.settings.capture.auto_stop_seconds;
        let cap_hide_cursor = self.settings.capture.hide_cursor;
        let cap_auto_enq = self.settings.capture.auto_enqueue;
        let capture_card = self.section_box(
            "Screen Capture Defaults",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Default Capture Preset",
                    CapturePreset::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let b = Button::new(SharedString::from(format!("s-cap-p-{p:?}")))
                                .xsmall()
                                .label(p.short_label());
                            let b = if cap_preset == p { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.preset = p;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Default Frame Rate",
                    CaptureFrameRate::ALL
                        .iter()
                        .copied()
                        .map(|fr| {
                            let b = Button::new(SharedString::from(format!("s-cap-fr-{fr:?}")))
                                .xsmall()
                                .label(fr.label());
                            let b = if cap_fps == fr { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.frame_rate = fr;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Color Space",
                    amc_core::CaptureColorSpace::ALL
                        .iter()
                        .copied()
                        .map(|cs| {
                            let b = Button::new(SharedString::from(format!("s-cap-cs-{cs:?}")))
                                .xsmall()
                                .label(cs.short_label());
                            let b = if cap_cs == cs { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.color_space = cs;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Audio Codec",
                    amc_core::CaptureAudioCodec::ALL
                        .iter()
                        .copied()
                        .map(|ac| {
                            let b = Button::new(SharedString::from(format!("s-cap-ac-{ac:?}")))
                                .xsmall()
                                .label(ac.label());
                            let b = if cap_ac == ac { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.audio_codec = ac;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Default Auto-Stop",
                    [
                        (None, "Unlimited"),
                        (Some(300u64), "5m"),
                        (Some(900), "15m"),
                        (Some(1800), "30m"),
                        (Some(3600), "60m"),
                    ]
                    .into_iter()
                    .map(|(secs, lbl)| {
                        let b = Button::new(SharedString::from(format!("s-cap-as-{lbl}")))
                            .xsmall()
                            .label(lbl);
                        let b = if cap_auto_stop == secs {
                            b.primary()
                        } else {
                            b.ghost()
                        };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.capture.auto_stop_seconds = secs;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .collect(),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let b = Button::new("s-cap-sys-aud").xsmall().label(if cap_sys_audio {
                                "System Audio: On"
                            } else {
                                "System Audio: Off"
                            });
                            let b = if cap_sys_audio { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.include_system_audio =
                                    !this.settings.capture.include_system_audio;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-cap-mic").xsmall().label(if cap_mic {
                                "Microphone: On"
                            } else {
                                "Microphone: Off"
                            });
                            let b = if cap_mic { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.include_microphone =
                                    !this.settings.capture.include_microphone;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-cap-cursor").xsmall().label(if cap_hide_cursor {
                                "Hide Cursor: On"
                            } else {
                                "Hide Cursor: Off"
                            });
                            let b = if cap_hide_cursor { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.hide_cursor =
                                    !this.settings.capture.hide_cursor;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-cap-enq").xsmall().label(if cap_auto_enq {
                                "Auto-Enqueue Captures: On"
                            } else {
                                "Auto-Enqueue Captures: Off"
                            });
                            let b = if cap_auto_enq { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.auto_enqueue =
                                    !this.settings.capture.auto_enqueue;
                                this.commit(cx);
                            }))
                        }),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(capture_card).into_any_element()
    }

    /// SwiftUI-faithful 2-column Master/Detail Presets tab (`SCR-20261210-qxsg`)
    /// with Quiet.md surface tones, `0.5px` hairlines, and directional plane shadow.
    fn render_presets_master_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let opts = &self.settings.preset_options;
        let selected = self.selected_preset;
        let default_preset = self.settings.default_preset;

        let builtin_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| p.custom_slot_index().is_none())
            .collect();
        let custom_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| p.custom_slot_index().is_some())
            .collect();

        // Compact SwiftUI-style form row: label on left, segmented controls on right
        let form_row = |label: &'static str, controls: Vec<AnyElement>| {
            div()
                .w_full()
                .py(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .w(px(164.0))
                        .flex_shrink_0()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .flex_wrap()
                        .gap_1()
                        .children(controls),
                )
        };

        // Helper for macOS-style sliding toggle row
        type SettingsToggleFn = Box<dyn Fn(&mut SettingsView, &mut Context<SettingsView>)>;
        let toggle_row = |id: &'static str,
                          title: &'static str,
                          subtitle: &'static str,
                          enabled: bool,
                          on_toggle: SettingsToggleFn,
                          cx: &mut Context<Self>| {
            div()
                .w_full()
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(title),
                        )
                        .child(div().text_xs().text_color(muted).child(subtitle)),
                )
                .child(
                    div()
                        .id(id)
                        .w(px(40.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .px(px(2.0))
                        .rounded(design::radius::PILL)
                        .bg(if enabled {
                            rgb(0x2563eb)
                        } else {
                            design::surface::PILL_NEUTRAL
                        })
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .when(enabled, |el| el.justify_end())
                        .when(!enabled, |el| el.justify_start())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_toggle(this, cx);
                        }))
                        .child(
                            div()
                                .w(px(17.0))
                                .h(px(17.0))
                                .rounded(design::radius::PILL)
                                .bg(rgb(0xffffff)),
                        ),
                )
        };

        let mut detail_rows: Vec<AnyElement> = Vec::new();

        match selected {
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 => {
                detail_rows.push(
                    form_row(
                        "Encoder",
                        HardwareAccel::all()
                            .iter()
                            .copied()
                            .map(|hw| {
                                let b = Button::new(SharedString::from(format!("pmd-hw-{hw:?}")))
                                    .xsmall()
                                    .label(hw.label());
                                let b = if opts.hardware_accel == hw {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.hardware_accel = hw;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Quality (CRF)",
                        CodecQualityLevel::ALL
                            .iter()
                            .copied()
                            .map(|q| {
                                let b = Button::new(SharedString::from(format!("pmd-q-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if opts.quality == q {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.quality = q;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Encoding Speed",
                        EncodingSpeed::ALL
                            .iter()
                            .copied()
                            .map(|sp| {
                                let b = Button::new(SharedString::from(format!("pmd-sp-{sp:?}")))
                                    .xsmall()
                                    .label(sp.label());
                                let b = if opts.speed == sp {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.speed = sp;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Container",
                        CodecContainer::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-c-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.container = c;
                                    // Opus is MKV-only; auto-reset to AAC when switching away from MKV (Swift parity)
                                    if c != CodecContainer::Mkv
                                        && this.settings.preset_options.audio_format
                                            == CodecAudioFormat::Opus
                                    {
                                        this.settings.preset_options.audio_format =
                                            CodecAudioFormat::Aac;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Resolution Limit",
                        CodecResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-r-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.resolution_limit == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.resolution_limit = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Codec",
                        CodecAudioFormat::ALL
                            .iter()
                            .copied()
                            .filter(|a| {
                                *a != CodecAudioFormat::Opus
                                    || opts.container == CodecContainer::Mkv
                            })
                            .map(|a| {
                                let b = Button::new(SharedString::from(format!("pmd-a-{a:?}")))
                                    .xsmall()
                                    .label(a.label());
                                let b = if opts.audio_format == a {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.audio_format = a;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Bitrate",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|br| {
                                let b = Button::new(SharedString::from(format!("pmd-br-{br:?}")))
                                    .xsmall()
                                    .label(br.label());
                                let b = if opts.audio_bitrate == br {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.audio_bitrate = br;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if selected == ExportPreset::Av1 {
                    detail_rows.push(
                        form_row(
                            "SVT-AV1 Tune",
                            Av1Tune::ALL
                                .iter()
                                .copied()
                                .map(|t| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1t-{t:?}")))
                                        .xsmall()
                                        .label(t.label());
                                    let b = if opts.av1_tune == t {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_tune = t;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        form_row(
                            "Film Grain Synthesis",
                            [0u8, 4, 8, 16, 24, 32]
                                .into_iter()
                                .map(|g| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1g-{g}")))
                                        .xsmall()
                                        .label(if g == 0 { "Off".into() } else { format!("{g}") });
                                    let b = if opts.av1_film_grain == g {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_film_grain = g;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        form_row(
                            "Film Grain Denoise",
                            [(false, "Off"), (true, "On (Denoise Before Synthesis)")]
                                .into_iter()
                                .map(|(fgd, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1fgd-{fgd}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.av1_film_grain_denoise == fgd {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_film_grain_denoise = fgd;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        form_row(
                            "Sharpness",
                            [-3i8, -1, 0, 1, 2, 4]
                                .into_iter()
                                .map(|sh| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1sh-{sh}")))
                                        .xsmall()
                                        .label(if sh == 0 {
                                            "0 (Default)".into()
                                        } else {
                                            format!("{sh:+}")
                                        });
                                    let b = if opts.av1_sharpness == sh {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_sharpness = sh;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        form_row(
                            "Variance Boost",
                            [(0u8, "Off"), (1, "Low (1)"), (2, "Med (2)"), (3, "High (3)"), (4, "Max (4)")]
                                .into_iter()
                                .map(|(vb, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1vb-{vb}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.av1_variance_boost == vb {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_variance_boost = vb;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    if opts.av1_variance_boost > 0 {
                        detail_rows.push(
                            form_row(
                                "Variance Boost Curve",
                                [0u8, 1, 2, 3, 4]
                                    .into_iter()
                                    .map(|vc| {
                                        let b = Button::new(SharedString::from(format!(
                                            "pmd-av1vc-{vc}"
                                        )))
                                        .xsmall()
                                        .label(format!("Curve {vc}"));
                                        let b = if opts.av1_variance_boost_curve == vc {
                                            b.primary()
                                        } else {
                                            b.outline()
                                        };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.preset_options.av1_variance_boost_curve = vc;
                                            this.commit(cx);
                                        }))
                                        .into_any_element()
                                    })
                                    .collect(),
                            )
                            .into_any_element(),
                        );
                    }
                    detail_rows.push(
                        form_row(
                            "Fast Decode",
                            [(false, "Off"), (true, "On (Lower Decode CPU)")]
                                .into_iter()
                                .map(|(fd, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1fd-{fd}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.av1_fast_decode == fd {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_fast_decode = fd;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
            }
            ExportPreset::Av2 => {
                detail_rows.push(
                    form_row(
                        "Container",
                        Av2Container::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-av2c-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.av2.container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Bit Depth",
                        Av2BitDepth::ALL
                            .iter()
                            .copied()
                            .map(|d| {
                                let b = Button::new(SharedString::from(format!("pmd-av2d-{d:?}")))
                                    .xsmall()
                                    .label(d.label());
                                let b = if opts.av2.bit_depth == d {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.bit_depth = d;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Rate Control",
                        Av2RateControl::ALL
                            .iter()
                            .copied()
                            .map(|rc| {
                                let b = Button::new(SharedString::from(format!("pmd-av2rc-{rc:?}")))
                                    .xsmall()
                                    .label(rc.label());
                                let b = if opts.av2.rate_control == rc {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.rate_control = rc;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Codec",
                        Av2AudioCodec::ALL
                            .iter()
                            .copied()
                            .map(|ac| {
                                let b = Button::new(SharedString::from(format!("pmd-av2a-{ac:?}")))
                                    .xsmall()
                                    .label(ac.label());
                                let b = if opts.av2.audio_codec == ac {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.audio_codec = ac;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                // Extended AV2 settings (QP/Bitrate, Speed, Resolution, Audio Bitrate, Parallel Chunks, Threads)
                if opts.av2.rate_control == Av2RateControl::ConstantQuality {
                    let qp = opts.av2.quality_qp;
                    detail_rows.push(
                        form_row(
                            "Quality (QP)",
                            vec![
                                Button::new("pmd-av2-qp-m10")
                                    .outline()
                                    .xsmall()
                                    .label("-10")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            this.settings.preset_options.av2.quality_qp.saturating_sub(10);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-m5")
                                    .outline()
                                    .xsmall()
                                    .label("-5")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            this.settings.preset_options.av2.quality_qp.saturating_sub(5);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-m1")
                                    .outline()
                                    .xsmall()
                                    .label("-1")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            this.settings.preset_options.av2.quality_qp.saturating_sub(1);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                div()
                                    .px_2()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("QP {qp}"))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-p1")
                                    .outline()
                                    .xsmall()
                                    .label("+1")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            (this.settings.preset_options.av2.quality_qp + 1).min(255);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-p5")
                                    .outline()
                                    .xsmall()
                                    .label("+5")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            (this.settings.preset_options.av2.quality_qp + 5).min(255);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-p10")
                                    .outline()
                                    .xsmall()
                                    .label("+10")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            (this.settings.preset_options.av2.quality_qp + 10).min(255);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                            ],
                        )
                        .into_any_element(),
                    );
                } else {
                    let kbps = opts.av2.target_bitrate_kbps;
                    detail_rows.push(
                        form_row(
                            "Target Bitrate",
                            [1500u32, 3000, 5000, 8000, 12000]
                                .into_iter()
                                .map(|br| {
                                    let b = Button::new(SharedString::from(format!(
                                        "pmd-av2-br-{br}"
                                    )))
                                    .xsmall()
                                    .label(format!("{}k", br));
                                    let b = if kbps == br { b.primary() } else { b.outline() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av2.target_bitrate_kbps = br;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                detail_rows.push(
                    form_row(
                        "Encoding Speed",
                        (0u32..=9)
                            .map(|sp| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-sp-{sp}")))
                                    .xsmall()
                                    .label(format!("{sp}"));
                                let b = if opts.av2.speed == sp {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.speed = sp;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let av2_cache_bytes = amc_media::Av2RecoveryStore::cache_size_bytes(
                    &amc_media::Av2RecoveryStore::default_root(),
                );
                detail_rows.push(
                    form_row(
                        "Recovery Cache",
                        vec![
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(amc_core::format_bytes(av2_cache_bytes))
                                .into_any_element(),
                            Button::new("pmd-av2-purge-cache")
                                .outline()
                                .xsmall()
                                .disabled(av2_cache_bytes == 0)
                                .label("Purge Cache")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let root = amc_media::Av2RecoveryStore::default_root();
                                    match amc_media::Av2RecoveryStore::purge_cache(&root) {
                                        Ok(freed) => {
                                            this.settings_notice = Some(format!(
                                                "Purged AV2 recovery cache ({} freed).",
                                                amc_core::format_bytes(freed)
                                            ));
                                        }
                                        Err(e) => {
                                            this.settings_notice = Some(format!(
                                                "Failed to purge AV2 recovery cache: {e}"
                                            ));
                                        }
                                    }
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Resolution Limit",
                        CodecResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|rl| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-rl-{rl:?}")))
                                    .xsmall()
                                    .label(rl.label());
                                let b = if opts.av2.resolution_limit == rl {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.resolution_limit = rl;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Bitrate",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|ab| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-ab-{ab:?}")))
                                    .xsmall()
                                    .label(ab.label());
                                let b = if opts.av2.audio_bitrate == ab {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.audio_bitrate = ab;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Parallel Chunks",
                        [(0u32, "Auto"), (1, "1 (Single)"), (2, "2"), (4, "4"), (8, "8")]
                            .into_iter()
                            .map(|(n, lbl)| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-pc-{n}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if opts.av2.parallel_chunks == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.parallel_chunks = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Threads / Worker",
                        [(0u32, "Auto"), (2, "2"), (4, "4"), (8, "8")]
                            .into_iter()
                            .map(|(n, lbl)| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-th-{n}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if opts.av2.threads == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.threads = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Tile Columns (log2)",
                        (0u32..=6)
                            .map(|n| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-tc-{n}")))
                                    .xsmall()
                                    .label(format!("{n}"));
                                let b = if opts.av2.tile_columns == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.tile_columns = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Tile Rows (log2)",
                        (0u32..=6)
                            .map(|n| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-tr-{n}")))
                                    .xsmall()
                                    .label(format!("{n}"));
                                let b = if opts.av2.tile_rows == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.tile_rows = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Vp9 => {
                detail_rows.push(
                    form_row(
                        "Container",
                        Vp9Container::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9c-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.vp9_container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.vp9_container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Bit Depth",
                        Vp9BitDepth::ALL
                            .iter()
                            .copied()
                            .map(|d| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9d-{d:?}")))
                                    .xsmall()
                                    .label(d.label());
                                let b = if opts.vp9_bit_depth == d {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.vp9_bit_depth = d;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Encoding Speed",
                        Vp9Speed::ALL
                            .iter()
                            .copied()
                            .map(|s| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9s-{s:?}")))
                                    .xsmall()
                                    .label(s.label());
                                let b = if opts.vp9_speed == s {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.vp9_speed = s;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Quality (CRF)",
                        CodecQualityLevel::ALL
                            .iter()
                            .copied()
                            .map(|q| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9q-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if opts.quality == q {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.quality = q;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Resolution Limit",
                        CodecResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9r-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.resolution_limit == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.resolution_limit = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Bitrate",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|ab| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9ab-{ab:?}")))
                                    .xsmall()
                                    .label(ab.label());
                                let b = if opts.audio_bitrate == ab {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.audio_bitrate = ab;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::ProRes => {
                detail_rows.push(
                    form_row(
                        "ProRes Profile",
                        ProResProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-pr-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.prores_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.prores_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::DnxHr => {
                detail_rows.push(
                    form_row(
                        "DNxHR Profile",
                        DnxHrProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-dnx-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.dnxhr_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dnxhr_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Container",
                        DnxHrContainer::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-dnxc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.dnxhr_container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dnxhr_container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::CineForm => {
                detail_rows.push(
                    form_row(
                        "CineForm Profile",
                        CineFormProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-cfp-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.cineform_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.cineform_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Quality",
                        CineFormQuality::ALL
                            .iter()
                            .copied()
                            .map(|q| {
                                let b = Button::new(SharedString::from(format!("pmd-cfq-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if opts.cineform_quality == q {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.cineform_quality = q;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::TvHevc => {
                detail_rows.push(
                    form_row(
                        "Resolution Limit",
                        TvResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-tvr-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.tv_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Framerate Mode",
                        TvFramerateMode::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-tvf-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.tv_framerate == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_framerate = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::TvAvcIntra => {
                detail_rows.push(
                    form_row(
                        "Resolution",
                        TvResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-r-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.tv_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Custom Hex Colors",
                        vec![
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .child(div().text_xs().text_color(muted).child("FG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_fg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("BG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_bg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("Grad"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_grad_hex_input).xsmall()))
                                .child(
                                    Button::new("pmd-wf-hex-apply")
                                        .outline()
                                        .xsmall()
                                        .label("Apply Hex")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let parse_opt = |s: &str| {
                                                let t = s.trim();
                                                if t.is_empty() {
                                                    None
                                                } else if amc_core::parse_hex_rgb(t).is_some() {
                                                    Some(t.to_string())
                                                } else {
                                                    None
                                                }
                                            };
                                            let fg_raw = this.wf_fg_hex_input.read(cx).value().to_string();
                                            let bg_raw = this.wf_bg_hex_input.read(cx).value().to_string();
                                            let gr_raw = this.wf_grad_hex_input.read(cx).value().to_string();
                                            this.settings.preset_options.waveform_custom_fg_hex =
                                                parse_opt(&fg_raw);
                                            this.settings.preset_options.waveform_custom_bg_hex =
                                                parse_opt(&bg_raw);
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex =
                                                parse_opt(&gr_raw);
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .child(
                                    Button::new("pmd-wf-hex-clear")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.settings.preset_options.waveform_custom_fg_hex = None;
                                            this.settings.preset_options.waveform_custom_bg_hex = None;
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex = None;
                                            this.wf_fg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_bg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_grad_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Frame Rate",
                        TvFramerateMode::ALL
                            .iter()
                            .copied()
                            .map(|fr| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-f-{fr:?}")))
                                    .xsmall()
                                    .label(fr.label());
                                let b = if opts.tv_framerate == fr {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_framerate = fr;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "AVC-Intra Class",
                        AvcIntraClass::ALL
                            .iter()
                            .copied()
                            .map(|cls| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-c-{cls:?}")))
                                    .xsmall()
                                    .label(cls.label());
                                let b = if opts.avc_intra_class == cls {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.avc_intra_class = cls;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Channels",
                        AvcIntraAudioChannels::ALL
                            .iter()
                            .copied()
                            .map(|ch| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-a-{ch:?}")))
                                    .xsmall()
                                    .label(ch.label());
                                let b = if opts.avc_intra_audio_channels == ch {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.avc_intra_audio_channels = ch;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let mca_def = &self.settings.avc_intra_mca_defaults;
                detail_rows.push(
                    form_row(
                        "Default MCA Labels",
                        vec![
                            {
                                let cur = mca_def.ch1;
                                let b = Button::new("pmd-mca-1ch").xsmall().label(if cur.is_some() {
                                    "1ch: Mono"
                                } else {
                                    "1ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch1 =
                                        if this.settings.avc_intra_mca_defaults.ch1.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Mono)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch2;
                                let lbl = match cur {
                                    Some(amc_core::McaStandardSoundfield::Stereo) => "2ch: Stereo",
                                    Some(amc_core::McaStandardSoundfield::DualMono) => "2ch: Dual Mono",
                                    Some(amc_core::McaStandardSoundfield::LtRt) => "2ch: Lt-Rt",
                                    _ => "2ch: Auto",
                                };
                                let b = Button::new("pmd-mca-2ch").xsmall().label(lbl);
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    use amc_core::McaStandardSoundfield as Sf;
                                    this.settings.avc_intra_mca_defaults.ch2 = match this
                                        .settings
                                        .avc_intra_mca_defaults
                                        .ch2
                                    {
                                        None => Some(Sf::Stereo),
                                        Some(Sf::Stereo) => Some(Sf::DualMono),
                                        Some(Sf::DualMono) => Some(Sf::LtRt),
                                        _ => None,
                                    };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch6;
                                let b = Button::new("pmd-mca-6ch").xsmall().label(if cur.is_some() {
                                    "6ch: 5.1"
                                } else {
                                    "6ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch6 =
                                        if this.settings.avc_intra_mca_defaults.ch6.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround51)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch8;
                                let b = Button::new("pmd-mca-8ch").xsmall().label(if cur.is_some() {
                                    "8ch: 7.1"
                                } else {
                                    "8ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch8 =
                                        if this.settings.avc_intra_mca_defaults.ch8.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround71)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "MXF Wrapper",
                        MxfWrapperMode::ALL
                            .iter()
                            .copied()
                            .map(|w| {
                                let b = Button::new(SharedString::from(format!("pmd-mxf-{w:?}")))
                                    .xsmall()
                                    .label(w.label());
                                let b = if opts.mxf_wrapper == w {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.mxf_wrapper = w;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::XdcamHd422 => {
                detail_rows.push(
                    form_row(
                        "Broadcast Format",
                        XdcamFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-xdf-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.xdcam_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.xdcam_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Audio Channels",
                        XdcamAudioChannels::ALL
                            .iter()
                            .copied()
                            .map(|ch| {
                                let b = Button::new(SharedString::from(format!("pmd-xdc-{ch:?}")))
                                    .xsmall()
                                    .label(ch.label());
                                let b = if opts.xdcam_audio_channels == ch {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.xdcam_audio_channels = ch;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let mca_def = &self.settings.avc_intra_mca_defaults;
                detail_rows.push(
                    form_row(
                        "Default MCA Labels",
                        vec![
                            {
                                let cur = mca_def.ch1;
                                let b = Button::new("pmd-mca-1ch").xsmall().label(if cur.is_some() {
                                    "1ch: Mono"
                                } else {
                                    "1ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch1 =
                                        if this.settings.avc_intra_mca_defaults.ch1.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Mono)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch2;
                                let lbl = match cur {
                                    Some(amc_core::McaStandardSoundfield::Stereo) => "2ch: Stereo",
                                    Some(amc_core::McaStandardSoundfield::DualMono) => "2ch: Dual Mono",
                                    Some(amc_core::McaStandardSoundfield::LtRt) => "2ch: Lt-Rt",
                                    _ => "2ch: Auto",
                                };
                                let b = Button::new("pmd-mca-2ch").xsmall().label(lbl);
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    use amc_core::McaStandardSoundfield as Sf;
                                    this.settings.avc_intra_mca_defaults.ch2 = match this
                                        .settings
                                        .avc_intra_mca_defaults
                                        .ch2
                                    {
                                        None => Some(Sf::Stereo),
                                        Some(Sf::Stereo) => Some(Sf::DualMono),
                                        Some(Sf::DualMono) => Some(Sf::LtRt),
                                        _ => None,
                                    };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch6;
                                let b = Button::new("pmd-mca-6ch").xsmall().label(if cur.is_some() {
                                    "6ch: 5.1"
                                } else {
                                    "6ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch6 =
                                        if this.settings.avc_intra_mca_defaults.ch6.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround51)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch8;
                                let b = Button::new("pmd-mca-8ch").xsmall().label(if cur.is_some() {
                                    "8ch: 7.1"
                                } else {
                                    "8ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch8 =
                                        if this.settings.avc_intra_mca_defaults.ch8.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround71)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "MXF Wrapper",
                        MxfWrapperMode::ALL
                            .iter()
                            .copied()
                            .map(|w| {
                                let b = Button::new(SharedString::from(format!("pmd-xmxf-{w:?}")))
                                    .xsmall()
                                    .label(w.label());
                                let b = if opts.mxf_wrapper == w {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.mxf_wrapper = w;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Proxy => {
                detail_rows.push(
                    form_row(
                        "Proxy Codec",
                        ProxyCodec::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-pxc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.proxy_codec == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.proxy_codec = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Resolution Limit",
                        ProxyResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-pxr-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.proxy_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.proxy_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::StreamCopy => {
                detail_rows.push(
                    form_row(
                        "Target Container",
                        StreamCopyContainer::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-sc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.stream_copy_container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.stream_copy_container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::AudioOnly => {
                detail_rows.push(
                    form_row(
                        "Audio Format",
                        AudioOnlyFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-ao-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.audio_only_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.audio_only_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if opts.audio_only_format == AudioOnlyFormat::Wav {
                    detail_rows.push(
                        form_row(
                            "WAV Bit Depth",
                            WavBitDepth::ALL
                                .iter()
                                .copied()
                                .map(|bd| {
                                    let b = Button::new(SharedString::from(format!("pmd-wbd-{bd:?}")))
                                        .xsmall()
                                        .label(bd.label());
                                    let b = if opts.audio_only_wav_bit_depth == bd {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.audio_only_wav_bit_depth = bd;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
            }
            ExportPreset::AnimatedStill => {
                detail_rows.push(
                    form_row(
                        "Animated Format",
                        AnimatedStillFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-as-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.animated_still_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.animated_still_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Custom Hex Colors",
                        vec![
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .child(div().text_xs().text_color(muted).child("FG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_fg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("BG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_bg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("Grad"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_grad_hex_input).xsmall()))
                                .child(
                                    Button::new("pmd-wf-hex-apply")
                                        .outline()
                                        .xsmall()
                                        .label("Apply Hex")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let parse_opt = |s: &str| {
                                                let t = s.trim();
                                                if t.is_empty() {
                                                    None
                                                } else if amc_core::parse_hex_rgb(t).is_some() {
                                                    Some(t.to_string())
                                                } else {
                                                    None
                                                }
                                            };
                                            let fg_raw = this.wf_fg_hex_input.read(cx).value().to_string();
                                            let bg_raw = this.wf_bg_hex_input.read(cx).value().to_string();
                                            let gr_raw = this.wf_grad_hex_input.read(cx).value().to_string();
                                            this.settings.preset_options.waveform_custom_fg_hex =
                                                parse_opt(&fg_raw);
                                            this.settings.preset_options.waveform_custom_bg_hex =
                                                parse_opt(&bg_raw);
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex =
                                                parse_opt(&gr_raw);
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .child(
                                    Button::new("pmd-wf-hex-clear")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.settings.preset_options.waveform_custom_fg_hex = None;
                                            this.settings.preset_options.waveform_custom_bg_hex = None;
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex = None;
                                            this.wf_fg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_bg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_grad_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Frame Rate",
                        [8u32, 12, 15, 24, 30]
                            .into_iter()
                            .map(|fps| {
                                let b = Button::new(SharedString::from(format!("pmd-asfps-{fps}")))
                                    .xsmall()
                                    .label(format!("{fps} fps"));
                                let b = if opts.animated_still.fps == fps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.animated_still.fps = fps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Max Dimension",
                        [(0u32, "Source"), (480, "480px"), (720, "720px"), (1080, "1080px")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (dim, lbl))| {
                                let b = Button::new(("pmd-asdim", i)).xsmall().label(lbl);
                                let b = if opts.animated_still.max_dimension == dim {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.animated_still.max_dimension = dim;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let as_lossless = opts.animated_still.lossless;
                let as_q = opts.animated_still.quality;
                let as_loop = opts.animated_still.loop_count == 0;
                detail_rows.push(
                    form_row(
                        "Quality & Loop",
                        vec![
                            {
                                let b = Button::new("pmd-as-ll").xsmall().label(if as_lossless {
                                    "Lossless: On"
                                } else {
                                    "Lossless: Off"
                                });
                                let b = if as_lossless { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.animated_still.lossless =
                                        !this.settings.preset_options.animated_still.lossless;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            Button::new("pmd-as-q")
                                .outline()
                                .xsmall()
                                .disabled(as_lossless)
                                .label(format!("Quality: {as_q}"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.animated_still.quality =
                                        match this.settings.preset_options.animated_still.quality {
                                            0..=59 => 60,
                                            60..=74 => 75,
                                            75..=89 => 90,
                                            _ => 50,
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element(),
                            {
                                let b = Button::new("pmd-as-loop").xsmall().label(if as_loop {
                                    "Loop: Forever"
                                } else {
                                    "Loop: Once"
                                });
                                let b = if as_loop { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.animated_still.loop_count =
                                        if this.settings.preset_options.animated_still.loop_count
                                            == 0
                                        {
                                            1
                                        } else {
                                            0
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                        ],
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::WaveformVideo => {
                // Live animated WaveformStylePreview (Swift `WaveformSettingsView` parity)
                let (wf_w, wf_h) = opts.waveform_resolution.dimensions();
                let (box_w, box_h) = if wf_w > wf_h {
                    (288.0f32, 162.0f32)
                } else if wf_h > wf_w {
                    (96.0f32, 170.0f32)
                } else {
                    (162.0f32, 162.0f32)
                };
                detail_rows.push(
                    div()
                        .w_full()
                        .p_3()
                        .rounded(design::radius::MD)
                        .bg(design::surface::WELL)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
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
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child("Live Waveform Preview"),
                                        )
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .text_xs()
                                                .text_color(design::chip::BLUE.fg)
                                                .child(format!("{wf_w}×{wf_h} · {} fps", opts.waveform_fps)),
                                        ),
                                )
                                .child({
                                    let paused = self.waveform_preview_paused;
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Button::new("pmd-wf-open-tab")
                                                .ghost()
                                                .xsmall()
                                                .label("Audio Waveform Tab →")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.tab = SettingsTab::AudioWaveform;
                                                    this.render_waveform_preview_frame();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("pmd-wf-preview-toggle")
                                                .ghost()
                                                .xsmall()
                                                .label(if paused { "Resume" } else { "Pause" })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.waveform_preview_paused =
                                                        !this.waveform_preview_paused;
                                                    cx.notify();
                                                })),
                                        )
                                }),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .py_1()
                                .child(
                                    div()
                                        .w(px(box_w))
                                        .h(px(box_h))
                                        .rounded(design::radius::SM)
                                        .overflow_hidden()
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::DEFAULT)
                                        .bg(rgb(0x0b0f17))
                                        .when_some(
                                            self.waveform_preview_frame.clone(),
                                            |el, frame| {
                                                el.child(
                                                    img(frame)
                                                        .w_full()
                                                        .h_full()
                                                        .object_fit(ObjectFit::Contain),
                                                )
                                            },
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(if opts.waveform_transparent {
                                    "Animated with simulated audio over checkerboard. Exports with real audio and ProRes 4444 alpha transparency."
                                } else {
                                    "Animated with simulated audio. Exported videos follow the real audio frequency spectrum."
                                }),
                        )
                        .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Waveform Style",
                        WaveformStyle::ALL
                            .iter()
                            .copied()
                            .map(|st| {
                                let b = Button::new(SharedString::from(format!("pmd-wfs-{st:?}")))
                                    .xsmall()
                                    .label(st.label());
                                let b = if opts.waveform_style == st {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_style = st;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Color",
                        WaveformColor::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-wfc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.waveform_color == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_color = c;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Resolution",
                        WaveformResolution::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-wfr-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.waveform_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_resolution = r;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Gradient",
                        std::iter::once(None)
                            .chain(WaveformColor::ALL.iter().copied().map(Some))
                            .map(|gc| {
                                let lbl = gc.map(|c| c.label()).unwrap_or("Solid");
                                let b = Button::new(SharedString::from(format!("pmd-wfg-{gc:?}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if opts.waveform_gradient_color == gc {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_gradient_color = gc;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Alpha Output",
                        [(false, "Dark MP4"), (true, "Transparent ProRes 4444")]
                            .into_iter()
                            .map(|(alpha, lbl)| {
                                let b = Button::new(SharedString::from(format!("pmd-wfa-{alpha}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if opts.waveform_transparent == alpha {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_transparent = alpha;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Background Theme",
                        [
                            ("Obsidian", None, None),
                            ("Midnight", Some("#0F172A"), Some("#1E293B")),
                            ("Deep Teal", Some("#042F2E"), Some("#0F172A")),
                            ("Studio Carbon", Some("#18181B"), Some("#27272A")),
                            ("Pure Black", Some("#000000"), None),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (lbl, bg_hex, grad_hex))| {
                            let active = opts.waveform_custom_bg_hex.as_deref() == bg_hex
                                && opts.waveform_custom_bg_gradient_hex.as_deref() == grad_hex;
                            let b = Button::new(("pmd-wfbg-theme", i)).xsmall().label(lbl);
                            let b = if active { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_custom_bg_hex =
                                    bg_hex.map(str::to_string);
                                this.settings.preset_options.waveform_custom_bg_gradient_hex =
                                    grad_hex.map(str::to_string);
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Custom Hex Colors",
                        vec![
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .child(div().text_xs().text_color(muted).child("FG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_fg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("BG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_bg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("Grad"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_grad_hex_input).xsmall()))
                                .child(
                                    Button::new("pmd-wf-hex-apply")
                                        .outline()
                                        .xsmall()
                                        .label("Apply Hex")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let parse_opt = |s: &str| {
                                                let t = s.trim();
                                                if t.is_empty() {
                                                    None
                                                } else if amc_core::parse_hex_rgb(t).is_some() {
                                                    Some(t.to_string())
                                                } else {
                                                    None
                                                }
                                            };
                                            let fg_raw = this.wf_fg_hex_input.read(cx).value().to_string();
                                            let bg_raw = this.wf_bg_hex_input.read(cx).value().to_string();
                                            let gr_raw = this.wf_grad_hex_input.read(cx).value().to_string();
                                            this.settings.preset_options.waveform_custom_fg_hex =
                                                parse_opt(&fg_raw);
                                            this.settings.preset_options.waveform_custom_bg_hex =
                                                parse_opt(&bg_raw);
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex =
                                                parse_opt(&gr_raw);
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .child(
                                    Button::new("pmd-wf-hex-clear")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.settings.preset_options.waveform_custom_fg_hex = None;
                                            this.settings.preset_options.waveform_custom_bg_hex = None;
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex = None;
                                            this.wf_fg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_bg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_grad_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Frame Rate",
                        [15u32, 24, 30, 60]
                            .into_iter()
                            .map(|fps| {
                                let b = Button::new(SharedString::from(format!("pmd-wffps-{fps}")))
                                    .xsmall()
                                    .label(format!("{fps} fps"));
                                let b = if opts.waveform_fps == fps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_fps = fps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Opacity & Bands",
                        [0.25f32, 0.5, 0.75, 1.0]
                            .into_iter()
                            .map(|op| {
                                let pct = (op * 100.0).round() as u32;
                                let b = Button::new(SharedString::from(format!("pmd-wfop-{pct}")))
                                    .xsmall()
                                    .label(format!("{pct}%"));
                                let b = if (opts.waveform_opacity - op).abs() < 0.05 {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_opacity = op;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain([16usize, 32, 64, 96, 128].into_iter().map(|bands| {
                                let b = Button::new(SharedString::from(format!("pmd-wfb-{bands}")))
                                    .xsmall()
                                    .label(format!("{bands}b"));
                                let b = if opts.waveform_bands == bands {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_bands = bands;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            }))
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Waveform Behavior",
                        vec![
                            {
                                let norm = opts.waveform_normalize;
                                let b = Button::new("pmd-wfnorm").xsmall().label(if norm {
                                    "Normalize Audio: On"
                                } else {
                                    "Normalize Audio: Off"
                                });
                                let b = if norm { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.waveform_normalize =
                                        !this.settings.preset_options.waveform_normalize;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let def_on = self.settings.default_waveform_video_enabled;
                                let b = Button::new("pmd-wfdef").xsmall().label(if def_on {
                                    "Auto-Enable on Audio-Only: On"
                                } else {
                                    "Auto-Enable on Audio-Only: Off"
                                });
                                let b = if def_on { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.default_waveform_video_enabled =
                                        !this.settings.default_waveform_video_enabled;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            Button::new("pmd-wfreset")
                                .ghost()
                                .xsmall()
                                .label("Reset Defaults")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let d = amc_core::PresetOptions::default();
                                    this.settings.preset_options.waveform_style = d.waveform_style;
                                    this.settings.preset_options.waveform_color = d.waveform_color;
                                    this.settings.preset_options.waveform_gradient_color =
                                        d.waveform_gradient_color;
                                    this.settings.preset_options.waveform_custom_fg_hex = None;
                                    this.settings.preset_options.waveform_custom_fg_gradient_hex =
                                        None;
                                    this.settings.preset_options.waveform_custom_bg_hex = None;
                                    this.settings.preset_options.waveform_custom_bg_gradient_hex =
                                        None;
                                    this.settings.preset_options.waveform_resolution =
                                        d.waveform_resolution;
                                    this.settings.preset_options.waveform_transparent =
                                        d.waveform_transparent;
                                    this.settings.preset_options.waveform_opacity =
                                        d.waveform_opacity;
                                    this.settings.preset_options.waveform_fps = d.waveform_fps;
                                    this.settings.preset_options.waveform_bands = d.waveform_bands;
                                    this.settings.preset_options.waveform_normalize =
                                        d.waveform_normalize;
                                    this.commit(cx);
                                }))
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::ImageSequence => {
                detail_rows.push(
                    form_row(
                        "Image Format",
                        ImageSequenceFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-is-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.image_sequence_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.image_sequence_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if opts.image_sequence_format == ImageSequenceFormat::Jpeg {
                    detail_rows.push(
                        form_row(
                            "JPEG Quality (q:v)",
                            [(2u8, "Best (2)"), (4, "High (4)"), (8, "Medium (8)"), (15, "Small (15)")]
                                .into_iter()
                                .map(|(q, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-isq-{q}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.image_sequence_jpeg_quality == q {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.image_sequence_jpeg_quality = q;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                detail_rows.push(
                    form_row(
                        "Frame Number Padding",
                        [3u8, 4, 5, 6, 8]
                            .into_iter()
                            .map(|pad| {
                                let b = Button::new(SharedString::from(format!("pmd-isp-{pad}")))
                                    .xsmall()
                                    .label(format!("{pad} digits"));
                                let b = if opts.image_sequence_padding == pad {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.image_sequence_padding = pad;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Dcp => {
                detail_rows.push(
                    form_row(
                        "DCP Container",
                        DcpResolution::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-dcp-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.dcp_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Custom Hex Colors",
                        vec![
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .child(div().text_xs().text_color(muted).child("FG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_fg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("BG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_bg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("Grad"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_grad_hex_input).xsmall()))
                                .child(
                                    Button::new("pmd-wf-hex-apply")
                                        .outline()
                                        .xsmall()
                                        .label("Apply Hex")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let parse_opt = |s: &str| {
                                                let t = s.trim();
                                                if t.is_empty() {
                                                    None
                                                } else if amc_core::parse_hex_rgb(t).is_some() {
                                                    Some(t.to_string())
                                                } else {
                                                    None
                                                }
                                            };
                                            let fg_raw = this.wf_fg_hex_input.read(cx).value().to_string();
                                            let bg_raw = this.wf_bg_hex_input.read(cx).value().to_string();
                                            let gr_raw = this.wf_grad_hex_input.read(cx).value().to_string();
                                            this.settings.preset_options.waveform_custom_fg_hex =
                                                parse_opt(&fg_raw);
                                            this.settings.preset_options.waveform_custom_bg_hex =
                                                parse_opt(&bg_raw);
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex =
                                                parse_opt(&gr_raw);
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .child(
                                    Button::new("pmd-wf-hex-clear")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.settings.preset_options.waveform_custom_fg_hex = None;
                                            this.settings.preset_options.waveform_custom_bg_hex = None;
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex = None;
                                            this.wf_fg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_bg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_grad_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Frame Rate",
                        [24u32, 25, 30, 48]
                            .into_iter()
                            .map(|fps| {
                                let b =
                                    Button::new(SharedString::from(format!("pmd-dcpfps-{fps}")))
                                        .xsmall()
                                        .label(format!("{fps} fps"));
                                let b = if opts.dcp_fps == fps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_fps = fps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Max Bitrate",
                        [100u32, 150, 200, 250]
                            .into_iter()
                            .map(|mbps| {
                                let b =
                                    Button::new(SharedString::from(format!("pmd-dcpbr-{mbps}")))
                                        .xsmall()
                                        .label(format!("{mbps} Mbps"));
                                let b = if opts.dcp_max_bitrate_mbps == mbps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_max_bitrate_mbps = mbps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Intermediate Files",
                        vec![{
                            let keep = opts.dcp_keep_intermediate_files;
                            let b = Button::new("pmd-dcp-keep-inter").xsmall().label(if keep {
                                "Keep Intermediate WAV/Essence: On"
                            } else {
                                "Keep Intermediate WAV/Essence: Off"
                            });
                            let b = if keep { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.dcp_keep_intermediate_files =
                                    !this.settings.preset_options.dcp_keep_intermediate_files;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Imf => {
                detail_rows.push(
                    form_row(
                        "IMF Profile",
                        ImfProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-imf-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.imf_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.imf_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    form_row(
                        "Intermediate Files",
                        vec![{
                            let keep = opts.imf_keep_intermediate_files;
                            let b = Button::new("pmd-imf-keep-inter").xsmall().label(if keep {
                                "Keep Intermediate WAV/Essence: On"
                            } else {
                                "Keep Intermediate WAV/Essence: Off"
                            });
                            let b = if keep { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.imf_keep_intermediate_files =
                                    !this.settings.preset_options.imf_keep_intermediate_files;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::VideoLoop | ExportPreset::VideoLoopWithSound => {
                detail_rows.push(
                    form_row(
                        "Default Loop Audio",
                        vec![{
                            let mute_def = self.settings.videoloop_mute_by_default;
                            let b = Button::new("pmd-vl-mute").xsmall().label(if mute_def {
                                "Mute Audio by Default: On"
                            } else {
                                "Mute Audio by Default: Off"
                            });
                            let b = if mute_def { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.videoloop_mute_by_default =
                                    !this.settings.videoloop_mute_by_default;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
            }
            _ => {
                detail_rows.push(
                    div()
                        .p_3()
                        .rounded(design::radius::MD)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .text_xs()
                        .text_color(muted)
                        .child("This preset uses fixed broadcast/web-tuned encoding parameters. Shared subtitle and loudness options below still apply.")
                        .into_any_element(),
                );
            }
        }

        // Per-preset metadata preservation override (Swift `PresetSettingsView` parity).
        let meta_override = opts
            .preserve_metadata_overrides
            .get(selected.settings_key())
            .copied();
        let global_meta_lbl = if opts.preserve_metadata {
            "Default (Preserve)"
        } else {
            "Default (Strip)"
        };
        detail_rows.push(
            form_row(
                "Original Metadata",
                [
                    (None, global_meta_lbl),
                    (Some(true), "Preserve"),
                    (Some(false), "Strip"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (val, lbl))| {
                    let active = meta_override == val;
                    let b = Button::new(SharedString::from(format!(
                        "pmd-meta-{}-{i}",
                        selected.settings_key()
                    )))
                    .xsmall()
                    .label(lbl);
                    let b = if active { b.primary() } else { b.outline() };
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        let key = selected.settings_key().to_string();
                        match val {
                            Some(v) => {
                                this.settings
                                    .preset_options
                                    .preserve_metadata_overrides
                                    .insert(key, v);
                            }
                            None => {
                                this.settings
                                    .preset_options
                                    .preserve_metadata_overrides
                                    .remove(&key);
                            }
                        }
                        this.commit(cx);
                    }))
                    .into_any_element()
                })
                .collect(),
            )
            .into_any_element(),
        );

        if selected.custom_slot_index().is_some() {
            detail_rows.push(self.render_custom_slots_tab(cx));
        }

        let suffix = selected.file_suffix(opts);
        let ext = selected.output_extension(opts, None);
        let badge_text = if suffix.is_empty() {
            format!(".{ext}")
        } else {
            format!("{suffix}  .{ext}")
        };
        let is_default = selected == default_preset;
        let loud_enabled = opts.loudness.is_enabled();
        let loud_target = opts.loudness.target;
        let loud_two_pass = opts.loudness.two_pass;
        let keep_subs = self.settings.keep_subtitles;

        div()
            .size_full()
            .flex()
            // Left Master Column: Built-in Presets List (matching SCR-20261210-qxsg)
            .child(
                div()
                    .id("presets-master-list")
                    .w(px(240.0))
                    .flex_shrink_0()
                    .h_full()
                    .p_2p5()
                    .bg(design::surface::PANEL)
                    .border_r(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::plane_right())
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("Built-in Presets"),
                    )
                    .children(builtin_presets.into_iter().map(|preset| {
                        let active = preset == selected;
                        let is_def = preset == default_preset;
                        let name = preset.resolved_display_name(opts);
                        let p_ext = format!(".{}", preset.output_extension(opts, None));
                        div()
                            .id(SharedString::from(format!("pm-row-{preset:?}")))
                            .w_full()
                            .px_2p5()
                            .py_1p5()
                            .rounded(design::radius::MD)
                            .bg(if active {
                                rgb(0x2563eb)
                            } else {
                                rgba(0x00000000)
                            })
                            .when(!active, |el| {
                                el.hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_preset = preset;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                Hsla::from(rgb(0xffffff))
                                            } else {
                                                fg
                                            })
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if active {
                                                Hsla::from(rgb(0xdbeafe))
                                            } else {
                                                muted
                                            })
                                            .child(p_ext),
                                    ),
                            )
                            .when(is_def, |el| {
                                el.child(
                                    div()
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .flex_shrink_0()
                                        .rounded(design::radius::PILL)
                                        .bg(rgb(0x22c55e))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(AmcIcon::Check, 10.0, rgb(0xffffff))),
                                )
                            })
                    }))
                    .child(div().my_1().child(design::divider_h()))
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("Custom Presets"),
                    )
                    .children(custom_presets.into_iter().map(|preset| {
                        let active = preset == selected;
                        let is_def = preset == default_preset;
                        let name = preset.resolved_display_name(opts);
                        let p_ext = format!(".{}", preset.output_extension(opts, None));
                        let slot_idx = preset.custom_slot_index().unwrap_or(0);
                        div()
                            .id(SharedString::from(format!("pm-crow-{preset:?}")))
                            .w_full()
                            .px_2p5()
                            .py_1p5()
                            .rounded(design::radius::MD)
                            .bg(if active {
                                rgb(0x2563eb)
                            } else {
                                rgba(0x00000000)
                            })
                            .when(!active, |el| {
                                el.hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.selected_preset = preset;
                                this.load_slot_into_inputs(slot_idx, window, cx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                Hsla::from(rgb(0xffffff))
                                            } else {
                                                fg
                                            })
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if active {
                                                Hsla::from(rgb(0xdbeafe))
                                            } else {
                                                muted
                                            })
                                            .child(p_ext),
                                    ),
                            )
                            .when(is_def, |el| {
                                el.child(
                                    div()
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .flex_shrink_0()
                                        .rounded(design::radius::PILL)
                                        .bg(rgb(0x22c55e))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(AmcIcon::Check, 10.0, rgb(0xffffff))),
                                )
                            })
                    })),
            )
            // Right Detail Column: Selected Preset Configuration (matching SCR-20261210-qxsg)
            .child(
                div()
                    .id("presets-detail-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_6()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Detail Header: Title + Set as Default + Suffix/Ext Pill + Description
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child(selected.resolved_display_name(opts)),
                                    )
                                    .child(if is_default {
                                        div()
                                            .px_2p5()
                                            .py(px(3.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::chip::GREEN.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::chip::GREEN.border)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(design::chip::GREEN.fg)
                                            .child("✓ Default Preset")
                                            .into_any_element()
                                    } else {
                                        Button::new("pmd-set-default")
                                            .ghost()
                                            .xsmall()
                                            .label("Set as Default")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.default_preset = selected;
                                                this.commit(cx);
                                            }))
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::SM)
                                            .bg(design::chip::BLUE.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::chip::BLUE.border)
                                            .font_family(mono.clone())
                                            .text_xs()
                                            .text_color(design::chip::BLUE.fg)
                                            .child(badge_text),
                                    ),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(selected.description()),
                            ),
                    )
                    .child(design::divider_h())
                    // Preset-Specific Controls
                    .child(div().w_full().flex().flex_col().gap_2().children(detail_rows))
                    .child(design::divider_h())
                    // Shared Toggles: Preset Visibility + Keep Subtitles + Loudness Normalization
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(toggle_row(
                                "pmd-show-in-picker",
                                "Show in Preset Picker",
                                "Display this preset in the main toolbar preset dropdown menu",
                                self.settings.is_preset_visible(selected),
                                Box::new(move |this, cx| {
                                    this.settings.toggle_preset_visibility(selected);
                                    this.commit(cx);
                                }),
                                cx,
                            ))
                            .child(toggle_row(
                                "pmd-keep-subs",
                                "Keep Subtitles",
                                "Copy subtitle streams from the source file into the output",
                                keep_subs,
                                Box::new(|this, cx| {
                                    this.settings.keep_subtitles = !this.settings.keep_subtitles;
                                    this.commit(cx);
                                }),
                                cx,
                            ))
                            .child(toggle_row(
                                "pmd-loudness-toggle",
                                "Loudness Normalization",
                                "Measure each audio track, then normalize it to the target (two-pass loudnorm). Applies to all re-encoding presets.",
                                loud_enabled,
                                Box::new(|this, cx| {
                                    if this.settings.preset_options.loudness.is_enabled() {
                                        this.settings.preset_options.loudness.target =
                                            LoudnessTarget::Off;
                                    } else {
                                        let two_pass =
                                            this.settings.preset_options.loudness.two_pass;
                                        let mut cfg =
                                            LoudnessConfig::for_target(LoudnessTarget::EbuR128);
                                        cfg.two_pass = two_pass;
                                        this.settings.preset_options.loudness = cfg;
                                    }
                                    this.commit(cx);
                                }),
                                cx,
                            ))
                            .when(loud_enabled, |el| {
                                el.child(
                                    div()
                                        .mt_1()
                                        .p_3()
                                        .rounded(design::radius::MD)
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(form_row(
                                            "Target Standard",
                                            LoudnessTarget::ALL
                                                .iter()
                                                .copied()
                                                .filter(|t| *t != LoudnessTarget::Off)
                                                .map(|t| {
                                                    let b = Button::new(SharedString::from(
                                                        format!("pmd-lt-{t:?}"),
                                                    ))
                                                    .xsmall()
                                                    .label(t.label());
                                                    let b = if loud_target == t {
                                                        b.primary()
                                                    } else {
                                                        b.outline()
                                                    };
                                                    b.on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            let two_pass = this
                                                                .settings
                                                                .preset_options
                                                                .loudness
                                                                .two_pass;
                                                            let mut cfg =
                                                                if t == LoudnessTarget::Custom {
                                                                    let mut c = this
                                                                        .settings
                                                                        .preset_options
                                                                        .loudness
                                                                        .clone();
                                                                    c.target =
                                                                        LoudnessTarget::Custom;
                                                                    c
                                                                } else {
                                                                    LoudnessConfig::for_target(t)
                                                                };
                                                            cfg.two_pass = two_pass;
                                                            this.settings.preset_options.loudness =
                                                                cfg;
                                                            this.sync_inputs_from_settings(
                                                                window, cx,
                                                            );
                                                            this.commit(cx);
                                                        },
                                                    ))
                                                    .into_any_element()
                                                })
                                                .collect(),
                                        ))
                                        .child(form_row(
                                            "Pass Mode",
                                            vec![
                                                {
                                                    let b = Button::new("pmd-l2p-on")
                                                        .xsmall()
                                                        .label("2-Pass Linear");
                                                    let b = if loud_two_pass {
                                                        b.primary()
                                                    } else {
                                                        b.outline()
                                                    };
                                                    b.on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings
                                                            .preset_options
                                                            .loudness
                                                            .two_pass = true;
                                                        this.commit(cx);
                                                    }))
                                                    .into_any_element()
                                                },
                                                {
                                                    let b = Button::new("pmd-l2p-off")
                                                        .xsmall()
                                                        .label("Single-Pass");
                                                    let b = if !loud_two_pass {
                                                        b.primary()
                                                    } else {
                                                        b.outline()
                                                    };
                                                    b.on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings
                                                            .preset_options
                                                            .loudness
                                                            .two_pass = false;
                                                        this.commit(cx);
                                                    }))
                                                    .into_any_element()
                                                },
                                            ],
                                        ))
                                        .when(loud_target == LoudnessTarget::Custom, |el| {
                                            el.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_3()
                                                    .pt_1()
                                                    .child(
                                                        div()
                                                            .w(px(110.0))
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child("Integrated LUFS"),
                                                            )
                                                            .child(
                                                                Input::new(&self.loud_lufs_input)
                                                                    .xsmall(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(110.0))
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child("LRA (LU)"),
                                                            )
                                                            .child(
                                                                Input::new(&self.loud_lra_input)
                                                                    .xsmall(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(110.0))
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child("True Peak dBTP"),
                                                            )
                                                            .child(
                                                                Input::new(&self.loud_tp_input)
                                                                    .xsmall(),
                                                            ),
                                                    ),
                                            )
                                        }),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_custom_slots_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let slot_presets = [
            ExportPreset::Custom1,
            ExportPreset::Custom2,
            ExportPreset::Custom3,
            ExportPreset::Custom4,
            ExportPreset::Custom5,
            ExportPreset::Custom6,
            ExportPreset::Custom7,
            ExportPreset::Custom8,
            ExportPreset::Custom9,
            ExportPreset::Custom10,
        ];

        self.section_box(
            "Custom FFmpeg Preset Slots (1–10)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .children(slot_presets.iter().enumerate().map(|(idx, p)| {
                            let label = p.resolved_display_name(&self.settings.preset_options);
                            let btn = Button::new(SharedString::from(format!("slot-tab-{idx}")))
                                .xsmall()
                                .label(label);
                            let btn = if self.active_slot == idx {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(move |this, _, window, cx| {
                                this.load_slot_into_inputs(idx, window, cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Display Name"))
                                .child(Input::new(&self.custom_name_input).small()),
                        )
                        .child(
                            div()
                                .w(px(140.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("File Suffix"))
                                .child(Input::new(&self.custom_suffix_input).small()),
                        )
                        .child(
                            div()
                                .w(px(100.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Extension"))
                                .child(Input::new(&self.custom_ext_input).small()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("FFmpeg Output Arguments (inserted after `-i <input>`)"),
                        )
                        .child(Input::new(&self.custom_args_input).small()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child({
                            let active = self
                                .settings
                                .preset_options
                                .custom_slots
                                .get(self.active_slot)
                                .map(|s| s.active)
                                .unwrap_or(true);
                            let b = Button::new("cs-slot-active").xsmall().label(if active {
                                "Slot Enabled: Yes"
                            } else {
                                "Slot Enabled: Hidden"
                            });
                            let b = if active { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_slots();
                                let idx = this.active_slot;
                                if let Some(slot) = this.settings.preset_options.custom_slots.get_mut(idx) {
                                    slot.active = !slot.active;
                                }
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let apply_crop = self
                                .settings
                                .preset_options
                                .custom_slots
                                .get(self.active_slot)
                                .map(|s| s.apply_crop)
                                .unwrap_or(true);
                            let b = Button::new("cs-slot-crop").xsmall().label(if apply_crop {
                                "Apply Crop Filter: On"
                            } else {
                                "Apply Crop Filter: Off"
                            });
                            let b = if apply_crop { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_slots();
                                let idx = this.active_slot;
                                if let Some(slot) = this.settings.preset_options.custom_slots.get_mut(idx) {
                                    slot.apply_crop = !slot.apply_crop;
                                }
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let apply_audio = self
                                .settings
                                .preset_options
                                .custom_slots
                                .get(self.active_slot)
                                .map(|s| s.apply_audio_routing)
                                .unwrap_or(true);
                            let b = Button::new("cs-slot-audio").xsmall().label(if apply_audio {
                                "Apply Audio Routing: On"
                            } else {
                                "Apply Audio Routing: Off"
                            });
                            let b = if apply_audio { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_slots();
                                let idx = this.active_slot;
                                if let Some(slot) = this.settings.preset_options.custom_slots.get_mut(idx) {
                                    slot.apply_audio_routing = !slot.apply_audio_routing;
                                }
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Changes save automatically to settings.toml and appear under the Custom preset category."),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("export-custom-slot")
                                        .outline()
                                        .xsmall()
                                        .label("Export Slot…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ensure_slots();
                                            let idx = this.active_slot;
                                            let Some(slot) = this.settings.preset_options.custom_slots.get(idx).cloned() else {
                                                return;
                                            };
                                            let default_name = format!(
                                                "{}.amcslot.json",
                                                slot.name.trim().replace(' ', "_").to_ascii_lowercase()
                                            );
                                            cx.spawn(async move |this, cx| {
                                                let picked = cx
                                                    .background_executor()
                                                    .spawn(async move {
                                                        rfd::FileDialog::new()
                                                            .set_title("Export Custom Preset Slot")
                                                            .set_file_name(&default_name)
                                                            .add_filter("AMC Custom Slot", &["json"])
                                                            .save_file()
                                                    })
                                                    .await;
                                                if let Some(dest) = picked
                                                    && let Ok(json) = serde_json::to_string_pretty(&slot)
                                                {
                                                    let dest_bg = dest.clone();
                                                    let res = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            std::fs::write(&dest_bg, json)
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |v, cx| {
                                                        v.settings_notice = Some(match res {
                                                            Ok(()) => format!("Exported custom slot to {}", dest.display()),
                                                            Err(e) => format!("Export failed: {e}"),
                                                        });
                                                        cx.notify();
                                                    });
                                                }
                                            })
                                            .detach();
                                        })),
                                )
                                .child(
                                    Button::new("import-custom-slot")
                                        .outline()
                                        .xsmall()
                                        .label("Import Slot…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let idx = this.active_slot;
                                            cx.spawn_in(window, async move |this, cx| {
                                                let picked = cx
                                                    .background_executor()
                                                    .spawn(async move {
                                                        let src = rfd::FileDialog::new()
                                                            .set_title("Import Custom Preset Slot")
                                                            .add_filter("AMC Custom Slot", &["json"])
                                                            .pick_file()?;
                                                        let parsed = std::fs::read_to_string(&src)
                                                            .ok()
                                                            .and_then(|s| {
                                                                serde_json::from_str::<CustomPresetSlot>(&s).ok()
                                                            });
                                                        Some((src, parsed))
                                                    })
                                                    .await;
                                                if let Some((src, parsed)) = picked {
                                                    let _ = this.update_in(cx, |v, window, cx| {
                                                        match parsed {
                                                            Some(slot) => {
                                                                v.ensure_slots();
                                                                v.settings.preset_options.custom_slots[idx] = slot;
                                                                v.commit(cx);
                                                                v.load_slot_into_inputs(idx, window, cx);
                                                                v.settings_notice = Some(format!(
                                                                    "Imported custom slot {} from {}",
                                                                    idx + 1,
                                                                    src.display()
                                                                ));
                                                            }
                                                            None => {
                                                                v.settings_notice = Some(
                                                                    "Invalid custom slot JSON file.".into(),
                                                                );
                                                            }
                                                        }
                                                        cx.notify();
                                                    });
                                                }
                                            })
                                            .detach();
                                        })),
                                )
                                .child(
                                    Button::new("reset-custom-slot")
                                        .ghost()
                                        .xsmall()
                                        .label("Reset Slot to Default")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let idx = this.active_slot;
                                            let defaults = CustomPresetSlot::defaults();
                                            if let Some(def) = defaults.get(idx).cloned() {
                                                this.ensure_slots();
                                                this.settings.preset_options.custom_slots[idx] = def;
                                                this.commit(cx);
                                                this.load_slot_into_inputs(idx, window, cx);
                                            }
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
            cx,
        )
    }

    fn handle_shortcut_record_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        if self.recording_command.is_none() {
            if self.show_builtin_shortcuts && event.keystroke.key == "escape" {
                self.show_builtin_shortcuts = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            // Ctrl/Cmd+1..8 quick-jump across Settings sidebar tabs (Swift SettingsView parity).
            if primary
                && !event.keystroke.modifiers.alt
                && !event.keystroke.modifiers.shift
                && let Ok(digit) = event.keystroke.key.as_str().parse::<usize>()
                && (1..=SettingsTab::ALL.len()).contains(&digit)
            {
                let next_tab = SettingsTab::ALL[digit - 1];
                self.tab = next_tab;
                self.sync_embedded_history_tab(cx);
                if next_tab == SettingsTab::AudioWaveform {
                    self.render_waveform_preview_frame();
                }
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        let Some(cmd) = self.recording_command else {
            return;
        };
        let key = event.keystroke.key.as_str();
        // Ignore bare modifier presses
        if matches!(
            key,
            "control" | "shift" | "alt" | "platform" | "meta" | "super" | "command"
        ) {
            return;
        }
        cx.stop_propagation();
        if key == "escape" && !event.keystroke.modifiers.control && !event.keystroke.modifiers.platform {
            self.recording_command = None;
            self.shortcut_notice = Some("Shortcut recording cancelled.".into());
            cx.notify();
            return;
        }

        let slot = self.recording_slot;
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let binding = KeyBinding::new(
            key,
            primary,
            event.keystroke.modifiers.alt,
            event.keystroke.modifiers.shift,
        );
        self.apply_shortcut_assignment(cmd, slot, binding, cx);
    }

    fn apply_shortcut_assignment(
        &mut self,
        cmd: ShortcutCommand,
        slot: ShortcutSlot,
        binding: KeyBinding,
        cx: &mut Context<Self>,
    ) {
        if let Some(conflict) = self.settings.shortcuts.find_conflict(cmd, &binding) {
            self.shortcut_notice = Some(format!(
                "{} is already bound to '{}' in {}. Click Reassign to swap, or press another key.",
                binding.display_label(),
                conflict.label(),
                cmd.scope().label()
            ));
            self.shortcut_conflict = Some((cmd, slot, conflict, binding));
            // Keep recording active on conflict so the user can immediately press another key
            // as instructed by the banner (or click Reassign / press Escape).
            self.recording_command = Some(cmd);
            cx.notify();
            return;
        }

        let display = binding.display_label();
        self.settings.shortcuts.set_binding_slot(cmd, slot, binding);
        self.shortcut_conflict = None;
        self.recording_command = None;
        let slot_tag = match slot {
            ShortcutSlot::Primary => "",
            ShortcutSlot::Secondary => " (secondary)",
        };
        self.shortcut_notice = Some(format!("Bound '{}'{slot_tag} to {display}.", cmd.label()));
        self.commit(cx);
    }

    fn export_amckeys_dialog(&mut self, cx: &mut Context<Self>) {
        let json = match self
            .settings
            .shortcuts
            .export_amckeys_json("Aagedal Media Converter Shortcuts")
        {
            Ok(j) => j,
            Err(e) => {
                self.shortcut_notice = Some(format!("Export failed: {e}"));
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Export Shortcuts Preset (.amckeys)")
                        .set_file_name("shortcuts.amckeys")
                        .add_filter("AMC Shortcuts", &["amckeys", "json"])
                        .save_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path_bg, json) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.shortcut_notice = Some(match res {
                        Ok(()) => format!("Exported shortcuts to {}", path.display()),
                        Err(e) => format!("Failed to write .amckeys: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn import_amckeys_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let path = rfd::FileDialog::new()
                        .set_title("Import Shortcuts Preset (.amckeys)")
                        .add_filter("AMC Shortcuts", &["amckeys", "json"])
                        .pick_file()?;
                    let res = std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|raw| {
                            ShortcutMap::import_amckeys_json(&raw).map_err(|e| e.to_string())
                        });
                    Some(res)
                })
                .await;
            if let Some(res) = picked {
                let _ = this.update(cx, |view, cx| match res {
                    Ok((name, map)) => {
                        view.settings.shortcuts = map;
                        view.shortcut_notice = Some(format!("Imported shortcut preset '{name}'."));
                        view.commit(cx);
                    }
                    Err(e) => {
                        view.shortcut_notice = Some(format!("Import failed: {e}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn export_settings_snapshot_dialog(&mut self, cx: &mut Context<Self>) {
        let json = match self.settings.export_snapshot_json() {
            Ok(j) => j,
            Err(e) => {
                self.settings_notice = Some(format!("Export failed: {e}"));
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Export Settings Backup")
                        .set_file_name("aagedal-settings-backup.json")
                        .add_filter("Settings Backup", &["json", "toml"])
                        .save_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path_bg, json) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.settings_notice = Some(match res {
                        Ok(()) => format!("Exported settings backup to {}", path.display()),
                        Err(e) => format!("Failed to write settings backup: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn import_settings_snapshot_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Import Settings Backup")
                        .add_filter("Settings Backup", &["json", "toml"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        std::fs::read_to_string(&path_bg)
                            .map_err(|e| e.to_string())
                            .and_then(|raw| AppSettings::import_snapshot(&raw))
                    })
                    .await;
                let _ = this.update(cx, |view, cx| match res {
                    Ok(mut restored) => {
                        // Protect machine-local binary paths, AI model paths, local folders, and
                        // platform hardware acceleration so imported backups cannot hijack executed binaries.
                        restored.preserve_machine_local_overrides_from(&view.settings);
                        view.settings = restored;
                        view.pending_sync_inputs = true;
                        view.settings_notice = Some(format!(
                            "Imported settings backup from {} (local binary/folder overrides preserved).",
                            path.display()
                        ));
                        view.commit_and_redetect(cx);
                    }
                    Err(e) => {
                        view.settings_notice = Some(format!("Settings import failed: {e}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn render_shortcuts_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let sc_query = self.shortcut_search_query.trim().to_ascii_lowercase();
        let commands: Vec<ShortcutCommand> = ShortcutCommand::ALL
            .iter()
            .copied()
            .filter(|cmd| {
                self.shortcut_scope_filter
                    .is_none_or(|scope| cmd.scope() == scope)
                    && (!self.shortcut_customized_only || self.settings.shortcuts.is_customized(*cmd))
                    && (sc_query.is_empty()
                        || cmd.label().to_ascii_lowercase().contains(&sc_query)
                        || cmd.scope().label().to_ascii_lowercase().contains(&sc_query)
                        || self
                            .settings
                            .shortcuts
                            .binding_for(*cmd)
                            .display_label()
                            .to_ascii_lowercase()
                            .contains(&sc_query))
            })
            .collect();

        let customized_count = ShortcutCommand::ALL
            .iter()
            .filter(|cmd| self.settings.shortcuts.is_customized(**cmd))
            .count();
        let saved_presets = self.settings.shortcut_presets.clone();

        self.section_box(
            "Keyboard Shortcuts",
            div()
                .flex()
                .flex_col()
                .gap_3()
                // Named Shortcut Layout Presets bar
                .child(
                    div()
                        .p_2()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(muted)
                                        .child("Saved Presets:"),
                                )
                                .when(saved_presets.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("None yet — save your custom layout"),
                                    )
                                })
                                .children(saved_presets.into_iter().enumerate().map(|(idx, preset)| {
                                    let is_active = preset.map == self.settings.shortcuts;
                                    let name_for_load = preset.name.clone();
                                    let map_for_load = preset.map.clone();
                                    let name_for_del = preset.name.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .child({
                                            let b = Button::new(SharedString::from(format!(
                                                "sc-preset-load-{idx}"
                                            )))
                                            .xsmall()
                                            .label(preset.name);
                                            let b = if is_active { b.primary() } else { b.outline() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.shortcuts = map_for_load.clone();
                                                this.recording_command = None;
                                                this.shortcut_conflict = None;
                                                this.shortcut_notice = Some(format!(
                                                    "Applied shortcut preset '{name_for_load}'."
                                                ));
                                                this.commit(cx);
                                            }))
                                        })
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "sc-preset-del-{idx}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label("×")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if idx < this.settings.shortcut_presets.len() {
                                                    this.settings.shortcut_presets.remove(idx);
                                                    this.shortcut_notice = Some(format!(
                                                        "Deleted shortcut preset '{name_for_del}'."
                                                    ));
                                                    this.commit(cx);
                                                }
                                            })),
                                        )
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .w(px(195.0))
                                        .child(Input::new(&self.shortcut_preset_name_input).xsmall()),
                                )
                                .child(
                                    Button::new("sc-preset-save")
                                        .outline()
                                        .xsmall()
                                        .label("Save Preset")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let raw_name = this
                                                .shortcut_preset_name_input
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            let name = if raw_name.is_empty() {
                                                format!(
                                                    "Layout {}",
                                                    this.settings.shortcut_presets.len() + 1
                                                )
                                            } else {
                                                raw_name
                                            };
                                            let entry = ShortcutPreset {
                                                name: name.clone(),
                                                map: this.settings.shortcuts.clone(),
                                            };
                                            if let Some(existing) = this
                                                .settings
                                                .shortcut_presets
                                                .iter_mut()
                                                .find(|p| p.name.eq_ignore_ascii_case(&name))
                                            {
                                                existing.map = entry.map;
                                            } else {
                                                this.settings.shortcut_presets.push(entry);
                                            }
                                            this.shortcut_preset_name_input.update(cx, |inp, cx| {
                                                inp.set_value(String::new(), window, cx);
                                            });
                                            this.shortcut_notice = Some(format!(
                                                "Saved shortcut layout preset '{name}'."
                                            ));
                                            this.commit(cx);
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let b = Button::new("sc-scope-all").xsmall().label("All");
                                    let b = if self.shortcut_scope_filter.is_none() {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.shortcut_scope_filter = None;
                                        cx.notify();
                                    }))
                                })
                                .children(ShortcutScope::ALL.iter().copied().map(|scope| {
                                    let b = Button::new(SharedString::from(format!(
                                        "sc-scope-{scope:?}"
                                    )))
                                    .xsmall()
                                    .label(scope.label());
                                    let b = if self.shortcut_scope_filter == Some(scope) {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.shortcut_scope_filter = Some(scope);
                                        cx.notify();
                                    }))
                                }))
                                .child({
                                    let b = Button::new("sc-filter-custom").xsmall().label("Customized");
                                    let b = if self.shortcut_customized_only {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.shortcut_customized_only = !this.shortcut_customized_only;
                                        cx.notify();
                                    }))
                                })
                                .child(
                                    div()
                                        .w(px(190.0))
                                        .ml_2()
                                        .child(Input::new(&self.shortcut_search_input).xsmall()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("sc-builtin-ref")
                                        .outline()
                                        .xsmall()
                                        .label("Built-in Reference…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_builtin_shortcuts = true;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("sc-import")
                                        .outline()
                                        .xsmall()
                                        .label("Import .amckeys…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.import_amckeys_dialog(cx);
                                        })),
                                )
                                .child(
                                    Button::new("sc-export")
                                        .outline()
                                        .xsmall()
                                        .label("Export .amckeys…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_amckeys_dialog(cx);
                                        })),
                                )
                                .when(customized_count > 0, |el| {
                                    el.child(
                                        Button::new("sc-reset-all")
                                            .ghost()
                                            .xsmall()
                                            .label(format!("Reset All ({customized_count})"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.shortcuts.reset_all();
                                                this.recording_command = None;
                                                this.shortcut_notice =
                                                    Some("Restored all default shortcuts.".into());
                                                this.commit(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .when_some(self.recording_command, |el, cmd| {
                    let slot_label = match self.recording_slot {
                        ShortcutSlot::Primary => "primary",
                        ShortcutSlot::Secondary => "secondary",
                    };
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::SM)
                            .bg(design::banner::WARNING.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::banner::WARNING.border)
                            .text_xs()
                            .text_color(design::banner::WARNING.fg)
                            .child(format!(
                                "Recording {slot_label} shortcut for '{}' ({}) — press any key combination, click a keycap, or press Esc to cancel.",
                                cmd.label(),
                                cmd.scope().label()
                            )),
                    )
                })
                .when_some(
                    self.shortcut_conflict.clone(),
                    |el, (target_cmd, target_slot, conflict_cmd, binding)| {
                        let prev_binding = match target_slot {
                            ShortcutSlot::Primary => Some(self.settings.shortcuts.binding_for(target_cmd)),
                            ShortcutSlot::Secondary => {
                                self.settings.shortcuts.secondary_binding_for(target_cmd)
                            }
                        };
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::SM)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!(
                                            "{} is bound to '{}'. Swap bindings with '{}'?",
                                            binding.display_label(),
                                            conflict_cmd.label(),
                                            target_cmd.label(),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Button::new("sc-conflict-reassign")
                                                .primary()
                                                .xsmall()
                                                .label("Reassign & Swap")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let lbl = binding.display_label();
                                                    // Clear or swap whichever slot on conflict_cmd held `binding`
                                                    if this.settings.shortcuts.secondary_binding_for(conflict_cmd).as_ref() == Some(&binding) {
                                                        this.settings.shortcuts.set_secondary_binding(conflict_cmd, prev_binding.clone());
                                                    } else if let Some(prev) = prev_binding.clone() {
                                                        this.settings.shortcuts.set_binding(conflict_cmd, prev);
                                                    } else {
                                                        this.settings.shortcuts.reset_command(conflict_cmd);
                                                    }
                                                    this.settings.shortcuts.set_binding_slot(
                                                        target_cmd,
                                                        target_slot,
                                                        binding.clone(),
                                                    );
                                                    this.shortcut_conflict = None;
                                                    this.shortcut_notice = Some(format!(
                                                        "Reassigned {lbl} to '{}' (swapped with '{}').",
                                                        target_cmd.label(),
                                                        conflict_cmd.label(),
                                                    ));
                                                    this.commit(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("sc-conflict-dismiss")
                                                .ghost()
                                                .xsmall()
                                                .label("Dismiss")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.shortcut_conflict = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    },
                )
                .when_some(self.shortcut_notice.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(rgb(0x93c5fd)).child(msg))
                })
                .child(self.render_shortcut_keyboard(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(commands.into_iter().map(|cmd| {
                            let binding = self.settings.shortcuts.binding_for(cmd);
                            let sec_binding = self.settings.shortcuts.secondary_binding_for(cmd);
                            let is_rec_primary = self.recording_command == Some(cmd)
                                && self.recording_slot == ShortcutSlot::Primary;
                            let is_rec_secondary = self.recording_command == Some(cmd)
                                && self.recording_slot == ShortcutSlot::Secondary;
                            let is_rec = is_rec_primary || is_rec_secondary;
                            let is_custom = self.settings.shortcuts.is_customized(cmd);
                            let drag_label = cmd.label();
                            div()
                                .id(SharedString::from(format!("sc-row-{cmd:?}")))
                                .px_2p5()
                                .py_1p5()
                                .rounded(design::radius::SM)
                                .bg(if is_rec {
                                    design::banner::WARNING.bg
                                } else {
                                    design::surface::SUBSURFACE
                                })
                                .border(design::HAIRLINE)
                                .border_color(if is_rec {
                                    Hsla::from(design::banner::WARNING.border)
                                } else {
                                    Hsla::from(design::ring::SUBTLE)
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .on_drag(DraggedShortcutCommand(cmd), move |_, _, _, cx| {
                                    cx.new(|_| DragShortcutPill(drag_label))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child("⋮⋮"),
                                        )
                                        .child(div().text_xs().text_color(fg).child(cmd.label()))
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::PILL_NEUTRAL)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(cmd.scope().label()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        // Primary slot badge + record
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::CARD_HOVER)
                                                .border(design::HAIRLINE)
                                                .border_color(if is_custom {
                                                    Hsla::from(design::ring::SELECTED)
                                                } else {
                                                    Hsla::from(design::ring::DEFAULT)
                                                })
                                                .text_xs()
                                                .font_family(mono.clone())
                                                .text_color(if is_rec_primary {
                                                    Hsla::from(rgb(0xfcd34d))
                                                } else {
                                                    fg
                                                })
                                                .child(if is_rec_primary {
                                                    "Press keys…".to_string()
                                                } else {
                                                    binding.display_label()
                                                }),
                                        )
                                        .child({
                                            let b = Button::new(SharedString::from(format!(
                                                "sc-rec-{cmd:?}"
                                            )))
                                            .xsmall()
                                            .label(if is_rec_primary { "Cancel" } else { "1" });
                                            let b =
                                                if is_rec_primary { b.primary() } else { b.outline() };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                if this.recording_command == Some(cmd)
                                                    && this.recording_slot == ShortcutSlot::Primary
                                                {
                                                    this.recording_command = None;
                                                } else {
                                                    this.recording_command = Some(cmd);
                                                    this.recording_slot = ShortcutSlot::Primary;
                                                    this.focus_handle.focus(window, cx);
                                                }
                                                cx.notify();
                                            }))
                                        })
                                        // Secondary slot badge + record + clear
                                        .when(sec_binding.is_some() || is_rec_secondary, |el| {
                                            el.child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded(design::radius::XS)
                                                    .bg(design::surface::SUBSURFACE)
                                                    .border(design::HAIRLINE)
                                                    .border_color(Hsla::from(design::ring::DEFAULT))
                                                    .text_xs()
                                                    .font_family(mono.clone())
                                                    .text_color(if is_rec_secondary {
                                                        Hsla::from(rgb(0xfcd34d))
                                                    } else {
                                                        muted
                                                    })
                                                    .child(if is_rec_secondary {
                                                        "Press 2nd…".to_string()
                                                    } else {
                                                        sec_binding
                                                            .as_ref()
                                                            .map(KeyBinding::display_label)
                                                            .unwrap_or_default()
                                                    }),
                                            )
                                        })
                                        .child({
                                            let b = Button::new(SharedString::from(format!(
                                                "sc-rec2-{cmd:?}"
                                            )))
                                            .xsmall()
                                            .label(if is_rec_secondary {
                                                "Cancel"
                                            } else if sec_binding.is_some() {
                                                "2"
                                            } else {
                                                "+2"
                                            });
                                            let b = if is_rec_secondary {
                                                b.primary()
                                            } else {
                                                b.ghost()
                                            };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                if this.recording_command == Some(cmd)
                                                    && this.recording_slot
                                                        == ShortcutSlot::Secondary
                                                {
                                                    this.recording_command = None;
                                                } else {
                                                    this.recording_command = Some(cmd);
                                                    this.recording_slot = ShortcutSlot::Secondary;
                                                    this.focus_handle.focus(window, cx);
                                                }
                                                cx.notify();
                                            }))
                                        })
                                        .when(sec_binding.is_some(), |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-clr2-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("×")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings
                                                        .shortcuts
                                                        .set_secondary_binding(cmd, None);
                                                    this.shortcut_notice = Some(format!(
                                                        "Cleared secondary binding for '{}'.",
                                                        cmd.label()
                                                    ));
                                                    this.commit(cx);
                                                })),
                                            )
                                        })
                                        .when(is_custom, |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-rst-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Reset")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings.shortcuts.reset_command(cmd);
                                                    this.shortcut_notice = Some(format!(
                                                        "Reset '{}' to default.",
                                                        cmd.label()
                                                    ));
                                                    this.commit(cx);
                                                })),
                                            )
                                        }),
                                )
                        })),
                )
                .into_any_element(),
            cx,
        )
    }

    /// Interactive on-screen visual keyboard map showing bound shortcuts for the active modifier
    /// layer & scope (ported from Swift 4.8 `ShortcutKeyboardView.swift`).
    fn render_shortcut_keyboard(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let mono = cx.theme().mono_font_family.clone();

        let p = self.kb_mod_primary;
        let a = self.kb_mod_alt;
        let s = self.kb_mod_shift;

        let active_scopes: Vec<ShortcutScope> = match self.shortcut_scope_filter {
            Some(sc) => vec![sc],
            None => ShortcutScope::ALL.to_vec(),
        };

        let lookup_key = |key_id: &str| -> Vec<(ShortcutCommand, ShortcutSlot, bool)> {
            self.settings
                .shortcuts
                .commands_for_key(&active_scopes, key_id, p, a, s)
        };

        const ROWS: &[&[(&str, &str, f32)]] = &[
            &[
                ("escape", "Esc", 42.0),
                ("f1", "F1", 36.0),
                ("f2", "F2", 36.0),
                ("f3", "F3", 36.0),
                ("f4", "F4", 36.0),
                ("f5", "F5", 36.0),
                ("f6", "F6", 36.0),
                ("f7", "F7", 36.0),
                ("f8", "F8", 36.0),
                ("f9", "F9", 36.0),
                ("f10", "F10", 38.0),
                ("f11", "F11", 38.0),
                ("f12", "F12", 38.0),
            ],
            &[
                ("1", "1", 38.0),
                ("2", "2", 38.0),
                ("3", "3", 38.0),
                ("4", "4", 38.0),
                ("5", "5", 38.0),
                ("6", "6", 38.0),
                ("7", "7", 38.0),
                ("8", "8", 38.0),
                ("9", "9", 38.0),
                ("0", "0", 38.0),
                ("-", "-", 38.0),
                ("=", "=", 38.0),
                ("backspace", "⌫", 52.0),
            ],
            &[
                ("tab", "Tab", 46.0),
                ("q", "Q", 38.0),
                ("w", "W", 38.0),
                ("e", "E", 38.0),
                ("r", "R", 38.0),
                ("t", "T", 38.0),
                ("y", "Y", 38.0),
                ("u", "U", 38.0),
                ("i", "I", 38.0),
                ("o", "O", 38.0),
                ("p", "P", 38.0),
                ("[", "[", 38.0),
                ("]", "]", 38.0),
                ("delete", "Del", 44.0),
            ],
            &[
                ("a", "A", 40.0),
                ("s", "S", 40.0),
                ("d", "D", 40.0),
                ("f", "F", 40.0),
                ("g", "G", 40.0),
                ("h", "H", 40.0),
                ("j", "J", 40.0),
                ("k", "K", 40.0),
                ("l", "L", 40.0),
                (";", ";", 40.0),
                ("'", "'", 40.0),
                ("enter", "↵", 58.0),
            ],
            &[
                ("z", "Z", 40.0),
                ("x", "X", 40.0),
                ("c", "C", 40.0),
                ("v", "V", 40.0),
                ("b", "B", 40.0),
                ("n", "N", 40.0),
                ("m", "M", 40.0),
                (",", ",", 40.0),
                (".", ".", 40.0),
                ("/", "/", 40.0),
                ("home", "Home", 44.0),
                ("end", "End", 44.0),
            ],
            &[
                ("space", "Space", 190.0),
                ("left", "←", 42.0),
                ("down", "↓", 42.0),
                ("up", "↑", 42.0),
                ("right", "→", 42.0),
                ("pageup", "PgUp", 46.0),
                ("pagedown", "PgDn", 46.0),
            ],
        ];

        let primary_label = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };

        div()
            .p_3()
            .rounded(px(8.0))
            .bg(design::surface::WELL)
            .border(design::HAIRLINE)
            .border_color(design::ring::SUBTLE)
            .shadow(design::shadow::well_inset())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Keyboard Map Layer:"),
                            )
                            .child({
                                let b = Button::new("sc-kb-mod-p").xsmall().label(primary_label);
                                let b = if p { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.kb_mod_primary = !this.kb_mod_primary;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let b = Button::new("sc-kb-mod-a").xsmall().label("Alt");
                                let b = if a { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.kb_mod_alt = !this.kb_mod_alt;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let b = Button::new("sc-kb-mod-s").xsmall().label("Shift");
                                let b = if s { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.kb_mod_shift = !this.kb_mod_shift;
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        if self.recording_command.is_some() {
                            "Click any keycap to assign with active modifiers"
                        } else {
                            "Highlighted keys are bound · Click to inspect · Drag command onto keycap"
                        },
                    )),
            )
            .children(ROWS.iter().enumerate().map(|(row_idx, row)| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(row.iter().enumerate().map(|(col_idx, &(key_id, legend, w))| {
                        let hits = lookup_key(key_id);
                        let is_bound = !hits.is_empty();
                        let is_custom = hits.iter().any(|(_, _, custom)| *custom);
                        let is_inspected = self.inspected_key.as_ref().is_some_and(|k| {
                            k.key == key_id && k.primary == p && k.alt == a && k.shift == s
                        });
                        let is_rec_target = self.recording_command.is_some();
                        let bg = if is_inspected {
                            rgb(0x1d4ed8)
                        } else if is_bound {
                            if is_custom {
                                rgb(0x16324f)
                            } else {
                                rgb(0x1e2b45)
                            }
                        } else {
                            rgb(0x171a22)
                        };
                        let cap_border = if is_inspected {
                            Hsla::from(rgb(0x60a5fa))
                        } else if is_custom {
                            Hsla::from(rgb(0x38bdf8))
                        } else if is_bound {
                            Hsla::from(rgb(0x3b82f6))
                        } else if is_rec_target {
                            Hsla::from(rgba(0xf59e0b66))
                        } else {
                            border
                        };
                        let micro = hits.first().map(|(cmd, _, _)| {
                            let short: String = cmd.label().chars().take(5).collect();
                            if hits.len() > 1 {
                                format!("{short}+{}", hits.len() - 1)
                            } else {
                                short
                            }
                        });
                        let key_owned = key_id.to_string();
                        let key_for_drop = key_id.to_string();

                        div()
                            .id(SharedString::from(format!("kb-cap-{row_idx}-{col_idx}")))
                            .w(px(w))
                            .h(px(34.0))
                            .px_1()
                            .rounded(px(5.0))
                            .bg(bg)
                            .border_1()
                            .border_color(cap_border)
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .on_drop(cx.listener(move |this, dragged: &DraggedShortcutCommand, _, cx| {
                                let binding = KeyBinding::new(
                                    &key_for_drop,
                                    this.kb_mod_primary,
                                    this.kb_mod_alt,
                                    this.kb_mod_shift,
                                );
                                this.inspected_key = Some(binding.clone());
                                this.apply_shortcut_assignment(
                                    dragged.0,
                                    ShortcutSlot::Primary,
                                    binding,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .font_weight(if is_bound || is_inspected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_bound || is_inspected { fg } else { muted })
                                    .child(legend),
                            )
                            .when_some(micro, |el, m| {
                                el.child(
                                    div()
                                        .text_size(px(8.0))
                                        .text_color(rgb(0x93c5fd))
                                        .overflow_hidden()
                                        .child(m),
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let binding = KeyBinding::new(
                                        &key_owned,
                                        this.kb_mod_primary,
                                        this.kb_mod_alt,
                                        this.kb_mod_shift,
                                    );
                                    this.inspected_key = Some(binding.clone());
                                    if let Some(cmd) = this.recording_command {
                                        let slot = this.recording_slot;
                                        this.apply_shortcut_assignment(cmd, slot, binding, cx);
                                    } else {
                                        let scopes: Vec<ShortcutScope> =
                                            match this.shortcut_scope_filter {
                                                Some(sc) => vec![sc],
                                                None => ShortcutScope::ALL.to_vec(),
                                            };
                                        let matches = this.settings.shortcuts.commands_for_key(
                                            &scopes,
                                            &key_owned,
                                            this.kb_mod_primary,
                                            this.kb_mod_alt,
                                            this.kb_mod_shift,
                                        );
                                        let disp = binding.display_label();
                                        this.shortcut_notice = Some(if matches.is_empty() {
                                            format!("{disp} is unbound in the selected scope.")
                                        } else {
                                            let summary: Vec<String> = matches
                                                .iter()
                                                .map(|(cmd, slot, _)| {
                                                    let tag = match slot {
                                                        ShortcutSlot::Primary => "",
                                                        ShortcutSlot::Secondary => " [2nd]",
                                                    };
                                                    format!(
                                                        "{}{} ({})",
                                                        cmd.label(),
                                                        tag,
                                                        cmd.scope().label()
                                                    )
                                                })
                                                .collect();
                                            format!("{disp} → {}", summary.join(" · "))
                                        });
                                        cx.notify();
                                    }
                                }),
                            )
                    }))
            }))
            // Key Details Inspector Panel (Swift `ShortcutKeyboardView` Key Details parity)
            .when_some(self.inspected_key.clone(), |el, key_b| {
                let all_hits = self.settings.shortcuts.commands_for_key(
                    ShortcutScope::ALL,
                    &key_b.key,
                    key_b.primary,
                    key_b.alt,
                    key_b.shift,
                );
                el.child(
                    div()
                        .mt_2()
                        .p_2p5()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SELECTED)
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child(format!(
                                                    "Key Details: {}",
                                                    key_b.display_label()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(format!("{} binding(s) across all scopes", all_hits.len())),
                                        ),
                                )
                                .child(
                                    Button::new("sc-key-details-close")
                                        .ghost()
                                        .xsmall()
                                        .label("Close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.inspected_key = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(all_hits.is_empty(), |inner| {
                            inner.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("No commands bound to this key. Drag any command row onto this keycap or click Record (1 / +2) to assign."),
                            )
                        })
                        .children(all_hits.into_iter().map(|(cmd, slot, is_custom)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(div().text_xs().text_color(fg).child(cmd.label()))
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::PILL_NEUTRAL)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(cmd.scope().label()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(match slot {
                                                    ShortcutSlot::Primary => "Primary",
                                                    ShortcutSlot::Secondary => "Secondary",
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(slot == ShortcutSlot::Secondary, |b| {
                                            b.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-kd-clr2-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Clear 2nd")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings
                                                        .shortcuts
                                                        .set_secondary_binding(cmd, None);
                                                    this.commit(cx);
                                                })),
                                            )
                                        })
                                        .when(is_custom, |b| {
                                            b.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-kd-rst-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Reset")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings.shortcuts.reset_command(cmd);
                                                    this.commit(cx);
                                                })),
                                            )
                                        }),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    fn render_watch_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let active = self.settings.watch_folder_enabled;
        let auto = self.settings.watch_folder_auto_convert;
        let sub = self.settings.watch_folder_include_subfolders;
        let ret_days = self.settings.watch_folder_ledger_retention_days;
        let cleanup_on = self.settings.output_cleanup_enabled;
        let cleanup_days = self.settings.output_cleanup_days;
        let folder_str = self
            .settings
            .watch_folder_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not configured".to_string());

        let watch_card = self.section_box(
            "Automated Watch Folder",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().text_xs().text_color(muted).child("Watched Directory"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(folder_str),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("sw-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose Folder…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder("Select Watch Folder", FolderTarget::Watch, cx);
                                        })),
                                )
                                .when_some(self.settings.watch_folder_path.clone(), |el, dir| {
                                    el.child(
                                        Button::new("sw-reveal")
                                            .ghost()
                                            .xsmall()
                                            .label("Reveal")
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                crate::reveal_path_on_disk(&dir);
                                            })),
                                    )
                                    .child(
                                        Button::new("sw-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.watch_folder_path = None;
                                                this.settings.watch_folder_enabled = false;
                                                this.watch_warning = None;
                                                this.commit(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .when_some(self.watch_warning.clone(), |el, warn| {
                    el.child(div().text_xs().text_color(rgb(0xfca5a5)).child(warn))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child({
                            let b = Button::new("sw-enable").xsmall().label(if active {
                                "Watch Mode: Enabled"
                            } else {
                                "Watch Mode: Disabled"
                            });
                            let b = if active { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let Some(dir) = this.settings.watch_folder_path.as_ref() else {
                                    this.watch_warning =
                                        Some("Choose a watch folder first.".into());
                                    cx.notify();
                                    return;
                                };
                                if *dir == this.settings.output_dir {
                                    this.watch_warning = Some(
                                        "Watch folder cannot be the same as the output folder."
                                            .into(),
                                    );
                                    this.settings.watch_folder_enabled = false;
                                    this.commit(cx);
                                    return;
                                }
                                this.watch_warning = None;
                                this.settings.watch_folder_enabled =
                                    !this.settings.watch_folder_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("sw-auto").xsmall().label(if auto {
                                "Auto-Convert: On"
                            } else {
                                "Auto-Convert: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_auto_convert =
                                    !this.settings.watch_folder_auto_convert;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("sw-subfolders").xsmall().label(if sub {
                                "Include Subfolders: On"
                            } else {
                                "Include Subfolders: Off"
                            });
                            let b = if sub { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_include_subfolders =
                                    !this.settings.watch_folder_include_subfolders;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let pres = self.settings.watch_folder_preserve_subfolders;
                            let b = Button::new("sw-preserve-sub").xsmall().label(if pres {
                                "Preserve Subfolders in Output: On"
                            } else {
                                "Preserve Subfolders in Output: Off"
                            });
                            let b = if pres { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_preserve_subfolders =
                                    !this.settings.watch_folder_preserve_subfolders;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(self.pill_row(
                    "File Settling Time",
                    [2u64, 3, 5, 10, 15]
                        .into_iter()
                        .map(|secs| {
                            let active = self.settings.watch_folder_settling_secs == secs;
                            let b = Button::new(SharedString::from(format!("sw-settle-{secs}")))
                                .xsmall()
                                .label(format!("{secs}s"));
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.watch_folder_settling_secs = secs;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = self.settings.watch_folder_activate_on_launch;
                            let b = Button::new("sw-on-launch").xsmall().label(if on {
                                "Activate on Launch: On"
                            } else {
                                "Activate on Launch: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_activate_on_launch =
                                    !this.settings.watch_folder_activate_on_launch;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = self.settings.watch_folder_keep_awake;
                            let b = Button::new("sw-keep-awake").xsmall().label(if on {
                                "Keep Awake While Watching: On"
                            } else {
                                "Keep Awake While Watching: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_keep_awake =
                                    !this.settings.watch_folder_keep_awake;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(self.pill_row(
                    "Ignore Files Older Than",
                    {
                        let legacy_ign = self.settings.watch_folder_ignore_older_value == 0
                            && self.settings.watch_folder_ignore_older_days > 0;
                        let ign_unit = if legacy_ign {
                            amc_core::WatchFolderDurationUnit::Days
                        } else {
                            self.settings.watch_folder_ignore_older_unit
                        };
                        let ign_val = if self.settings.watch_folder_ignore_older_value > 0 {
                            self.settings.watch_folder_ignore_older_value
                        } else if legacy_ign {
                            self.settings.watch_folder_ignore_older_days
                        } else {
                            0
                        };
                        let vals: &[u32] = match ign_unit {
                            amc_core::WatchFolderDurationUnit::Minutes => &[0, 15, 30, 60, 120],
                            amc_core::WatchFolderDurationUnit::Hours => &[0, 1, 6, 12, 24, 48],
                            amc_core::WatchFolderDurationUnit::Days => &[0, 1, 3, 7, 30],
                        };
                        vals.iter()
                            .copied()
                            .map(|v| {
                                let active = ign_val == v;
                                let lbl = if v == 0 {
                                    "Off".to_string()
                                } else {
                                    format!("{v}{}", ign_unit.short_label())
                                };
                                let b = Button::new(SharedString::from(format!("sw-ign-{v}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.watch_folder_ignore_older_value = v;
                                    if this.settings.watch_folder_ignore_older_unit
                                        == amc_core::WatchFolderDurationUnit::Days
                                    {
                                        this.settings.watch_folder_ignore_older_days = v;
                                    } else {
                                        this.settings.watch_folder_ignore_older_days = 0;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain(amc_core::WatchFolderDurationUnit::ALL.iter().copied().map(
                                |u| {
                                    let b = Button::new(SharedString::from(format!(
                                        "sw-ign-u-{u:?}"
                                    )))
                                    .xsmall()
                                    .label(u.label());
                                    let b = if ign_unit == u {
                                        b.outline()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.watch_folder_ignore_older_unit = u;
                                        if this.settings.watch_folder_ignore_older_value == 0
                                            && this.settings.watch_folder_ignore_older_days > 0
                                        {
                                            this.settings.watch_folder_ignore_older_value =
                                                this.settings.watch_folder_ignore_older_days;
                                            this.settings.watch_folder_ignore_older_days = 0;
                                        }
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                },
                            ))
                            .collect()
                    },
                    cx,
                ))
                .child(self.pill_row(
                    "Auto-Delete Source After",
                    {
                        let legacy_del = self.settings.watch_folder_delete_source_value == 0
                            && self.settings.watch_folder_delete_source_days > 0;
                        let del_unit = if legacy_del {
                            amc_core::WatchFolderDurationUnit::Days
                        } else {
                            self.settings.watch_folder_delete_source_unit
                        };
                        let del_val = if self.settings.watch_folder_delete_source_value > 0 {
                            self.settings.watch_folder_delete_source_value
                        } else if legacy_del {
                            self.settings.watch_folder_delete_source_days
                        } else {
                            0
                        };
                        let vals: &[u32] = match del_unit {
                            amc_core::WatchFolderDurationUnit::Minutes => &[0, 30, 60, 120],
                            amc_core::WatchFolderDurationUnit::Hours => &[0, 1, 6, 24, 48],
                            amc_core::WatchFolderDurationUnit::Days => &[0, 1, 7, 14, 30],
                        };
                        vals.iter()
                            .copied()
                            .map(|v| {
                                let active = del_val == v;
                                let lbl = if v == 0 {
                                    "Never".to_string()
                                } else {
                                    format!("{v}{}", del_unit.short_label())
                                };
                                let b = Button::new(SharedString::from(format!("sw-delsrc-{v}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.watch_folder_delete_source_value = v;
                                    if this.settings.watch_folder_delete_source_unit
                                        == amc_core::WatchFolderDurationUnit::Days
                                    {
                                        this.settings.watch_folder_delete_source_days = v;
                                    } else {
                                        this.settings.watch_folder_delete_source_days = 0;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain(amc_core::WatchFolderDurationUnit::ALL.iter().copied().map(
                                |u| {
                                    let b = Button::new(SharedString::from(format!(
                                        "sw-delsrc-u-{u:?}"
                                    )))
                                    .xsmall()
                                    .label(u.label());
                                    let b = if del_unit == u {
                                        b.outline()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.watch_folder_delete_source_unit = u;
                                        if this.settings.watch_folder_delete_source_value == 0
                                            && this.settings.watch_folder_delete_source_days > 0
                                        {
                                            this.settings.watch_folder_delete_source_value =
                                                this.settings.watch_folder_delete_source_days;
                                            this.settings.watch_folder_delete_source_days = 0;
                                        }
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                },
                            ))
                            .collect()
                    },
                    cx,
                ))
                .child(self.pill_row(
                    "Import Ledger Retention",
                    [1u32, 7, 14, 30]
                        .into_iter()
                        .map(|days| {
                            let b = Button::new(SharedString::from(format!("sw-ret-{days}")))
                                .xsmall()
                                .label(format!("{days}d"));
                            let b = if ret_days == days {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.watch_folder_ledger_retention_days = days;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .chain(std::iter::once(
                            Button::new("sw-forget-ledger")
                                .outline()
                                .xsmall()
                                .label("Forget Imported Files")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::ForgetWatchLedger);
                                }))
                                .into_any_element(),
                        ))
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Files are stability-checked across two scans and remembered in a persistent import ledger (keyed by size & mtime) across restarts. Replaced or rewritten files are re-imported automatically; nested output folders are skipped."),
                )
                .into_any_element(),
            cx,
        );

        let cleanup_card = self.section_box(
            "Output Folder Cleanup",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child({
                            let b = Button::new("sw-clean-en").xsmall().label(if cleanup_on {
                                "Auto-Clean Old Outputs: On"
                            } else {
                                "Auto-Clean Old Outputs: Off"
                            });
                            let b = if cleanup_on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.output_cleanup_enabled =
                                    !this.settings.output_cleanup_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child(
                            Button::new("sw-clean-now")
                                .outline()
                                .xsmall()
                                .label(if self.confirm_cleanup_outputs {
                                    "Click Again to Delete Old Outputs"
                                } else {
                                    "Clean Old Outputs Now"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.confirm_cleanup_outputs {
                                        this.confirm_cleanup_outputs = true;
                                        cx.notify();
                                        return;
                                    }
                                    this.confirm_cleanup_outputs = false;
                                    cx.emit(SettingsEvent::CleanupOutputs);
                                    cx.notify();
                                })),
                        )
                        .when(self.confirm_cleanup_outputs, |el| {
                            el.child(
                                Button::new("sw-clean-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_cleanup_outputs = false;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .child(self.pill_row(
                    "Remove Outputs Older Than",
                    [7u32, 14, 30, 90]
                        .into_iter()
                        .map(|days| {
                            let b = Button::new(SharedString::from(format!("sw-cdays-{days}")))
                                .xsmall()
                                .label(format!("{days} days"));
                            let b = if cleanup_days == days {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.output_cleanup_days = days;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Queued inputs and outputs are strictly protected and never removed during cleanup."),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(watch_card)
            .child(cleanup_card)
            .into_any_element()
    }

    fn render_downloads_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let dl_folder_card = self.section_box(
            "Download Location",
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Web Downloads Folder (yt-dlp)"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(fg)
                                .child(self.settings.download_dir.display().to_string()),
                        ),
                )
                .child(
                    Button::new("set-dl-dir")
                        .outline()
                        .xsmall()
                        .label("Choose…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_folder(
                                "Select Web Download Folder",
                                FolderTarget::Download,
                                cx,
                            );
                        })),
                )
                .into_any_element(),
            cx,
        );

        let ytdlp_card = self.section_box(
            "Web Downloader (yt-dlp)",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Default Quality",
                    YtDlpQuality::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let b = Button::new(SharedString::from(format!("si-ytq-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let b = if self.settings.ytdlp_quality == q {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.ytdlp_quality = q;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Browser Cookies",
                    YtDlpCookieSource::ALL
                        .iter()
                        .copied()
                        .map(|src| {
                            let b = Button::new(SharedString::from(format!("si-ytc-{src:?}")))
                                .xsmall()
                                .label(src.label());
                            let b = if self.settings.ytdlp_cookie_source == src {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.ytdlp_cookie_source = src;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .when(self.settings.ytdlp_cookie_source != YtDlpCookieSource::None, |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(150.0)).text_xs().text_color(muted).child("Browser Profile"))
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.ytdlp_cookie_profile_input).small()),
                            ),
                    )
                })
                .child(self.pill_row(
                    "Filename Safety",
                    YtDlpFilenameRestrictionMode::ALL
                        .iter()
                        .copied()
                        .map(|mode| {
                            let b = Button::new(SharedString::from(format!("si-ytfn-{mode:?}")))
                                .xsmall()
                                .label(mode.label());
                            let b = if self.settings.ytdlp_filename_restriction == mode {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.ytdlp_filename_restriction = mode;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Behavior & Safety",
                    vec![
                        {
                            let auto = self.settings.ytdlp_auto_enqueue;
                            let b = Button::new("si-yt-auto").xsmall().label(if auto {
                                "Auto-Add to Convert Queue: On"
                            } else {
                                "Auto-Add to Convert Queue: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_auto_enqueue = !this.settings.ytdlp_auto_enqueue;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let ae = self.settings.ytdlp_auto_encode;
                            let b = Button::new("si-yt-autoenc").xsmall().label(if ae {
                                "Auto-Encode: On"
                            } else {
                                "Auto-Encode: Off"
                            });
                            let b = if ae { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_auto_encode = !this.settings.ytdlp_auto_encode;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let au = self.settings.ytdlp_auto_upload;
                            let b = Button::new("si-yt-autoup").xsmall().label(if au {
                                "Auto-Upload: On"
                            } else {
                                "Auto-Upload: Off"
                            });
                            let b = if au { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_auto_upload = !this.settings.ytdlp_auto_upload;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let ka = self.settings.ytdlp_keep_awake_while_waiting;
                            let b = Button::new("si-yt-awake").xsmall().label(if ka {
                                "Keep Awake (Scheduled): On"
                            } else {
                                "Keep Awake (Scheduled): Off"
                            });
                            let b = if ka { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_keep_awake_while_waiting =
                                    !this.settings.ytdlp_keep_awake_while_waiting;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let gr = self.settings.ytdlp_growing_file_recording;
                            let b = Button::new("si-yt-grow").xsmall().label(if gr {
                                "Growing-File Recording: On"
                            } else {
                                "Growing-File Recording: Off"
                            });
                            let b = if gr { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_growing_file_recording =
                                    !this.settings.ytdlp_growing_file_recording;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let prefer_rs = self.settings.prefer_ytdlp_rs;
                            let b = Button::new("si-yt-rs").xsmall().label(if prefer_rs {
                                "Prefer yt-dlp-rs Router: On"
                            } else {
                                "Prefer yt-dlp-rs Router: Off"
                            });
                            let b = if prefer_rs { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.prefer_ytdlp_rs = !this.settings.prefer_ytdlp_rs;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let allow_lan = self.settings.ytdlp_allow_private_network;
                            let b = Button::new("si-yt-lan").xsmall().label(if allow_lan {
                                "Allow Private/LAN URLs: On"
                            } else {
                                "Allow Private/LAN URLs: Blocked"
                            });
                            let b = if allow_lan { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_allow_private_network =
                                    !this.settings.ytdlp_allow_private_network;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                // yt-dlp binary auto-download / update row
                .child(self.pill_row(
                    "yt-dlp Binary",
                    vec![
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded(design::radius::SM)
                            .bg(if self.binaries.yt_dlp.is_some() {
                                design::chip::GREEN.bg
                            } else {
                                design::chip::NEUTRAL.bg
                            })
                            .text_xs()
                            .text_color(if self.binaries.yt_dlp.is_some() {
                                Hsla::from(design::chip::GREEN.fg)
                            } else {
                                muted
                            })
                            .child(
                                self.binaries
                                    .yt_dlp
                                    .as_ref()
                                    .map(|p| format!("Detected: {}", p.display()))
                                    .unwrap_or_else(|| {
                                        "Not installed (auto-downloads on first use)".into()
                                    }),
                            )
                            .into_any_element(),
                        Button::new("si-ytdlp-dl")
                            .primary()
                            .xsmall()
                            .disabled(self.tool_dl_active.is_some())
                            .label(if self.tool_dl_active == Some(ManagedTool::YtDlp) {
                                "Downloading…"
                            } else if self.binaries.yt_dlp.is_some() {
                                "Update yt-dlp"
                            } else {
                                "Download yt-dlp"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_managed_tool_download(ManagedTool::YtDlp, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-ytdlp-pick")
                            .outline()
                            .xsmall()
                            .label("Override…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_binary_override("yt-dlp", BinaryOverrideTarget::YtDlp, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-ytdlp-reset")
                            .ghost()
                            .xsmall()
                            .disabled(self.settings.ytdlp_path_override.is_none())
                            .label("Reset")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_binary_override(BinaryOverrideTarget::YtDlp, None, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-ytdlp-remove-managed")
                            .ghost()
                            .xsmall()
                            .disabled(
                                self.tool_dl_active.is_some()
                                    || !crate::cached_path_exists(
                                        &amc_media::managed_tools_dir()
                                            .join(ManagedTool::YtDlp.binary_name()),
                                    ),
                            )
                            .label("Remove Managed")
                            .on_click(cx.listener(|this, _, _, cx| {
                                match remove_managed_tool(ManagedTool::YtDlp) {
                                    Ok(true) => {
                                        this.tool_dl_error = None;
                                        this.tool_dl_status =
                                            Some("Removed managed yt-dlp binary.".into());
                                        cx.emit(SettingsEvent::RedetectBinaries);
                                    }
                                    Ok(false) => {
                                        this.tool_dl_status =
                                            Some("No managed yt-dlp binary installed.".into());
                                    }
                                    Err(err) => {
                                        this.tool_dl_error =
                                            Some(format!("Failed to remove yt-dlp: {err}"));
                                    }
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ],
                    cx,
                ))
                // Deno JS Runtime management row (Swift YTDLPSettingsView parity)
                .child(self.pill_row(
                    "Deno JS Runtime",
                    vec![
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded(design::radius::SM)
                            .bg(if self.binaries.deno.is_some() {
                                design::chip::GREEN.bg
                            } else {
                                design::chip::NEUTRAL.bg
                            })
                            .text_xs()
                            .text_color(if self.binaries.deno.is_some() {
                                Hsla::from(design::chip::GREEN.fg)
                            } else {
                                muted
                            })
                            .child(
                                self.binaries
                                    .deno
                                    .as_ref()
                                    .map(|p| format!("Detected: {}", p.display()))
                                    .unwrap_or_else(|| {
                                        "Not installed (auto-downloads for YouTube JS challenges)"
                                            .into()
                                    }),
                            )
                            .into_any_element(),
                        Button::new("si-deno-dl")
                            .primary()
                            .xsmall()
                            .disabled(self.tool_dl_active.is_some())
                            .label(if self.tool_dl_active == Some(ManagedTool::Deno) {
                                "Downloading…"
                            } else if self.binaries.deno.is_some() {
                                "Update Deno"
                            } else {
                                "Download Deno"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_managed_tool_download(ManagedTool::Deno, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-deno-pick")
                            .outline()
                            .xsmall()
                            .label("Override…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_binary_override("deno", BinaryOverrideTarget::Deno, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-deno-reset")
                            .ghost()
                            .xsmall()
                            .disabled(self.settings.deno_path_override.is_none())
                            .label("Reset")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_binary_override(BinaryOverrideTarget::Deno, None, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-deno-remove-managed")
                            .ghost()
                            .xsmall()
                            .disabled(
                                self.tool_dl_active.is_some()
                                    || !crate::cached_path_exists(
                                        &amc_media::managed_tools_dir()
                                            .join(ManagedTool::Deno.binary_name()),
                                    ),
                            )
                            .label("Remove Managed")
                            .on_click(cx.listener(|this, _, _, cx| {
                                match remove_managed_tool(ManagedTool::Deno) {
                                    Ok(true) => {
                                        this.tool_dl_error = None;
                                        this.tool_dl_status =
                                            Some("Removed managed Deno binary.".into());
                                        cx.emit(SettingsEvent::RedetectBinaries);
                                    }
                                    Ok(false) => {
                                        this.tool_dl_status =
                                            Some("No managed Deno binary installed.".into());
                                    }
                                    Err(err) => {
                                        this.tool_dl_error =
                                            Some(format!("Failed to remove Deno: {err}"));
                                    }
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ],
                    cx,
                ))
                .when_some(self.tool_dl_status.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(rgb(0x93c5fd)).child(msg))
                })
                .when_some(self.tool_dl_error.clone(), |el, err| {
                    el.child(div().text_xs().text_color(rgb(0xfca5a5)).child(err))
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(dl_folder_card)
            .child(ytdlp_card)
            .into_any_element()
    }

    fn render_upload_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let rclone_card = self.section_box(
            "Cloud Delivery & Upload Profiles (rclone / FTP / SFTP / SMB / S3)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.pill_row(
                    "Active Profile",
                    std::iter::once({
                        let is_legacy = self.settings.rclone.active_profile_id.is_none();
                        let b = Button::new("si-rcprof-legacy")
                            .xsmall()
                            .label("Default rclone Remote");
                        let b = if is_legacy { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.rclone.active_profile_id = None;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .chain(self.settings.rclone.profiles.iter().map(|p| {
                        let pid = p.id;
                        let is_act = self.settings.rclone.active_profile_id == Some(pid);
                        let b = Button::new(SharedString::from(format!("si-rcprof-{pid}")))
                            .xsmall()
                            .label(p.display_label());
                        let b = if is_act { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.rclone.active_profile_id = Some(pid);
                            this.pending_sync_inputs = true;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }))
                    .chain(UploadBackendType::ALL.iter().copied().map(|bt| {
                        Button::new(SharedString::from(format!("si-rcadd-{bt:?}")))
                            .outline()
                            .xsmall()
                            .label(format!("+ {}", bt.label()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let prof = UploadProfile::new_for_backend(bt);
                                let pid = prof.id;
                                this.settings.rclone.profiles.push(prof);
                                this.settings.rclone.active_profile_id = Some(pid);
                                this.pending_sync_inputs = true;
                                this.commit(cx);
                            }))
                            .into_any_element()
                    }))
                    .chain(std::iter::once(
                        Button::new("si-rc-fz-import")
                            .outline()
                            .xsmall()
                            .label("Import FileZilla XML…")
                            .on_click(cx.listener(|_this, _, _, cx| {
                                cx.spawn(async move |this, cx| {
                                    let picked = cx
                                        .background_executor()
                                        .spawn(async move {
                                            rfd::FileDialog::new()
                                                .set_title("Import FileZilla XML (sitemanager.xml)")
                                                .add_filter("FileZilla XML", &["xml"])
                                                .pick_file()
                                        })
                                        .await;
                                    let Some(path) = picked else {
                                        return;
                                    };
                                    let parsed = cx
                                        .background_executor()
                                        .spawn(async move {
                                            let raw = std::fs::read_to_string(&path)
                                                .map_err(|e| e.to_string())?;
                                            parse_filezilla_sites(&raw)
                                        })
                                        .await;
                                    let _ = this.update(cx, |view, cx| match parsed {
                                        Ok(sites) => {
                                            let mut imported = 0usize;
                                            let mut last_id = None;
                                            for site in sites.iter().filter(|s| s.status.can_import()) {
                                                let prof = UploadProfile::from_filezilla_site(site);
                                                last_id = Some(prof.id);
                                                view.settings.rclone.profiles.push(prof);
                                                imported += 1;
                                            }
                                            if let Some(pid) = last_id {
                                                view.settings.rclone.active_profile_id = Some(pid);
                                                view.pending_sync_inputs = true;
                                            }
                                            view.rclone_test_status = Some(if imported > 0 {
                                                Ok(format!(
                                                    "Imported {imported} FileZilla profile(s)."
                                                ))
                                            } else {
                                                Err("No importable FTP/SFTP sites found in XML."
                                                    .into())
                                            });
                                            view.commit(cx);
                                        }
                                        Err(err) => {
                                            view.rclone_test_status = Some(Err(err));
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            }))
                            .into_any_element(),
                    ))
                    .collect(),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!(
                                    "Destination: {}",
                                    self.settings
                                        .rclone
                                        .effective_destination_preview()
                                        .unwrap_or_else(|| self
                                            .settings
                                            .rclone
                                            .configuration_hint()
                                            .unwrap_or_else(|| "Not configured".to_string()))
                                )),
                        )
                        .child(
                            Button::new("si-rc-test")
                                .outline()
                                .xsmall()
                                .disabled(self.rclone_testing)
                                .label(if self.rclone_testing {
                                    "Testing…"
                                } else {
                                    "Test Connection"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let Some(rc_bin) = this.binaries.rclone.clone() else {
                                        this.rclone_test_status =
                                            Some(Err("rclone binary not found.".into()));
                                        cx.notify();
                                        return;
                                    };
                                    let cfg = this.settings.rclone.clone();
                                    this.rclone_testing = true;
                                    this.rclone_test_status = None;
                                    cx.notify();
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move {
                                                test_rclone_connection(&rc_bin, &cfg)
                                                    .map_err(|e| e.to_string())
                                            })
                                            .await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.rclone_testing = false;
                                            view.rclone_test_status = Some(res);
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                        ),
                )
                .when_some(self.rclone_test_status.clone(), |el, res| {
                    let (ok, msg) = match res {
                        Ok(m) => (true, m),
                        Err(e) => (false, e),
                    };
                    el.child(
                        div()
                            .text_xs()
                            .text_color(if ok { rgb(0x86efac) } else { rgb(0xfca5a5) })
                            .child(msg),
                    )
                })
                .when(self.settings.rclone.active_profile().is_none(), |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(150.0)).text_xs().text_color(muted).child("Remote & Folder"))
                            .child(div().w(px(180.0)).child(Input::new(&self.rclone_remote_input).small()))
                            .child(div().text_sm().text_color(muted).child(":"))
                            .child(div().flex_1().child(Input::new(&self.rclone_path_input).small())),
                    )
                })
                .when_some(self.settings.rclone.active_profile().cloned(), |el, prof| {
                    let bt = prof.backend;
                    let pid = prof.id;
                    let is_s3 = bt == UploadBackendType::S3;
                    let is_ftp = bt == UploadBackendType::Ftp;
                    let is_sftp = bt == UploadBackendType::Sftp;
                    let is_smb = bt == UploadBackendType::Smb;
                    let is_rc = bt == UploadBackendType::RcloneRemote;
                    let sftp_key = prof
                        .sftp_key_file
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    let sftp_using_key = !sftp_key.is_empty();
                    let sftp_key_valid = !sftp_key.is_empty()
                        && crate::cached_path_exists(std::path::Path::new(&sftp_key));
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().secondary)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().w(px(120.0)).text_xs().text_color(muted).child("Profile Name"))
                                    .child(div().flex_1().child(Input::new(&self.rc_prof_name_input).small()))
                                    .child(
                                        Button::new("si-rcprof-del")
                                            .danger()
                                            .xsmall()
                                            .label("Delete Profile")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.rclone.profiles.retain(|p| p.id != pid);
                                                this.settings.rclone.active_profile_id =
                                                    this.settings.rclone.profiles.first().map(|p| p.id);
                                                this.pending_sync_inputs = true;
                                                this.commit(cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(120.0))
                                            .text_xs()
                                            .text_color(muted)
                                            .child(if is_s3 {
                                                "Bucket & Region"
                                            } else if is_rc {
                                                "rclone Remote"
                                            } else {
                                                "Server & Port"
                                            }),
                                    )
                                    .child(div().flex_1().child(Input::new(&self.rc_prof_server_input).small()))
                                    .when(!is_rc, |el| {
                                        el.child(div().w(px(110.0)).child(Input::new(&self.rc_prof_port_input).small()))
                                    })
                                    .when(is_ftp, |el| {
                                        let ftps = prof.use_ftps;
                                        let b = Button::new("si-rcprof-ftps")
                                            .xsmall()
                                            .label(if ftps { "FTPS: On" } else { "FTPS: Off" });
                                        let b = if ftps { b.primary() } else { b.outline() };
                                        el.child(b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(p) = this.settings.rclone.active_profile_mut() {
                                                p.use_ftps = !p.use_ftps;
                                                this.commit(cx);
                                            }
                                        })))
                                    }),
                            )
                            .when(is_sftp, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().w(px(120.0)).text_xs().text_color(muted).child("SFTP Auth"))
                                        .child({
                                            let b = Button::new("si-sftp-pass").xsmall().label("Password");
                                            let b = if !sftp_using_key { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(p) = this.settings.rclone.active_profile_mut() {
                                                    p.sftp_key_file = None;
                                                    this.pending_sync_inputs = true;
                                                    this.commit(cx);
                                                }
                                            }))
                                        })
                                        .child({
                                            let b = Button::new("si-sftp-key").xsmall().label("SSH Key File");
                                            let b = if sftp_using_key { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(|_this, _, _, cx| {
                                                cx.spawn(async move |this, cx| {
                                                    let picked = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            rfd::FileDialog::new()
                                                                .set_title("Select SSH Private Key")
                                                                .pick_file()
                                                        })
                                                        .await;
                                                    if let Some(path) = picked {
                                                        let _ = this.update(cx, |view, cx| {
                                                            if let Some(p) = view.settings.rclone.active_profile_mut() {
                                                                p.sftp_key_file = Some(path.to_string_lossy().into_owned());
                                                                view.pending_sync_inputs = true;
                                                                view.commit(cx);
                                                            }
                                                        });
                                                    }
                                                })
                                                .detach();
                                            }))
                                        })
                                        .when(sftp_using_key, |el| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(if sftp_key_valid {
                                                        rgb(0x86efac)
                                                    } else {
                                                        rgb(0xfcd34d)
                                                    })
                                                    .child(if sftp_key_valid {
                                                        "Key found"
                                                    } else {
                                                        "Key file not found"
                                                    }),
                                            )
                                        }),
                                )
                            })
                            .when(!is_rc, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(120.0))
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if is_s3 { "Access / Secret" } else { "User & Password" }),
                                        )
                                        .child(div().flex_1().child(Input::new(&self.rc_prof_user_input).small()))
                                        .child(div().flex_1().child(Input::new(&self.rc_prof_pass_input).small())),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().w(px(120.0)).text_xs().text_color(muted).child("Remote Path"))
                                    .child(div().flex_1().child(Input::new(&self.rc_prof_path_input).small())),
                            )
                            .when(is_sftp || is_smb || is_s3, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(120.0))
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if is_sftp {
                                                    "SSH Key Path"
                                                } else if is_smb {
                                                    "SMB Share"
                                                } else {
                                                    "S3 Endpoint"
                                                }),
                                        )
                                        .child(div().flex_1().child(Input::new(&self.rc_prof_extra_input).small())),
                                )
                            }),
                    )
                })
                .child(self.pill_row(
                    "Retry Attempts",
                    (0u8..=5)
                        .map(|n| {
                            let active = self.settings.rclone.retry_count == n;
                            let b = Button::new(SharedString::from(format!("si-rcret-{n}")))
                                .xsmall()
                                .label(if n == 0 { "None".into() } else { format!("{n}×") });
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.rclone.retry_count = n;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Bandwidth Cap",
                    [
                        (None, "Unlimited"),
                        (Some("5M"), "5 MB/s"),
                        (Some("20M"), "20 MB/s"),
                        (Some("50M"), "50 MB/s"),
                    ]
                    .into_iter()
                    .map(|(val, lbl)| {
                        let active = self.settings.rclone.bandwidth_limit.as_deref() == val;
                        let b = Button::new(SharedString::from(format!("si-rcbw-{lbl}")))
                            .xsmall()
                            .label(lbl);
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.rclone.bandwidth_limit = val.map(str::to_string);
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Transfer Options",
                    vec![
                        {
                            let auto = self.settings.rclone.auto_upload_converted;
                            let b = Button::new("si-rc-auto").xsmall().label(if auto {
                                "Auto-Upload Converted: On"
                            } else {
                                "Auto-Upload Converted: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.auto_upload_converted =
                                    !this.settings.rclone.auto_upload_converted;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let def_up = self.settings.rclone.upload_default_enabled;
                            let b = Button::new("si-rc-defup").xsmall().label(if def_up {
                                "Default Upload on New Clips: On"
                            } else {
                                "Default Upload on New Clips: Off"
                            });
                            let b = if def_up { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.upload_default_enabled =
                                    !this.settings.rclone.upload_default_enabled;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let cs = self.settings.rclone.verify_checksum;
                            let b = Button::new("si-rc-cs").xsmall().label("Checksum Verify");
                            let b = if cs { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.verify_checksum =
                                    !this.settings.rclone.verify_checksum;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let sc = self.settings.rclone.upload_sidecars;
                            let b = Button::new("si-rc-sc").xsmall().label(if sc {
                                "Upload Sidecars: On"
                            } else {
                                "Upload Sidecars: Off"
                            });
                            let b = if sc { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.upload_sidecars =
                                    !this.settings.rclone.upload_sidecars;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                .when(self.settings.rclone.upload_sidecars, |el| {
                    el.child(self.pill_row(
                        "Sidecar Categories",
                        UploadSidecarKind::ALL
                            .iter()
                            .copied()
                            .map(|kind| {
                                let on = self.settings.rclone.sidecar_filter.includes(kind);
                                let b = Button::new(SharedString::from(format!(
                                    "si-rc-sck-{kind:?}"
                                )))
                                .xsmall()
                                .label(kind.label());
                                let b = if on { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.rclone.sidecar_filter.toggle(kind);
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ))
                })
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(rclone_card).into_any_element()
    }

    fn render_transcription_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let post = &self.settings.post_conversion;

        let auto_transcribe_card = self.section_box(
            "Post-Conversion Transcription & Subtitle Embedding",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = post.auto_transcribe_default;
                            let b = Button::new("s-post-auto-transcribe")
                                .xsmall()
                                .label(if on {
                                    "Auto Whisper Subtitles (Default): On"
                                } else {
                                    "Auto Whisper Subtitles (Default): Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_transcribe_default =
                                    !this.settings.post_conversion.auto_transcribe_default;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = post.embed_generated_subtitles;
                            let b = Button::new("s-post-embed-srt")
                                .xsmall()
                                .label(if on {
                                    "Embed Generated SRT into Output: On"
                                } else {
                                    "Embed Generated SRT into Output: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.embed_generated_subtitles =
                                    !this.settings.post_conversion.embed_generated_subtitles;
                                this.commit(cx);
                            }))
                        }),
                )
                .when(post.embed_generated_subtitles, |el| {
                    el.child(
                        div()
                            .p_2()
                            .rounded(px(6.0))
                            .bg(rgba(0xf59e0b1a))
                            .border_1()
                            .border_color(rgba(0xf59e0b44))
                            .text_xs()
                            .text_color(rgb(0xfde68a))
                            .child("MP4/MOV outputs convert SRT to mov_text; MKV embeds native subrip. External .srt files are always preserved alongside the video."),
                    )
                })
                .into_any_element(),
            cx,
        );

        let model_display = self
            .settings
            .whisper_model_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Auto-detect in ~/.local/share/whisper or ~/.cache/whisper".into());

        let silero_display = self
            .binaries
            .silero_vad
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not found (run media-build --vad-only)".into());

        let w2v_display = self
            .settings
            .wav2vec2_model_dir
            .as_ref()
            .or(self.cached_w2v_model.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| {
                "Choose a HuggingFace wav2vec2 / MMS folder (config.json, vocab.json, *.safetensors)"
                    .into()
            });

        // Whisper Model Manager rows (Swift `WhisperSettingsView` parity)
        let whisper_total_bytes: u64 = self
            .whisper_models
            .iter()
            .filter_map(|s| s.size_bytes)
            .sum();
        let whisper_installed_count = self
            .whisper_models
            .iter()
            .filter(|s| s.installed_path.is_some())
            .count();
        let dl_active_model = self.whisper_dl_model;
        let dl_progress = self.whisper_dl_progress;
        let (dl_got, dl_tot) = self.whisper_dl_bytes;

        let model_status_for = |m: WhisperModel| -> Option<&WhisperModelStatus> {
            self.whisper_models.iter().find(|s| s.model == m)
        };

        let build_model_row = |m: WhisperModel, cx: &mut Context<Self>| -> AnyElement {
            let st = model_status_for(m);
            let installed = st.is_some_and(|s| s.installed_path.is_some());
            let disk_size = st.and_then(|s| s.size_bytes);
            let is_selected = self.settings.whisper_model == m
                && self.settings.whisper_model_path.is_none();
            let is_downloading_this = dl_active_model == Some(m);
            let any_downloading = dl_active_model.is_some();

            div()
                .px_2p5()
                .py_1p5()
                .rounded(design::radius::SM)
                .bg(if is_selected {
                    design::chip::BLUE.bg
                } else {
                    design::surface::SUBSURFACE
                })
                .border(design::HAIRLINE)
                .border_color(if is_selected {
                    design::chip::BLUE.border
                } else {
                    design::ring::SUBTLE
                })
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(m.label()),
                                )
                                .when(is_selected, |el| {
                                    el.child(
                                        div()
                                            .px_1p5()
                                            .rounded(design::radius::XS)
                                            .bg(design::chip::BLUE.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::chip::BLUE.border)
                                            .text_xs()
                                            .text_color(design::chip::BLUE.fg)
                                            .child("Selected"),
                                    )
                                })
                                .child(
                                    div()
                                        .px_1p5()
                                        .rounded(design::radius::XS)
                                        .bg(if installed {
                                            design::chip::GREEN.bg
                                        } else {
                                            design::chip::NEUTRAL.bg
                                        })
                                        .border(design::HAIRLINE)
                                        .border_color(if installed {
                                            design::chip::GREEN.border
                                        } else {
                                            design::chip::NEUTRAL.border
                                        })
                                        .text_xs()
                                        .text_color(if installed {
                                            Hsla::from(design::chip::GREEN.fg)
                                        } else {
                                            muted
                                        })
                                        .child(if let Some(sz) = disk_size {
                                            format!("Installed · {}", format_bytes(sz))
                                        } else {
                                            "Not Downloaded".to_string()
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("{}  ·  {}", m.size_and_ram_label(), m.ggml_filename())),
                        )
                        .when(is_downloading_this, |el| {
                            let pct = (dl_progress * 100.0).round() as u32;
                            el.child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(4.0))
                                            .rounded(px(2.0))
                                            .bg(design::surface::WELL)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(dl_progress as f32))
                                                    .bg(rgb(0x3b82f6)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x93c5fd))
                                            .child(format!(
                                                "Downloading… {pct}% ({} / {})",
                                                format_bytes(dl_got),
                                                format_bytes(dl_tot)
                                            )),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child({
                            let b = Button::new(SharedString::from(format!("si-wmsel-{m:?}")))
                                .xsmall()
                                .label(if is_selected { "Active" } else { "Use" });
                            let b = if is_selected { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.whisper_model = m;
                                this.settings.whisper_model_path = None;
                                this.commit(cx);
                            }))
                        })
                        .when(is_downloading_this, |el| {
                            el.child(
                                Button::new(SharedString::from(format!("si-wmcancel-{m:?}")))
                                    .danger()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(flag) = &this.whisper_dl_cancel {
                                            flag.store(true, Ordering::Relaxed);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(!installed && !is_downloading_this, |el| {
                            el.child(
                                Button::new(SharedString::from(format!("si-wmdl-{m:?}")))
                                    .primary()
                                    .xsmall()
                                    .disabled(any_downloading)
                                    .label("Download")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_whisper_model_download(m, cx);
                                    })),
                            )
                        })
                        .when(installed && !is_downloading_this, |el| {
                            el.child(
                                Button::new(SharedString::from(format!("si-wmdel-{m:?}")))
                                    .ghost()
                                    .xsmall()
                                    .disabled(any_downloading)
                                    .label("Delete")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        match delete_whisper_model(m) {
                                            Ok(true) => {
                                                this.whisper_dl_error = None;
                                                this.settings_notice = Some(format!(
                                                    "Deleted Whisper model {}",
                                                    m.label()
                                                ));
                                                this.refresh_whisper_models(cx);
                                                this.refresh_versions(cx);
                                            }
                                            Ok(false) => {}
                                            Err(err) => {
                                                this.whisper_dl_error = Some(format!(
                                                    "Failed to delete model: {err}"
                                                ));
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element()
        };

        let std_rows: Vec<AnyElement> = WhisperModel::STANDARD
            .iter()
            .copied()
            .map(|m| build_model_row(m, cx))
            .collect();
        let reg_rows: Vec<AnyElement> = WhisperModel::REGIONAL
            .iter()
            .copied()
            .map(|m| build_model_row(m, cx))
            .collect();

        let whisper_card = self.section_box(
            "Local Whisper Model Manager, Silero VAD & wav2vec2 Forced Alignment",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!(
                                    "Installed: {whisper_installed_count} model{}  ·  Total disk usage: {}",
                                    if whisper_installed_count == 1 { "" } else { "s" },
                                    format_bytes(whisper_total_bytes)
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("si-wm-reveal")
                                        .outline()
                                        .xsmall()
                                        .label("Reveal Models Folder")
                                        .on_click(|_, _, _| {
                                            let dir = whisper_models_dir();
                                            let _ = std::fs::create_dir_all(&dir);
                                            crate::reveal_path_on_disk(&dir);
                                        }),
                                )
                                .when(whisper_installed_count > 0, |el| {
                                    let confirm = self.confirm_delete_all_whisper;
                                    if confirm {
                                        el.child(
                                            Button::new("si-wm-delall-yes")
                                                .danger()
                                                .xsmall()
                                                .label("Confirm Delete All")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.confirm_delete_all_whisper = false;
                                                    match delete_all_whisper_models() {
                                                        Ok(n) => {
                                                            this.settings_notice = Some(format!(
                                                                "Deleted {n} Whisper model(s)."
                                                            ));
                                                            this.refresh_whisper_models(cx);
                                                            this.refresh_versions(cx);
                                                        }
                                                        Err(err) => {
                                                            this.whisper_dl_error = Some(format!(
                                                                "Delete failed: {err}"
                                                            ));
                                                        }
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("si-wm-delall-no")
                                                .ghost()
                                                .xsmall()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.confirm_delete_all_whisper = false;
                                                    cx.notify();
                                                })),
                                        )
                                    } else {
                                        el.child(
                                            Button::new("si-wm-delall")
                                                .ghost()
                                                .xsmall()
                                                .disabled(dl_active_model.is_some())
                                                .label("Delete All Models")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.confirm_delete_all_whisper = true;
                                                    cx.notify();
                                                })),
                                        )
                                    }
                                }),
                        ),
                )
                .when_some(self.whisper_dl_error.clone(), |el, err| {
                    el.child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .rounded(design::radius::SM)
                            .bg(design::chip::RED.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::chip::RED.border)
                            .text_xs()
                            .text_color(design::chip::RED.fg)
                            .child(err),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child("STANDARD MODELS (MULTILINGUAL)"),
                )
                .child(div().flex().flex_col().gap_1().children(std_rows))
                .child(
                    div()
                        .pt_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child("REGIONAL MODELS (NORWEGIAN NB-WHISPER / SWEDISH KB-WHISPER)"),
                )
                .child(div().flex().flex_col().gap_1().children(reg_rows))
                .child(self.pill_row(
                    "Default Language",
                    {
                        let list = if self.whisper_show_all_langs {
                            WHISPER_LANGUAGES
                        } else {
                            WHISPER_LANGS
                        };
                        list.iter()
                            .copied()
                            .map(|(code, lbl)| {
                                let b = Button::new(SharedString::from(format!("si-wl-{code}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if self.settings.whisper_language == code {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.whisper_language = code.to_string();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain(std::iter::once(
                                Button::new("si-wl-more")
                                    .outline()
                                    .xsmall()
                                    .label(if self.whisper_show_all_langs {
                                        "Fewer Languages"
                                    } else {
                                        "All 30 Languages…"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.whisper_show_all_langs = !this.whisper_show_all_langs;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            ))
                            .collect()
                    },
                    cx,
                ))
                .child(self.pill_row(
                    "Speaker Style & Speed",
                    SubtitleSpeakerStyle::ALL
                        .iter()
                        .copied()
                        .map(|style| {
                            let b = Button::new(SharedString::from(format!("si-wsp-{style:?}")))
                                .xsmall()
                                .label(style.label());
                            let b = if self.settings.whisper_speaker_style == style {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.whisper_speaker_style = style;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .chain(std::iter::once({
                            let fast = self.settings.whisper_faster_transcription;
                            let b = Button::new("si-wfast").xsmall().label(if fast {
                                "Faster 30s Chunks: On"
                            } else {
                                "Faster 30s Chunks: Off"
                            });
                            let b = if fast { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_faster_transcription =
                                    !this.settings.whisper_faster_transcription;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }))
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(div().w(px(150.0)).text_xs().text_color(muted).child("Custom Vocabulary"))
                        .child(div().flex_1().child(Input::new(&self.whisper_vocab_input).small())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Container note: MP4/MOV embeds subtitles as mov_text; MKV/WebM preserves native SRT/ASS/WebVTT streams."),
                )
                .child(self.pill_row(
                    "Output Format",
                    TranscriptFormat::ALL
                        .iter()
                        .copied()
                        .map(|fmt| {
                            let b = Button::new(SharedString::from(format!("si-wf-{fmt:?}")))
                                .xsmall()
                                .label(fmt.label());
                            let b = if self.settings.whisper_format == fmt {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.whisper_format = fmt;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .chain(std::iter::once({
                            let tr = self.settings.whisper_translate_to_english;
                            let b = Button::new("si-wtr").xsmall().label("Translate → EN");
                            let b = if tr { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_translate_to_english =
                                    !this.settings.whisper_translate_to_english;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }))
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Max Subtitle Line Length",
                    vec![
                        Button::new("si-wml-dec")
                            .outline()
                            .xsmall()
                            .label("−2")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_max_line_length = this
                                    .settings
                                    .whisper_max_line_length
                                    .saturating_sub(2)
                                    .max(20);
                                this.commit(cx);
                            }))
                            .into_any_element(),
                        div()
                            .px_2()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{} chars", self.settings.whisper_max_line_length))
                            .into_any_element(),
                        Button::new("si-wml-inc")
                            .outline()
                            .xsmall()
                            .label("+2")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_max_line_length =
                                    (this.settings.whisper_max_line_length + 2).min(80);
                                this.commit(cx);
                            }))
                            .into_any_element(),
                    ],
                    cx,
                ))
                .child(self.pill_row(
                    "Silero VAD",
                    vec![
                        {
                            let en = self.settings.whisper_vad_enabled;
                            let b = Button::new("si-vad-en").xsmall().label(if en {
                                "VAD Gating: On"
                            } else {
                                "VAD Gating: Off"
                            });
                            let b = if en { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_vad_enabled =
                                    !this.settings.whisper_vad_enabled;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let active = (self.settings.whisper_vad_threshold - 0.30).abs() < 0.05;
                            let b = Button::new("si-vad-t30").xsmall().label("Sens. 0.30");
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_vad_threshold = 0.30;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let active = (self.settings.whisper_vad_threshold - 0.50).abs() < 0.05;
                            let b = Button::new("si-vad-t50").xsmall().label("Balanced 0.50");
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_vad_threshold = 0.50;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let active = (self.settings.whisper_vad_threshold - 0.70).abs() < 0.05;
                            let b = Button::new("si-vad-t70").xsmall().label("Strict 0.70");
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.whisper_vad_threshold = 0.70;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                .child(self.pill_row(
                    "VAD Timing",
                    vec![
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Min Speech:")
                            .into_any_element(),
                        {
                            let cur = self.settings.whisper_vad_min_speech_ms;
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .children([100u32, 250, 500].into_iter().map(|ms| {
                                    let b = Button::new(SharedString::from(format!("si-vad-sp-{ms}")))
                                        .xsmall()
                                        .label(format!("{ms}ms"));
                                    let b = if cur == ms { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.whisper_vad_min_speech_ms = ms;
                                        this.commit(cx);
                                    }))
                                }))
                                .into_any_element()
                        },
                        div()
                            .ml_2()
                            .text_xs()
                            .text_color(muted)
                            .child("Min Silence:")
                            .into_any_element(),
                        {
                            let cur = self.settings.whisper_vad_min_silence_ms;
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .children([100u32, 300, 600].into_iter().map(|ms| {
                                    let b = Button::new(SharedString::from(format!("si-vad-si-{ms}")))
                                        .xsmall()
                                        .label(format!("{ms}ms"));
                                    let b = if cur == ms { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.whisper_vad_min_silence_ms = ms;
                                        this.commit(cx);
                                    }))
                                }))
                                .into_any_element()
                        },
                    ],
                    cx,
                ))
                .child(self.pill_row(
                    "wav2vec2 Alignment",
                    vec![{
                        let en = self.settings.wav2vec2_enabled;
                        let b = Button::new("si-w2v-en").xsmall().label(if en {
                            "Word-Level CTC Alignment: On"
                        } else {
                            "Word-Level CTC Alignment: Off"
                        });
                        let b = if en { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.wav2vec2_enabled = !this.settings.wav2vec2_enabled;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }],
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .pt_1()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Whisper GGML Model File (.bin)"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(model_display),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("si-wmodel-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose .bin…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_binary_override(
                                                "Select Whisper GGML Model (.bin)",
                                                BinaryOverrideTarget::WhisperModel,
                                                cx,
                                            );
                                        })),
                                )
                                .when(self.settings.whisper_model_path.is_some(), |el| {
                                    el.child(
                                        Button::new("si-wmodel-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_binary_override(
                                                    BinaryOverrideTarget::WhisperModel,
                                                    None,
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Silero VAD Model (bundled ggml-silero-v6.2.0.bin)"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(if self.binaries.silero_vad.is_some() {
                                            Hsla::from(rgb(0x86efac))
                                        } else {
                                            fg
                                        })
                                        .child(silero_display),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("si-vad-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Override…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_binary_override(
                                                "Select Silero VAD GGML Model (.bin)",
                                                BinaryOverrideTarget::SileroVad,
                                                cx,
                                            );
                                        })),
                                )
                                .when(self.settings.silero_vad_model_override.is_some(), |el| {
                                    el.child(
                                        Button::new("si-vad-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Reset")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_binary_override(
                                                    BinaryOverrideTarget::SileroVad,
                                                    None,
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("wav2vec2 / MMS Model Folder (Candle pure-Rust)"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(if self.cached_w2v_model.is_some() {
                                            Hsla::from(rgb(0x86efac))
                                        } else {
                                            muted
                                        })
                                        .child(w2v_display),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("si-w2v-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose Folder…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder(
                                                "Select HuggingFace wav2vec2 Model Directory",
                                                FolderTarget::Wav2Vec2Model,
                                                cx,
                                            );
                                        })),
                                )
                                .when(self.settings.wav2vec2_model_dir.is_some(), |el| {
                                    el.child(
                                        Button::new("si-w2v-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.wav2vec2_model_dir = None;
                                                this.commit(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(auto_transcribe_card)
            .child(whisper_card)
            .into_any_element()
    }

    fn render_ocr_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let tess_status_label = match self.binaries.tesseract.as_deref() {
            Some(bin) => {
                let ver = self
                    .versions
                    .tesseract
                    .as_deref()
                    .unwrap_or("installed");
                format!("Tesseract: {ver} ({})", bin.display())
            }
            None => "Tesseract not found on PATH — configure path in Tools & Diagnostics".into(),
        };
        let tess_ok = self.binaries.tesseract.is_some();
        let ocr_card = self.section_box(
            "Bitmap Subtitle OCR (Tesseract)",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(if tess_ok { rgb(0x86efac) } else { rgb(0xfcd34d) })
                        .child(tess_status_label),
                )
                .child(self.pill_row(
                    "Default OCR Language",
                    {
                        let filtered_cached: Vec<String> = self
                            .cached_tesseract_langs
                            .iter()
                            .filter(|c| !is_non_text_tesseract_model(c))
                            .cloned()
                            .collect();
                        let langs: Vec<String> = if !filtered_cached.is_empty() {
                            filtered_cached
                        } else {
                            OCR_LANGS.iter().map(|(c, _)| (*c).to_string()).collect()
                        };
                        langs
                            .into_iter()
                            .map(|code| {
                                let disp = tesseract_language_display_name(&code);
                                let active = self.settings.ocr_language == code;
                                let b = Button::new(SharedString::from(format!("si-ocr-{code}")))
                                    .xsmall()
                                    .label(format!("{disp} ({code})"));
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.ocr_language = code.clone();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect()
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Used by PGS/DVD bitmap OCR when the subtitle stream does not declare an installed language."),
                        )
                        .child(
                            Button::new("si-ocr-tessdata")
                                .outline()
                                .xsmall()
                                .label("Reveal Tessdata Folder")
                                .on_click(cx.listener(|this, _, _, _| {
                                    let dir = find_tesseract_tessdata_dir(
                                        this.binaries.tesseract.as_deref(),
                                    )
                                    .or_else(user_tesseract_tessdata_dir);
                                    if let Some(d) = dir {
                                        let _ = std::fs::create_dir_all(&d);
                                        crate::reveal_path_on_disk(&d);
                                    }
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(ocr_card).into_any_element()
    }

    fn run_mcp_self_test(&mut self, cx: &mut Context<Self>) {
        let Some(bin) = self.binaries.mcp_server.clone() else {
            self.mcp_test_report = Some(McpSelfTestReport {
                ok: false,
                binary_path: PathBuf::from("aagedal-media-converter-mcp"),
                protocol_version: None,
                server_version: None,
                tool_count: 0,
                latency_ms: 0,
                message: "aagedal-media-converter-mcp binary was not found. Build with `cargo build --release -p amc-mcp` or set AMC_MCP_PATH.".into(),
            });
            cx.notify();
            return;
        };
        if self.mcp_test_running {
            return;
        }
        self.mcp_test_running = true;
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let report = probe_mcp_server(&bin);
            let _ = tx.send(report);
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(25))
                    .await;
                match rx.try_recv() {
                    Ok(report) => {
                        let _ = this.update(cx, |view, cx| {
                            view.mcp_test_running = false;
                            view.mcp_test_report = Some(report);
                            cx.notify();
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |view, cx| {
                            view.mcp_test_running = false;
                            view.settings_notice = Some(
                                "MCP self-test worker terminated unexpectedly.".to_string(),
                            );
                            cx.notify();
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        })
        .detach();
    }

    fn render_agent_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono_font = cx.theme().mono_font_family.clone();

        let mcp_path = self
            .binaries
            .mcp_server
            .clone()
            .unwrap_or_else(|| PathBuf::from("aagedal-media-converter-mcp"));
        let mcp_found = self.binaries.mcp_server.is_some();
        let selected_client = self.selected_mcp_client;
        let config_snippet = selected_client.generate_config(&mcp_path);

        let status_card = self.section_box(
            "Local MCP Server (AI Agent Integration)",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Expose Aagedal Media Converter's 42 media automation tools (probing, planning, async batch jobs, analytics, transcription, subtitle embedding, MXF/DCP/IMF, and downloads) to local MCP clients over JSON-RPC stdio."),
                )
                .child(
                    div()
                        .p_2()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if mcp_found {
                                            rgb(0x86efac)
                                        } else {
                                            rgb(0xfde047)
                                        })
                                        .child(if mcp_found {
                                            "MCP Helper Binary Detected"
                                        } else {
                                            "MCP Helper Binary Not Found (using PATH fallback)"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono_font.clone())
                                        .text_color(fg)
                                        .truncate()
                                        .child(mcp_path.display().to_string()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let p = mcp_path.display().to_string();
                                    Button::new("s-mcp-copy-path")
                                        .ghost()
                                        .xsmall()
                                        .label("Copy Path")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                p.clone(),
                                            ));
                                            this.settings_notice =
                                                Some("Copied MCP server path to clipboard.".into());
                                            cx.notify();
                                        }))
                                })
                                .when(mcp_found, |el| {
                                    let reveal_path = mcp_path.clone();
                                    el.child(
                                        Button::new("s-mcp-reveal-helper")
                                            .ghost()
                                            .xsmall()
                                            .label("Reveal Helper")
                                            .on_click(move |_, _, _| {
                                                crate::reveal_path_on_disk(&reveal_path);
                                            }),
                                    )
                                })
                                .child(
                                    Button::new("s-mcp-test")
                                        .primary()
                                        .xsmall()
                                        .disabled(self.mcp_test_running)
                                        .label(if self.mcp_test_running {
                                            "Testing..."
                                        } else {
                                            "Test MCP Server"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_mcp_self_test(cx);
                                        })),
                                ),
                        ),
                )
                .when_some(self.mcp_test_report.clone(), |el, rep| {
                    let tint = if rep.ok {
                        design::banner::SUCCESS
                    } else {
                        design::banner::DANGER
                    };
                    el.child(
                        div()
                            .p_2()
                            .rounded(design::radius::SM)
                            .bg(tint.bg)
                            .border(design::HAIRLINE)
                            .border_color(tint.border)
                            .text_xs()
                            .text_color(tint.fg)
                            .child(rep.message),
                    )
                })
                .into_any_element(),
            cx,
        );

        let snippet_for_copy = config_snippet.clone();
        let config_card = self.section_box(
            "MCP Client Setup Snippets",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(McpClientKind::ALL.iter().copied().enumerate().map(|(i, c)| {
                            let active = selected_client == c;
                            let b = Button::new(("s-mcp-client", i))
                                .xsmall()
                                .label(c.label());
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_mcp_client = c;
                                cx.notify();
                            }))
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(selected_client.config_hint()),
                )
                .child(
                    div()
                        .p_3()
                        .rounded(design::radius::SM)
                        .bg(design::surface::WELL)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .shadow(design::shadow::well_inset())
                        .font_family(mono_font.clone())
                        .text_xs()
                        .text_color(rgb(0xdbeafe))
                        .child(config_snippet),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("s-mcp-copy-config")
                                .primary()
                                .xsmall()
                                .label("Copy Configuration")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        snippet_for_copy.clone(),
                                    ));
                                    this.settings_notice = Some(format!(
                                        "Copied {} MCP configuration to clipboard.",
                                        selected_client.label()
                                    ));
                                    cx.notify();
                                })),
                        )
                        .when_some(self.settings_notice.clone(), |el, note| {
                            el.child(div().text_xs().text_color(rgb(0x86efac)).child(note))
                        }),
                )
                .into_any_element(),
            cx,
        );

        let access_card = self.section_box(
            "Agent Access Policy & Approved Source Folders",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Local MCP Access",
                    vec![{
                        let on = self.settings.mcp_enabled;
                        let b = Button::new("s-mcp-enabled").xsmall().label(if on {
                            "MCP Access: Enabled"
                        } else {
                            "MCP Access: Disabled"
                        });
                        let b = if on { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.mcp_enabled = !this.settings.mcp_enabled;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }],
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(if self.settings.mcp_approved_folders.is_empty() {
                                    "Approved Source Folders: Unrestricted (add folders to restrict agent read access)."
                                } else {
                                    "Approved Source Folders (agents may only read media inside these directories):"
                                }),
                        )
                        .child(
                            Button::new("s-mcp-add-folder")
                                .outline()
                                .xsmall()
                                .label("+ Add Folder…")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.spawn(async move |entity, cx| {
                                        let picked = cx
                                            .background_executor()
                                            .spawn(async move {
                                                rfd::FileDialog::new()
                                                    .set_title("Approve Source Folder for MCP Agents")
                                                    .pick_folder()
                                            })
                                            .await;
                                        if let Some(dir) = picked {
                                            let _ = entity.update(cx, |v, cx| {
                                                if !v.settings.mcp_approved_folders.contains(&dir) {
                                                    v.settings.mcp_approved_folders.push(dir);
                                                    v.commit(cx);
                                                }
                                            });
                                        }
                                    })
                                    .detach();
                                })),
                        ),
                )
                .children(self.settings.mcp_approved_folders.iter().enumerate().map(|(idx, dir)| {
                    let path_str = dir.display().to_string();
                    div()
                        .px_2p5()
                        .py_1()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono_font.clone())
                                .text_color(fg)
                                .truncate()
                                .child(path_str),
                        )
                        .child(
                            Button::new(("s-mcp-rm-dir", idx))
                                .ghost()
                                .xsmall()
                                .label("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if idx < this.settings.mcp_approved_folders.len() {
                                        this.settings.mcp_approved_folders.remove(idx);
                                        this.commit(cx);
                                    }
                                })),
                        )
                }))
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(status_card)
            .child(access_card)
            .child(config_card)
            .into_any_element()
    }

    fn render_tools_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        struct ToolRow {
            id: &'static str,
            name: &'static str,
            path: Option<String>,
            version: Option<String>,
            override_target: Option<BinaryOverrideTarget>,
            is_overridden: bool,
        }

        let whisper_status_path = self
            .binaries
            .whisper
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| {
                self.versions
                    .ffmpeg_whisper_ok
                    .then(|| "Built-in FFmpeg af_whisper filter (bundled)".to_string())
            });

        let rows: Vec<ToolRow> = vec![
            ToolRow {
                id: "ffmpeg",
                name: "ffmpeg",
                path: self
                    .binaries
                    .ffmpeg
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ffmpeg.clone(),
                override_target: Some(BinaryOverrideTarget::Ffmpeg),
                is_overridden: self.settings.ffmpeg_path_override.is_some(),
            },
            ToolRow {
                id: "ffprobe",
                name: "ffprobe",
                path: self
                    .binaries
                    .ffprobe
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ffprobe.clone(),
                override_target: Some(BinaryOverrideTarget::Ffprobe),
                is_overridden: self.settings.ffprobe_path_override.is_some(),
            },
            ToolRow {
                id: "raw2bmx",
                name: "raw2bmx (bmxtools)",
                path: self
                    .binaries
                    .raw2bmx
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.raw2bmx.clone(),
                override_target: Some(BinaryOverrideTarget::Raw2bmx),
                is_overridden: self.settings.raw2bmx_path_override.is_some(),
            },
            ToolRow {
                id: "bmxtranswrap",
                name: "bmxtranswrap (bmxtools)",
                path: self
                    .binaries
                    .bmxtranswrap
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.bmxtranswrap.clone(),
                override_target: Some(BinaryOverrideTarget::Bmxtranswrap),
                is_overridden: self.settings.bmxtranswrap_path_override.is_some(),
            },
            ToolRow {
                id: "mxf2raw",
                name: "mxf2raw (bmxtools)",
                path: self
                    .binaries
                    .mxf2raw
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.mxf2raw.clone(),
                override_target: Some(BinaryOverrideTarget::Mxf2raw),
                is_overridden: self.settings.mxf2raw_path_override.is_some(),
            },
            ToolRow {
                id: "libmpv",
                name: "libmpv (embedded preview)",
                path: if self.libmpv_ok {
                    #[cfg(target_os = "macos")]
                    let detail = "Loaded via runtime FFI (Metal/MoltenVK EDR + SW fallback)";
                    #[cfg(not(target_os = "macos"))]
                    let detail = "Loaded via runtime FFI (MPV_RENDER_API_TYPE_SW)";
                    Some(detail.to_string())
                } else {
                    None
                },
                version: None,
                override_target: None,
                is_overridden: false,
            },
            ToolRow {
                id: "mpv",
                name: "mpv CLI",
                path: self.binaries.mpv.as_ref().map(|p| p.display().to_string()),
                version: self.versions.mpv.clone(),
                override_target: Some(BinaryOverrideTarget::Mpv),
                is_overridden: self.settings.mpv_path_override.is_some(),
            },
            ToolRow {
                id: "ytdlp",
                name: "yt-dlp (web downloads)",
                path: self
                    .binaries
                    .yt_dlp
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ytdlp.clone(),
                override_target: Some(BinaryOverrideTarget::YtDlp),
                is_overridden: self.settings.ytdlp_path_override.is_some(),
            },
            ToolRow {
                id: "ytdlp-rs",
                name: "yt-dlp-rs (native Rust downloader)",
                path: self
                    .binaries
                    .yt_dlp_rs
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ytdlp_rs.clone(),
                override_target: Some(BinaryOverrideTarget::YtDlpRs),
                is_overridden: self.settings.ytdlp_rs_path_override.is_some(),
            },
            ToolRow {
                id: "deno",
                name: "deno (yt-dlp JS runtime)",
                path: self
                    .binaries
                    .deno
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.deno.clone(),
                override_target: Some(BinaryOverrideTarget::Deno),
                is_overridden: self.settings.deno_path_override.is_some(),
            },
            ToolRow {
                id: "whisper",
                name: "whisper (speech-to-text)",
                path: whisper_status_path,
                version: self.versions.whisper.clone(),
                override_target: Some(BinaryOverrideTarget::Whisper),
                is_overridden: self.settings.whisper_path_override.is_some(),
            },
            ToolRow {
                id: "silero_vad",
                name: "Silero VAD model (ggml)",
                path: self
                    .binaries
                    .silero_vad
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self
                    .cached_silero_size_kb
                    .map(|kb| format!("{kb} KB GGML model")),
                override_target: Some(BinaryOverrideTarget::SileroVad),
                is_overridden: self.settings.silero_vad_model_override.is_some(),
            },
            ToolRow {
                id: "wav2vec2",
                name: "wav2vec2 forced aligner (Candle)",
                path: Some(
                    self.cached_w2v_model
                        .as_ref()
                        .map(|p| format!("Built-in Candle engine · Model: {}", p.display()))
                        .unwrap_or_else(|| {
                            "Built-in Candle engine ready (select model folder in Settings → Transcription)"
                                .to_string()
                        }),
                ),
                version: Some("Pure-Rust Wav2Vec2ForCTC + Viterbi CTC aligner".to_string()),
                override_target: None,
                is_overridden: false,
            },
            ToolRow {
                id: "rclone",
                name: "rclone (cloud delivery)",
                path: self
                    .binaries
                    .rclone
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.rclone.clone(),
                override_target: Some(BinaryOverrideTarget::Rclone),
                is_overridden: self.settings.rclone_path_override.is_some(),
            },
            ToolRow {
                id: "tesseract",
                name: "tesseract (PGS / VOBSUB bitmap subtitle OCR)",
                path: self
                    .binaries
                    .tesseract
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.tesseract.clone(),
                override_target: Some(BinaryOverrideTarget::Tesseract),
                is_overridden: self.settings.tesseract_path_override.is_some(),
            },
            ToolRow {
                id: "mkvextract",
                name: "mkvextract (embedded DVD VOBSUB extraction)",
                path: self
                    .binaries
                    .mkvextract
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self
                    .tool_diagnostics
                    .iter()
                    .find(|d| d.id == "mkvextract")
                    .and_then(|d| d.version.clone()),
                override_target: None,
                is_overridden: false,
            },
            ToolRow {
                id: "avmenc",
                name: "avmenc (experimental AV2 encoder)",
                path: self
                    .binaries
                    .avmenc
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.avmenc.clone(),
                override_target: Some(BinaryOverrideTarget::Avmenc),
                is_overridden: self.settings.avmenc_path_override.is_some(),
            },
            ToolRow {
                id: "avmdec",
                name: "avmdec (experimental AV2 decoder)",
                path: self
                    .binaries
                    .avmdec
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.avmdec.clone(),
                override_target: Some(BinaryOverrideTarget::Avmdec),
                is_overridden: self.settings.avmdec_path_override.is_some(),
            },
            ToolRow {
                id: "ssimulacra2",
                name: "ssimulacra2_rs (perceptual quality analytics)",
                path: self
                    .binaries
                    .ssimulacra2
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ssimulacra2.clone(),
                override_target: Some(BinaryOverrideTarget::Ssimulacra2),
                is_overridden: self.settings.ssimulacra2_path_override.is_some(),
            },
            {
                let (backend_path, helpers) = if let Some(cap) = &self.cached_capture_caps {
                    let bp = cap
                        .gpu_screen_recorder
                        .as_ref()
                        .or(cap.wl_screenrec.as_ref())
                        .or(cap.wf_recorder.as_ref())
                        .or(cap.ffmpeg.as_ref())
                        .map(|p| p.display().to_string());
                    #[cfg(target_os = "macos")]
                    let h = format!(
                        "Backend: {} · Preview (screencapture): {}",
                        cap.preferred_backend()
                            .map(|b| b.label())
                            .unwrap_or("None"),
                        if cap.can_preview() { "yes" } else { "no" },
                    );
                    #[cfg(not(target_os = "macos"))]
                    let h = format!(
                        "Backend: {} · Region (slurp): {} · Preview (grim): {}",
                        cap.preferred_backend()
                            .map(|b| b.label())
                            .unwrap_or("None"),
                        if cap.slurp.is_some() { "yes" } else { "no" },
                        if cap.grim.is_some() { "yes" } else { "no" },
                    );
                    (bp, Some(h))
                } else {
                    (None, Some("Scanning screen capture backends…".to_string()))
                };
                ToolRow {
                    id: "screen_capture",
                    name: "Screen Capture backend",
                    path: backend_path,
                    version: helpers,
                    override_target: None,
                    is_overridden: false,
                }
            },
        ];

        let cfg_path = AppSettings::config_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Unavailable".to_string());

        let caps_summary = format!(
            "FFmpeg built-in filters:  af_whisper: {}  ·  libvmaf: {}",
            if self.versions.ffmpeg_whisper_ok {
                "enabled"
            } else {
                "absent"
            },
            if self.versions.ffmpeg_vmaf_ok {
                "enabled"
            } else {
                "absent"
            }
        );

        let tools_box = self.section_box(
            "Bundled & System Media Tools",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_xs().text_color(rgb(0x93c5fd)).child(caps_summary))
                .children(rows.into_iter().map(|row| {
                    let ok = row.path.is_some();
                    let target = row.override_target;
                    let row_name = row.name;
                    div()
                        .p_2()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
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
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child(row.name),
                                        )
                                        .when(row.is_overridden, |el| {
                                            el.child(
                                                div()
                                                    .px_1()
                                                    .rounded(px(4.0))
                                                    .bg(rgba(0x2563eb44))
                                                    .text_xs()
                                                    .text_color(rgb(0x93c5fd))
                                                    .child("Custom Path"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if ok {
                                                    rgb(0x86efac)
                                                } else {
                                                    rgb(0xfca5a5)
                                                })
                                                .child(if ok { "Detected" } else { "Not Found" }),
                                        )
                                        .when(!ok, |el| {
                                            let jump_tab = match row.id {
                                                "ytdlp" | "ytdlp-rs" | "deno" => {
                                                    Some(SettingsTab::Downloads)
                                                }
                                                "whisper" | "silero_vad" | "wav2vec2" => {
                                                    Some(SettingsTab::Transcription)
                                                }
                                                "rclone" => Some(SettingsTab::Upload),
                                                "tesseract" => Some(SettingsTab::Ocr),
                                                "ssimulacra2" => Some(SettingsTab::Analytics),
                                                "amc-mcp" => Some(SettingsTab::AgentAccess),
                                                "bmxtranswrap" | "raw2bmx" | "mxf2raw"
                                                | "avmenc" | "avmdec" => Some(SettingsTab::Presets),
                                                _ => None,
                                            };
                                            el.when_some(jump_tab, |el, target_tab| {
                                                el.child(
                                                    Button::new(SharedString::from(format!(
                                                        "tool-cfg-{}",
                                                        row.id
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Configure →")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.tab = target_tab;
                                                        cx.notify();
                                                    })),
                                                )
                                            })
                                        })
                                        .when_some(target, |el, tgt| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "tool-ov-{}",
                                                    row.id
                                                )))
                                                .outline()
                                                .xsmall()
                                                .label("Override…")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.pick_binary_override(row_name, tgt, cx);
                                                })),
                                            )
                                            .when(row.is_overridden, |el| {
                                                el.child(
                                                    Button::new(SharedString::from(format!(
                                                        "tool-clr-{}",
                                                        row.id
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Reset")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_binary_override(tgt, None, cx);
                                                    })),
                                                )
                                            })
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(muted)
                                .child(
                                    row.path
                                        .unwrap_or_else(|| "Install or set AMC_*_PATH".into()),
                                ),
                        )
                        .when_some(row.version, |el, v| {
                            el.child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(rgb(0x93c5fd))
                                    .truncate()
                                    .child(v),
                            )
                        })
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .pt_2()
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono)
                                .text_color(muted)
                                .child(format!("Config: {cfg_path}")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("export-settings-snap")
                                        .outline()
                                        .xsmall()
                                        .label("Export Settings…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_settings_snapshot_dialog(cx);
                                        })),
                                )
                                .child(
                                    Button::new("import-settings-snap")
                                        .outline()
                                        .xsmall()
                                        .label("Import Settings…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.import_settings_snapshot_dialog(cx);
                                        })),
                                )
                                .child(
                                    Button::new("copy-diag-report")
                                        .outline()
                                        .xsmall()
                                        .label("Copy Diagnostics")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let report = format_diagnostics_report(
                                                &this.tool_diagnostics,
                                                &this.model_diagnostics,
                                            );
                                            cx.write_to_clipboard(ClipboardItem::new_string(report));
                                            this.settings_notice = Some(
                                                "Copied tool & model diagnostics report to clipboard."
                                                    .into(),
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("redetect-tools")
                                        .outline()
                                        .xsmall()
                                        .label("Re-Detect Binaries")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.binaries =
                                                MediaBinaries::discover_from_settings(&this.settings);
                                            cx.emit(SettingsEvent::RedetectBinaries);
                                            this.refresh_versions(cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .when_some(self.settings_notice.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(rgb(0x93c5fd)).child(msg))
                })
                .when(!self.tool_diagnostics.is_empty(), |el| {
                    let diags = self.tool_diagnostics.clone();
                    let unhealthy_count = diags
                        .iter()
                        .filter(|d| d.path.is_some() && !d.is_healthy())
                        .count();
                    el.child(
                        div()
                            .mt_2()
                            .p_2p5()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(if unhealthy_count > 0 {
                                design::banner::WARNING.border
                            } else {
                                design::ring::SUBTLE
                            })
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .child("Binary Architecture & Health Diagnostics"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if unhealthy_count > 0 {
                                                rgb(0xfde047)
                                            } else {
                                                rgb(0x86efac)
                                            })
                                            .child(if unhealthy_count > 0 {
                                                format!("{unhealthy_count} issue(s) detected")
                                            } else {
                                                format!(
                                                    "{}/{} binaries healthy",
                                                    diags.iter().filter(|d| d.is_healthy()).count(),
                                                    diags.len()
                                                )
                                            }),
                                    ),
                            )
                            .children(diags.into_iter().map(|d| {
                                let healthy = d.is_healthy();
                                let present = d.path.is_some();
                                let status_color = if healthy {
                                    rgb(0x86efac)
                                } else if present {
                                    rgb(0xfde047)
                                } else {
                                    rgb(0x94949e)
                                };
                                let status_text = if healthy {
                                    format!("OK · {}", d.architecture)
                                } else if let Some(ref fail) = d.failure {
                                    format!("Issue · {fail}")
                                } else if !present {
                                    "Not installed".to_string()
                                } else if !d.executable {
                                    "Not executable".to_string()
                                } else if !d.compatible {
                                    format!("Incompatible arch ({})", d.architecture)
                                } else {
                                    d.architecture.clone()
                                };
                                let detail = d
                                    .note
                                    .clone()
                                    .or_else(|| d.version.clone())
                                    .or_else(|| d.path.as_ref().map(|p| p.display().to_string()));
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(div().text_color(fg).child(d.name))
                                            .when_some(detail, |row, text| {
                                                row.child(
                                                    div()
                                                        .text_color(muted)
                                                        .truncate()
                                                        .child(text),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(status_color)
                                            .child(status_text),
                                    )
                            })),
                    )
                })
                .when(!self.model_diagnostics.is_empty(), |el| {
                    let models = self.model_diagnostics.clone();
                    el.child(
                        div()
                            .mt_2()
                            .p_2p5()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Local AI / Speech Model Diagnostics"),
                            )
                            .children(models.into_iter().map(|m| {
                                let size_lbl = m
                                    .size_bytes
                                    .map(format_bytes)
                                    .unwrap_or_else(|| "—".to_string());
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(div().text_color(fg).child(m.name))
                                            .child(
                                                div()
                                                    .text_color(muted)
                                                    .truncate()
                                                    .child(m.message),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(if m.available {
                                                rgb(0x86efac)
                                            } else {
                                                rgb(0xfca5a5)
                                            })
                                            .child(if m.available {
                                                format!("Ready ({size_lbl})")
                                            } else {
                                                "Missing".to_string()
                                            }),
                                    )
                            })),
                    )
                })
                .child({
                    let caps = &self.versions.ffmpeg_caps;
                    let cap_badges: [(&str, bool); 15] = [
                        ("libx264", caps.libx264),
                        ("libx265", caps.libx265),
                        ("SVT-AV1", caps.libsvtav1),
                        ("VP9", caps.libvpx_vp9),
                        ("ProRes", caps.prores_ks),
                        ("H.264 NVENC", caps.h264_nvenc),
                        ("HEVC NVENC", caps.hevc_nvenc),
                        ("H.264 VAAPI", caps.h264_vaapi),
                        ("HEVC VAAPI", caps.hevc_vaapi),
                        ("H.264 VideoToolbox", caps.h264_videotoolbox),
                        ("HEVC VideoToolbox", caps.hevc_videotoolbox),
                        ("libvmaf", caps.libvmaf),
                        ("XPSNR", caps.xpsnr_filter),
                        ("af_whisper", caps.whisper_filter),
                        ("loudnorm", caps.loudnorm_filter),
                    ];
                    div()
                        .pt_2()
                        .border_t(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child("FFMPEG ENCODER & FILTER CAPABILITIES"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .children(cap_badges.into_iter().map(|(label, ok)| {
                                    let tint = if ok {
                                        design::chip::GREEN
                                    } else {
                                        design::chip::NEUTRAL
                                    };
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(design::radius::XS)
                                        .bg(tint.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(tint.border)
                                        .text_xs()
                                        .text_color(if ok {
                                            Hsla::from(tint.fg)
                                        } else {
                                            muted
                                        })
                                        .child(if ok {
                                            format!("✓ {label}")
                                        } else {
                                            format!("· {label}")
                                        })
                                })),
                        )
                })
                .into_any_element(),
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(tools_box)
            .into_any_element()
    }

    fn render_updates_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let updates_card = self.section_box(
            "Application Updates",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(format!(
                                            "Current Version: v{}",
                                            env!("CARGO_PKG_VERSION")
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Checks GitHub Releases on demand (no background telemetry)."),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("t-check-updates")
                                        .primary()
                                        .xsmall()
                                        .disabled(self.update_check_running)
                                        .label(if self.update_check_running {
                                            "Checking…"
                                        } else {
                                            "Check for Updates"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.check_for_updates(cx);
                                        })),
                                )
                                .child(
                                    Button::new("t-open-releases")
                                        .outline()
                                        .xsmall()
                                        .label("GitHub Releases")
                                        .on_click(|_, _, cx| {
                                            cx.open_url("https://github.com/aagedal/aagedal-media-converter-rs/releases");
                                        }),
                                ),
                        ),
                )
                .child(self.pill_row(
                    "Auto-Check",
                    std::iter::once({
                        let on = self.settings.auto_check_updates;
                        let b = Button::new("t-auto-upd").xsmall().label(if on {
                            "Check Automatically: On"
                        } else {
                            "Check Automatically: Off"
                        });
                        let b = if on { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.auto_check_updates = !this.settings.auto_check_updates;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .chain(UpdateCheckFrequency::ALL.iter().copied().map(|freq| {
                        let active = self.settings.update_check_frequency == freq;
                        let b = Button::new(SharedString::from(format!("t-upd-f-{freq:?}")))
                            .xsmall()
                            .disabled(!self.settings.auto_check_updates)
                            .label(freq.label());
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.update_check_frequency = freq;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }))
                    .collect(),
                    cx,
                ))
                .when_some(self.settings.last_update_check_utc, |el, ts| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Last checked: {} UTC", format_utc_timestamp(ts))),
                    )
                })
                .when_some(self.update_check_result.clone(), |el, res| match res {
                    Ok(info) => {
                        let tint = if info.update_available {
                            design::chip::AMBER
                        } else {
                            design::chip::GREEN
                        };
                        let rel_url = info.release_url.clone();
                        el.child(
                            div()
                                .p_2()
                                .rounded(design::radius::SM)
                                .bg(tint.bg)
                                .border(design::HAIRLINE)
                                .border_color(tint.border)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tint.fg)
                                                .child(if info.update_available {
                                                    format!(
                                                        "Update available: v{} (installed: v{})",
                                                        info.latest_version, info.current_version
                                                    )
                                                } else {
                                                    format!(
                                                        "Up to date (latest release: v{})",
                                                        info.latest_version
                                                    )
                                                }),
                                        )
                                        .when(info.update_available, |el| {
                                            el.child(
                                                Button::new("t-open-new-rel")
                                                    .primary()
                                                    .xsmall()
                                                    .label("Download Release")
                                                    .on_click(move |_, _, cx| {
                                                        cx.open_url(&rel_url);
                                                    }),
                                            )
                                        }),
                                )
                                .when_some(info.release_notes, |el, notes| {
                                    let snippet: String = notes.chars().take(240).collect();
                                    el.child(div().text_xs().text_color(muted).child(snippet))
                                }),
                        )
                    }
                    Err(err) => el.child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(design::radius::SM)
                            .bg(design::chip::NEUTRAL.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::chip::NEUTRAL.border)
                            .text_xs()
                            .text_color(muted)
                            .child(err),
                    ),
                })
                .into_any_element(),
            cx,
        );
        div().flex().flex_col().gap_3().child(updates_card).into_any_element()
    }
}

#[derive(Clone, Copy)]
enum FolderTarget {
    Output,
    Download,
    Watch,
    Wav2Vec2Model,
    Screenshot,
    SettingsSync,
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
                        div()
                            .w(px(224.0))
                            .flex_shrink_0()
                            .h_full()
                            .bg(design::surface::PANEL)
                            .border_r(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::plane_right())
                            .flex()
                            .flex_col()
                            .child(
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
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.search_query.clear();
                                                    this.search_input.update(cx, |inp, cx| {
                                                        inp.set_value(String::new(), window, cx);
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("settings-sidebar-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .px_2()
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
                                                    .justify_start()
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
                                                    .child(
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
                                                            .child(
                                                                t.label_for(
                                                                    self.settings.app_language,
                                                                ),
                                                            ),
                                                    ),
                                            )
                                            .when_some(matched_term, |el, term| {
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
    fn settings_tab_search_matches_relevant_tabs() {
        assert_eq!(SettingsTab::ALL.len(), 21);
        assert!(SettingsTab::AgentAccess.matches_query("mcp").is_some());
        assert!(SettingsTab::Shortcuts.matches_query("azerty").is_some());
        assert!(SettingsTab::Presets.matches_query("av2").is_some());
        assert!(SettingsTab::AudioWaveform.matches_query("visualizer").is_some());
        assert!(SettingsTab::Analytics.matches_query("vmaf").is_some());
        assert!(SettingsTab::ToolDiagnostics.matches_query("xpsnr").is_some());
        assert!(
            SettingsTab::General
                .matches_query("nonexistent_xyz_setting")
                .is_none()
        );
    }
}

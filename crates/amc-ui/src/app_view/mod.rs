mod agent_jobs;
mod conversion;
mod init;
mod inspector;
mod merge_clips;
mod popovers;
mod preview;
mod queue;
mod queue_order;
mod render;
mod routing_sheets;
mod sheets;
mod settings_sync;
mod managed_tool_updates;
mod shortcuts;
mod upload_secrets;
mod url_overlay;
#[cfg(test)]
mod tests;

use crate::CliLaunchOptions;
use crate::analytics_view::{AnalyticsEvent, AnalyticsItemOption, AnalyticsView};
use crate::camera_card_view::{CameraCardEvent, CameraCardImportView};
use crate::capture_view::{CaptureEvent, CaptureView};
use crate::design;
use crate::download_view::{DownloadEvent, DownloadView};
use crate::fullscreen_player::{FullscreenPlayerView, FullscreenPlaylistItem};
use crate::group_card::{GroupCardCallbacks, render_group_card};
use crate::history_view::{HistoryEvent, HistoryView};
use crate::icons::{AmcIcon, icon};
use crate::merge_view::{MergeEvent, MergeView};
use crate::metadata_view::{
    MetadataViewState, MetadataViewerCallbacks, render_metadata_viewer,
};
use crate::mpv_preview::{MpvPreviewEvent, MpvPreviewView, png_bytes_to_render_image};
use crate::queue_card::{QueueCardCallbacks, QueueDownloadAction, render_queue_card};
use crate::scene_encode_view::{SceneEncodeView, SceneEncodeViewEvent};
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::transcription_view::{TranscribeItemOption, TranscriptionEvent, TranscriptionView};
use crate::upload_view::{UploadEvent, UploadView};
use amc_core::{
    RemoteSettingsSnapshot, SETTINGS_SYNC_FILE_NAME,
    AppSettings, AudioChannelOperation, AudioRoutingConfig, AudioTrackEncoding, ChannelDownmix,
    CombinedAnalyticsReport, CommandExtras, ConversionStatus, DcpContentKind, DcpItemMetadata,
    DownloadSection, EncodeHistoryEntry, EncodeHistoryStore, EncodeOutcome, EncodeSourceFacts,
    EncodingGroup, EncodingGroupId, ExportPreset, FfmpegCommandBuilder, FollowUpStatus,
    GroupSortMode, HdrTonemapAlgorithm, ImfContentKind, ImfItemMetadata, LastSessionSnapshot,
    LoudnessConfig, LoudnessTarget, MediaAdjustments, MergeClip, MergeCompatibility, MetadataEdits,
    QueueDownloadState, QueueItem, QueueItemId, QueueState, ReplacementAudioMode,
    SUBTITLE_LANGUAGES, SavedQueueItem, ShortcutCommand, ShortcutScope, SubtitleAttachment,
    SubtitleBurnPosition, SubtitleConversionMethod, SubtitleMode, SubtitleOcrConfig,
    SubtitleRoutingConfig, SubtitleTrackRoute, SubtitleTrackSource, TargetFrameRate, TimecodeMode,
    TrimPlan, UiKey, VideoRotation, WhisperConfig, detect_image_sequence, format_bytes,
    format_duration, is_bitmap_subtitle_codec, is_camera_card_directory, language_display_name,
    local_history_device_identity, now_utc_secs, step_timecode, tr, validate_timecode,
    validate_timecode_with_fps,
};
use amc_media::{
    CancelFlag, ConversionError, ConversionExecTools, ConversionJob, ConversionJobError,
    ConversionJobOutcome, ConversionPhase, GrowingRecordingRegistry, MediaBinaries, MergeRunOptions,
    PowerAssertionGuard,
    QualityMetricsSelection, SubtitleEmbedTrack, WatchFolderScanner, WatchPollOptions,
    apply_preview_cache_policy, build_dcp_config, build_imf_config, capture_frame_screenshot,
    check_conversion_preflight, embed_subtitle_into_video, embed_subtitles_into_video,
    execute_conversion_job_with_phase, extract_thumbnail_png,
    measure_path_bytes, measure_video_quality_with_selection, play_completion_sound,
    probe_file_native, probe_file_with_bmx, run_bitmap_subtitle_ocr,
    run_conformance_merge_with_options, run_conversion, run_merge_reporting, run_transcription,
    send_desktop_notification, write_metadata_sidecar_if_enabled,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Empty-queue workflow tips; `{CommandName}` placeholders show the current binding
/// (`amc_core::shortcuts::expand_shortcut_placeholders`).
const WORKFLOW_TIPS: &[&str] = &[
    "Tip: Press {TogglePresetQuickSelect} to open the Preset Quick-Select overlay (1–9, 0 selects instantly).",
    "Tip: Press {OpenFiles} to add files, and {StartOrCancelConversion} to start or cancel conversion.",
    "Tip: Press {OpenQuickUrlOverlay} to open the Quick Download URL overlay (auto-pastes clipboard URLs).",
    "Tip: Alt+Click Play on the toolbar to pick a one-off output folder and start encoding immediately.",
    "Tip: Alt+Click Reset to invert the 'Reset Clears Edits' setting for a single reset.",
    "Tip: In Preview, use J / K / L for reverse, pause, and fast-forward scrubbing (Alt+J / Alt+L for slow shuttle).",
    "Tip: Start typing any digits, +, -, :, or ; in Preview or Fullscreen to jump straight to a timecode.",
    "Tip: Use Up / Down arrows in Preview (or Shift+Up / Shift+Down in Fullscreen) to step ±10 frames at a time.",
    "Tip: Press Alt+I or Alt+O in Preview or Fullscreen to clear only Trim In or Trim Out.",
    "Tip: Press [ and ] in Preview to jump between keyframes, or Shift+K to snap trim points for lossless Stream Copy.",
    "Tip: Press C in Preview to toggle Crop mode, R to reset crop, and Ctrl/Cmd+1–7 for crop aspect ratios.",
    "Tip: Press S in Preview or Fullscreen to save a high-bit-depth still-frame screenshot.",
    "Tip: Toggle VU / FFT in the Preview audio meter to inspect live 24-band frequency spectrum.",
    "Tip: In Fullscreen Player, press A for Auto-Next and Ctrl/Cmd+L for Loop Queue across your playlist.",
    "Tip: Hold Alt while dragging the Fullscreen timeline for 10× precision scrubbing.",
    "Tip: Press {ToggleDateTag} to toggle the automatic Date Tag on the selected clip's metadata comment.",
    "Tip: Click a queue card's comment field and press Tab / Shift+Tab to cycle comments across clips.",
    "Tip: Click 'Tags' on any queue card to open the tabbed Metadata Editor with per-field Write/Preserve controls.",
    "Tip: Double-click an output filename on a queue or group card to rename it inline.",
    "Tip: Shift+Click the top-left audio badge on a thumbnail to quick-mute, or click it to open Audio Routing.",
    "Tip: Right-click any queue card or encoding group for quick actions, track pickers, and diagnostics.",
    "Tip: Multi-select queue cards with Shift+Click or Ctrl/Cmd+Click to batch-group, mute, tag, or compare metadata.",
    "Tip: Click Info on a completed queue item to automatically compare Source vs. Encoded metadata side by side.",
    "Tip: Press {ImportCameraCard}, click the SD Card toolbar icon, or drop a Sony XAVC, Panasonic P2, or cinema camera folder to open Memory Card Import.",
    "Tip: Drop a folder of numbered PNG/TIFF/EXR/DPX/JXL/J2K frames to automatically import it as an Image Sequence.",
    "Tip: Drag finished queue cards directly out into your NLE or file manager.",
    "Tip: In Merge & Timeline, click 'Conform & Merge' to transcode only mismatched clips and keep matching clips lossless.",
    "Tip: Configure multiple FTP/FTPS, SFTP, SMB, and S3 upload profiles — or import FileZilla sitemanager.xml.",
    "Tip: Add custom vocabulary terms in Whisper Transcription to improve recognition of names and technical jargon.",
    "Tip: Use the selective Export modal in Analytics to build custom JSON, Markdown, or HTML SVG reports.",
    "Tip: Customize all Main, Preview, and Fullscreen shortcuts in Settings → Shortcuts (with .amckeys import/export).",
    "Tip: Set up a Watch Folder in Settings → Watch Folder to auto-import and convert incoming media files.",
    "Tip: Connect Claude Desktop, Claude Code, Codex, or OpenCode via Settings → Agent / MCP.",
    "Tip: Press {NextTip} to load a different tip here.",
    "Tip: Press {NewEncodingGroup} to create an encoding group with its own preset and clip settings.",
    "Tip: Press {ToggleMuteSelected} to toggle mute on the selected queue items.",
    "Tip: Press {ShowShortcuts} to see all keyboard shortcuts.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePage {
    Queue,
    CameraCard,
    Capture,
    Merge,
    SceneOptimize,
    Analytics,
    Transcribe,
    Upload,
    Metadata,
    Downloads,
    History,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackPickerMode {
    WhisperAudio,
    BitmapOcr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetadataPopoverTab {
    Comment,
    Description,
    Title,
    Artist,
}

impl MetadataPopoverTab {
    const ALL: &'static [Self] = &[Self::Comment, Self::Description, Self::Title, Self::Artist];

    fn label(self) -> &'static str {
        match self {
            Self::Comment => "Comment",
            Self::Description => "Description",
            Self::Title => "Title",
            Self::Artist => "Artist",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveSheet {
    Preview(QueueItemId),
    AudioRouting(QueueItemId),
    SubtitleRouting(QueueItemId),
    Inspector,
    DcpMetadata(QueueItemId),
    ImfMetadata(QueueItemId),
    Timecode(QueueItemId),
    ErrorDetails(QueueItemId),
    TrackPicker(QueueItemId, TrackPickerMode),
    MetadataPopover(QueueItemId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueContextMenu {
    Item {
        id: QueueItemId,
        position: Point<Pixels>,
    },
    Group {
        id: EncodingGroupId,
        position: Point<Pixels>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmAction {
    ClearQueue,
    DeleteGroup(EncodingGroupId),
    QuitWhileEncoding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConversionTarget {
    All,
    SingleItem(QueueItemId),
    SingleGroup(EncodingGroupId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresetOverrideTarget {
    Item(QueueItemId),
    Group(EncodingGroupId),
    BatchSelected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueFilter {
    All,
    Waiting,
    Done,
    Failed,
}

impl QueueFilter {
    fn matches(self, status: ConversionStatus) -> bool {
        match self {
            Self::All => true,
            Self::Waiting => matches!(
                status,
                ConversionStatus::Downloading
                    | ConversionStatus::Waiting
                    | ConversionStatus::Converting
            ),
            Self::Done => status == ConversionStatus::Done,
            Self::Failed => matches!(
                status,
                ConversionStatus::Failed | ConversionStatus::Cancelled
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueSortMode {
    Manual,
    NameAsc,
    NameDesc,
    DurationDesc,
    SizeDesc,
    DateOldest,
    DateNewest,
}

impl QueueSortMode {
    fn next(self) -> Self {
        match self {
            Self::Manual => Self::NameAsc,
            Self::NameAsc => Self::NameDesc,
            Self::NameDesc => Self::DurationDesc,
            Self::DurationDesc => Self::SizeDesc,
            Self::SizeDesc => Self::DateOldest,
            Self::DateOldest => Self::DateNewest,
            Self::DateNewest => Self::Manual,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Manual => "Sort: Manual",
            Self::NameAsc => "Sort: Name A→Z",
            Self::NameDesc => "Sort: Name Z→A",
            Self::DurationDesc => "Sort: Longest",
            Self::SizeDesc => "Sort: Largest",
            Self::DateOldest => "Sort: Oldest",
            Self::DateNewest => "Sort: Newest",
        }
    }
}

#[derive(Debug, Clone)]
struct CopiedClipSettings {
    preset_override: Option<ExportPreset>,
    adjustments: Option<MediaAdjustments>,
    crop: Option<amc_core::CropRect>,
    loudness_override: Option<LoudnessConfig>,
    subtitle_routing: Option<SubtitleRoutingConfig>,
    auto_analytics: bool,
    auto_transcribe: bool,
    embed_subtitles: bool,
    auto_upload: bool,
}

/// Grouped state for the Quick Download URL overlay (URL probe, clip range, options, and inputs).
pub(super) struct UrlOverlayState {
    pub(super) visible: bool,
    pub(super) audio_only: bool,
    pub(super) live_from_start: bool,
    pub(super) clip_enabled: bool,
    pub(super) auto_enqueue: bool,
    pub(super) auto_encode: bool,
    pub(super) auto_upload: bool,
    pub(super) pasted_from_clipboard: bool,
    pub(super) schedule_delay_secs: Option<u64>,
    pub(super) history_idx: Option<usize>,
    pub(super) error: Option<String>,
    pub(super) inspect: Option<amc_media::YtDlpInspectResult>,
    pub(super) inspecting: bool,
    pub(super) thumbnail: Option<Arc<RenderImage>>,
    pub(super) preview_pos: f64,
    pub(super) timeline_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) input: Entity<InputState>,
    pub(super) clip_start: Entity<InputState>,
    pub(super) clip_end: Entity<InputState>,
    /// Wall-clock "HH:MM" start for a scheduled download (Swift schedule date picker).
    pub(super) schedule_time: Entity<InputState>,
    /// Instagram carousel / X post picker (Swift post picker): the post URL and its videos
    /// or the error listing them.
    pub(super) post_videos: Option<(String, Result<Vec<amc_core::PostVideo>, String>)>,
    /// The post URL whose videos are being listed; another URL in the input is not loading.
    pub(super) post_loading_for: Option<String>,
    /// Chosen video numbers (`PostVideo::index`).
    pub(super) post_selected: HashSet<usize>,
}

/// Grouped selection and inline-edit state for the Audio & Subtitle Routing sheets.
#[derive(Default)]
pub(super) struct RoutingSheetState {
    pub(super) audio_selected_tracks: HashSet<usize>,
    pub(super) audio_last_clicked_track: Option<usize>,
    /// Output-track gap (0 = before the first) under the pointer while dragging outputs.
    pub(super) audio_drop_insertion: Option<usize>,
    pub(super) subtitle_selected_tracks: HashSet<usize>,
    pub(super) subtitle_last_clicked_track: Option<usize>,
    pub(super) subtitle_expanded_lang_track: Option<usize>,
    pub(super) subtitle_show_all_langs: bool,
    pub(super) subtitle_editing_title: Option<(QueueItemId, usize)>,
}

pub struct ConverterAppView {
    focus_handle: FocusHandle,
    binaries: MediaBinaries,
    settings: AppSettings,
    persisted_output_dir_before_cli: Option<PathBuf>,
    persisted_overwrite_before_cli: Option<bool>,
    quit_on_complete: bool,
    selected_preset: ExportPreset,
    items: Vec<QueueItem>,
    groups: Vec<EncodingGroup>,
    /// Where the single clips and groups sit relative to each other (Swift `queueOrder`).
    queue_order: Vec<amc_core::queue_order::QueueEntry>,
    queue_undo_stack: Vec<QueueUndoState>,
    queue_redo_stack: Vec<QueueUndoState>,
    copied_clip_settings: Option<CopiedClipSettings>,
    queue_filter: QueueFilter,
    queue_sort: QueueSortMode,
    queue_search_query: String,
    show_queue_filter_overlay: bool,
    queue_scroll_handle: ScrollHandle,
    thumbnails: HashMap<QueueItemId, Arc<RenderImage>>,
    selected_item_id: Option<QueueItemId>,
    selected_item_ids: HashSet<QueueItemId>,
    selected_group_id: Option<EncodingGroupId>,
    inline_comment_item_id: Option<QueueItemId>,
    inline_rename_item_id: Option<QueueItemId>,
    inline_rename_group_id: Option<EncodingGroupId>,
    context_menu: Option<QueueContextMenu>,
    confirm_action: Option<ConfirmAction>,
    tc_sheet_error: Option<String>,
    is_converting: bool,
    batch_started_at: Option<std::time::Instant>,
    batch_start_progress: f64,
    last_window_title: String,
    cancel_flag: Option<CancelFlag>,
    active_item_cancel_flag: Option<(QueueItemId, CancelFlag)>,
    active_followups: usize,
    followup_cancel_flags: Vec<CancelFlag>,
    item_subtitle_cancel_flags: HashMap<QueueItemId, CancelFlag>,
    pending_auto_clear_done: bool,
    pending_quit_after_followups: bool,
    pending_auto_encode_all: bool,
    pending_auto_encode_items: Vec<QueueItemId>,
    conversion_power_guard: Option<PowerAssertionGuard>,
    watch_power_guard: Option<PowerAssertionGuard>,
    active_page: ActivePage,
    active_sheet: Option<ActiveSheet>,
    show_tools_menu: bool,
    show_preset_drawer: bool,
    show_preset_quick_select: bool,
    preset_quick_select_index: usize,
    preset_override_target: Option<PresetOverrideTarget>,
    show_watch_pending_popover: bool,
    url_overlay: UrlOverlayState,
    dcp_draft_kind: DcpContentKind,
    imf_draft_kind: ImfContentKind,
    show_about_modal: bool,
    show_about_licenses: bool,
    about_license_idx: usize,
    update_banner_release: Option<amc_media::ReleaseUpdateCheck>,
    update_banner_dismissed: bool,
    routing: RoutingSheetState,
    show_watch_drawer: bool,
    show_all_item_overrides: bool,
    metadata_view: MetadataViewState,
    camera_card_view: Entity<CameraCardImportView>,
    capture_view: Entity<CaptureView>,
    analytics_view: Entity<AnalyticsView>,
    merge_view: Entity<MergeView>,
    scene_encode_view: Entity<SceneEncodeView>,
    transcription_view: Entity<TranscriptionView>,
    upload_view: Entity<UploadView>,
    settings_view: Entity<SettingsView>,
    download_view: Entity<DownloadView>,
    history_view: Entity<HistoryView>,
    encode_history: EncodeHistoryStore,
    app_session_id: uuid::Uuid,
    last_session: Option<LastSessionSnapshot>,
    last_session_dismissed: bool,
    watch_scanner: Arc<Mutex<WatchFolderScanner>>,
    watch_ingested_count: usize,
    watch_pending_count: usize,
    last_synced_page: ActivePage,
    _watch_task: Option<Task<()>>,
    status_notice: Option<String>,
    status_notice_tracked: Option<String>,
    status_notice_gen: u64,
    _status_notice_task: Option<Task<()>>,
    /// "Settings updated from …", shown at the top after another machine's settings arrive.
    settings_sync_notice: Option<String>,
    _settings_sync_notice_task: Option<Task<()>>,
    upload_secret_sync: upload_secrets::UploadSecretSync,
    /// Conversions agents run through the MCP server, shown in the queue.
    agent_jobs: agent_jobs::AgentJobs,
    mpv_preview: Entity<MpvPreviewView>,
    output_name_input: Entity<InputState>,
    group_name_input: Entity<InputState>,
    meta_title_input: Entity<InputState>,
    meta_artist_input: Entity<InputState>,
    meta_album_input: Entity<InputState>,
    meta_copyright_input: Entity<InputState>,
    meta_comment_input: Entity<InputState>,
    meta_desc_input: Entity<InputState>,
    meta_popover_tab: MetadataPopoverTab,
    p2_import_progress: Option<(f32, String)>,
    p2_import_failure_message: Option<String>,
    p2_import_cancel: Option<CancelFlag>,
    /// Bumped when a P2 preparation starts, so a task only clears its own overlay state.
    p2_import_generation: u64,
    /// P2 drops waiting for the preparation in progress to end.
    p2_pending_drops: std::collections::VecDeque<queue::PendingP2Drop>,
    /// The dropped files of the P2 preparation in progress, saved with the session until
    /// it ends (see `LastSessionSnapshot::pending_imports`).
    p2_in_flight_sources: Vec<PathBuf>,
    group_created_toast: Option<(EncodingGroupId, String)>,
    meta_timecode_input: Entity<InputState>,
    metadata_search_input: Entity<InputState>,
    queue_search_input: Entity<InputState>,
    inline_comment_input: Entity<InputState>,
    inline_rename_input: Entity<InputState>,
    tc_sheet_input: Entity<InputState>,
    pkg_title_input: Entity<InputState>,
    pkg_annotation_input: Entity<InputState>,
    pkg_rating_input: Entity<InputState>,
    pkg_lang_input: Entity<InputState>,
    subtitle_title_input: Entity<InputState>,
    syncing_output_input: bool,
    tip_index: usize,
    _subscriptions: Vec<Subscription>,
    /// "Don't ask again" checkbox state of the quit-while-encoding dialog.
    quit_dont_ask_again: bool,
    /// Cancel flags of running post-conversion analytics, for the per-row cancel button.
    item_analytics_cancel_flags: HashMap<QueueItemId, CancelFlag>,
    /// Toolbar "Merge Clips" toggle (Swift `mergeClipsEnabled`, not persisted).
    merge_clips_enabled: bool,
    /// Open recursive encoding generations prompt (Swift row button).
    recursive_prompt: Option<sheets::RecursiveEncodingPrompt>,
    /// Conversion progress on the launcher icon (Swift Dock tile progress).
    launcher_progress: crate::launcher_entry::LauncherProgress,
    /// An old-encode cleanup pass is running; other requests are dropped until it ends
    /// (Swift `OutputFolderCleanupService.cleanupTask`).
    output_cleanup_running: bool,
}

impl Drop for ConverterAppView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some((_, flag)) = &self.active_item_cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        for flag in &self.followup_cancel_flags {
            flag.store(true, Ordering::Relaxed);
        }
        self.encode_history.mark_clean_exit();
        let _ = self.encode_history.save();
    }
}

impl ConverterAppView {
    fn save_settings_safely(&self) {
        if self.persisted_output_dir_before_cli.is_some()
            || self.persisted_overwrite_before_cli.is_some()
        {
            let mut copy = self.settings.clone();
            if let Some(orig_dir) = &self.persisted_output_dir_before_cli {
                copy.output_dir = orig_dir.clone();
            }
            if let Some(orig_overwrite) = self.persisted_overwrite_before_cli {
                copy.overwrite_existing = orig_overwrite;
            }
            let _ = copy.save();
        } else {
            let _ = self.settings.save();
        }
    }

    pub fn save_window_bounds(&mut self, bounds: Bounds<Pixels>) {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        let x = f32::from(bounds.origin.x);
        let y = f32::from(bounds.origin.y);
        if w.is_finite() && h.is_finite() && w >= 640.0 && h >= 420.0 {
            self.settings.window_width = Some(w);
            self.settings.window_height = Some(h);
            if x.is_finite() && y.is_finite() {
                self.settings.window_x = Some(x);
                self.settings.window_y = Some(y);
            }
            self.save_settings_safely();
        }
    }

    fn sync_camera_card_view(&self, cx: &mut Context<Self>) {
        let bins = self.binaries.clone();
        let card_upload_profiles: Vec<(uuid::Uuid, String)> = self
            .settings
            .rclone
            .profiles
            .iter()
            .map(|p| (p.id, p.name.clone()))
            .collect();
        let active_upload_profile_id = self.settings.rclone.active_profile_id;
        let preset_options = self.settings.preset_options.clone();
        self.camera_card_view.update(cx, |cv, cx| {
            cv.sync_binaries(bins, cx);
            cv.sync_upload_profiles(card_upload_profiles, active_upload_profile_id, cx);
            cv.sync_preset_options(preset_options, cx);
        });
    }

    fn open_camera_card_import(&mut self, cx: &mut Context<Self>) {
        self.show_tools_menu = false;
        self.show_preset_drawer = false;
        self.url_overlay.visible = false;
        self.close_active_sheet_if_open(cx);
        self.sync_camera_card_view(cx);
        self.camera_card_view.update(cx, |cv, cx| {
            cv.refresh_mounted_cards(cx);
        });
        self.active_page = ActivePage::CameraCard;
        cx.notify();
    }

    fn close_active_sheet_if_open(&mut self, cx: &mut Context<Self>) {
        if matches!(self.active_sheet, Some(ActiveSheet::Preview(_))) {
            self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
        }
        self.active_sheet = None;
    }

    fn sync_encode_history_if_enabled(&mut self, cx: &mut Context<Self>) {
        if !self.settings.encode_history_sync_enabled {
            return;
        }
        let Some(sync_folder) = self.settings.settings_sync_folder.clone() else {
            return;
        };
        let store = self.encode_history.clone();
        cx.spawn(async move |this, cx| {
            let synced = cx
                .background_executor()
                .spawn(async move {
                    let (dev_id, host) = local_history_device_identity();
                    store.sync_with_folder(&sync_folder, &dev_id, &host).ok()
                })
                .await;
            if let Some((merged, _devices)) = synced {
                let _ = this.update(cx, |view, cx| {
                    let mut merged_store = view.encode_history.clone();
                    merged_store.entries = merged;
                    let snap = view.last_session.clone();
                    view.history_view.update(cx, |hv, cx| {
                        hv.sync_data(merged_store, snap, cx);
                    });
                });
            }
        })
        .detach();
    }

    fn sync_all_child_views(&mut self, cx: &mut Context<Self>) {
        let bins = self.binaries.clone();
        let dl_dir = self.settings.download_dir.clone();
        let out_dir = self.settings.output_dir.clone();
        let preset_opts = self.settings.preset_options.clone();
        let q = self.settings.ytdlp_quality;
        let auto = self.settings.ytdlp_auto_enqueue;
        let rclone_cfg = self.settings.rclone.clone();
        let whisper_cfg = self.build_whisper_config();
        let cookie_src = self.settings.ytdlp_cookie_source;
        let prefer_rs = self.settings.prefer_ytdlp_rs;
        let allow_priv = self.settings.ytdlp_allow_private_network;
        let fn_restrict = self.settings.ytdlp_filename_restriction;
        let cookie_prof = self.settings.ytdlp_cookie_profile.clone();
        let auto_enc = self.settings.ytdlp_auto_encode;
        let auto_up = self.settings.ytdlp_auto_upload;
        let keep_awake = self.settings.ytdlp_keep_awake_while_waiting;
        let growing_rec = self.settings.ytdlp_growing_file_recording;
        let ocr_lang = self.settings.ocr_language.clone();
        self.download_view.update(cx, |dv, cx| {
            dv.sync_config(bins.clone(), dl_dir, q, cookie_src, auto, cx);
            dv.set_prefer_ytdlp_rs(prefer_rs, cx);
            dv.set_allow_private_network(allow_priv, cx);
            dv.set_extended_options(fn_restrict, cookie_prof, auto_enc, auto_up, keep_awake, cx);
            dv.set_growing_file_recording(growing_rec, cx);
        });
        let analytics_items: Vec<AnalyticsItemOption> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .map(|i| AnalyticsItemOption {
                id: i.id,
                label: i.file_name(),
                source_path: i.source_path.clone(),
                output_path: i.output_path.clone(),
                duration: i.metadata.as_ref().and_then(|m| m.duration),
                fps: i
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|f| f.as_f64()),
                source_range: amc_core::QualitySourceRange::from_trim(i.trim.start, i.trim.end),
                audio_streams: i.metadata.as_ref().map(|m| m.audio_streams.clone()).unwrap_or_default(),
                auto_quality: i.analytics_quality.clone(),
            })
            .collect();
        let an_src_res = self.settings.analytics_comparison_use_source_res;
        let an_vmaf = self.settings.analytics_vmaf_model.clone();
        let an_ssim2_max = self.settings.analytics_ssimulacra2_max_frames;
        self.analytics_view.update(cx, |av, cx| {
            av.sync_from_app(bins.clone(), analytics_items, None, cx);
            av.sync_analytics_settings(an_src_res, an_vmaf, an_ssim2_max, cx);
        });
        let native_mxf_trim = self.settings.native_mxf_trimmed_merge;
        let export_stitch_m = self.settings.export_stitch_markers;
        let ignore_stitch_tc = self.settings.ignore_stitch_timecode_trim_offset;
        self.merge_view.update(cx, |mv, cx| {
            mv.sync_config(bins.clone(), out_dir.clone(), preset_opts, cx);
            mv.set_merge_policy(native_mxf_trim, export_stitch_m, ignore_stitch_tc, cx);
        });
        let card_upload_profiles: Vec<(uuid::Uuid, String)> = self
            .settings
            .rclone
            .profiles
            .iter()
            .map(|p| (p.id, p.name.clone()))
            .collect();
        let active_upload_profile_id = self.settings.rclone.active_profile_id;
        self.camera_card_view.update(cx, |cv, cx| {
            cv.sync_binaries(bins.clone(), cx);
            cv.sync_upload_profiles(card_upload_profiles, active_upload_profile_id, cx);
        });
        let cap_settings = self.settings.capture.clone();
        self.capture_view.update(cx, |cv, cx| {
            cv.sync_config(bins.clone(), cap_settings, cx);
        });
        self.upload_view.update(cx, |uv, cx| {
            uv.sync_config(bins.clone(), rclone_cfg, cx);
        });
        let tc_pref = self.settings.preferred_timecode_display_mode;
        let log_scale = self.settings.trim_waveform_log_scale;
        self.mpv_preview.update(cx, |pv, cx| {
            pv.set_preferred_timecode_mode(tc_pref, cx);
            pv.set_waveform_log_scale(log_scale, cx);
        });
        self.transcription_view.update(cx, |tv, cx| {
            tv.sync_settings(bins, out_dir, whisper_cfg, cx);
            tv.set_ocr_language(ocr_lang, cx);
        });
        let shortcuts = self.settings.shortcuts.clone();
        self.mpv_preview.update(cx, |pv, _| {
            pv.set_shortcuts(shortcuts);
        });
    }

    fn persist_last_session(&mut self) {
        if !self.settings.post_conversion.auto_save_session {
            return;
        }
        let order = self.queue_entries();
        let persistable_items: Vec<QueueItem> = self
            .items
            .iter()
            .filter(|i| !i.is_downloading())
            .cloned()
            .collect();
        let pending_imports = self.unprepared_p2_drop_paths();
        if persistable_items.is_empty() && self.groups.is_empty() && pending_imports.is_empty() {
            LastSessionSnapshot::clear_saved();
            self.last_session = None;
            return;
        }
        let snap = LastSessionSnapshot::from_queue_and_groups(
            self.selected_preset,
            &persistable_items,
            &self.groups,
        )
        .with_order(&order, &persistable_items, &self.groups)
        .with_pending_imports(pending_imports);
        let _ = snap.save();
        self.last_session = Some(snap);
    }

    fn sync_history_view(&mut self, cx: &mut Context<Self>) {
        let store = self.encode_history.clone();
        let snap = self.last_session.clone();
        let preset_opts = self.settings.preset_options.clone();
        self.history_view.update(cx, |hv, cx| {
            hv.set_preset_options(preset_opts);
            hv.sync_data(store, snap, cx);
        });
        self.sync_encode_history_if_enabled(cx);
    }

    fn restore_last_session(&mut self, snap: LastSessionSnapshot, cx: &mut Context<Self>) {
        if let Some(p) = snap.selected_preset {
            self.selected_preset = p;
        }
        let order_before = self.queue_entries();
        // Saved row index -> restored clip or group, to rebuild the saved order.
        let mut restored_items: Vec<(usize, QueueItemId)> = Vec::new();
        let mut restored_group_ids: Vec<(usize, EncodingGroupId)> = Vec::new();
        let mut added_ids = Vec::new();
        for (index, saved) in snap.items.iter().enumerate() {
            if !saved.source_path.exists()
                || self.items.iter().any(|i| i.source_path == saved.source_path)
            {
                continue;
            }
            let item = saved.clone().into_queue_item();
            let id = item.id;
            self.items.push(item);
            added_ids.push(id);
            restored_items.push((index, id));
        }
        let mut restored_groups = 0usize;
        for (index, saved_grp) in snap.groups.iter().enumerate() {
            let Some(saved_grp) = saved_grp.with_existing_items() else {
                continue;
            };
            let grp_paths: Vec<&PathBuf> = saved_grp.items.iter().map(|i| &i.source_path).collect();
            let already_exists = self.groups.iter().any(|existing_grp| {
                existing_grp.name == saved_grp.name
                    && existing_grp.items.len() == grp_paths.len()
                    && existing_grp
                        .items
                        .iter()
                        .zip(grp_paths.iter())
                        .all(|(a, b)| &a.source_path == *b)
            });
            if already_exists {
                continue;
            }
            let grp = saved_grp.into_group();
            for child in &grp.items {
                added_ids.push(child.id);
            }
            restored_group_ids.push((index, grp.id));
            self.groups.push(grp);
            restored_groups += 1;
        }
        self.apply_queue_order(restored_queue_order(
            order_before,
            &snap.order,
            &restored_items,
            &restored_group_ids,
        ));
        if self.selected_item_id.is_none() {
            self.selected_item_id = self.items.first().map(|i| i.id);
        }
        for id in &added_ids {
            self.spawn_probe_and_thumbnail(*id, cx);
        }
        // Files whose P2 clips weren't prepared before the app quit (see `pending_imports`).
        let pending_imports: Vec<PathBuf> = snap
            .existing_pending_imports()
            .into_iter()
            .filter(|p| !self.unprepared_p2_drop_paths().contains(p))
            .collect();
        if !pending_imports.is_empty() {
            self.enqueue_paths(pending_imports, cx);
        }
        self.persist_last_session();
        self.status_notice = Some(if restored_groups > 0 {
            format!(
                "Restored {} item(s) and {} group(s) from last session.",
                added_ids.len(),
                restored_groups
            )
        } else {
            format!("Restored {} item(s) from last session.", added_ids.len())
        });
        cx.notify();
    }

    fn open_settings_tab(
        &mut self,
        tab: crate::settings_view::SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_preset_drawer = false;
        self.show_tools_menu = false;
        self.sync_history_view(cx);
        let s = self.settings.clone();
        let b = self.binaries.clone();
        let mpv = self.mpv_preview.read(cx).is_available();
        self.settings_view.update(cx, |sv, cx| {
            sv.sync_from_app(s, b, mpv, window, cx);
            sv.open_tab(tab, window, cx);
        });
        self.active_page = ActivePage::Settings;
        cx.notify();
    }

    fn open_settings_for_preset(
        &mut self,
        preset: ExportPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_preset_drawer = false;
        self.show_tools_menu = false;
        self.sync_history_view(cx);
        let s = self.settings.clone();
        let b = self.binaries.clone();
        let mpv = self.mpv_preview.read(cx).is_available();
        self.settings_view.update(cx, |sv, cx| {
            sv.sync_from_app(s, b, mpv, window, cx);
            sv.open_preset_settings(preset, window, cx);
        });
        self.active_page = ActivePage::Settings;
        cx.notify();
    }

    pub fn is_converting(&self) -> bool {
        self.is_converting
    }

    /// Cancels active conversions and gives worker/watchdog threads a brief bounded grace window
    /// to kill child processes (`ffmpeg`/`avmenc`/`bmxtranswrap`) and discard partial files before
    /// terminating the application.
    pub fn cancel_and_quit(&mut self, cx: &mut Context<Self>) {
        let scene_running = self.scene_encode_view.read(cx).is_running();
        if !self.is_converting && !scene_running {
            cx.quit();
            return;
        }
        if self.is_converting {
            self.cancel_conversion(cx);
        }
        if scene_running {
            self.scene_encode_view
                .update(cx, |sv, cx| sv.cancel_active(cx));
        }
        cx.spawn(async move |this, cx| {
            for _ in 0..20 {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let still_running = this
                    .update(cx, |v, cx| {
                        v.is_converting || v.scene_encode_view.read(cx).is_running()
                    })
                    .unwrap_or(false);
                if !still_running {
                    break;
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        let busy = self.is_converting || self.scene_encode_view.read(cx).is_running();
        if busy && self.settings.confirm_quit_while_encoding {
            self.quit_dont_ask_again = false;
            self.confirm_action = Some(ConfirmAction::QuitWhileEncoding);
            cx.notify();
        } else {
            self.cancel_and_quit(cx);
        }
    }

    /// Called from GPUI's `on_window_should_close` so clicking the red close button / `X`
    /// honors `confirm_quit_while_encoding` identically to `Cmd/Ctrl+Q`.
    pub fn should_block_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        let busy = self.is_converting || self.scene_encode_view.read(cx).is_running();
        if busy && self.settings.confirm_quit_while_encoding {
            self.quit_dont_ask_again = false;
            self.confirm_action = Some(ConfirmAction::QuitWhileEncoding);
            cx.notify();
            true
        } else {
            if self.is_converting {
                self.cancel_conversion(cx);
            }
            if self.scene_encode_view.read(cx).is_running() {
                self.scene_encode_view
                    .update(cx, |sv, cx| sv.cancel_active(cx));
            }
            false
        }
    }

}

fn sanitize_and_clamp_timecode(raw: &str, fps: Option<f64>) -> Option<String> {
    let drop_frame = raw.contains(';');
    let parts: Vec<&str> = raw.split([':', ';']).collect();
    if parts.len() != 4 {
        return None;
    }
    let hh = parts[0].parse::<u32>().ok()?.min(23);
    let mm = parts[1].parse::<u32>().ok()?.min(59);
    let ss = parts[2].parse::<u32>().ok()?.min(59);
    let nominal_fps = fps
        .filter(|f| f.is_finite() && *f > 0.0)
        .map(|f| f.round() as u32)
        .unwrap_or(30)
        .clamp(1, 120);
    let mut ff = parts[3].parse::<u32>().ok()?.min(nominal_fps.saturating_sub(1));
    if drop_frame && ss == 0 && (mm % 10 != 0) && ff < 2 {
        ff = 2;
    }
    let sep = if drop_frame { ';' } else { ':' };
    Some(format!("{hh:02}:{mm:02}:{ss:02}{sep}{ff:02}"))
}

/// Redacts local user home directory paths and HTTP(S) URLs from copied failure diagnostic reports
/// (Swift `QueueFailureDiagnostics`).
fn redact_diagnostic_text(raw: &str) -> String {
    let mut out = raw.to_string();
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        out = out.replace(&home, "~");
    }
    // Redact query strings on URLs (potential auth tokens / cookies)
    let mut redacted = String::with_capacity(out.len());
    for word in out.split_inclusive(|c: char| c.is_whitespace()) {
        if word.starts_with("http://") || word.starts_with("https://") {
            if let Some(q_idx) = word.find('?') {
                let trailing: String = word
                    .chars()
                    .rev()
                    .take_while(|c| c.is_whitespace())
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                redacted.push_str(&word[..q_idx]);
                redacted.push_str("?<redacted>");
                redacted.push_str(&trailing);
            } else {
                redacted.push_str(word);
            }
        } else {
            redacted.push_str(word);
        }
    }
    redacted
}


/// A queue state kept for undo and redo.
type QueueUndoState = (
    Vec<QueueItem>,
    Vec<EncodingGroup>,
    Vec<amc_core::queue_order::QueueEntry>,
);

/// The queue order after restoring a saved session: the rows already in the queue, then the
/// restored clips and groups in their saved order. Snapshots without an order put the groups
/// first, as the queue used to show them.
fn restored_queue_order(
    mut order: Vec<amc_core::queue_order::QueueEntry>,
    saved: &[amc_core::queue_order::SavedQueueSlot],
    items: &[(usize, QueueItemId)],
    groups: &[(usize, EncodingGroupId)],
) -> Vec<amc_core::queue_order::QueueEntry> {
    use amc_core::queue_order::{QueueEntry, SavedQueueSlot};
    let item_entry = |index: usize| {
        items
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, id)| QueueEntry::Item(*id))
    };
    let group_entry = |index: usize| {
        groups
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, id)| QueueEntry::Group(*id))
    };
    order.extend(saved.iter().filter_map(|slot| match slot {
        SavedQueueSlot::Item(i) => item_entry(*i),
        SavedQueueSlot::Group(g) => group_entry(*g),
    }));
    let missing: Vec<QueueEntry> = groups
        .iter()
        .map(|(_, id)| QueueEntry::Group(*id))
        .chain(items.iter().map(|(_, id)| QueueEntry::Item(*id)))
        .filter(|entry| !order.contains(entry))
        .collect();
    order.extend(missing);
    order
}

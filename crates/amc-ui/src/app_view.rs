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
use crate::queue_card::{QueueCardCallbacks, render_queue_card};
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::transcription_view::{TranscribeItemOption, TranscriptionEvent, TranscriptionView};
use crate::upload_view::{UploadEvent, UploadView};
use amc_core::{
    AnimatedStillFormat, AppSettings, AudioBitrate, AudioChannelOperation, AudioOnlyFormat,
    AudioRoutingConfig, AudioTrackEncoding, Av2AudioCodec, Av2BitDepth, Av2Container,
    Av2RateControl, Av2SourceGeometry, Av2TrimPlan, ChannelDownmix, CineFormProfile,
    CineFormQuality, CodecAudioFormat,
    CodecContainer, CodecQualityLevel, CodecResolutionLimit, CombinedAnalyticsReport,
    CommandExtras, ConversionStatus, DcpConfig, DcpContentKind, DcpItemMetadata, DcpResolution,
    DnxHrContainer, DnxHrProfile, DownloadSection, EncodeHistoryEntry, EncodeHistoryStore,
    EncodeOutcome, EncodeSourceFacts, EncodingGroup, EncodingGroupId, EncodingSpeed, ExportPreset,
    FfmpegCommandBuilder, FollowUpStatus, GroupSortMode, HardwareAccel, ImageSequenceFormat,
    ImfConfig, ImfContentKind, ImfItemMetadata, ImfProfile, LastSessionSnapshot, LoudnessConfig,
    LoudnessTarget, MatroskaMetadata, MediaAdjustments, MergeClip, MergeCompatibility,
    MetadataEdits, MxfWrapperMode, NativeWaveformRenderConfig, ProResProfile, ProxyCodec,
    ProxyResolutionLimit, QueueItem, QueueItemId, QueueState, ReplacementAudioMode, Rgb,
    SavedQueueItem, ShortcutCommand, ShortcutScope, StreamCopyContainer, SubtitleAttachment,
    SubtitleBurnPosition, SubtitleConversionMethod, SubtitleMode, SubtitleOcrConfig, TimecodeMode,
    TrimPlan, TvFramerateMode, TvResolutionLimit, VideoRotation,
    Vp9BitDepth, Vp9Container, Vp9Speed, WaveformColor, WaveformResolution, WaveformStyle,
    WhisperConfig, XdcamAudioChannels, XdcamFormat, detect_image_sequence, format_bytes,
    format_duration, is_bitmap_subtitle_codec, is_camera_card_directory,
    local_history_device_identity, now_utc_secs, render_metadata_sidecar, sidecar_path_for,
    step_timecode, validate_timecode, validate_timecode_with_fps,
};
use amc_media::{
    CancelFlag, ConversionError, GrowingRecordingRegistry, MediaBinaries, MergeRunOptions,
    PowerAssertionGuard, QualityMetricsSelection, WatchFolderScanner, WatchPollOptions,
    analyze_loudness, apply_post_encode_mxf_processing_with_mca_defaults, apply_preview_cache_policy,
    capture_frame_screenshot,
    check_conversion_preflight, embed_subtitle_into_video,
    extract_thumbnail_png, is_supported_media_file, measure_video_quality_with_selection,
    play_completion_sound, probe_file, probe_file_native, probe_file_with_bmx,
    probe_stream_copy_clean_end_cut, render_native_waveform_video_with_background,
    run_av2_conversion, run_bitmap_subtitle_ocr, run_conformance_merge_with_options,
    run_conversion, run_dcp_package, run_image_sequence_export_with_options, run_imf_package,
    run_merge_with_options, run_transcription, send_desktop_notification,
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

const WORKFLOW_TIPS: &[&str] = &[
    "Tip: Press Ctrl/Cmd+P to open the Preset Quick-Select overlay (1–9, 0 selects instantly).",
    "Tip: Press Ctrl/Cmd+O to add files, and Ctrl/Cmd+Enter to start or cancel conversion.",
    "Tip: Press Ctrl/Cmd+U to open the Quick Download URL overlay (auto-pastes clipboard URLs).",
    "Tip: Alt+Click Play on the toolbar to pick a one-off output folder and start encoding immediately.",
    "Tip: Alt+Click Reset to invert the 'Reset Clears Edits' setting for a single reset.",
    "Tip: In Preview, use J / K / L for reverse, pause, and fast-forward scrubbing (Shift+J / Shift+L for slow shuttle).",
    "Tip: Start typing any digits, +, -, :, or ; in Preview or Fullscreen to jump straight to a timecode.",
    "Tip: Use Up / Down arrows in Preview or Fullscreen to step ±10 frames at a time.",
    "Tip: Press Alt+I or Alt+O in Preview or Fullscreen to clear only Trim In or Trim Out.",
    "Tip: Press [ and ] in Preview to jump between keyframes, or Shift+K to snap trim points for lossless Stream Copy.",
    "Tip: Press C in Preview to toggle Crop mode, R to reset crop, and Ctrl/Cmd+1–9 for crop aspect ratios.",
    "Tip: Press S in Preview or Fullscreen to save a high-bit-depth still-frame screenshot.",
    "Tip: Toggle VU / FFT in the Preview audio meter to inspect live 24-band frequency spectrum.",
    "Tip: In Fullscreen Player, press A for Auto-Next and Ctrl/Cmd+L for Loop Queue across your playlist.",
    "Tip: Hold Alt while dragging the Fullscreen timeline for 10× precision scrubbing.",
    "Tip: Press Ctrl/Cmd+D to toggle the automatic Date Tag on the selected clip's metadata comment.",
    "Tip: Click a queue card's comment field and press Tab / Shift+Tab to cycle comments across clips.",
    "Tip: Click 'Tags' on any queue card to open the tabbed Metadata Editor with per-field Write/Preserve controls.",
    "Tip: Double-click an output filename on a queue or group card to rename it inline.",
    "Tip: Shift+Click the top-left audio badge on a thumbnail to quick-mute, or click it to open Audio Routing.",
    "Tip: Right-click any queue card or encoding group for quick actions, track pickers, and diagnostics.",
    "Tip: Multi-select queue cards with Shift+Click or Ctrl/Cmd+Click to batch-group, mute, tag, or compare metadata.",
    "Tip: Click Info on a completed queue item to automatically compare Source vs. Encoded metadata side by side.",
    "Tip: Drop a Sony XAVC, Panasonic P2, or cinema camera folder onto the window to open Memory Card Import.",
    "Tip: Drop a folder of numbered PNG/TIFF/EXR/DPX/JXL/J2K frames to automatically import it as an Image Sequence.",
    "Tip: Drag finished queue cards directly out into your NLE or file manager.",
    "Tip: In Merge & Timeline, click 'Conform & Merge' to transcode only mismatched clips and keep matching clips lossless.",
    "Tip: Configure multiple FTP/FTPS, SFTP, SMB, and S3 upload profiles — or import FileZilla sitemanager.xml.",
    "Tip: Add custom vocabulary terms in Whisper Transcription to improve recognition of names and technical jargon.",
    "Tip: Use the selective Export modal in Analytics to build custom JSON, Markdown, or HTML SVG reports.",
    "Tip: Customize all Main, Preview, and Fullscreen shortcuts in Settings → Shortcuts (with .amckeys import/export).",
    "Tip: Set up a Watch Folder in Settings → Watch Folder to auto-import and convert incoming media files.",
    "Tip: Connect Claude Desktop, Claude Code, Codex, or OpenCode via Settings → Agent / MCP.",
    "Tip: Press Ctrl/Cmd+R anytime to cycle to another tip.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePage {
    Queue,
    CameraCard,
    Capture,
    Merge,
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
                ConversionStatus::Waiting | ConversionStatus::Converting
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

pub struct ConverterAppView {
    focus_handle: FocusHandle,
    binaries: MediaBinaries,
    settings: AppSettings,
    persisted_output_dir_before_cli: Option<PathBuf>,
    quit_on_complete: bool,
    selected_preset: ExportPreset,
    items: Vec<QueueItem>,
    groups: Vec<EncodingGroup>,
    queue_filter: QueueFilter,
    queue_sort: QueueSortMode,
    queue_search_query: String,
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
    show_url_overlay: bool,
    url_overlay_audio_only: bool,
    url_overlay_live_from_start: bool,
    url_overlay_clip_enabled: bool,
    url_overlay_auto_enqueue: bool,
    url_overlay_auto_encode: bool,
    url_overlay_auto_upload: bool,
    url_overlay_pasted_from_clipboard: bool,
    url_overlay_schedule_delay_secs: Option<u64>,
    url_overlay_history_idx: Option<usize>,
    url_overlay_error: Option<String>,
    url_overlay_inspect: Option<amc_media::YtDlpInspectResult>,
    url_overlay_inspecting: bool,
    dcp_draft_kind: DcpContentKind,
    imf_draft_kind: ImfContentKind,
    show_about_modal: bool,
    show_about_licenses: bool,
    about_license_idx: usize,
    update_banner_release: Option<amc_media::ReleaseUpdateCheck>,
    update_banner_dismissed: bool,
    audio_routing_selected_tracks: HashSet<usize>,
    audio_routing_last_clicked_track: Option<usize>,
    show_watch_drawer: bool,
    show_all_item_overrides: bool,
    metadata_view: MetadataViewState,
    camera_card_view: Entity<CameraCardImportView>,
    capture_view: Entity<CaptureView>,
    analytics_view: Entity<AnalyticsView>,
    merge_view: Entity<MergeView>,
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
    _watch_task: Option<Task<()>>,
    status_notice: Option<String>,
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
    group_created_toast: Option<(EncodingGroupId, String)>,
    meta_timecode_input: Entity<InputState>,
    metadata_search_input: Entity<InputState>,
    queue_search_input: Entity<InputState>,
    inline_comment_input: Entity<InputState>,
    inline_rename_input: Entity<InputState>,
    tc_sheet_input: Entity<InputState>,
    url_overlay_input: Entity<InputState>,
    url_overlay_clip_start: Entity<InputState>,
    url_overlay_clip_end: Entity<InputState>,
    pkg_title_input: Entity<InputState>,
    pkg_annotation_input: Entity<InputState>,
    pkg_rating_input: Entity<InputState>,
    pkg_lang_input: Entity<InputState>,
    syncing_output_input: bool,
    tip_index: usize,
    _subscriptions: Vec<Subscription>,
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
        if let Some(orig_dir) = &self.persisted_output_dir_before_cli {
            let mut copy = self.settings.clone();
            copy.output_dir = orig_dir.clone();
            let _ = copy.save();
        } else {
            let _ = self.settings.save();
        }
    }

    fn apply_default_item_flags(&mut self, item: &mut QueueItem) {
        item.include_date_tag = self.settings.comment_settings.include_date_tag_by_default;
        item.auto_analytics = self.settings.post_conversion.auto_analytics_default;
        item.auto_transcribe = self.settings.post_conversion.auto_transcribe_default;
        item.embed_subtitles = self.settings.post_conversion.embed_generated_subtitles;
        item.auto_upload = self.settings.rclone.upload_default_enabled;
        if self
            .settings
            .effective_filename_template()
            .contains("{counter}")
            && item.custom_counter_value.is_none()
        {
            item.custom_counter_value =
                Some(self.settings.filename_processing.reserve_counter());
            self.save_settings_safely();
        }
        if self.selected_preset == ExportPreset::VideoLoop
            && self.settings.videoloop_mute_by_default
            && item.preset_override.is_none()
        {
            let routing = item
                .audio_routing
                .get_or_insert_with(AudioRoutingConfig::default);
            routing.mute_all = true;
        }
        match self.settings.default_timecode_mode {
            TimecodeMode::PreserveSource => {}
            TimecodeMode::Disable => {
                let edits = item
                    .metadata_edits
                    .get_or_insert_with(MetadataEdits::default);
                edits.timecode_mode = TimecodeMode::Disable;
                edits.timecode_override = None;
            }
            TimecodeMode::Manual => {
                let tc = self.settings.default_manual_timecode.trim();
                if validate_timecode(tc) {
                    let edits = item
                        .metadata_edits
                        .get_or_insert_with(MetadataEdits::default);
                    edits.timecode_mode = TimecodeMode::Manual;
                    edits.timecode_override = Some(tc.to_string());
                }
            }
        }
    }

    fn build_whisper_config(&self) -> WhisperConfig {
        WhisperConfig {
            model: self.settings.whisper_model,
            model_path: self.settings.whisper_model_path.clone(),
            language: self.settings.whisper_language.clone(),
            translate_to_english: self.settings.whisper_translate_to_english,
            format: self.settings.whisper_format,
            vad_enabled: self.settings.whisper_vad_enabled,
            vad_model_path: self.settings.silero_vad_model_override.clone(),
            vad_threshold: self.settings.whisper_vad_threshold,
            vad_min_speech_ms: self.settings.whisper_vad_min_speech_ms,
            vad_min_silence_ms: self.settings.whisper_vad_min_silence_ms,
            wav2vec2_enabled: self.settings.wav2vec2_enabled,
            wav2vec2_model_dir: self.settings.wav2vec2_model_dir.clone(),
            speaker_style: self.settings.whisper_speaker_style,
            max_line_length: self.settings.whisper_max_line_length,
            audio_stream_index: None,
            vocabulary: self.settings.whisper_vocabulary.clone(),
            faster_transcription: self.settings.whisper_faster_transcription,
            trim_start: None,
            trim_end: None,
        }
    }

    fn cancel_single_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        if let Some((active_id, ref flag)) = self.active_item_cancel_flag
            && active_id == item_id
        {
            flag.store(true, Ordering::Relaxed);
            self.status_notice = Some("Cancelling current item (queue will continue)…".to_string());
            cx.notify();
        }
    }

    fn reencode_completed_output(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(out_path) = self
            .find_item(item_id)
            .and_then(|i| i.output_path.clone())
            .filter(|p| p.exists())
        else {
            self.status_notice = Some("Output file is not available to re-encode.".to_string());
            cx.notify();
            return;
        };
        let mut next = QueueItem::new(out_path);
        self.apply_default_item_flags(&mut next);
        let new_id = next.id;
        self.items.push(next);
        self.selected_item_id = Some(new_id);
        self.spawn_probe_and_thumbnail(new_id, cx);
        self.persist_last_session();
        self.status_notice = Some("Added completed output to queue for re-encoding.".to_string());
        cx.notify();
    }

    fn perform_auto_clear_completed(&mut self, cx: &mut Context<Self>) {
        let removed_item_ids: Vec<QueueItemId> = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Done)
            .map(|i| i.id)
            .chain(
                self.groups
                    .iter()
                    .filter(|g| g.effective_status() == ConversionStatus::Done)
                    .flat_map(|g| g.items.iter().map(|i| i.id)),
            )
            .collect();
        for id in &removed_item_ids {
            self.thumbnails.remove(id);
        }
        self.items.retain(|i| i.status != ConversionStatus::Done);
        self.groups
            .retain(|g| g.effective_status() != ConversionStatus::Done);
        if self
            .selected_group_id
            .is_some_and(|gid| !self.groups.iter().any(|g| g.id == gid))
        {
            self.selected_group_id = None;
        }
        if self
            .selected_item_id
            .is_some_and(|id| self.find_item(id).is_none())
        {
            self.selected_item_id = self.items.first().map(|i| i.id);
            if self.selected_item_id.is_none() {
                self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
            }
        }
        self.persist_last_session();
    }

    fn finish_followup_task(&mut self, cancel_ref: &CancelFlag, cx: &mut Context<Self>) {
        self.active_followups = self.active_followups.saturating_sub(1);
        self.followup_cancel_flags
            .retain(|f| !Arc::ptr_eq(f, cancel_ref));
        if self.active_followups == 0 && !self.is_converting {
            if self.pending_auto_clear_done {
                self.pending_auto_clear_done = false;
                self.perform_auto_clear_completed(cx);
            }
            if self.pending_quit_after_followups {
                self.pending_quit_after_followups = false;
                cx.quit();
                return;
            }
        }
        cx.notify();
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

    fn any_inspector_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.output_name_input.focus_handle(cx).is_focused(window)
            || self.group_name_input.focus_handle(cx).is_focused(window)
            || self.meta_title_input.focus_handle(cx).is_focused(window)
            || self.meta_artist_input.focus_handle(cx).is_focused(window)
            || self.meta_album_input.focus_handle(cx).is_focused(window)
            || self.meta_copyright_input.focus_handle(cx).is_focused(window)
            || self.meta_comment_input.focus_handle(cx).is_focused(window)
            || self.meta_desc_input.focus_handle(cx).is_focused(window)
            || self.meta_timecode_input.focus_handle(cx).is_focused(window)
            || self.metadata_search_input.focus_handle(cx).is_focused(window)
            || self.queue_search_input.focus_handle(cx).is_focused(window)
            || self.inline_comment_input.focus_handle(cx).is_focused(window)
            || self.inline_rename_input.focus_handle(cx).is_focused(window)
            || self.tc_sheet_input.focus_handle(cx).is_focused(window)
            || self.url_overlay_input.focus_handle(cx).is_focused(window)
            || self.url_overlay_clip_start.focus_handle(cx).is_focused(window)
            || self.url_overlay_clip_end.focus_handle(cx).is_focused(window)
            || self.pkg_title_input.focus_handle(cx).is_focused(window)
            || self.pkg_annotation_input.focus_handle(cx).is_focused(window)
            || self.pkg_rating_input.focus_handle(cx).is_focused(window)
            || self.pkg_lang_input.focus_handle(cx).is_focused(window)
    }

    fn item_matches_queue_search(&self, item: &QueueItem) -> bool {
        let q = self.queue_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        if item.file_name().to_ascii_lowercase().contains(&q) {
            return true;
        }
        if item
            .comment
            .as_deref()
            .is_some_and(|c| c.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
        if item
            .metadata_edits
            .as_ref()
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|c| c.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
        if item
            .metadata
            .as_ref()
            .and_then(|m| m.video_format_summary())
            .is_some_and(|v| v.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
        false
    }

    fn group_matches_queue_search(&self, group: &EncodingGroup) -> bool {
        let q = self.queue_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        if group.name.to_ascii_lowercase().contains(&q) {
            return true;
        }
        group.items.iter().any(|i| self.item_matches_queue_search(i))
    }

    fn visible_queue_item_ids(&self) -> Vec<QueueItemId> {
        self.items
            .iter()
            .filter(|i| self.queue_filter.matches(i.status) && self.item_matches_queue_search(i))
            .map(|i| i.id)
            .collect()
    }

    fn apply_queue_sort(&mut self, mode: QueueSortMode, cx: &mut Context<Self>) {
        self.queue_sort = mode;
        match mode {
            QueueSortMode::Manual => {}
            QueueSortMode::NameAsc => {
                self.items.sort_by(|a, b| {
                    a.file_name()
                        .to_ascii_lowercase()
                        .cmp(&b.file_name().to_ascii_lowercase())
                });
            }
            QueueSortMode::NameDesc => {
                self.items.sort_by(|a, b| {
                    b.file_name()
                        .to_ascii_lowercase()
                        .cmp(&a.file_name().to_ascii_lowercase())
                });
            }
            QueueSortMode::DurationDesc => {
                self.items.sort_by(|a, b| {
                    let da = a.metadata.as_ref().and_then(|m| m.duration).unwrap_or(0.0);
                    let db = b.metadata.as_ref().and_then(|m| m.duration).unwrap_or(0.0);
                    db.total_cmp(&da)
                });
            }
            QueueSortMode::SizeDesc => {
                self.items.sort_by(|a, b| {
                    let sa = a.metadata.as_ref().and_then(|m| m.size_bytes).unwrap_or(0);
                    let sb = b.metadata.as_ref().and_then(|m| m.size_bytes).unwrap_or(0);
                    sb.cmp(&sa)
                });
            }
            QueueSortMode::DateOldest | QueueSortMode::DateNewest => {
                let ts = |item: &QueueItem| -> u64 {
                    std::fs::metadata(&item.source_path)
                        .ok()
                        .and_then(|m| m.created().ok().or_else(|| m.modified().ok()))
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                };
                if mode == QueueSortMode::DateOldest {
                    self.items.sort_by_key(ts);
                } else {
                    self.items.sort_by_key(|a| std::cmp::Reverse(ts(a)));
                }
            }
        }
        cx.notify();
    }

    fn handle_card_select(
        &mut self,
        id: QueueItemId,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let toggle_mod = modifiers.control || modifiers.platform;
        if modifiers.shift {
            let visible = self.visible_queue_item_ids();
            let anchor = self.selected_item_id.unwrap_or(id);
            if let (Some(a_idx), Some(b_idx)) = (
                visible.iter().position(|&v| v == anchor),
                visible.iter().position(|&v| v == id),
            ) {
                let (lo, hi) = if a_idx <= b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                self.selected_item_ids.clear();
                for &vid in &visible[lo..=hi] {
                    self.selected_item_ids.insert(vid);
                }
                self.selected_item_id = Some(id);
                self.selected_group_id = None;
                cx.notify();
                return;
            }
        } else if toggle_mod {
            if self.selected_item_ids.is_empty()
                && let Some(prev) = self.selected_item_id
            {
                self.selected_item_ids.insert(prev);
            }
            if !self.selected_item_ids.remove(&id) {
                self.selected_item_ids.insert(id);
                self.select_item(id, window, cx);
            } else {
                self.selected_item_id = self.selected_item_ids.iter().next().copied();
                cx.notify();
            }
            return;
        }
        self.selected_item_ids.clear();
        self.selected_item_ids.insert(id);
        self.select_item(id, window, cx);
    }

    fn start_inline_comment(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.selected_item_ids.clear();
        self.selected_item_ids.insert(id);
        let current = self
            .find_item(id)
            .and_then(|i| {
                i.comment.clone().or_else(|| {
                    i.metadata_edits
                        .as_ref()
                        .and_then(|m| m.comment.clone())
                })
            })
            .unwrap_or_default();
        self.inline_comment_item_id = Some(id);
        self.syncing_output_input = true;
        self.inline_comment_input.update(cx, |inp, cx| {
            inp.set_value(current, window, cx);
            inp.focus(window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    fn cycle_inline_comment(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.visible_queue_item_ids();
        if visible.is_empty() {
            return;
        }
        let next_id = if let Some(curr) = self.inline_comment_item_id.or(self.selected_item_id) {
            if let Some(pos) = visible.iter().position(|&v| v == curr) {
                let next_pos = if reverse {
                    (pos + visible.len() - 1) % visible.len()
                } else {
                    (pos + 1) % visible.len()
                };
                visible[next_pos]
            } else {
                visible[0]
            }
        } else {
            visible[0]
        };
        self.start_inline_comment(next_id, window, cx);
    }

    fn group_selected_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting || self.selected_item_ids.len() < 2 {
            return;
        }
        let selected = self.selected_item_ids.clone();
        let mut moved = Vec::new();
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.items) {
            if selected.contains(&item.id) && item.status != ConversionStatus::Converting {
                moved.push(item);
            } else {
                remaining.push(item);
            }
        }
        self.items = remaining;
        if moved.is_empty() {
            return;
        }
        let count = moved.len();
        let idx = self.groups.len() + 1;
        let name = format!("Group {idx}");
        let mut grp = EncodingGroup::new(name.clone(), moved);
        grp.preset = self.settings.default_group_preset;
        grp.concat_enabled = self.settings.default_group_merge;
        grp.sequential_naming_enabled =
            self.settings.default_group_sequential_naming && !grp.concat_enabled;
        let gid = grp.id;
        self.groups.push(grp);
        self.selected_item_ids.clear();
        self.selected_item_id = None;
        self.inline_comment_item_id = None;
        self.select_group(gid, window, cx);
        self.persist_last_session();
        self.status_notice = Some(format!(
            "Created encoding group \"{name}\" from {count} selected clip(s)."
        ));
        cx.notify();
    }

    fn batch_toggle_mute_selected(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<QueueItemId> = self.selected_item_ids.iter().copied().collect();
        if ids.is_empty() {
            return;
        }
        let all_muted = ids.iter().all(|id| {
            self.find_item(*id)
                .and_then(|i| i.audio_routing.as_ref())
                .is_some_and(|r| r.mute_all)
        });
        let next_muted = !all_muted;
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                let streams = item
                    .metadata
                    .as_ref()
                    .map(|m| m.audio_streams.clone())
                    .unwrap_or_default();
                let routing = item
                    .audio_routing
                    .get_or_insert_with(|| AudioRoutingConfig::from_streams(&streams));
                routing.mute_all = next_muted;
            }
        }
        self.status_notice = Some(format!(
            "{} {} selected clip(s).",
            if next_muted { "Muted" } else { "Unmuted" },
            ids.len()
        ));
        cx.notify();
    }

    fn batch_toggle_date_tag_selected(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<QueueItemId> = self.selected_item_ids.iter().copied().collect();
        if ids.is_empty() {
            return;
        }
        let all_on = ids
            .iter()
            .all(|id| self.find_item(*id).is_some_and(|i| i.include_date_tag));
        let next_on = !all_on;
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                item.include_date_tag = next_on;
            }
        }
        self.status_notice = Some(format!(
            "Date tag {} for {} selected clip(s).",
            if next_on { "On" } else { "Off" },
            ids.len()
        ));
        cx.notify();
    }

    fn batch_reset_selected(&mut self, cx: &mut Context<Self>) {
        let clear_edits = self.settings.reset_clears_edits;
        let ids: Vec<QueueItemId> = self.selected_item_ids.iter().copied().collect();
        let mut reset_count = 0usize;
        for id in ids {
            if let Some(item) = self.find_item_mut(id)
                && item.status != ConversionStatus::Converting
            {
                Self::reset_item_with_policy(item, clear_edits);
                reset_count += 1;
            }
        }
        if reset_count > 0 {
            self.status_notice = Some(format!("Reset {reset_count} selected clip(s)."));
            cx.notify();
        }
    }

    fn batch_remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_item_ids.clone();
        if selected.is_empty() {
            return;
        }
        let mut removed = 0usize;
        self.items.retain(|i| {
            if selected.contains(&i.id) && i.status != ConversionStatus::Converting {
                removed += 1;
                false
            } else {
                true
            }
        });
        for id in &selected {
            if !self.items.iter().any(|i| i.id == *id) {
                self.thumbnails.remove(id);
                self.selected_item_ids.remove(id);
                if self.inline_comment_item_id == Some(*id) {
                    self.inline_comment_item_id = None;
            self.inline_rename_item_id = None;
            self.inline_rename_group_id = None;
            self.context_menu = None;
            self.confirm_action = None;
            self.tc_sheet_error = None;
                }
            }
        }
        if self
            .selected_item_id
            .is_some_and(|id| !self.items.iter().any(|i| i.id == id))
        {
            self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
            if let Some(next_id) = self.items.first().map(|i| i.id) {
                self.select_item(next_id, window, cx);
            } else {
                self.selected_item_id = None;
                self.clear_inspector_inputs(window, cx);
            }
        }
        if removed > 0 {
            self.persist_last_session();
            self.status_notice = Some(format!("Removed {removed} clip(s) from queue."));
            cx.notify();
        }
    }

    pub fn new(initial_files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_options(
            CliLaunchOptions {
                initial_files,
                ..Default::default()
            },
            window,
            cx,
        )
    }

    pub fn new_with_options(
        launch_opts: CliLaunchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut settings = AppSettings::load();
        if settings.settings_sync_enabled
            && let Some(sync_folder) = settings.settings_sync_folder.clone()
            && let Err(err) = settings.sync_with_folder(&sync_folder)
        {
            tracing::warn!("Settings folder sync on launch failed: {err}");
        }
        let persisted_output_dir_before_cli = if let Some(dir) = launch_opts.output_dir_override {
            let orig = settings.output_dir.clone();
            settings.output_dir = dir;
            Some(orig)
        } else {
            None
        };
        let quit_on_complete = launch_opts.quit_on_complete;
        let binaries = MediaBinaries::discover_from_settings(&settings);
        let selected_preset = launch_opts
            .preset_override
            .unwrap_or(settings.default_preset);
        let mpv_preview = cx.new(|cx| {
            let mut pv = MpvPreviewView::new(cx);
            pv.set_preferred_timecode_mode(settings.preferred_timecode_display_mode, cx);
            pv
        });
        let libmpv_ok = mpv_preview.read(cx).is_available();
        let settings_view = cx.new(|cx| {
            SettingsView::new(settings.clone(), binaries.clone(), libmpv_ok, window, cx)
        });
        let analytics_view = cx.new(|cx| {
            let mut av = AnalyticsView::new(binaries.clone(), cx);
            av.sync_analytics_settings(
                settings.analytics_comparison_use_source_res,
                settings.analytics_vmaf_model.clone(),
                settings.analytics_ssimulacra2_max_frames,
                cx,
            );
            av
        });
        let camera_card_view =
            cx.new(|cx| CameraCardImportView::new(binaries.clone(), window, cx));
        let capture_view =
            cx.new(|cx| CaptureView::new(binaries.clone(), settings.capture.clone(), cx));
        let merge_view = cx.new(|cx| {
            let mut mv = MergeView::new(
                binaries.clone(),
                settings.output_dir.clone(),
                settings.preset_options.clone(),
                window,
                cx,
            );
            mv.set_merge_policy(
                settings.native_mxf_trimmed_merge,
                settings.export_stitch_markers,
                settings.ignore_stitch_timecode_trim_offset,
                cx,
            );
            mv
        });
        let whisper_cfg = WhisperConfig {
            model: settings.whisper_model,
            model_path: settings.whisper_model_path.clone(),
            language: settings.whisper_language.clone(),
            translate_to_english: settings.whisper_translate_to_english,
            format: settings.whisper_format,
            vad_enabled: settings.whisper_vad_enabled,
            vad_model_path: settings.silero_vad_model_override.clone(),
            vad_threshold: settings.whisper_vad_threshold,
            vad_min_speech_ms: settings.whisper_vad_min_speech_ms,
            vad_min_silence_ms: settings.whisper_vad_min_silence_ms,
            wav2vec2_enabled: settings.wav2vec2_enabled,
            wav2vec2_model_dir: settings.wav2vec2_model_dir.clone(),
            speaker_style: settings.whisper_speaker_style,
            max_line_length: settings.whisper_max_line_length,
            audio_stream_index: None,
            vocabulary: settings.whisper_vocabulary.clone(),
            faster_transcription: settings.whisper_faster_transcription,
            trim_start: None,
            trim_end: None,
        };
        let transcription_view = cx.new(|cx| {
            let mut tv = TranscriptionView::new(
                binaries.clone(),
                settings.output_dir.clone(),
                whisper_cfg,
                window,
                cx,
            );
            tv.set_ocr_language(settings.ocr_language.clone(), cx);
            tv
        });
        let upload_view = cx.new(|cx| {
            UploadView::new(binaries.clone(), settings.rclone.clone(), window, cx)
        });
        let download_view = cx.new(|cx| {
            let mut dv = DownloadView::new(
                binaries.clone(),
                settings.download_dir.clone(),
                settings.ytdlp_quality,
                settings.ytdlp_cookie_source,
                settings.ytdlp_auto_enqueue,
                window,
                cx,
            );
            dv.set_prefer_ytdlp_rs(settings.prefer_ytdlp_rs, cx);
            dv.set_allow_private_network(settings.ytdlp_allow_private_network, cx);
            dv.set_extended_options(
                settings.ytdlp_filename_restriction,
                settings.ytdlp_cookie_profile.clone(),
                settings.ytdlp_auto_encode,
                settings.ytdlp_auto_upload,
                settings.ytdlp_keep_awake_while_waiting,
                cx,
            );
            dv.set_growing_file_recording(settings.ytdlp_growing_file_recording, cx);
            dv
        });
        let mut encode_history = EncodeHistoryStore::load();
        let recovered_interrupted = encode_history.recover_interrupted_on_startup();
        let _ = encode_history.save();
        let app_session_id = uuid::Uuid::new_v4();
        let last_session = LastSessionSnapshot::load();
        let history_view = cx.new(|cx| {
            let mut hv = HistoryView::new(encode_history.clone(), last_session.clone(), window, cx);
            hv.set_current_session_id(app_session_id);
            hv
        });
        let output_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Default (source + preset suffix)"));
        let group_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Group master name…"));
        let meta_title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Title tag…"));
        let meta_artist_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Artist / Author…"));
        let meta_album_input = cx.new(|cx| InputState::new(window, cx).placeholder("Album / Project…"));
        let meta_copyright_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Copyright…"));
        let meta_comment_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Comment…"));
        let meta_desc_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Description…"));
        let meta_timecode_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("01:00:00:00"));
        let metadata_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search fields & values (Ctrl+F)…")
        });
        let queue_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter queue (Ctrl+F)…")
        });
        let inline_comment_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Metadata comment (Enter to finish · Tab next)…")
        });
        let inline_rename_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Output name (Enter to apply, Esc to cancel)…")
        });
        let tc_sheet_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("01:00:00:00 or 01:00:00;00")
        });
        let url_overlay_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste video or stream URL (Enter to download, ↑/↓ history)…")
        });
        let url_overlay_clip_start =
            cx.new(|cx| InputState::new(window, cx).placeholder("Start (e.g. 1:30)"));
        let url_overlay_clip_end =
            cx.new(|cx| InputState::new(window, cx).placeholder("End (e.g. 4:10)"));
        let pkg_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Title shown on server / player"));
        let pkg_annotation_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional annotation note"));
        let pkg_rating_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. PG-13"));
        let pkg_lang_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. en, fr, nb"));
        let url_overlay_sub =
            cx.subscribe_in(&url_overlay_input, window, |this, _, event, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => {
                        this.submit_url_overlay(window, cx);
                    }
                    InputEvent::Change => {
                        this.url_overlay_error = None;
                        cx.notify();
                    }
                    _ => {}
                }
            });
        let url_clip_start_sub =
            cx.subscribe_in(&url_overlay_clip_start, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.url_overlay_error = None;
                    cx.notify();
                }
            });
        let url_clip_end_sub =
            cx.subscribe_in(&url_overlay_clip_end, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.url_overlay_error = None;
                    cx.notify();
                }
            });
        let meta_search_sub =
            cx.subscribe_in(&metadata_search_input, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.metadata_view.search_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            });
        let queue_search_sub =
            cx.subscribe_in(&queue_search_input, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.queue_search_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            });
        let inline_comment_sub = cx.subscribe_in(
            &inline_comment_input,
            window,
            |this, state, event, window, cx| {
                if this.syncing_output_input {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        if let Some(id) = this.inline_comment_item_id {
                            let val = state.read(cx).value().trim().to_string();
                            let opt = if val.is_empty() { None } else { Some(val.clone()) };
                            if let Some(item) = this.find_item_mut(id) {
                                item.comment = opt.clone();
                                if let Some(edits) = item.metadata_edits.as_mut() {
                                    edits.comment = opt;
                                }
                            }
                            if this.selected_item_id == Some(id) {
                                this.syncing_output_input = true;
                                this.meta_comment_input.update(cx, |inp, cx| {
                                    inp.set_value(val, window, cx);
                                });
                                this.syncing_output_input = false;
                            }
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        this.inline_comment_item_id = None;
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        let inline_rename_sub = cx.subscribe_in(
            &inline_rename_input,
            window,
            |this, state, event, window, cx| {
                if this.syncing_output_input {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let raw = state.read(cx).value().trim().to_string();
                        this.commit_inline_rename(raw, window, cx);
                    }
                    _ => {}
                }
            },
        );
        let tc_sheet_sub = cx.subscribe_in(
            &tc_sheet_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_output_input {
                    return;
                }
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. })
                    && let Some(ActiveSheet::Timecode(item_id)) = this.active_sheet
                {
                    let raw = state.read(cx).value().trim().to_string();
                    this.apply_tc_sheet_value(item_id, raw, cx);
                }
            },
        );
        mpv_preview.update(cx, |pv, cx| {
            pv.set_shortcuts(settings.shortcuts.clone());
            pv.set_waveform_log_scale(settings.trim_waveform_log_scale, cx);
        });

        let mpv_sub = cx.subscribe(&mpv_preview, |this, _, event: &MpvPreviewEvent, cx| {
            match event {
                MpvPreviewEvent::TrimChanged { item_id, trim } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        item.trim = trim.clone();
                        cx.notify();
                    }
                }
                MpvPreviewEvent::CropChanged { item_id, crop } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        item.crop = crop.clone();
                        cx.notify();
                    }
                }
                MpvPreviewEvent::OpenFullscreen { item_id } => {
                    this.open_fullscreen_player(*item_id, cx);
                }
                MpvPreviewEvent::TakeScreenshot {
                    item_id,
                    timestamp_secs,
                } => {
                    this.take_item_screenshot(*item_id, *timestamp_secs, cx);
                }
                MpvPreviewEvent::ImageSequenceFpsChanged { item_id, fps } => {
                    if let Some(item) = this.find_item_mut(*item_id)
                        && let Some(seq) = item.image_sequence.as_mut()
                    {
                        seq.fps = (*fps).round().clamp(1.0, 240.0) as u32;
                        this.persist_last_session();
                        cx.notify();
                    }
                }
                MpvPreviewEvent::WaveformLogScaleChanged(log_scale) => {
                    this.settings.trim_waveform_log_scale = *log_scale;
                    this.save_settings_safely();
                    cx.notify();
                }
                MpvPreviewEvent::ExportGainChanged { item_id, gain_db } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        let adj = item.adjustments.get_or_insert_with(MediaAdjustments::default);
                        adj.audio_gain_db = *gain_db;
                        if !adj.is_active() {
                            item.adjustments = None;
                        }
                        this.persist_last_session();
                        cx.notify();
                    }
                }
            }
        });

        let settings_sub = cx.subscribe(&settings_view, |this, _, event: &SettingsEvent, cx| {
            match event {
                SettingsEvent::Updated(new_settings) => {
                    let watch_dir_changed =
                        this.settings.watch_folder_path != new_settings.watch_folder_path;
                    let preset_changed =
                        this.settings.default_preset != new_settings.default_preset;
                    this.settings = (**new_settings).clone();
                    this.save_settings_safely();
                    if preset_changed {
                        this.selected_preset = this.settings.default_preset;
                    }
                    this.binaries = MediaBinaries::discover_from_settings(&this.settings);
                    if watch_dir_changed
                        && let Some(dir) = this.settings.watch_folder_path.as_deref()
                        && let Ok(mut guard) = this.watch_scanner.lock()
                    {
                        let opts = WatchPollOptions {
                            include_subfolders: this.settings.watch_folder_include_subfolders,
                            retention_days: this.settings.watch_folder_ledger_retention_days,
                            settling_secs: this.settings.watch_folder_settling_secs,
                            ignore_older_days: this.settings.watch_folder_ignore_older_days,
                            ignore_older_secs: this.settings.effective_watch_ignore_older_secs(),
                        };
                        guard.seed_existing_with_options(
                            dir,
                            Some(&this.settings.output_dir),
                            opts,
                        );
                    }
                    this.sync_watch_power_guard();
                    this.sync_all_child_views(cx);
                    this.sync_encode_history_if_enabled(cx);
                    cx.notify();
                }
                SettingsEvent::RedetectBinaries => {
                    this.binaries = MediaBinaries::discover_from_settings(&this.settings);
                    this.sync_all_child_views(cx);
                    cx.notify();
                }
                SettingsEvent::ForgetWatchLedger => {
                    if let Ok(mut guard) = this.watch_scanner.lock() {
                        guard.forget_imported();
                    }
                    this.status_notice =
                        Some("Cleared watch folder import ledger; files can now be re-imported.".into());
                    cx.notify();
                }
                SettingsEvent::CleanupOutputs => {
                    this.run_output_folder_cleanup(cx);
                }
                SettingsEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            }
        });

        let analytics_sub = cx.subscribe_in(
            &analytics_view,
            window,
            |this, _, event: &AnalyticsEvent, window, cx| {
                match event {
                    AnalyticsEvent::ApplyTrim {
                        item_id,
                        start,
                        end,
                    } => {
                        if let Some(item) = this.find_item_mut(*item_id) {
                            let next_trim = TrimPlan {
                                start: *start,
                                end: *end,
                            };
                            let crop = item.crop.clone();
                            item.trim = next_trim.clone();
                            this.mpv_preview.update(cx, |pv, cx| {
                                pv.sync_item_edits(*item_id, next_trim, crop, cx);
                            });
                            cx.notify();
                        }
                    }
                    AnalyticsEvent::ApplyLoudnessTarget { item_id, config } => {
                        if let Some(item) = this.find_item_mut(*item_id) {
                            item.loudness_override = Some(config.clone());
                            cx.notify();
                        }
                    }
                    AnalyticsEvent::SeekPreview { item_id, time_secs } => {
                        let id = *item_id;
                        let target_secs = (*time_secs).max(0.0);
                        this.active_page = ActivePage::Queue;
                        this.preview_item(id, window, cx);
                        this.mpv_preview.update(cx, |pv, cx| {
                            pv.seek_absolute(target_secs, cx);
                        });
                        this.status_notice = Some(format!(
                            "Opened preview at {}.",
                            format_duration(target_secs)
                        ));
                        cx.notify();
                    }
                    AnalyticsEvent::Close => {
                        this.active_page = ActivePage::Queue;
                        cx.notify();
                    }
                }
            },
        );

        let merge_sub = cx.subscribe(&merge_view, |this, _, event: &MergeEvent, cx| match event {
            MergeEvent::RequestSyncFromQueue => {
                this.sync_merge_clips_from_queue(cx);
            }
            MergeEvent::RequestOpenCameraCard => {
                let bins = this.binaries.clone();
                this.camera_card_view.update(cx, |cv, cx| {
                    cv.sync_binaries(bins, cx);
                });
                this.active_page = ActivePage::CameraCard;
                cx.notify();
            }
            MergeEvent::SaveGroupEdits {
                group_id,
                clips,
                markers,
                master_name,
            } => {
                if let Some(group) = this.groups.iter_mut().find(|g| g.id == *group_id) {
                    let old_items = std::mem::take(&mut group.items);
                    let mut rebuilt = Vec::with_capacity(clips.len());
                    let mut any_changed = old_items.len() != clips.len();
                    for (idx, mc) in clips.iter().enumerate() {
                        let existing = old_items
                            .iter()
                            .find(|i| i.id == mc.id)
                            .or_else(|| old_items.iter().find(|i| i.source_path == mc.path));
                        let changed = match existing {
                            Some(orig) => {
                                orig.source_path != mc.path
                                    || orig.trim != mc.trim
                                    || old_items.get(idx).is_none_or(|at| at.id != orig.id)
                            }
                            None => true,
                        };
                        let mut item = existing
                            .cloned()
                            .unwrap_or_else(|| QueueItem::new(mc.path.clone()));
                        item.id = mc.id;
                        item.trim = mc.trim.clone();
                        if changed {
                            item.reset();
                            any_changed = true;
                        }
                        rebuilt.push(item);
                    }
                    group.items = rebuilt;
                    if group.markers != *markers {
                        group.markers = markers.clone();
                        any_changed = true;
                    }
                    if !master_name.trim().is_empty() && group.name != *master_name {
                        group.name = master_name.clone();
                        any_changed = true;
                    }
                    group.normalize_sequential_naming();
                    if any_changed {
                        group.reset();
                    }
                    let new_ids: Vec<QueueItemId> = group
                        .items
                        .iter()
                        .filter(|i| !i.metadata_loaded || !this.thumbnails.contains_key(&i.id))
                        .map(|i| i.id)
                        .collect();
                    this.status_notice = Some(format!(
                        "Updated group \"{}\" ({} clips, {} markers).",
                        group.name,
                        group.items.len(),
                        group.markers.len(),
                    ));
                    for id in new_ids {
                        this.spawn_probe_and_thumbnail(id, cx);
                    }
                }
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
            MergeEvent::Completed {
                output_path,
                source_paths,
                preset_name,
                media_duration_secs,
                encode_duration_secs,
            } => {
                if this.settings.post_conversion.record_encode_history {
                    let (dev_id, host) = local_history_device_identity();
                    let input_size_bytes: u64 = source_paths
                        .iter()
                        .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
                        .sum();
                    let output_size_bytes = if output_path.is_dir() {
                        amc_media::measure_dir_bytes(output_path)
                    } else {
                        std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0)
                    };
                    let primary_src = source_paths
                        .first()
                        .cloned()
                        .unwrap_or_else(|| output_path.clone());
                    this.encode_history.record(EncodeHistoryEntry {
                        id: uuid::Uuid::new_v4(),
                        timestamp_utc: now_utc_secs(),
                        source_path: primary_src,
                        output_path: Some(output_path.clone()),
                        preset_name: preset_name.clone(),
                        outcome: EncodeOutcome::Succeeded,
                        input_size_bytes,
                        output_size_bytes,
                        media_duration_secs: *media_duration_secs,
                        encode_duration_secs: *encode_duration_secs,
                        error_message: None,
                        device_id: Some(dev_id),
                        machine_name: Some(host),
                        source_paths: source_paths.clone(),
                        is_merge: true,
                        package_metadata: None,
                        source_url: None,
                        session_id: Some(this.app_session_id),
                        source_facts: None,
                        recipe: None,
                    });
                    let _ = this.encode_history.save();
                    this.sync_history_view(cx);
                    this.sync_encode_history_if_enabled(cx);
                }
                if output_path.is_file() {
                    let ledger_path = amc_media::CompletedOutputLedger::default_path();
                    let mut ledger = amc_media::CompletedOutputLedger::load_from(&ledger_path);
                    if ledger.mark_completed(output_path) {
                        let _ = ledger.save_to(&ledger_path);
                    }
                }
                this.status_notice = Some(format!(
                    "Merged clip saved: {}",
                    output_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("merged output")
                ));
                cx.notify();
            }
            MergeEvent::EnqueueOutput(path) => {
                this.enqueue_paths(vec![path.clone()], cx);
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
            MergeEvent::Close => {
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
        });

        let camera_card_sub = cx.subscribe_in(
            &camera_card_view,
            window,
            |this, _, event: &CameraCardEvent, window, cx| match event {
                CameraCardEvent::OpenInTimeline {
                    clips,
                    master_name,
                    preset,
                    preferred_mode,
                } => {
                    let bins = this.binaries.clone();
                    let out_dir = this.settings.output_dir.clone();
                    let opts = this.settings.preset_options.clone();
                    let clips = clips.clone();
                    let master_name = master_name.clone();
                    let preset = *preset;
                    let preferred_mode = *preferred_mode;
                    this.merge_view.update(cx, |mv, cx| {
                        mv.sync_config(bins, out_dir, opts, cx);
                        mv.load_from_camera_card(
                            clips,
                            master_name,
                            preset,
                            preferred_mode,
                            window,
                            cx,
                        );
                    });
                    this.active_page = ActivePage::Merge;
                    cx.notify();
                }
                CameraCardEvent::ImportAsGroups {
                    groups: incoming,
                    preset,
                    stream_copy_container,
                    upload_enabled,
                    upload_profile_id,
                    auto_encode,
                } => {
                    if let Some(pid) = upload_profile_id {
                        this.settings.rclone.active_profile_id = Some(*pid);
                        let _ = this.settings.save();
                        let rc = this.settings.rclone.clone();
                        let bins = this.binaries.clone();
                        this.upload_view.update(cx, |uv, cx| {
                            uv.sync_config(bins, rc, cx);
                        });
                    }
                    if let Some(container) = stream_copy_container {
                        this.settings.preset_options.stream_copy_container = *container;
                        let _ = this.settings.save();
                    }
                    let count = incoming.len();
                    let mut first_gid = None;
                    let mut probe_ids = Vec::new();
                    for (name, paths, group_concat) in incoming {
                        let items: Vec<QueueItem> = paths
                            .iter()
                            .cloned()
                            .map(|p| {
                                let mut it = QueueItem::new(p);
                                this.apply_default_item_flags(&mut it);
                                it
                            })
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        for it in &items {
                            probe_ids.push(it.id);
                        }
                        let mut grp = EncodingGroup::new(name, items);
                        grp.preset = Some(*preset);
                        grp.concat_enabled = *group_concat;
                        grp.upload_enabled = *upload_enabled;
                        if first_gid.is_none() {
                            first_gid = Some(grp.id);
                        }
                        this.groups.push(grp);
                    }
                    for id in probe_ids {
                        this.spawn_probe_and_thumbnail(id, cx);
                    }
                    if let Some(gid) = first_gid {
                        this.select_group(gid, window, cx);
                    }
                    this.persist_last_session();
                    this.status_notice = Some(format!(
                        "Imported {count} encoding group(s) from memory card."
                    ));
                    this.active_page = ActivePage::Queue;
                    if *auto_encode && !this.is_converting {
                        this.start_conversion(cx);
                    }
                    cx.notify();
                }
                CameraCardEvent::OpenUploadSettings => {
                    let s = this.settings.clone();
                    let b = this.binaries.clone();
                    let mpv = this.mpv_preview.read(cx).is_available();
                    this.settings_view.update(cx, |sv, cx| {
                        sv.sync_from_app(s, b, mpv, window, cx);
                        sv.open_tab(crate::settings_view::SettingsTab::Integrations, window, cx);
                    });
                    this.active_page = ActivePage::Settings;
                    cx.notify();
                }
                CameraCardEvent::ImportToQueue { paths } => {
                    this.enqueue_paths(paths.clone(), cx);
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                CameraCardEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            },
        );

        let capture_sub = cx.subscribe_in(
            &capture_view,
            window,
            |this, _, event: &CaptureEvent, window, cx| match event {
                CaptureEvent::EnqueueRecording(path) => {
                    this.enqueue_paths(vec![path.clone()], cx);
                    this.status_notice = Some(format!(
                        "Added screen capture to queue: {}",
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("recording")
                    ));
                    cx.notify();
                }
                CaptureEvent::OpenInTimeline(path) => {
                    let path_bg = path.clone();
                    let ffprobe_bg = this.binaries.ffprobe.clone();
                    let bins = this.binaries.clone();
                    let out_dir = this.settings.output_dir.clone();
                    let opts = this.settings.preset_options.clone();
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("ScreenCapture")
                        .to_string();
                    let clip_initial = MergeClip::from_metadata(
                        uuid::Uuid::new_v4(),
                        path.clone(),
                        TrimPlan::default(),
                        None,
                    );
                    let clip_id = clip_initial.id;
                    this.merge_view.update(cx, |mv, cx| {
                        mv.sync_config(bins, out_dir, opts, cx);
                        mv.load_from_camera_card(
                            vec![clip_initial],
                            stem,
                            ExportPreset::H264,
                            amc_core::MergeMode::StreamCopy,
                            window,
                            cx,
                        );
                    });
                    this.active_page = ActivePage::Merge;
                    cx.notify();

                    if let Some(ffprobe) = ffprobe_bg {
                        let path_for_clip = path_bg.clone();
                        cx.spawn(async move |this, cx| {
                            let meta = cx
                                .background_executor()
                                .spawn(async move { probe_file(&ffprobe, &path_bg).ok() })
                                .await;
                            if let Some(meta) = meta {
                                let probed_clip = MergeClip::from_metadata(
                                    clip_id,
                                    path_for_clip.clone(),
                                    TrimPlan::default(),
                                    Some(&meta),
                                );
                                let _ = this.update(cx, |view, cx| {
                                    view.merge_view.update(cx, |mv, cx| {
                                        mv.update_clip_metadata_by_path(
                                            &path_for_clip,
                                            &probed_clip,
                                            cx,
                                        );
                                    });
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }
                }
                CaptureEvent::SettingsChanged(cap_settings) => {
                    this.settings.capture = cap_settings.clone();
                    this.save_settings_safely();
                }
                CaptureEvent::RecordingStateChanged { .. } => {
                    cx.notify();
                }
                CaptureEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            },
        );

        let transcription_sub = cx.subscribe(
            &transcription_view,
            |this, _, event: &TranscriptionEvent, cx| match event {
                TranscriptionEvent::AttachSubtitle { item_id, srt_path } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        item.subtitle = Some(SubtitleAttachment::new(srt_path.clone()));
                        this.status_notice = Some("Attached Whisper SRT subtitles to clip.".into());
                        cx.notify();
                    }
                }
                TranscriptionEvent::ConfigChanged(cfg) => {
                    this.settings.whisper_model = cfg.model;
                    this.settings.whisper_model_path = cfg.model_path.clone();
                    this.settings.whisper_language = cfg.language.clone();
                    this.settings.whisper_format = cfg.format;
                    this.settings.whisper_translate_to_english = cfg.translate_to_english;
                    this.settings.whisper_vad_enabled = cfg.vad_enabled;
                    this.settings.silero_vad_model_override = cfg.vad_model_path.clone();
                    this.settings.whisper_vad_threshold = cfg.vad_threshold;
                    this.settings.whisper_speaker_style = cfg.speaker_style;
                    this.settings.whisper_max_line_length = cfg.max_line_length;
                    this.settings.whisper_vocabulary = cfg.vocabulary.clone();
                    this.settings.whisper_faster_transcription = cfg.faster_transcription;
                    this.settings.wav2vec2_enabled = cfg.wav2vec2_enabled;
                    this.settings.wav2vec2_model_dir = cfg.wav2vec2_model_dir.clone();
                    this.save_settings_safely();
                }
                TranscriptionEvent::OcrLanguageChanged(lang) => {
                    this.settings.ocr_language = lang.clone();
                    this.save_settings_safely();
                }
                TranscriptionEvent::ModelPathChanged(path) => {
                    this.settings.whisper_model_path = path.clone();
                    this.save_settings_safely();
                }
                TranscriptionEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            },
        );

        let upload_sub = cx.subscribe(&upload_view, |this, _, event: &UploadEvent, cx| match event {
            UploadEvent::ConfigChanged(cfg) => {
                this.settings.rclone = cfg.clone();
                this.save_settings_safely();
            }
            UploadEvent::RequestUploadCompletedQueue => {
                let mut completed: Vec<PathBuf> = this
                    .items
                    .iter()
                    .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                    .filter(|i| i.status == ConversionStatus::Done)
                    .filter_map(|i| i.output_path.clone())
                    .filter(|p| p.is_file() || p.is_dir())
                    .collect();
                for g in &this.groups {
                    if g.effective_status() == ConversionStatus::Done
                        && let Some(p) = &g.output_path
                        && (p.is_file() || p.is_dir())
                        && !completed.contains(p)
                    {
                        completed.push(p.clone());
                    }
                }
                if completed.is_empty() {
                    this.status_notice = Some("No completed converted files in the queue yet.".into());
                } else {
                    this.upload_view.update(cx, |uv, cx| {
                        for p in completed {
                            uv.enqueue_upload(p, cx);
                        }
                    });
                }
                cx.notify();
            }
            UploadEvent::Close => {
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
        });

        let download_sub = cx.subscribe(&download_view, |this, _, event: &DownloadEvent, cx| {
            match event {
                DownloadEvent::Completed {
                    path,
                    url,
                    auto_enqueue,
                    auto_encode,
                    auto_upload,
                } => {
                    if *auto_enqueue {
                        this.enqueue_paths(vec![path.clone()], cx);
                        let mut queued_id = None;
                        if let Some(item) = this
                            .items
                            .iter_mut()
                            .rev()
                            .find(|i| i.source_path == *path)
                        {
                            item.source_url = Some(url.clone());
                            if *auto_upload {
                                item.auto_upload = true;
                            }
                            queued_id = Some(item.id);
                        }
                        this.persist_last_session();
                        this.status_notice = Some(format!(
                            "Downloaded and queued: {}",
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("media file")
                        ));
                        if *auto_encode
                            && let Some(id) = queued_id
                            && !this.is_converting
                        {
                            this.start_single_item_conversion(id, cx);
                        }
                        cx.notify();
                    }
                }
                DownloadEvent::EnqueueFile(path) => {
                    this.enqueue_paths(vec![path.clone()], cx);
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                DownloadEvent::SettingsChanged {
                    quality,
                    cookie_source,
                    auto_enqueue,
                    prefer_ytdlp_rs,
                    download_dir,
                } => {
                    this.settings.ytdlp_quality = *quality;
                    this.settings.ytdlp_cookie_source = *cookie_source;
                    this.settings.ytdlp_auto_enqueue = *auto_enqueue;
                    this.settings.prefer_ytdlp_rs = *prefer_ytdlp_rs;
                    this.settings.download_dir = download_dir.clone();
                    this.save_settings_safely();
                    cx.notify();
                }
                DownloadEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            }
        });

        let input_sub =
            cx.subscribe_in(&output_name_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input {
                    return;
                }
                if matches!(event, InputEvent::Change)
                    && let Some(sel_id) = this.selected_item_id
                    && let Some(item) = this.find_item_mut(sel_id)
                {
                    let raw = state.read(cx).value().trim().to_string();
                    item.custom_output_stem = if raw.is_empty() { None } else { Some(raw) };
                    cx.notify();
                }
            });

        let group_name_sub =
            cx.subscribe_in(&group_name_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input {
                    return;
                }
                if matches!(event, InputEvent::Change)
                    && let Some(gid) = this.selected_group_id
                    && let Some(grp) = this.groups.iter_mut().find(|g| g.id == gid)
                {
                    let raw = state.read(cx).value().trim().to_string();
                    if !raw.is_empty() {
                        grp.name = raw;
                        if grp.sequential_naming_enabled {
                            grp.normalize_sequential_naming();
                        }
                        cx.notify();
                    }
                }
            });

        let meta_title_sub =
            cx.subscribe_in(&meta_title_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.title = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_artist_sub =
            cx.subscribe_in(&meta_artist_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.artist = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_album_sub =
            cx.subscribe_in(&meta_album_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.album = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_copyright_sub =
            cx.subscribe_in(&meta_copyright_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.copyright = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_comment_sub =
            cx.subscribe_in(&meta_comment_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                let opt = if val.is_empty() { None } else { Some(val.clone()) };
                if let Some(id) = this.selected_item_id
                    && let Some(item) = this.find_item_mut(id)
                {
                    item.comment = opt.clone();
                }
                this.update_selected_metadata_edits(|e| e.comment = opt, cx);
            });
        let meta_desc_sub =
            cx.subscribe_in(&meta_desc_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.description = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_tc_sub =
            cx.subscribe_in(&meta_timecode_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.timecode_override = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });

        let history_sub = cx.subscribe(&history_view, |this, _, event: &HistoryEvent, cx| {
            match event {
                HistoryEvent::RequeueFiles(paths) => {
                    this.enqueue_paths(paths.clone(), cx);
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::RequeueItems(saved_items) => {
                    let mut added_ids = Vec::new();
                    for saved in saved_items.iter().cloned() {
                        if !saved.source_path.exists() {
                            continue;
                        }
                        let item = saved.into_queue_item();
                        let id = item.id;
                        this.items.push(item);
                        added_ids.push(id);
                    }
                    if this.selected_item_id.is_none() {
                        this.selected_item_id = added_ids.first().copied();
                    }
                    for id in &added_ids {
                        this.spawn_probe_and_thumbnail(*id, cx);
                    }
                    this.persist_last_session();
                    this.status_notice = Some(format!(
                        "Re-queued {} item(s) with saved recipe.",
                        added_ids.len()
                    ));
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::RestoreSession(snap) => {
                    this.restore_last_session(snap.clone(), cx);
                    this.last_session_dismissed = true;
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::DiscardSession => {
                    LastSessionSnapshot::clear_saved();
                    this.last_session = None;
                    this.last_session_dismissed = true;
                    this.sync_history_view(cx);
                    this.status_notice = Some("Discarded saved last session.".into());
                    cx.notify();
                }
                HistoryEvent::RevealPath(path) => {
                    Self::reveal_path_on_disk(path);
                }
                HistoryEvent::RelinkSourcePaths(pairs) => {
                    let mut total_updated = 0usize;
                    for (old_p, new_p) in pairs {
                        total_updated += this.encode_history.relink_source_path(old_p, new_p);
                    }
                    if total_updated > 0 {
                        let _ = this.encode_history.save();
                        this.sync_history_view(cx);
                    }
                }
                HistoryEvent::RemoveEntry(id) => {
                    if this.encode_history.remove(*id) {
                        let _ = this.encode_history.save();
                        this.sync_history_view(cx);
                    }
                }
                HistoryEvent::ClearHistory => {
                    this.encode_history.clear();
                    let _ = this.encode_history.save();
                    this.sync_history_view(cx);
                }
                HistoryEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            }
        });

        let mut scanner = WatchFolderScanner::load_default();
        if settings.watch_folder_activate_on_launch
            && !settings.watch_folder_enabled
            && settings
                .watch_folder_path
                .as_deref()
                .is_some_and(|dir| dir.is_dir() && dir != settings.output_dir)
        {
            settings.watch_folder_enabled = true;
        }
        if settings.watch_folder_enabled
            && let Some(dir) = settings.watch_folder_path.as_deref()
        {
            let opts = WatchPollOptions {
                include_subfolders: settings.watch_folder_include_subfolders,
                retention_days: settings.watch_folder_ledger_retention_days,
                settling_secs: settings.watch_folder_settling_secs,
                ignore_older_days: settings.watch_folder_ignore_older_days,
                ignore_older_secs: settings.effective_watch_ignore_older_secs(),
            };
            scanner.seed_existing_with_options(dir, Some(&settings.output_dir), opts);
        }
        let init_watch_power_guard =
            (settings.watch_folder_enabled && settings.watch_folder_keep_awake)
                .then(|| PowerAssertionGuard::acquire("Watch folder monitoring active"));

        let init_url_auto_enqueue = settings.ytdlp_auto_enqueue;
        let init_dcp_kind =
            DcpContentKind::from_str_lossy(&settings.package_metadata.dcp_content_kind);
        let init_imf_kind =
            ImfContentKind::from_str_lossy(&settings.package_metadata.imf_content_kind);
        let init_meta_collapsed = settings.metadata_collapsed_sections.clone();

        let mut view = Self {
            focus_handle: cx.focus_handle(),
            binaries,
            settings,
            persisted_output_dir_before_cli,
            quit_on_complete,
            selected_preset,
            items: Vec::new(),
            groups: Vec::new(),
            queue_filter: QueueFilter::All,
            queue_sort: QueueSortMode::Manual,
            queue_search_query: String::new(),
            thumbnails: HashMap::new(),
            selected_item_id: None,
            selected_item_ids: HashSet::new(),
            selected_group_id: None,
            inline_comment_item_id: None,
            inline_rename_item_id: None,
            inline_rename_group_id: None,
            context_menu: None,
            confirm_action: None,
            tc_sheet_error: None,
            is_converting: false,
            batch_started_at: None,
            batch_start_progress: 0.0,
            last_window_title: "Aagedal Media Converter".to_string(),
            cancel_flag: None,
            active_item_cancel_flag: None,
            active_followups: 0,
            followup_cancel_flags: Vec::new(),
            item_subtitle_cancel_flags: HashMap::new(),
            pending_auto_clear_done: false,
            pending_quit_after_followups: false,
            conversion_power_guard: None,
            watch_power_guard: init_watch_power_guard,
            active_page: ActivePage::Queue,
            active_sheet: None,
            show_tools_menu: false,
            show_preset_drawer: false,
            show_preset_quick_select: false,
            preset_quick_select_index: 0,
            preset_override_target: None,
            show_watch_pending_popover: false,
            show_url_overlay: false,
            url_overlay_audio_only: false,
            url_overlay_live_from_start: false,
            url_overlay_clip_enabled: false,
            url_overlay_auto_enqueue: init_url_auto_enqueue,
            url_overlay_auto_encode: false,
            url_overlay_auto_upload: false,
            url_overlay_pasted_from_clipboard: false,
            url_overlay_schedule_delay_secs: None,
            url_overlay_history_idx: None,
            url_overlay_error: None,
            url_overlay_inspect: None,
            url_overlay_inspecting: false,
            dcp_draft_kind: init_dcp_kind,
            imf_draft_kind: init_imf_kind,
            show_about_modal: false,
            show_about_licenses: false,
            about_license_idx: 0,
            update_banner_release: None,
            update_banner_dismissed: false,
            audio_routing_selected_tracks: HashSet::new(),
            audio_routing_last_clicked_track: None,
            show_watch_drawer: false,
            show_all_item_overrides: false,
            metadata_view: MetadataViewState {
                collapsed_sections: init_meta_collapsed.into_iter().collect(),
                ..Default::default()
            },
            camera_card_view,
            capture_view,
            analytics_view,
            merge_view,
            transcription_view,
            upload_view,
            settings_view,
            download_view,
            history_view,
            encode_history,
            app_session_id,
            last_session,
            last_session_dismissed: false,
            watch_scanner: Arc::new(Mutex::new(scanner)),
            watch_ingested_count: 0,
            _watch_task: None,
            status_notice: (recovered_interrupted > 0).then(|| {
                format!(
                    "Recovered {recovered_interrupted} interrupted encode(s) from previous session — view in Encode History."
                )
            }),
            mpv_preview,
            output_name_input,
            group_name_input,
            meta_title_input,
            meta_artist_input,
            meta_album_input,
            meta_copyright_input,
            meta_comment_input,
            meta_desc_input,
            meta_popover_tab: MetadataPopoverTab::Comment,
            p2_import_progress: None,
            p2_import_failure_message: None,
            p2_import_cancel: None,
            group_created_toast: None,
            meta_timecode_input,
            metadata_search_input,
            queue_search_input,
            inline_comment_input,
            inline_rename_input,
            tc_sheet_input,
            url_overlay_input,
            url_overlay_clip_start,
            url_overlay_clip_end,
            pkg_title_input,
            pkg_annotation_input,
            pkg_rating_input,
            pkg_lang_input,
            syncing_output_input: false,
            tip_index: (now_utc_secs() as usize) % WORKFLOW_TIPS.len(),
            _subscriptions: vec![
                mpv_sub,
                settings_sub,
                analytics_sub,
                merge_sub,
                camera_card_sub,
                capture_sub,
                transcription_sub,
                upload_sub,
                download_sub,
                history_sub,
                input_sub,
                group_name_sub,
                meta_title_sub,
                meta_artist_sub,
                meta_album_sub,
                meta_copyright_sub,
                meta_comment_sub,
                meta_desc_sub,
                meta_tc_sub,
                meta_search_sub,
                queue_search_sub,
                inline_comment_sub,
                inline_rename_sub,
                tc_sheet_sub,
                url_overlay_sub,
                url_clip_start_sub,
                url_clip_end_sub,
            ],
        };

        view.start_watch_folder_loop(cx);
        if view.settings.output_cleanup_enabled {
            view.run_output_folder_cleanup(cx);
        }
        // Swift `OutputFolderCleanupService`: re-check expired outputs hourly while running.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(3600))
                    .await;
                let should_run = this
                    .update(cx, |view, cx| {
                        if view.settings.output_cleanup_enabled {
                            view.run_output_folder_cleanup(cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !should_run {
                    break;
                }
            }
        })
        .detach();
        let cache_policy = view.settings.preview_cache_policy;
        cx.background_executor()
            .spawn(async move {
                let _ = apply_preview_cache_policy(cache_policy);
            })
            .detach();

        // Automatic non-blocking GitHub Releases update check honoring frequency (Swift UpdateChecker parity).
        if view.settings.auto_check_updates {
            let now = now_utc_secs();
            let last = view.settings.last_update_check_utc.unwrap_or(0);
            let interval = view.settings.update_check_frequency.interval_secs();
            if now.saturating_sub(last) >= interval {
                cx.spawn(async move |this, cx| {
                    let check = cx
                        .background_executor()
                        .spawn(async move {
                            amc_media::check_latest_github_release(env!("CARGO_PKG_VERSION")).ok()
                        })
                        .await;
                    if let Some(res) = check {
                        let _ = this.update(cx, |v, cx| {
                            v.settings.last_update_check_utc = Some(now_utc_secs());
                            v.save_settings_safely();
                            if res.update_available {
                                v.update_banner_release = Some(res);
                                v.update_banner_dismissed = false;
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            }
        }

        // Check for crash-orphaned growing screen recordings from an interrupted session.
        {
            let reg_path = GrowingRecordingRegistry::default_path();
            let mut reg = GrowingRecordingRegistry::load_from(&reg_path);
            let stale: Vec<PathBuf> = reg
                .drain_stale()
                .into_iter()
                .filter(|p| p.is_file())
                .collect();
            if !stale.is_empty() {
                let _ = reg.save_to(&reg_path);
                let count = stale.len();
                view.enqueue_paths(stale, cx);
                view.status_notice = Some(format!(
                    "Recovered {count} interrupted screen recording(s) into the queue."
                ));
            }
        }

        if !launch_opts.initial_files.is_empty() {
            view.enqueue_paths(launch_opts.initial_files, cx);
            if launch_opts.auto_start && !view.items.is_empty() {
                // Allow initial async ffprobe tasks a brief head-start before launching conversion.
                cx.spawn(async move |this, cx| {
                    for _ in 0..25 {
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                        let ready = this
                            .update(cx, |v, _| v.items.iter().all(|i| i.metadata_loaded))
                            .unwrap_or(true);
                        if ready {
                            break;
                        }
                    }
                    let _ = this.update(cx, |v, cx| {
                        if !v.is_converting && !v.items.is_empty() {
                            v.start_conversion(cx);
                        }
                    });
                })
                .detach();
            }
        }

        view
    }

    fn sync_watch_power_guard(&mut self) {
        if self.settings.watch_folder_enabled && self.settings.watch_folder_keep_awake {
            if self.watch_power_guard.is_none() {
                self.watch_power_guard =
                    Some(PowerAssertionGuard::acquire("Watch folder monitoring active"));
            }
        } else {
            self.watch_power_guard = None;
        }
    }

    fn start_watch_folder_loop(&mut self, cx: &mut Context<Self>) {
        let scanner = self.watch_scanner.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut last_pending_snapshot: Vec<(PathBuf, u64, bool)> = Vec::new();
            let mut poll_ticks: u64 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(2))
                    .await;
                poll_ticks = poll_ticks.wrapping_add(1);

                let watch_cfg = this
                    .update(cx, |view, _| {
                        if !view.settings.watch_folder_enabled {
                            return None;
                        }
                        let dir = view.settings.watch_folder_path.clone()?;
                        let delete_days = view.settings.watch_folder_delete_source_days;
                        let protected = if delete_days > 0 && poll_ticks % 15 == 0 {
                            let mut set = HashSet::new();
                            for item in &view.items {
                                set.insert(item.source_path.clone());
                            }
                            for grp in &view.groups {
                                for item in &grp.items {
                                    set.insert(item.source_path.clone());
                                }
                            }
                            Some(set)
                        } else {
                            None
                        };
                        Some((
                            dir,
                            view.settings.output_dir.clone(),
                            view.settings.watch_folder_auto_convert,
                            WatchPollOptions {
                                include_subfolders: view.settings.watch_folder_include_subfolders,
                                retention_days: view.settings.watch_folder_ledger_retention_days,
                                settling_secs: view.settings.watch_folder_settling_secs,
                                ignore_older_days: view.settings.watch_folder_ignore_older_days,
                            ignore_older_secs: view.settings.effective_watch_ignore_older_secs(),
                            },
                            delete_days,
                            protected,
                        ))
                    })
                    .ok()
                    .flatten();

                let Some((watch_dir, output_dir, auto_convert, poll_opts, delete_days, protected)) =
                    watch_cfg
                else {
                    if !last_pending_snapshot.is_empty() {
                        last_pending_snapshot.clear();
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }
                    continue;
                };

                let scanner_bg = scanner.clone();
                let (new_files, pending_snapshot) = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(mut guard) = scanner_bg.lock() else {
                            return (Vec::new(), Vec::new());
                        };
                        let files =
                            guard.poll_with_options(&watch_dir, Some(&output_dir), poll_opts);
                        if let Some(prot) = protected
                            && delete_days > 0
                        {
                            let _ = guard.cleanup_old_watch_sources(&watch_dir, delete_days, &prot);
                        }
                        let pend: Vec<(PathBuf, u64, bool)> = guard
                            .pending_details()
                            .into_iter()
                            .map(|p| (p.path, p.size_bytes, p.is_growing))
                            .collect();
                        (files, pend)
                    })
                    .await;

                let pending_changed = pending_snapshot != last_pending_snapshot;
                last_pending_snapshot = pending_snapshot;

                if !new_files.is_empty() {
                    let count = new_files.len();
                    let _ = this.update(cx, |view, cx| {
                        view.watch_ingested_count += count;
                        view.enqueue_paths(new_files, cx);
                        if auto_convert && !view.is_converting {
                            view.start_conversion(cx);
                        }
                        cx.notify();
                    });
                } else if pending_changed {
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            }
        });
        self._watch_task = Some(task);
    }

    fn open_watch_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.watch_folder_path.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new().set_title("Select Watch Folder");
                    if let Some(dir) = current
                        && dir.is_dir()
                    {
                        dialog = dialog.set_directory(&dir);
                    }
                    dialog.pick_folder()
                })
                .await;

            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Ok(mut guard) = view.watch_scanner.lock() {
                        let opts = WatchPollOptions {
                            include_subfolders: view.settings.watch_folder_include_subfolders,
                            retention_days: view.settings.watch_folder_ledger_retention_days,
                            settling_secs: view.settings.watch_folder_settling_secs,
                            ignore_older_days: view.settings.watch_folder_ignore_older_days,
                            ignore_older_secs: view.settings.effective_watch_ignore_older_secs(),
                        };
                        guard.seed_existing_with_options(
                            &dir,
                            Some(&view.settings.output_dir),
                            opts,
                        );
                    }
                    view.settings.watch_folder_path = Some(dir);
                    view.save_settings_safely();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn toggle_watch_folder(&mut self, cx: &mut Context<Self>) {
        if !self.settings.watch_folder_enabled {
            let Some(dir) = self.settings.watch_folder_path.clone() else {
                self.show_watch_drawer = true;
                self.status_notice =
                    Some("Choose a watch folder first before enabling watch mode.".to_string());
                cx.notify();
                return;
            };
            if dir == self.settings.output_dir {
                self.status_notice = Some(
                    "Watch folder cannot be the same as the output folder (would loop)."
                        .to_string(),
                );
                cx.notify();
                return;
            }
            if let Ok(mut guard) = self.watch_scanner.lock() {
                let opts = WatchPollOptions {
                    include_subfolders: self.settings.watch_folder_include_subfolders,
                    retention_days: self.settings.watch_folder_ledger_retention_days,
                    settling_secs: self.settings.watch_folder_settling_secs,
                    ignore_older_days: self.settings.watch_folder_ignore_older_days,
                    ignore_older_secs: self.settings.effective_watch_ignore_older_secs(),
                };
                guard.seed_existing_with_options(&dir, Some(&self.settings.output_dir), opts);
            }
            self.settings.watch_folder_enabled = true;
            self.status_notice = None;
        } else {
            self.settings.watch_folder_enabled = false;
        }
        self.sync_watch_power_guard();
        self.save_settings_safely();
        cx.notify();
    }

    fn mutate_audio_routing(
        &mut self,
        item_id: QueueItemId,
        f: impl FnOnce(&mut AudioRoutingConfig),
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.find_item_mut(item_id) {
            if item.audio_routing.is_none()
                && let Some(meta) = &item.metadata
            {
                item.audio_routing = Some(AudioRoutingConfig::from_streams(&meta.audio_streams));
            }
            if let Some(routing) = item.audio_routing.as_mut() {
                f(routing);
            }
            cx.notify();
        }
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
        self.mpv_preview.update(cx, |pv, cx| {
            pv.set_preferred_timecode_mode(tc_pref, cx);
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

    fn run_output_folder_cleanup(&mut self, cx: &mut Context<Self>) {
        let output_dir = self.settings.output_dir.clone();
        let days = self.settings.output_cleanup_days;
        let mut protected = std::collections::HashSet::new();
        for item in self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
        {
            protected.insert(item.source_path.clone());
            if let Some(out) = &item.output_path {
                protected.insert(out.clone());
            }
        }
        for grp in &self.groups {
            if let Some(out) = &grp.output_path {
                protected.insert(out.clone());
            }
        }
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move {
                    amc_media::cleanup_old_outputs(&output_dir, days, &protected)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if !report.errors.is_empty() {
                    view.status_notice = Some(format!(
                        "Output cleanup finished with {} error(s): {}",
                        report.errors.len(),
                        report.errors[0]
                    ));
                    cx.notify();
                } else if report.removed_files > 0 {
                    view.status_notice = Some(format!(
                        "Moved {} old output file(s) to Trash ({} reclaimed; {} queued protected).",
                        report.removed_files,
                        format_bytes(report.reclaimed_bytes),
                        report.skipped_protected
                    ));
                    cx.notify();
                } else {
                    view.status_notice = Some(format!(
                        "Output cleanup complete: no files older than {days} day(s) removed."
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reveal_output_for_item(&mut self, item_id: QueueItemId, _cx: &mut Context<Self>) {
        let Some(path) = self
            .find_item(item_id)
            .and_then(|i| i.output_path.clone())
        else {
            return;
        };
        crate::reveal_path_on_disk(&path);
    }

    fn spawn_probe_output(&self, item_id: QueueItemId, output_path: PathBuf, cx: &mut Context<Self>) {
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            return;
        };
        let mxf2raw = self.binaries.mxf2raw.clone();
        cx.spawn(async move |this, cx| {
            let meta = cx
                .background_executor()
                .spawn(async move {
                    probe_file_with_bmx(&ffprobe, mxf2raw.as_deref(), &output_path).ok()
                })
                .await;
            if let Some(meta) = meta {
                let _ = this.update(cx, |view, cx| {
                    if let Some(item) = view.find_item_mut(item_id) {
                        item.output_metadata = Some(meta);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Runs configured post-conversion quality analytics (`PSNR`/`XPSNR`/`SSIM`/`VMAF`/`SSIMULACRA2`)
    /// comparing `source_path` against `output_path` and optionally writes an HTML sidecar report.
    fn spawn_post_conversion_analytics(
        &mut self,
        item_id: QueueItemId,
        source_path: PathBuf,
        output_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            if let Some(item) = self.find_item_mut(item_id) {
                item.analytics_status = FollowUpStatus::Failed("FFmpeg unavailable".into());
            }
            return;
        };
        let ssim2_bin = self.binaries.ssimulacra2.clone();
        let post = self.settings.post_conversion.clone();
        let selection = QualityMetricsSelection::from_metric_keys(&post.auto_analytics_metrics, 24);
        let export_report = post.auto_analytics_export_report;
        let export_format = post.auto_analytics_export_format;

        if let Some(item) = self.find_item_mut(item_id) {
            item.analytics_status = FollowUpStatus::Running("Analyzing quality...".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_followups += 1;
        self.followup_cancel_flags.push(cancel.clone());
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let res = measure_video_quality_with_selection(
                &ffmpeg,
                ssim2_bin.as_deref(),
                &source_path,
                &output_path,
                selection,
                worker_cancel,
            );
            let outcome = match res {
                Ok(metrics) => {
                    if export_report {
                        let file_name = output_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("output")
                            .to_string();
                        let report = CombinedAnalyticsReport {
                            file_name,
                            quality: Some(metrics.clone()),
                            ..Default::default()
                        };
                        let stem = output_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("output");
                        let ext = export_format.extension();
                        let report_path =
                            output_path.with_file_name(format!("{stem}_analytics.{ext}"));
                        let content = match export_format {
                            amc_core::AnalyticsAutoExportFormat::Html => report.to_html(),
                            amc_core::AnalyticsAutoExportFormat::Json => report.to_json(),
                            amc_core::AnalyticsAutoExportFormat::Markdown => report.to_markdown(),
                        };
                        let _ = amc_core::atomic_write_string(&report_path, &content);
                    }
                    let mut parts = Vec::new();
                    if let Some(v) = metrics.vmaf {
                        parts.push(format!("VMAF {v:.1}"));
                    }
                    if let Some(s) = metrics.ssim_all {
                        parts.push(format!("SSIM {s:.3}"));
                    }
                    if let Some(p) = metrics.psnr_avg {
                        parts.push(format!("PSNR {p:.1}dB"));
                    }
                    if let Some(x) = metrics.xpsnr {
                        parts.push(format!("XPSNR {x:.1}dB"));
                    }
                    if let Some(s2) = metrics.ssimulacra2 {
                        parts.push(format!("SSIM2 {s2:.1}"));
                    }
                    let summary = if parts.is_empty() {
                        "Analytics done".to_string()
                    } else {
                        parts.join(" · ")
                    };
                    Ok(summary)
                }
                Err(err) => Err(err.to_string()),
            };
            let _ = tx.send(outcome);
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                match rx.try_recv() {
                    Ok(outcome) => {
                        let _ = this.update(cx, |view, cx| {
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.analytics_status = match outcome {
                                    Ok(summary) => FollowUpStatus::Done(summary),
                                    Err(err) => FollowUpStatus::Failed(err),
                                };
                            }
                            view.finish_followup_task(&cancel, cx);
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |view, cx| {
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.analytics_status =
                                    FollowUpStatus::Failed("Analytics worker ended unexpectedly".into());
                            }
                            view.finish_followup_task(&cancel, cx);
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        })
        .detach();
    }

    /// Runs automatic post-conversion Whisper transcription on `output_path` and optionally
    /// embeds the generated SRT into `output_path` atomically (`mov_text`/`subrip`).
    /// When `defer_upload` is true, queues `upload_target_path` for rclone upload only AFTER
    /// subtitle generation/embedding finishes, eliminating file-overwrite and missing-sidecar races.
    fn spawn_post_conversion_transcription(
        &mut self,
        item_id: QueueItemId,
        output_path: PathBuf,
        embed_subtitles: bool,
        defer_upload: bool,
        upload_target_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            if let Some(item) = self.find_item_mut(item_id) {
                item.subtitle_status = FollowUpStatus::Failed("FFmpeg unavailable".into());
            }
            if defer_upload {
                let up_path = upload_target_path.clone();
                self.upload_view.update(cx, |uv, cx| {
                    uv.enqueue_upload(up_path, cx);
                });
                if let Some(item) = self.find_item_mut(item_id) {
                    item.upload_status = FollowUpStatus::Done("Upload queued".into());
                }
            }
            return;
        };
        let whisper_bin = self.binaries.whisper.clone();
        let ffprobe_bin = self.binaries.ffprobe.clone();
        let tesseract_bin = self.binaries.tesseract.clone();
        let ocr_lang = self.settings.ocr_language.clone();
        let mut whisper_cfg = self.build_whisper_config();
        let (sub_method, source_for_ocr, bitmap_track_idx, trim_for_ocr) = self
            .find_item(item_id)
            .map(|i| {
                if let Some(track_idx) = i.selected_audio_stream_index {
                    whisper_cfg.audio_stream_index = Some(track_idx);
                }
                (
                    i.subtitle_method,
                    i.source_path.clone(),
                    i.selected_bitmap_subtitle_stream_index,
                    i.trim.clone(),
                )
            })
            .unwrap_or((
                SubtitleConversionMethod::Whisper,
                output_path.clone(),
                None,
                TrimPlan::default(),
            ));

        if let Some(item) = self.find_item_mut(item_id) {
            item.subtitle_status = FollowUpStatus::Running(
                if sub_method == SubtitleConversionMethod::BitmapOcr {
                    "Running OCR...".into()
                } else {
                    "Transcribing...".into()
                },
            );
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_followups += 1;
        self.followup_cancel_flags.push(cancel.clone());
        self.item_subtitle_cancel_flags.insert(item_id, cancel.clone());
        cx.notify();

        enum SubtitleFollowupMsg {
            Progress(String),
            Finished(Result<String, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<SubtitleFollowupMsg>();
        let worker_cancel = cancel.clone();
        let out_for_upload = upload_target_path;
        std::thread::spawn(move || {
            let out_dir = output_path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let outcome = match sub_method {
                SubtitleConversionMethod::BitmapOcr => {
                    let Some(tess) = tesseract_bin.as_deref() else {
                        let _ = tx.send(SubtitleFollowupMsg::Finished(Err(
                            "Tesseract binary not found for bitmap OCR".into(),
                        )));
                        return;
                    };
                    let ocr_cfg = SubtitleOcrConfig {
                        language: ocr_lang.clone(),
                        trim_start: trim_for_ocr.start,
                        trim_end: trim_for_ocr.end,
                    };
                    let out_stem = output_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("subtitles");
                    let target_srt = out_dir.join(format!("{out_stem}.srt"));
                    let tx_prog = tx.clone();
                    match run_bitmap_subtitle_ocr(
                        Some(&ffmpeg),
                        ffprobe_bin.as_deref(),
                        tess,
                        &source_for_ocr,
                        bitmap_track_idx,
                        &ocr_cfg,
                        &target_srt,
                        worker_cancel.clone(),
                        move |p| {
                            let label = if p.total_frames > 0 {
                                format!(
                                    "OCR {}/{} ({:.0}%)",
                                    p.completed_frames,
                                    p.total_frames,
                                    (p.fraction * 100.0).clamp(0.0, 100.0)
                                )
                            } else {
                                p.stage
                            };
                            let _ = tx_prog.send(SubtitleFollowupMsg::Progress(label));
                        },
                    ) {
                        Ok(res) => {
                            if embed_subtitles {
                                let _ = tx.send(SubtitleFollowupMsg::Progress(
                                    "Embedding OCR SRT...".into(),
                                ));
                                match embed_subtitle_into_video(
                                    &ffmpeg,
                                    &output_path,
                                    &res.srt_path,
                                    Some(ocr_lang.as_str()),
                                    worker_cancel,
                                ) {
                                    Ok(codec) => Ok(format!("OCR SRT + {codec}")),
                                    Err(err) => Err(format!("OCR SRT saved; embed failed: {err}")),
                                }
                            } else {
                                Ok(format!("OCR SRT ({} cues)", res.segments.len()))
                            }
                        }
                        Err(err) => Err(err.to_string()),
                    }
                }
                SubtitleConversionMethod::Whisper => {
                    let tx_prog = tx.clone();
                    let res = run_transcription(
                        &ffmpeg,
                        whisper_bin.as_deref(),
                        &output_path,
                        &out_dir,
                        &whisper_cfg,
                        worker_cancel.clone(),
                        move |p| {
                            let pct = (p.fraction * 100.0).clamp(0.0, 100.0);
                            let label = if pct > 1.0 && pct < 99.5 {
                                format!("SRT {:.0}%", pct)
                            } else {
                                p.stage
                            };
                            let _ = tx_prog.send(SubtitleFollowupMsg::Progress(label));
                        },
                    );
                    match res {
                        Ok(tr) => {
                            if embed_subtitles {
                                let _ = tx.send(SubtitleFollowupMsg::Progress(
                                    "Embedding SRT...".into(),
                                ));
                                let lang = (!whisper_cfg.language.eq_ignore_ascii_case("auto"))
                                    .then_some(whisper_cfg.language.as_str());
                                match embed_subtitle_into_video(
                                    &ffmpeg,
                                    &output_path,
                                    &tr.srt_path,
                                    lang,
                                    worker_cancel,
                                ) {
                                    Ok(codec) => Ok(format!("SRT + {codec}")),
                                    Err(err) => Err(format!("SRT saved; embed failed: {err}")),
                                }
                            } else {
                                Ok(format!("SRT ({} cues)", tr.segments.len()))
                            }
                        }
                        Err(err) => Err(err.to_string()),
                    }
                }
            };
            let _ = tx.send(SubtitleFollowupMsg::Finished(outcome));
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                let mut latest_progress: Option<String> = None;
                let mut finished: Option<Result<String, String>> = None;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(SubtitleFollowupMsg::Progress(stage)) => {
                            latest_progress = Some(stage);
                        }
                        Ok(SubtitleFollowupMsg::Finished(outcome)) => {
                            finished = Some(outcome);
                            break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if let Some(outcome) = finished {
                    let _ = this.update(cx, |view, cx| {
                        view.item_subtitle_cancel_flags.remove(&item_id);
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.subtitle_status = match outcome {
                                Ok(summary) => FollowUpStatus::Done(summary),
                                Err(err) if cancel.load(Ordering::Relaxed) => {
                                    FollowUpStatus::Failed(format!("Cancelled ({err})"))
                                }
                                Err(err) => FollowUpStatus::Failed(err),
                            };
                        }
                        if defer_upload && !cancel.load(Ordering::Relaxed) {
                            let up_path = out_for_upload.clone();
                            view.upload_view.update(cx, |uv, cx| {
                                uv.enqueue_upload(up_path, cx);
                            });
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.upload_status = FollowUpStatus::Done("Upload queued".into());
                            }
                        }
                        view.finish_followup_task(&cancel, cx);
                    });
                    break;
                }
                if let Some(stage) = latest_progress {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.subtitle_status = FollowUpStatus::Running(stage);
                            cx.notify();
                        }
                    });
                }
                if disconnected {
                    let _ = this.update(cx, |view, cx| {
                        view.item_subtitle_cancel_flags.remove(&item_id);
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.subtitle_status = FollowUpStatus::Failed(
                                "Transcription worker ended unexpectedly".into(),
                            );
                        }
                        view.finish_followup_task(&cancel, cx);
                    });
                    break;
                }
            }
        })
        .detach();
    }

    fn update_selected_metadata_edits(
        &mut self,
        f: impl FnOnce(&mut MetadataEdits),
        cx: &mut Context<Self>,
    ) {
        let Some(sel_id) = self.selected_item_id else {
            return;
        };
        if let Some(item) = self.find_item_mut(sel_id) {
            let mut edits = item.metadata_edits.clone().unwrap_or_default();
            f(&mut edits);
            item.comment = edits.comment.clone();
            item.metadata_edits = if edits.is_empty() { None } else { Some(edits) };
            cx.notify();
        }
    }

    fn update_selected_adjustments(
        &mut self,
        f: impl FnOnce(&mut MediaAdjustments),
        cx: &mut Context<Self>,
    ) {
        let Some(sel_id) = self.selected_item_id else {
            return;
        };
        if let Some(item) = self.find_item_mut(sel_id) {
            let mut adj = item.adjustments.clone().unwrap_or_default();
            f(&mut adj);
            let next_adj = if adj.is_active() { Some(adj) } else { None };
            item.adjustments = next_adj.clone();
            self.mpv_preview.update(cx, |pv, _| {
                pv.sync_adjustments(next_adj.as_ref());
            });
            self.persist_last_session();
            cx.notify();
        }
    }

    fn persist_last_session(&mut self) {
        if !self.settings.post_conversion.auto_save_session {
            return;
        }
        if self.items.is_empty() && self.groups.is_empty() {
            LastSessionSnapshot::clear_saved();
            self.last_session = None;
            return;
        }
        let snap = LastSessionSnapshot::from_queue_and_groups(
            self.selected_preset,
            &self.items,
            &self.groups,
        );
        let _ = snap.save();
        self.last_session = Some(snap);
    }

    fn sync_history_view(&mut self, cx: &mut Context<Self>) {
        let store = self.encode_history.clone();
        let snap = self.last_session.clone();
        self.history_view.update(cx, |hv, cx| {
            hv.sync_data(store, snap, cx);
        });
        self.sync_encode_history_if_enabled(cx);
    }

    fn restore_last_session(&mut self, snap: LastSessionSnapshot, cx: &mut Context<Self>) {
        if let Some(p) = snap.selected_preset {
            self.selected_preset = p;
        }
        let existing = snap.existing_items();
        let mut added_ids = Vec::new();
        for saved in existing {
            if self.items.iter().any(|i| i.source_path == saved.source_path) {
                continue;
            }
            let item = saved.into_queue_item();
            let id = item.id;
            self.items.push(item);
            added_ids.push(id);
        }
        let mut restored_groups = 0usize;
        for saved_grp in snap.existing_groups() {
            let grp = saved_grp.into_group();
            for child in &grp.items {
                added_ids.push(child.id);
            }
            self.groups.push(grp);
            restored_groups += 1;
        }
        if self.selected_item_id.is_none() {
            self.selected_item_id = self.items.first().map(|i| i.id);
        }
        for id in &added_ids {
            self.spawn_probe_and_thumbnail(*id, cx);
        }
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

    fn pick_subtitle_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Attach Subtitle File")
                        .add_filter("Subtitles", &["srt", "vtt", "ass", "ssa"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(item) = view.find_item_mut(item_id) {
                        let mode = item
                            .subtitle
                            .as_ref()
                            .map(|s| s.mode)
                            .unwrap_or(SubtitleMode::SoftMux);
                        let mut sub = SubtitleAttachment::new(path);
                        sub.mode = mode;
                        item.subtitle = Some(sub);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn apply_lossless_mp4_xmp_write(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        let Some(edits) = item.metadata_edits.clone() else {
            self.status_notice = Some("Enter at least one metadata tag first.".into());
            cx.notify();
            return;
        };
        let src = item.source_path.clone();
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "m4a") {
            self.status_notice = Some(
                "Lossless in-place XMP writing is supported for MP4/MOV/M4V/M4A containers. Use Fast Remux for other formats."
                    .into(),
            );
            cx.notify();
            return;
        }
        let creators = edits
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| vec![s.to_string()])
            .unwrap_or_default();
        let xmp = amc_metadata::XmpData {
            title: edits.title.clone(),
            creators,
            description: edits.comment.clone(),
            ..Default::default()
        };
        if xmp.title.is_none() && xmp.creators.is_empty() && xmp.description.is_none() {
            self.status_notice = Some(
                "Enter Title, Artist/Creator, or Comment to write lossless XMP into MP4/MOV."
                    .into(),
            );
            cx.notify();
            return;
        }

        let ffprobe = self.binaries.ffprobe.clone();
        let mxf2raw = self.binaries.mxf2raw.clone();
        self.status_notice = Some("Writing lossless XMP packet in-place…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let src_bg = src.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let existing = amc_metadata::mp4::read_mp4_metadata(&src_bg)
                        .ok()
                        .and_then(|m| m.xmp)
                        .unwrap_or_default();
                    let mut merged = existing;
                    if xmp.title.is_some() {
                        merged.title = xmp.title;
                    }
                    if !xmp.creators.is_empty() {
                        merged.creators = xmp.creators;
                    }
                    if xmp.description.is_some() {
                        merged.description = xmp.description;
                    }
                    amc_metadata::write_mp4_xmp(&src_bg, &merged).map_err(|e| e.to_string())?;
                    let refreshed = ffprobe
                        .as_deref()
                        .and_then(|p| probe_file_with_bmx(p, mxf2raw.as_deref(), &src_bg).ok());
                    Ok::<Option<amc_core::MediaMetadata>, String>(refreshed)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(refreshed_meta) => {
                        if let Some(meta) = refreshed_meta
                            && let Some(it) = view.find_item_mut(item_id)
                        {
                            it.metadata = Some(meta);
                        }
                        view.status_notice = Some(format!(
                            "Wrote lossless XMP packet into {}",
                            src.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("file")
                        ));
                    }
                    Err(e) => {
                        view.status_notice = Some(format!("Lossless XMP write failed: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_fast_metadata_remux(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.status_notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        let Some(edits) = item.metadata_edits.clone() else {
            self.status_notice = Some("Enter at least one metadata tag or timecode first.".into());
            cx.notify();
            return;
        };
        let src = item.source_path.clone();
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4");
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output");
        let dst = self.settings.output_dir.join(format!("{stem}_tagged.{ext}"));
        let dur = item.metadata.as_ref().and_then(|m| m.duration);
        let cmd = FfmpegCommandBuilder::build_metadata_remux(&src, &dst, &edits, dur);

        self.status_notice = Some("Remuxing metadata tags…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    run_conversion(&ffmpeg, &cmd, Arc::new(AtomicBool::new(false)), |_| {})
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(()) => {
                        view.status_notice = Some(format!(
                            "Metadata remux complete → {}",
                            dst.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("tagged file")
                        ));
                    }
                    Err(err) => {
                        view.status_notice = Some(format!("Metadata remux failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_item(&mut self, id: QueueItemId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_item_id = Some(id);
        self.selected_group_id = None;
        let (stem, title, artist, album, copyright, comment, tc) = self
            .find_item(id)
            .map(|i| {
                let e = i.metadata_edits.as_ref();
                (
                    i.custom_output_stem.clone().unwrap_or_default(),
                    e.and_then(|m| m.title.clone()).unwrap_or_default(),
                    e.and_then(|m| m.artist.clone()).unwrap_or_default(),
                    e.and_then(|m| m.album.clone()).unwrap_or_default(),
                    e.and_then(|m| m.copyright.clone()).unwrap_or_default(),
                    e.and_then(|m| m.comment.clone()).unwrap_or_default(),
                    e.and_then(|m| m.timecode_override.clone())
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        self.syncing_output_input = true;
        self.output_name_input
            .update(cx, |input, cx| input.set_value(stem, window, cx));
        self.meta_title_input
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.meta_artist_input
            .update(cx, |input, cx| input.set_value(artist, window, cx));
        self.meta_album_input
            .update(cx, |input, cx| input.set_value(album, window, cx));
        self.meta_copyright_input
            .update(cx, |input, cx| input.set_value(copyright, window, cx));
        self.meta_comment_input
            .update(cx, |input, cx| input.set_value(comment, window, cx));
        self.meta_timecode_input
            .update(cx, |input, cx| input.set_value(tc, window, cx));
        self.syncing_output_input = false;
        cx.notify();
    }

    fn clear_inspector_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_output_input = true;
        self.output_name_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_title_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_artist_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_album_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_copyright_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_comment_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_timecode_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.syncing_output_input = false;
    }

    pub fn enqueue_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        fn is_hidden_or_package(path: &std::path::Path) -> bool {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            if name.starts_with('.') {
                return true;
            }
            if path.is_dir() {
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".app")
                    || lower.ends_with(".bundle")
                    || lower.ends_with(".photoslibrary")
                    || lower.ends_with(".fcpbundle")
                {
                    return true;
                }
            }
            false
        }

        // Expand dropped folders into supported media files (up to depth 6), skipping hidden/package
        // entries, recognizing numbered image-sequence folders, and auto-importing IMF packages
        // with CPL virtual track display stems (Swift IMFPackageImporter parity).
        fn collect_media_paths(
            path: PathBuf,
            depth: usize,
            out: &mut Vec<(PathBuf, Option<amc_core::ImageSequenceImport>, Option<String>)>,
            imf_notes: &mut Vec<String>,
        ) {
            if depth > 0 && is_hidden_or_package(&path) {
                return;
            }
            if path.is_file() {
                let seq = detect_image_sequence(&path);
                out.push((path, seq, None));
            } else if path.is_dir() && depth < 6 {
                // Auto-detect SMPTE IMF package folders (ASSETMAP + CPL) on drag-drop
                if let Ok(imf) = amc_core::parse_imf_package(&path)
                    && !imf.essence_files.is_empty()
                {
                    let title_clean = amc_core::sanitize_output_stem(&imf.title)
                        .unwrap_or_else(|| "IMF".to_string());
                    let mut track_counts: std::collections::HashMap<String, usize> =
                        std::collections::HashMap::new();
                    let mut track_names_by_path: std::collections::HashMap<PathBuf, String> =
                        std::collections::HashMap::new();
                    for trk in &imf.tracks {
                        let count = track_counts.entry(trk.kind.clone()).or_insert(0);
                        *count += 1;
                        let label = format!("{title_clean}_{}_{}", trk.kind, *count);
                        track_names_by_path
                            .entry(trk.file_path.clone())
                            .or_insert(label);
                    }
                    let count = imf.essence_files.len();
                    for ess in imf.essence_files {
                        let stem_override = track_names_by_path.get(&ess).cloned();
                        out.push((ess, None, stem_override));
                    }
                    imf_notes.push(format!("Imported IMF \"{}\" ({count} essence track(s))", imf.title));
                    return;
                }
                let Ok(entries) = std::fs::read_dir(&path) else {
                    return;
                };
                let mut children: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| !is_hidden_or_package(p))
                    .collect();
                children.sort();

                // Check if this folder holds a numbered image sequence (e.g. PNG/EXR/DPX/TIFF/JPG frames)
                if let Some(first_seq_frame) = children.iter().find(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| {
                                matches!(
                                    e.to_ascii_lowercase().as_str(),
                                    "png" | "jpg" | "jpeg" | "tif" | "tiff" | "exr" | "dpx" | "tga"
                                )
                            })
                }) && let Some(seq) = detect_image_sequence(first_seq_frame)
                    && seq.frame_count >= 2
                {
                    out.push((first_seq_frame.clone(), Some(seq), None));
                    // Still recurse into subdirectories if any exist
                    for child in children.into_iter().filter(|c| c.is_dir()) {
                        collect_media_paths(child, depth + 1, out, imf_notes);
                    }
                    return;
                }

                for child in children {
                    if child.is_dir() {
                        collect_media_paths(child, depth + 1, out, imf_notes);
                    } else if child.is_file() && is_supported_media_file(&child) {
                        out.push((child, None, None));
                    }
                }
            }
        }

        let mut expanded = Vec::new();
        let mut imf_notes = Vec::new();
        for path in paths {
            collect_media_paths(path, 0, &mut expanded, &mut imf_notes);
        }

        let mut added_ids = Vec::new();
        for (path, detected_seq, custom_stem) in expanded {
            if self.items.iter().any(|item| item.source_path == path) {
                continue;
            }
            if let Ok(mut guard) = self.watch_scanner.lock() {
                guard.mark_processed(path.clone());
            }
            let mut item = QueueItem::new(path);
            self.apply_default_item_flags(&mut item);
            item.image_sequence = detected_seq;
            if let Some(stem) = custom_stem {
                item.custom_output_stem = Some(stem);
            }
            let id = item.id;
            self.items.push(item);
            added_ids.push(id);
        }

        if self.selected_item_id.is_none() {
            self.selected_item_id = added_ids.first().copied();
        }

        for id in added_ids {
            self.spawn_probe_and_thumbnail(id, cx);
        }

        self.persist_last_session();
        self.status_notice = (!imf_notes.is_empty()).then(|| imf_notes.join(" · "));
        cx.notify();
    }

    fn find_item(&self, id: QueueItemId) -> Option<&QueueItem> {
        self.items.iter().find(|i| i.id == id).or_else(|| {
            self.groups
                .iter()
                .flat_map(|g| g.items.iter())
                .find(|i| i.id == id)
        })
    }

    fn find_item_mut(&mut self, id: QueueItemId) -> Option<&mut QueueItem> {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            return Some(item);
        }
        self.groups
            .iter_mut()
            .flat_map(|g| g.items.iter_mut())
            .find(|i| i.id == id)
    }

    fn select_group(&mut self, gid: EncodingGroupId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_group_id = Some(gid);
        self.selected_item_id = None;
        if let Some(name) = self
            .groups
            .iter()
            .find(|g| g.id == gid)
            .map(|g| g.name.clone())
        {
            self.syncing_output_input = true;
            self.group_name_input.update(cx, |input, cx| {
                input.set_value(name, window, cx);
            });
            self.syncing_output_input = false;
        }
        cx.notify();
    }

    fn create_group_from_queue_or_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        // If there are waiting standalone items, bundle them into a new Encoding Group!
        let waiting_count = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Waiting)
            .count();
        if waiting_count > 0 {
            let mut moved = Vec::new();
            let mut remaining = Vec::new();
            for item in std::mem::take(&mut self.items) {
                if item.status == ConversionStatus::Waiting {
                    moved.push(item);
                } else {
                    remaining.push(item);
                }
            }
            self.items = remaining;
            let idx = self.groups.len() + 1;
            let name = format!("Group {idx}");
            let mut grp = EncodingGroup::new(name.clone(), moved);
            grp.preset = self.settings.default_group_preset;
            grp.concat_enabled = self.settings.default_group_merge;
            grp.sequential_naming_enabled =
                self.settings.default_group_sequential_naming && !grp.concat_enabled;
            let gid = grp.id;
            self.groups.push(grp);
            self.select_group(gid, window, cx);
            self.group_created_toast = Some((gid, name.clone()));
            self.persist_last_session();
            self.status_notice = Some(format!(
                "Created encoding group \"{name}\" from {waiting_count} waiting clip(s)."
            ));
            cx.notify();
            return;
        }

        // Otherwise prompt for files to create a fresh group
        cx.spawn_in(window, async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Files for New Encoding Group")
                        .pick_files()
                })
                .await;
            if let Some(paths) = picked
                && !paths.is_empty()
            {
                let _ = this.update_in(cx, |view, window, cx| {
                    let items: Vec<QueueItem> = paths
                        .into_iter()
                        .map(|p| {
                            let mut it = QueueItem::new(p);
                            view.apply_default_item_flags(&mut it);
                            it
                        })
                        .collect();
                    let ids: Vec<QueueItemId> = items.iter().map(|i| i.id).collect();
                    let idx = view.groups.len() + 1;
                    let mut grp = EncodingGroup::new(format!("Group {idx}"), items);
                    grp.preset = view.settings.default_group_preset;
                    grp.concat_enabled = view.settings.default_group_merge;
                    grp.sequential_naming_enabled =
                        view.settings.default_group_sequential_naming && !grp.concat_enabled;
                    let gid = grp.id;
                    view.groups.push(grp);
                    for id in ids {
                        view.spawn_probe_and_thumbnail(id, cx);
                    }
                    view.persist_last_session();
                    view.select_group(gid, window, cx);
                });
            }
        })
        .detach();
    }

    fn add_paths_to_group(&mut self, gid: EncodingGroupId, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut expanded = Vec::new();
        for p in paths {
            if p.is_file() {
                expanded.push(p);
            } else if p.is_dir()
                && let Ok(entries) = std::fs::read_dir(&p)
            {
                let mut kids: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                kids.sort();
                for k in kids {
                    if k.is_file() && is_supported_media_file(&k) {
                        expanded.push(k);
                    }
                }
            }
        }
        let mut added_ids = Vec::new();
        let default_date_tag = self.settings.comment_settings.include_date_tag_by_default;
        let default_auto_analytics = self.settings.post_conversion.auto_analytics_default;
        let default_auto_transcribe = self.settings.post_conversion.auto_transcribe_default;
        let default_embed_subtitles = self.settings.post_conversion.embed_generated_subtitles;
        let default_auto_upload = self.settings.rclone.upload_default_enabled;
        if let Some(grp) = self.groups.iter_mut().find(|g| g.id == gid) {
            for p in expanded {
                if grp.items.iter().any(|i| i.source_path == p) {
                    continue;
                }
                let mut item = QueueItem::new(p);
                item.include_date_tag = default_date_tag;
                item.auto_analytics = default_auto_analytics;
                item.auto_transcribe = default_auto_transcribe;
                item.embed_subtitles = default_embed_subtitles;
                item.auto_upload = default_auto_upload;
                added_ids.push(item.id);
                grp.items.push(item);
            }
            if grp.sequential_naming_enabled {
                grp.normalize_sequential_naming();
            }
        }
        for id in added_ids {
            self.spawn_probe_and_thumbnail(id, cx);
        }
        self.persist_last_session();
        cx.notify();
    }

    fn open_add_files_to_group_dialog(&mut self, gid: EncodingGroupId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Files to Encoding Group")
                        .pick_files()
                })
                .await;
            if let Some(paths) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.add_paths_to_group(gid, paths, cx);
                });
            }
        })
        .detach();
    }

    fn open_group_in_timeline(
        &mut self,
        gid: EncodingGroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(grp) = self.groups.iter().find(|g| g.id == gid) else {
            return;
        };
        let clips = grp.to_merge_clips();
        let markers = grp.markers.clone();
        let name = grp.name.clone();
        let preset = grp.effective_preset(self.selected_preset);
        let compat = grp.merge_compatibility();
        let preferred_mode = if preset == ExportPreset::StreamCopy && compat.is_compatible() {
            amc_core::MergeMode::StreamCopy
        } else {
            amc_core::MergeMode::Reencode
        };
        let target_preset = if preset == ExportPreset::StreamCopy {
            ExportPreset::H264
        } else {
            preset
        };
        let bins = self.binaries.clone();
        let out_dir = self.settings.output_dir.clone();
        let opts = self.settings.preset_options.clone();
        self.merge_view.update(cx, |mv, cx| {
            mv.sync_config(bins, out_dir, opts, cx);
            mv.load_from_group(
                gid,
                clips,
                markers,
                name,
                target_preset,
                preferred_mode,
                window,
                cx,
            );
        });
        self.active_page = ActivePage::Merge;
        cx.notify();
    }

    fn reveal_path_on_disk(path: &std::path::Path) {
        crate::reveal_path_on_disk(path);
    }

    fn spawn_probe_and_thumbnail(&self, id: QueueItemId, cx: &mut Context<Self>) {
        let Some(path) = self.find_item(id).map(|i| i.source_path.clone()) else {
            return;
        };

        let ffprobe = self.binaries.ffprobe.clone();
        let mxf2raw = self.binaries.mxf2raw.clone();
        let ffmpeg = self.binaries.ffmpeg.clone();

        cx.spawn(async move |this, cx| {
            let (meta, thumb) = cx
                .background_executor()
                .spawn(async move {
                    let meta = ffprobe
                        .as_deref()
                        .and_then(|bin| probe_file_with_bmx(bin, mxf2raw.as_deref(), &path).ok())
                        .or_else(|| probe_file_native(&path).ok());
                    let dur = meta.as_ref().and_then(|m| m.duration);
                    let thumb = ffmpeg
                        .as_deref()
                        .and_then(|bin| extract_thumbnail_png(bin, &path, dur, 240, 136).ok())
                        .and_then(|png| png_bytes_to_render_image(&png));
                    (meta, thumb)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let default_wf = view.settings.default_waveform_video_enabled;
                let mute_vl = view.settings.videoloop_mute_by_default;
                let fallback_preset = view.selected_preset;
                if let Some(item) = view.find_item_mut(id) {
                    if item.audio_routing.is_none()
                        && let Some(ref m) = meta
                        && !m.audio_streams.is_empty()
                    {
                        let mut routing = AudioRoutingConfig::from_streams(&m.audio_streams);
                        if mute_vl
                            && item.preset_override.unwrap_or(fallback_preset)
                                == ExportPreset::VideoLoop
                        {
                            routing.mute_all = true;
                        }
                        item.audio_routing = Some(routing);
                    }
                    if default_wf
                        && let Some(ref m) = meta
                        && m.video_streams.is_empty()
                        && !m.audio_streams.is_empty()
                    {
                        item.waveform_video_enabled = true;
                    }
                    item.metadata = meta;
                    item.metadata_loaded = true;
                }
                if let Some(img) = thumb {
                    view.thumbnails.insert(id, img);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_add_image_sequence_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select First Frame of Numbered Image Sequence")
                        .add_filter(
                            "Image Sequence Frames",
                            &["png", "jpg", "jpeg", "tif", "tiff", "webp", "exr", "dpx"],
                        )
                        .pick_file()
                })
                .await;

            if let Some(frame_path) = picked {
                let _ = this.update(cx, |view, cx| {
                    let Some(seq) = detect_image_sequence(&frame_path) else {
                        view.status_notice = Some(
                            "Could not detect a numbered image sequence from that filename (expected e.g. frame_0001.png)."
                                .into(),
                        );
                        cx.notify();
                        return;
                    };
                    let mut item = QueueItem::new(frame_path);
                    view.apply_default_item_flags(&mut item);
                    let count = seq.frame_count;
                    item.image_sequence = Some(seq);
                    let id = item.id;
                    view.items.push(item);
                    if view.selected_item_id.is_none() {
                        view.selected_item_id = Some(id);
                    }
                    view.spawn_probe_and_thumbnail(id, cx);
                    view.persist_last_session();
                    view.status_notice = Some(format!("Imported image sequence ({count} frames @ 24 fps)."));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_add_files_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Media Files")
                        .add_filter(
                            "Media Files",
                            &[
                                "mp4", "mov", "mkv", "mxf", "avi", "webm", "m4v", "ts", "mts",
                                "m2ts", "flv", "wmv", "mpg", "mpeg", "wav", "flac", "mp3", "m4a",
                                "aac", "opus", "ogg", "aiff",
                            ],
                        )
                        .pick_files()
                })
                .await;

            if let Some(files) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.enqueue_paths(files, cx);
                });
            }
        })
        .detach();
    }

    fn open_output_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.output_dir.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new().set_title("Select Output Folder");
                    if current.is_dir() {
                        dialog = dialog.set_directory(&current);
                    }
                    dialog.pick_folder()
                })
                .await;

            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    if view.settings.watch_folder_path.as_deref() == Some(dir.as_path())
                        && view.settings.watch_folder_enabled
                    {
                        view.settings.watch_folder_enabled = false;
                        view.status_notice = Some(
                            "Output folder matched Watch Folder — paused watch mode to prevent an encode loop."
                                .to_string(),
                        );
                    }
                    view.settings.output_dir = dir;
                    view.persisted_output_dir_before_cli = None;
                    view.save_settings_safely();
                    view.sync_all_child_views(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_videoloop_auto_mute_transition(
        item: &mut QueueItem,
        prev_preset: ExportPreset,
        next_preset: ExportPreset,
        mute_by_default: bool,
    ) {
        if item.status != ConversionStatus::Waiting || prev_preset == next_preset {
            return;
        }
        if next_preset == ExportPreset::VideoLoop && mute_by_default {
            let routing = item
                .audio_routing
                .get_or_insert_with(AudioRoutingConfig::default);
            routing.mute_all = true;
        } else if prev_preset == ExportPreset::VideoLoop
            && let Some(r) = item.audio_routing.as_mut()
            && r.mute_all
        {
            r.mute_all = false;
        }
    }

    fn select_preset(&mut self, preset: ExportPreset, cx: &mut Context<Self>) {
        let prev = self.selected_preset;
        self.selected_preset = preset;
        self.settings.default_preset = preset;
        let mute_default = self.settings.videoloop_mute_by_default;
        if prev != preset {
            for item in self
                .items
                .iter_mut()
                .chain(self.groups.iter_mut().flat_map(|g| g.items.iter_mut()))
            {
                if item.preset_override.is_some() {
                    continue;
                }
                Self::apply_videoloop_auto_mute_transition(item, prev, preset, mute_default);
            }
        }
        self.save_settings_safely();
        cx.notify();
    }

    fn update_options(&mut self, f: impl FnOnce(&mut AppSettings), cx: &mut Context<Self>) {
        f(&mut self.settings);
        self.save_settings_safely();
        cx.notify();
    }

    fn preview_item(&mut self, id: QueueItemId, window: &mut Window, cx: &mut Context<Self>) {
        self.select_item(id, window, cx);
        self.active_sheet = Some(ActiveSheet::Preview(id));
        self.show_tools_menu = false;
        if let Some(item) = self.find_item(id) {
            let path = item.source_path.clone();
            let fps = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.frame_rate.as_ref())
                .map(|fr| fr.as_f64());
            let dims = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            let dur = item.metadata.as_ref().and_then(|m| m.duration);
            let trim = item.trim.clone();
            let crop = item.crop.clone();
            let adjustments = item.adjustments.clone();
            let audio_tracks = item
                .metadata
                .as_ref()
                .map(|m| m.audio_streams.len())
                .unwrap_or(0);
            let sub_tracks = item
                .metadata
                .as_ref()
                .map(|m| m.subtitle_streams.len())
                .unwrap_or(0);
            let source_tc = item.metadata.as_ref().and_then(|m| m.timecode.clone());
            let chapters = item
                .metadata
                .as_ref()
                .map(|m| m.chapters.clone())
                .unwrap_or_default();
            let has_alpha = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.pixel_format.as_deref())
                .is_some_and(amc_core::pixel_format_has_alpha);
            let eff_preset = item.effective_preset(self.selected_preset);
            let is_stream_copy = eff_preset == ExportPreset::StreamCopy;
            let is_img_seq = item.image_sequence.is_some();
            let seq_fps = item
                .image_sequence
                .as_ref()
                .map(|s| f64::from(s.fps))
                .unwrap_or(25.0);
            let ffmpeg = self.binaries.ffmpeg.clone();
            let ffprobe = self.binaries.ffprobe.clone();
            let gain_db = adjustments.as_ref().map(|a| a.audio_gain_db).unwrap_or(0.0);
            let loudness_on = item
                .effective_loudness(&self.settings.preset_options.loudness)
                .is_enabled();
            let wave_log_scale = self.settings.trim_waveform_log_scale;

            let audio_labels: Vec<String> = item
                .metadata
                .as_ref()
                .map(|m| {
                    m.audio_streams
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            format!(
                                "#{} · {} · {}",
                                i + 1,
                                a.language.as_deref().unwrap_or("und"),
                                a.codec.as_deref().unwrap_or("audio")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sub_labels: Vec<String> = item
                .metadata
                .as_ref()
                .map(|m| {
                    m.subtitle_streams
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            format!(
                                "#{} · {} · {}",
                                i + 1,
                                s.language.as_deref().unwrap_or("und"),
                                s.title
                                    .as_deref()
                                    .or(s.codec.as_deref())
                                    .unwrap_or("sub")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let display_aspect_ratio = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| {
                    let dar = v
                        .display_aspect_ratio
                        .as_ref()
                        .filter(|r| r.numerator > 0 && r.denominator > 0)
                        .map(|r| r.numerator as f64 / r.denominator as f64);
                    dar.map(|d| if v.is_quarter_turn_rotated() { 1.0 / d } else { d })
                });

            self.mpv_preview.update(cx, |preview, cx| {
                preview.set_waveform_log_scale(wave_log_scale, cx);
                preview.load_item(id, &path, fps, dims, dur, trim, crop, ffmpeg, ffprobe, cx);
                preview.set_track_counts(audio_tracks, sub_tracks, cx);
                preview.set_track_labels(audio_labels, sub_labels, cx);
                preview.set_display_aspect_ratio(display_aspect_ratio, cx);
                preview.set_media_context(source_tc, chapters, cx);
                preview.set_preview_flags(has_alpha, is_stream_copy, is_img_seq, seq_fps, cx);
                preview.sync_adjustments(adjustments.as_ref());
                preview.set_export_gain_state(gain_db, loudness_on, cx);
            });
        }
        cx.notify();
    }

    fn open_fullscreen_player(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        // Capture Preview's live playhead for seamless handoff, then pause Preview so audio doesn't double.
        let handoff_pos_secs = if self.selected_item_id == Some(item_id) {
            let pos = self.mpv_preview.read(cx).current_position_secs();
            (pos > 0.05).then_some(pos)
        } else {
            None
        };
        self.mpv_preview.update(cx, |pv, cx| {
            pv.pause_playback(cx);
        });
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        let path = item.source_path.clone();
        let fps = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64());
        let dims = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.oriented_dimensions());
        let bit_depth = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.bit_depth)
            .unwrap_or(8) as u8;
        let has_alpha = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.pixel_format.as_deref())
            .is_some_and(amc_core::pixel_format_has_alpha);
        let audio_tracks = item
            .metadata
            .as_ref()
            .map(|m| m.audio_streams.len())
            .unwrap_or(0);
        let sub_tracks = item
            .metadata
            .as_ref()
            .map(|m| m.subtitle_streams.len())
            .unwrap_or(0);
        let duration = item.metadata.as_ref().and_then(|m| m.duration);
        let trim = item.trim.clone();
        let crop_fs = item.crop.clone();
        let adj_fs = item.adjustments.clone();
        let title = format!("Timecode Player — {}", item.file_name());
        let ffmpeg = self.binaries.ffmpeg.clone();

        let audio_track_labels: Vec<String> = item
            .metadata
            .as_ref()
            .map(|m| {
                m.audio_streams
                    .iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let lang = a.language.as_deref().unwrap_or("und");
                        let codec = a.codec.as_deref().unwrap_or("audio");
                        let ch = a
                            .channel_layout
                            .as_deref()
                            .map(str::to_string)
                            .or_else(|| a.channels.map(|c| format!("{c}ch")))
                            .unwrap_or_default();
                        if ch.is_empty() {
                            format!("#{} · {lang} · {codec}", i + 1)
                        } else {
                            format!("#{} · {lang} · {codec} {ch}", i + 1)
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let subtitle_track_labels: Vec<String> = item
            .metadata
            .as_ref()
            .map(|m| {
                m.subtitle_streams
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let lang = s.language.as_deref().unwrap_or("und");
                        let codec = s.codec.as_deref().unwrap_or("sub");
                        match s.title.as_deref().filter(|t| !t.trim().is_empty()) {
                            Some(t) => format!("#{} · {lang} · {t}", i + 1),
                            None => format!("#{} · {lang} · {codec}", i + 1),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let source_tc_fs = item.metadata.as_ref().and_then(|m| m.timecode.clone());
        let playlist_fs: Vec<FullscreenPlaylistItem> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .map(|q| FullscreenPlaylistItem {
                item_id: q.id,
                path: q.source_path.clone(),
                fps: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|r| r.as_f64()),
                duration: q.metadata.as_ref().and_then(|m| m.duration),
                trim: q.trim.clone(),
                crop: q.crop.clone(),
                adjustments: q.adjustments.clone(),
                source_dimensions: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.oriented_dimensions()),
                source_timecode: q.metadata.as_ref().and_then(|m| m.timecode.clone()),
                audio_track_count: q
                    .metadata
                    .as_ref()
                    .map(|m| m.audio_streams.len())
                    .unwrap_or(0),
                subtitle_track_count: q
                    .metadata
                    .as_ref()
                    .map(|m| m.subtitle_streams.len())
                    .unwrap_or(0),
                audio_track_labels: q
                    .metadata
                    .as_ref()
                    .map(|m| {
                        m.audio_streams
                            .iter()
                            .enumerate()
                            .map(|(i, a)| {
                                format!(
                                    "#{} · {} · {}",
                                    i + 1,
                                    a.language.as_deref().unwrap_or("und"),
                                    a.codec.as_deref().unwrap_or("audio")
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                subtitle_track_labels: q
                    .metadata
                    .as_ref()
                    .map(|m| {
                        m.subtitle_streams
                            .iter()
                            .enumerate()
                            .map(|(i, s)| {
                                format!(
                                    "#{} · {} · {}",
                                    i + 1,
                                    s.language.as_deref().unwrap_or("und"),
                                    s.title
                                        .as_deref()
                                        .or(s.codec.as_deref())
                                        .unwrap_or("sub")
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                has_alpha: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .is_some_and(|v| {
                        v.has_alpha
                            || v.pixel_format
                                .as_deref()
                                .is_some_and(amc_core::pixel_format_has_alpha)
                    }),
                bit_depth: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.bit_depth)
                    .unwrap_or(8) as u8,
            })
            .collect();
        let playlist_idx_fs = playlist_fs
            .iter()
            .position(|e| e.item_id == item_id)
            .unwrap_or(0);

        let (tx, rx) = mpsc::channel::<(QueueItemId, TrimPlan)>();
        let sync_cb: Arc<dyn Fn(QueueItemId, TrimPlan) + Send + Sync> =
            Arc::new(move |id, next_trim| {
                let _ = tx.send((id, next_trim));
            });
        let (pos_tx, pos_rx) = mpsc::channel::<(QueueItemId, f64)>();
        let pos_sync_cb: Arc<dyn Fn(QueueItemId, f64) + Send + Sync> =
            Arc::new(move |id, pos_secs| {
                let _ = pos_tx.send((id, pos_secs));
            });
        let (vol_tx, vol_rx) = mpsc::channel::<(f64, bool)>();
        let vol_sync_cb: Arc<dyn Fn(f64, bool) + Send + Sync> =
            Arc::new(move |vol, muted| {
                let _ = vol_tx.send((vol, muted));
            });

        // Poll trim edits & close-time playback position emitted by the fullscreen player window
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(msg) => latest = Some(msg),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if let Some((id, next_trim)) = latest {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(it) = view.find_item_mut(id) {
                            it.trim = next_trim.clone();
                            let crop = it.crop.clone();
                            view.mpv_preview.update(cx, |pv, cx| {
                                pv.sync_item_edits(id, next_trim, crop, cx);
                            });
                            view.persist_last_session();
                            cx.notify();
                        }
                    });
                }
                if let Ok((pos_id, pos_secs)) = pos_rx.try_recv() {
                    let _ = this.update(cx, |view, cx| {
                        if view.selected_item_id == Some(pos_id) {
                            view.mpv_preview.update(cx, |pv, cx| {
                                pv.seek_absolute(pos_secs, cx);
                            });
                        }
                    });
                }
                let mut latest_vol = None;
                while let Ok(v) = vol_rx.try_recv() {
                    latest_vol = Some(v);
                }
                if let Some((vol_pct, muted)) = latest_vol {
                    let _ = this.update(cx, |view, _cx| {
                        view.settings.fullscreen_player_volume = (vol_pct / 100.0).clamp(0.0, 1.5);
                        view.settings.fullscreen_player_muted = muted;
                        view.save_settings_safely();
                    });
                }
                if disconnected {
                    break;
                }
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(800.0), px(520.0))),
            ..Default::default()
        };

        let item_preset_fs = self
            .find_item(item_id)
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let fallback_dir_fs = self.settings.resolved_output_dir_for(&path, item_preset_fs);
        let out_dir_fs = self.settings.screenshot.resolve_output_dir(&fallback_dir_fs);
        let shot_settings_fs = self.settings.screenshot.clone();
        let shortcuts_fs = self.settings.shortcuts.clone();
        let tc_pref_fs = self.settings.preferred_timecode_display_mode;
        let vol_pct_fs = (self.settings.fullscreen_player_volume * 100.0).clamp(0.0, 150.0);
        let muted_fs = self.settings.fullscreen_player_muted;
        let _ = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| {
                let mut fs = FullscreenPlayerView::new(
                    item_id,
                    path,
                    fps,
                    duration,
                    trim,
                    ffmpeg,
                    Some(sync_cb),
                    window,
                    cx,
                )
                .with_screenshot_config(out_dir_fs, shot_settings_fs)
                .with_shortcuts(shortcuts_fs)
                .with_media_context(
                    dims,
                    crop_fs,
                    adj_fs,
                    bit_depth,
                    has_alpha,
                    audio_tracks,
                    sub_tracks,
                )
                .with_track_labels(audio_track_labels, subtitle_track_labels)
                .with_initial_position(handoff_pos_secs);
                fs.set_initial_preferences(
                    tc_pref_fs,
                    vol_pct_fs,
                    muted_fs,
                    Some(vol_sync_cb),
                    cx,
                );
                fs.set_playlist(
                    playlist_fs,
                    playlist_idx_fs,
                    source_tc_fs,
                    Some(pos_sync_cb),
                    cx,
                );
                fs
            })
        });
    }

    fn take_item_screenshot(
        &mut self,
        item_id: QueueItemId,
        timestamp_secs: f64,
        cx: &mut Context<Self>,
    ) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.status_notice = Some("ffmpeg unavailable for frame capture.".into());
            cx.notify();
            return;
        };
        let Some(item) = self.find_item(item_id).cloned() else {
            return;
        };
        let dims = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.oriented_dimensions());
        let bit_depth = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.bit_depth)
            .unwrap_or(8) as u8;
        let has_alpha = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.pixel_format.as_deref())
            .is_some_and(amc_core::pixel_format_has_alpha);
        let item_preset = item.effective_preset(self.selected_preset);
        let fallback_dir = self
            .settings
            .resolved_output_dir_for(&item.source_path, item_preset);
        let out_dir = self.settings.screenshot.resolve_output_dir(&fallback_dir);
        let shot_settings = self.settings.screenshot.clone();
        self.status_notice = Some("Capturing still frame…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    capture_frame_screenshot(
                        &ffmpeg,
                        &item.source_path,
                        timestamp_secs,
                        dims,
                        item.crop.as_ref(),
                        item.adjustments.as_ref(),
                        bit_depth,
                        has_alpha,
                        &shot_settings,
                        &out_dir,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(saved) => {
                        let name = saved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("still.png")
                            .to_string();
                        view.mpv_preview.update(cx, |pv, cx| {
                            pv.set_last_screenshot_path(saved.clone(), cx);
                        });
                        view.status_notice = Some(format!("Saved still frame: {name}"));
                    }
                    Err(e) => {
                        view.mpv_preview.update(cx, |pv, cx| {
                            pv.set_capturing_screenshot(false, cx);
                        });
                        view.status_notice = Some(format!("Still frame capture failed: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_merge_clips_from_queue(&mut self, cx: &mut Context<Self>) {
        let clips: Vec<MergeClip> = self
            .items
            .iter()
            .map(|item| {
                MergeClip::from_metadata(
                    item.id,
                    item.source_path.clone(),
                    item.trim.clone(),
                    item.metadata.as_ref(),
                )
            })
            .collect();
        let bins = self.binaries.clone();
        let out_dir = self.settings.output_dir.clone();
        let opts = self.settings.preset_options.clone();
        self.merge_view.update(cx, |mv, cx| {
            mv.sync_config(bins, out_dir, opts, cx);
            mv.set_clips(clips, cx);
        });
    }

    fn open_transcription_for_item(&mut self, focus_id: Option<QueueItemId>, cx: &mut Context<Self>) {
        let options: Vec<TranscribeItemOption> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .map(|item| TranscribeItemOption {
                id: item.id,
                label: item.file_name(),
                path: item.source_path.clone(),
                trim: item.trim.clone(),
            })
            .collect();
        let bins = self.binaries.clone();
        let out_dir = self.settings.output_dir.clone();
        let target_id = focus_id
            .or(self.selected_item_id)
            .or_else(|| options.first().map(|i| i.id));
        let tc_pref = self.settings.preferred_timecode_display_mode;
        self.mpv_preview.update(cx, |pv, cx| {
            pv.set_preferred_timecode_mode(tc_pref, cx);
        });
        self.transcription_view.update(cx, |tv, cx| {
            tv.sync_from_app(bins, out_dir, options, target_id, cx);
        });
        self.active_page = ActivePage::Transcribe;
        cx.notify();
    }

    fn open_analytics_for_item(&mut self, focus_id: Option<QueueItemId>, cx: &mut Context<Self>) {
        let options: Vec<AnalyticsItemOption> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .map(|item| AnalyticsItemOption {
                id: item.id,
                label: item.file_name(),
                source_path: item.source_path.clone(),
                output_path: item.output_path.clone(),
                duration: item.metadata.as_ref().and_then(|m| m.duration),
                fps: item
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|r| r.as_f64()),
            })
            .collect();
        let bins = self.binaries.clone();
        let target_id = focus_id
            .or(self.selected_item_id)
            .or_else(|| self.items.first().map(|i| i.id));
        self.analytics_view.update(cx, |av, cx| {
            av.sync_from_app(bins, options, target_id, cx);
        });
        self.active_page = ActivePage::Analytics;
        cx.notify();
    }

    fn start_conversion(&mut self, cx: &mut Context<Self>) {
        self.start_conversion_for(ConversionTarget::All, cx);
    }

    fn start_single_item_conversion(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        self.start_conversion_for(ConversionTarget::SingleItem(item_id), cx);
    }

    fn start_single_group_conversion(&mut self, group_id: EncodingGroupId, cx: &mut Context<Self>) {
        self.start_conversion_for(ConversionTarget::SingleGroup(group_id), cx);
    }

    fn start_conversion_for(&mut self, target: ConversionTarget, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        let Some(ffmpeg_path) = self.binaries.ffmpeg.clone() else {
            self.status_notice =
                Some("ffmpeg not found on PATH (or set AMC_FFMPEG_PATH).".to_string());
            cx.notify();
            return;
        };
        let bmxtranswrap_path = self.binaries.bmxtranswrap.clone();
        let avmenc_path = self.binaries.avmenc.clone();
        let has_waiting_work = match target {
            ConversionTarget::All => {
                QueueState::has_waiting(&self.items)
                    || self.groups.iter().any(|g| g.has_waiting_work())
            }
            ConversionTarget::SingleItem(id) => self
                .find_item(id)
                .is_some_and(|i| i.status == ConversionStatus::Waiting),
            ConversionTarget::SingleGroup(gid) => self
                .groups
                .iter()
                .find(|g| g.id == gid)
                .is_some_and(|g| g.has_waiting_work()),
        };
        if !has_waiting_work {
            return;
        }

        // Preflight dependency & adjustment compatibility check for targeted waiting items & groups
        for item in self.items.iter().filter(|i| {
            i.status == ConversionStatus::Waiting
                && matches!(
                    target,
                    ConversionTarget::All | ConversionTarget::SingleItem(_)
                )
                && match target {
                    ConversionTarget::SingleItem(id) => i.id == id,
                    _ => true,
                }
        }) {
            let preset = item.effective_preset(self.selected_preset);
            if let Err(reason) =
                check_conversion_preflight(preset, &self.settings.preset_options, &self.binaries)
            {
                self.status_notice = Some(format!("Preflight check failed: {reason}"));
                cx.notify();
                return;
            }
            if let Some(adj) = &item.adjustments
                && let Err(reason) = adj.validate_for_preset(preset)
            {
                self.status_notice = Some(format!("{}: {reason}", item.file_name()));
                cx.notify();
                return;
            }
        }
        for grp in self.groups.iter().filter(|g| {
            g.has_waiting_work()
                && match target {
                    ConversionTarget::All => true,
                    ConversionTarget::SingleGroup(gid) => g.id == gid,
                    ConversionTarget::SingleItem(id) => {
                        !g.concat_enabled && g.items.iter().any(|i| i.id == id)
                    }
                }
        }) {
            let grp_preset = grp.preset.unwrap_or(self.selected_preset);
            if let Err(reason) =
                check_conversion_preflight(grp_preset, &self.settings.preset_options, &self.binaries)
            {
                self.status_notice = Some(format!("Preflight check failed: {reason}"));
                cx.notify();
                return;
            }
            if !grp.concat_enabled {
                for item in grp.items.iter().filter(|i| {
                    i.status == ConversionStatus::Waiting
                        && match target {
                            ConversionTarget::SingleItem(id) => i.id == id,
                            _ => true,
                        }
                }) {
                    let preset = item.effective_preset(grp_preset);
                    if let Err(reason) = check_conversion_preflight(
                        preset,
                        &self.settings.preset_options,
                        &self.binaries,
                    ) {
                        self.status_notice = Some(format!("Preflight check failed: {reason}"));
                        cx.notify();
                        return;
                    }
                    if let Some(adj) = &item.adjustments
                        && let Err(reason) = adj.validate_for_preset(preset)
                    {
                        self.status_notice = Some(format!("{}: {reason}", item.file_name()));
                        cx.notify();
                        return;
                    }
                }
            }
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel_flag.clone());
        self.active_item_cancel_flag = None;
        self.pending_auto_clear_done = false;
        self.pending_quit_after_followups = false;
        self.is_converting = true;
        self.batch_started_at = Some(std::time::Instant::now());
        self.batch_start_progress =
            QueueState::overall_progress_with_groups(&self.items, &self.groups) * 100.0;
        // Resolve dynamic `_2`, `_3` collision indices for unmerged group items before encoding starts.
        for grp in &mut self.groups {
            let grp_preset = grp.effective_preset(self.selected_preset);
            let grp_out_dir = grp
                .items
                .first()
                .map(|i| self.settings.resolved_output_dir_for(&i.source_path, grp_preset))
                .unwrap_or_else(|| self.settings.output_dir.clone());
            let eff_tpl = self.settings.effective_filename_template().to_string();
            let eff_proc = self.settings.effective_filename_processing();
            grp.assign_collision_indices_with_processing(
                &grp_out_dir,
                self.selected_preset,
                &self.settings.preset_options,
                &eff_tpl,
                &eff_proc,
            );
        }
        if self.settings.post_conversion.prevent_sleep_during_conversion {
            self.conversion_power_guard =
                Some(PowerAssertionGuard::acquire("Converting media queue"));
        }
        self.status_notice = None;
        let pkg_meta_cfg = self.settings.package_metadata.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut last_completed_output_dir: Option<PathBuf> = None;
            loop {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }

                // 1. Execute any waiting concat-mode Encoding Groups first
                let next_concat_group = this
                    .update(cx, |view, cx| {
                        let global_preset = view.selected_preset;
                        let options = view.settings.preset_options.clone();
                        let overwrite = view.settings.overwrite_existing;
                        let settings_snapshot = view.settings.clone();
                        let grp = view.groups.iter_mut().find(|g| {
                            g.concat_enabled
                                && !g.items.is_empty()
                                && g.status == ConversionStatus::Waiting
                                && match target {
                                    ConversionTarget::All => true,
                                    ConversionTarget::SingleGroup(gid) => g.id == gid,
                                    ConversionTarget::SingleItem(_) => false,
                                }
                        })?;
                        let grp_preset = grp.effective_preset(global_preset);
                        let out_dir = grp
                            .items
                            .first()
                            .map(|i| settings_snapshot.resolved_output_dir_for(&i.source_path, grp_preset))
                            .unwrap_or_else(|| settings_snapshot.output_dir.clone());
                        let plan = grp.build_merge_plan(&out_dir, global_preset, &options, overwrite);
                        let gid = grp.id;
                        let upload = grp.upload_enabled;
                        let transcribe = grp.transcription_enabled;
                        let analytics = grp.analytics_enabled;
                        let conformance_ref_idx = if grp.conformance_merge_enabled {
                            let idx = grp
                                .conformance_reference_item_id
                                .and_then(|rid| grp.items.iter().position(|i| i.id == rid))
                                .unwrap_or(0);
                            Some(idx)
                        } else {
                            None
                        };
                        let grp_markers = grp.markers.clone();
                        let first_item_id = grp.items.first().map(|i| i.id);
                        let first_src: PathBuf = grp
                            .items
                            .first()
                            .map(|i| i.source_path.clone())
                            .unwrap_or_else(|| plan.output_path.clone());
                        let first_meta = grp.items.first().and_then(|i| i.metadata.clone());
                        let total_input_bytes: u64 = grp
                            .items
                            .iter()
                            .map(|i| std::fs::metadata(&i.source_path).map(|m| m.len()).unwrap_or(0))
                            .sum();
                        let total_dur = grp.total_duration();
                        let grp_comment = grp.items.first().and_then(|i| i.comment.clone());
                        let grp_source_paths: Vec<PathBuf> =
                            grp.items.iter().map(|i| i.source_path.clone()).collect();
                        grp.status = ConversionStatus::Converting;
                        grp.progress = 0.0;
                        grp.error_message = None;
                        grp.output_path = Some(plan.output_path.clone());
                        let cancel_out = plan.output_path.clone();
                        view.upload_view.update(cx, |uv, cx| {
                            uv.cancel_upload_for_path(&cancel_out, cx);
                        });
                        cx.notify();
                        Some((
                            gid,
                            plan,
                            grp_preset,
                            options,
                            upload,
                            transcribe,
                            analytics,
                            conformance_ref_idx,
                            grp_markers,
                            first_item_id,
                            first_src,
                            grp_source_paths,
                            first_meta,
                            total_input_bytes,
                            total_dur,
                            grp_comment,
                        ))
                    })
                    .ok()
                    .flatten();

                if let Some((
                    gid,
                    plan,
                    grp_preset,
                    options,
                    group_upload,
                    group_transcribe,
                    group_analytics,
                    conformance_ref_idx,
                    grp_markers,
                    first_item_id,
                    first_src,
                    grp_source_paths,
                    first_meta,
                    total_input_bytes,
                    total_dur,
                    grp_comment,
                )) = next_concat_group
                {
                    let concat_started = std::time::Instant::now();
                    let (tx, rx) = mpsc::channel();
                    let ffmpeg_for_worker = ffmpeg_path.clone();
                    let bmx_for_worker = bmxtranswrap_path.clone();
                    let cancel_for_worker = cancel_flag.clone();
                    let out_path = plan.output_path.clone();

                    let options_for_worker = options.clone();
                    let merge_run_opts = this
                        .update(cx, |view, _| MergeRunOptions {
                            native_mxf_trimmed_merge: view.settings.native_mxf_trimmed_merge,
                            export_stitch_markers: view.settings.export_stitch_markers,
                            ignore_stitch_timecode_trim_offset: view
                                .settings
                                .ignore_stitch_timecode_trim_offset,
                            markers: grp_markers.clone(),
                        })
                        .unwrap_or_default();
                    let worker = cx.background_executor().spawn(async move {
                        if let Some(ref_idx) = conformance_ref_idx {
                            run_conformance_merge_with_options(
                                &ffmpeg_for_worker,
                                bmx_for_worker.as_deref(),
                                &plan,
                                ref_idx,
                                &options_for_worker,
                                &merge_run_opts,
                                cancel_for_worker,
                                |prog| {
                                    let _ = tx.send(prog);
                                },
                            )
                            .map(|_| ())
                        } else {
                            run_merge_with_options(
                                &ffmpeg_for_worker,
                                bmx_for_worker.as_deref(),
                                &plan,
                                &options_for_worker,
                                &merge_run_opts,
                                cancel_for_worker,
                                |prog| {
                                    let _ = tx.send(prog);
                                },
                            )
                        }
                    });

                    let poll_this = this.clone();
                    let poll_task = cx.spawn(async move |cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(120))
                                .await;
                            let mut latest = None;
                            while let Ok(p) = rx.try_recv() {
                                latest = Some(p);
                            }
                            if let Some(p) = latest {
                                let done = p.finished;
                                let ok = poll_this.update(cx, |view, cx| {
                                    if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                        g.progress = p.fraction;
                                        g.speed_label = p.speed_label();
                                        g.eta_label = p.eta_label();
                                        cx.notify();
                                    }
                                });
                                if ok.is_err() || done {
                                    break;
                                }
                            }
                        }
                    });

                    let result = worker.await;
                    drop(poll_task);
                    let concat_elapsed = concat_started.elapsed().as_secs_f64();
                    if result.is_ok()
                        && let Some(parent) = out_path.parent()
                    {
                        last_completed_output_dir = Some(parent.to_path_buf());
                    }

                    let _ = this.update(cx, |view, cx| {
                        let mut finished_out = None;
                        let (outcome, err_msg) = match result {
                            Ok(()) => {
                                if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                    g.status = ConversionStatus::Done;
                                    g.progress = 1.0;
                                    g.eta_label = None;
                                    g.output_path = Some(out_path.clone());
                                }
                                if out_path.is_file() {
                                    if let Ok(mut guard) = view.watch_scanner.lock() {
                                        guard.mark_processed(out_path.clone());
                                    }
                                    finished_out = Some(out_path.clone());
                                }
                                if view.settings.post_conversion.generate_metadata_sidecar {
                                    let fmt = view.settings.post_conversion.sidecar_format;
                                    let sidecar_body = render_metadata_sidecar(
                                        &first_src,
                                        &out_path,
                                        &grp_preset.resolved_display_name(&options),
                                        first_meta.as_ref(),
                                        grp_comment.as_deref(),
                                        fmt,
                                    );
                                    let _ = std::fs::write(
                                        sidecar_path_for(&out_path, fmt),
                                        sidecar_body,
                                    );
                                }
                                (EncodeOutcome::Succeeded, None)
                            }
                            Err(amc_media::MergeError::Conversion(ConversionError::Cancelled)) => {
                                if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                    g.status = ConversionStatus::Cancelled;
                                    g.progress = 0.0;
                                    g.eta_label = None;
                                }
                                (EncodeOutcome::Cancelled, None)
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                    g.status = ConversionStatus::Failed;
                                    g.error_message = Some(msg.clone());
                                    g.eta_label = None;
                                }
                                (EncodeOutcome::Failed, Some(msg))
                            }
                        };
                        if view.settings.post_conversion.record_encode_history {
                            let (dev_id, host) = local_history_device_identity();
                            let output_size = finished_out
                                .as_ref()
                                .and_then(|p| std::fs::metadata(p).ok())
                                .map(|m| m.len())
                                .unwrap_or(0);
                            view.encode_history.record(EncodeHistoryEntry {
                                id: uuid::Uuid::new_v4(),
                                timestamp_utc: now_utc_secs(),
                                source_path: first_src.clone(),
                                output_path: finished_out.clone(),
                                preset_name: format!("{} (Group)", grp_preset.resolved_display_name(&options)),
                                outcome,
                                input_size_bytes: total_input_bytes,
                                output_size_bytes: output_size,
                                media_duration_secs: (total_dur > 0.0).then_some(total_dur),
                                encode_duration_secs: concat_elapsed,
                                error_message: err_msg,
                                device_id: Some(dev_id),
                                machine_name: Some(host),
                                source_paths: grp_source_paths.clone(),
                                is_merge: true,
                                package_metadata: None,
                                source_url: None,
                                session_id: Some(view.app_session_id),
                                source_facts: view
                                    .groups
                                    .iter()
                                    .find(|g| g.id == gid)
                                    .and_then(|g| g.items.first())
                                    .and_then(|i| i.metadata.as_ref())
                                    .map(EncodeSourceFacts::from_metadata),
                                recipe: None,
                            });
                            if view.settings.history_retention_days > 0 {
                                view.encode_history.prune_by_retention_days(
                                    view.settings.history_retention_days,
                                    now_utc_secs(),
                                );
                            }
                            let _ = view.encode_history.save();
                            view.sync_history_view(cx);
                            view.sync_encode_history_if_enabled(cx);
                        }
                        if let Some(path) = finished_out {
                            {
                                let ledger_path = amc_media::CompletedOutputLedger::default_path();
                                let mut ledger = amc_media::CompletedOutputLedger::load_from(&ledger_path);
                                if ledger.mark_completed(&path) {
                                    let _ = ledger.save_to(&ledger_path);
                                }
                            }
                            let wants_group_upload = (group_upload
                                || view.settings.rclone.auto_upload_converted)
                                && view.settings.rclone.is_ready()
                                && view.binaries.rclone.is_some();
                            let group_embed = view.settings.post_conversion.embed_generated_subtitles;
                            let defer_group_upload = wants_group_upload
                                && group_transcribe
                                && view
                                    .settings
                                    .rclone
                                    .output_upload_waits_for_subtitles(group_transcribe, group_embed);
                            if wants_group_upload && !defer_group_upload {
                                view.upload_view.update(cx, |uv, cx| {
                                    uv.enqueue_upload(path.clone(), cx);
                                });
                            }
                            if let Some(anchor_id) = first_item_id {
                                if group_analytics {
                                    view.spawn_post_conversion_analytics(
                                        anchor_id,
                                        first_src.clone(),
                                        path.clone(),
                                        cx,
                                    );
                                }
                                if group_transcribe {
                                    view.spawn_post_conversion_transcription(
                                        anchor_id,
                                        path.clone(),
                                        group_embed,
                                        defer_group_upload,
                                        path.clone(),
                                        cx,
                                    );
                                }
                            }
                        }
                        cx.notify();
                    });
                    continue;
                }

                // 2. Otherwise pick the next waiting per-clip group item or standalone queue item
                let next_job = this
                    .update(cx, |view, cx| {
                        let opts = view.settings.preset_options.clone();
                        let tmpl = view.settings.effective_filename_template().to_string();
                        let overwrite = view.settings.overwrite_existing;
                        let keep_subtitles = view.settings.keep_subtitles;
                        let global_preset = view.selected_preset;
                        let settings_snapshot = view.settings.clone();

                        let (next_id, base_preset, force_upload, force_transcribe, force_analytics) =
                            match target {
                                ConversionTarget::SingleItem(target_id) => {
                                    if let Some((gpreset, gupload, gtrans, gqc)) =
                                        view.groups.iter().find_map(|g| {
                                            if !g.concat_enabled
                                                && g.items.iter().any(|i| {
                                                    i.id == target_id
                                                        && i.status == ConversionStatus::Waiting
                                                })
                                            {
                                                Some((
                                                    g.effective_preset(global_preset),
                                                    g.upload_enabled,
                                                    g.transcription_enabled,
                                                    g.analytics_enabled,
                                                ))
                                            } else {
                                                None
                                            }
                                        })
                                    {
                                        (target_id, gpreset, gupload, gtrans, gqc)
                                    } else if view.items.iter().any(|i| {
                                        i.id == target_id && i.status == ConversionStatus::Waiting
                                    }) {
                                        (target_id, global_preset, false, false, false)
                                    } else {
                                        return None;
                                    }
                                }
                                ConversionTarget::SingleGroup(target_gid) => {
                                    let grp = view.groups.iter().find(|g| g.id == target_gid)?;
                                    let item_id = grp.next_waiting_item_id()?;
                                    (
                                        item_id,
                                        grp.effective_preset(global_preset),
                                        grp.upload_enabled,
                                        grp.transcription_enabled,
                                        grp.analytics_enabled,
                                    )
                                }
                                ConversionTarget::All => {
                                    if let Some((item_id, gpreset, gupload, gtrans, gqc)) =
                                        view.groups.iter().find_map(|g| {
                                            g.next_waiting_item_id().map(|id| {
                                                (
                                                    id,
                                                    g.effective_preset(global_preset),
                                                    g.upload_enabled,
                                                    g.transcription_enabled,
                                                    g.analytics_enabled,
                                                )
                                            })
                                        })
                                    {
                                        (item_id, gpreset, gupload, gtrans, gqc)
                                    } else {
                                        let id = QueueState::next_waiting_id(&view.items)?;
                                        (id, global_preset, false, false, false)
                                    }
                                }
                            };

                        let comment_settings = view.settings.comment_settings.clone();
                        let existing_counter = view
                            .find_item(next_id)
                            .and_then(|i| i.custom_counter_value);
                        let counter = if tmpl.contains("{counter}") {
                            if let Some(c) = existing_counter {
                                Some(c)
                            } else {
                                let c = view.settings.filename_processing.reserve_counter();
                                view.save_settings_safely();
                                Some(c)
                            }
                        } else {
                            None
                        };
                        let filename_processing = view.settings.effective_filename_processing();
                        let item = view.find_item_mut(next_id)?;
                        if item.custom_counter_value.is_none() {
                            item.custom_counter_value = counter;
                        }
                        let recursive_generations = item
                            .recursive_generations
                            .filter(|&n| n >= 2 && n <= 100);
                        item.recursive_current_generation = recursive_generations.map(|_| 1);
                        let is_audio_only_item = item
                            .metadata
                            .as_ref()
                            .is_some_and(|m| m.video_streams.is_empty() && !m.audio_streams.is_empty());
                        let preset = if is_audio_only_item && item.waveform_video_enabled {
                            ExportPreset::WaveformVideo
                        } else {
                            item.effective_preset(base_preset)
                        };
                        let out_dir = settings_snapshot.resolved_output_dir_for(&item.source_path, preset);
                        let output_path = item.expected_output_path_with_processing(
                            &out_dir,
                            base_preset,
                            &opts,
                            &tmpl,
                            &filename_processing,
                            counter,
                            overwrite,
                        );
                        let cancel_out = output_path.clone();
                        let source_path = item.source_path.clone();
                        let trim = item.trim.clone();
                        let crop = item.crop.clone();
                        let adjustments = item.adjustments.clone();
                        let audio_routing = item.audio_routing.clone();
                        let loudness = item.effective_loudness(&opts.loudness).clone();
                        let mut metadata_edits = item.metadata_edits.clone();
                        let raw_comment = item.comment.clone();
                        let date_ymd = amc_core::format_utc_timestamp(now_utc_secs())
                            .chars()
                            .take(10)
                            .collect::<String>();
                        let comment = comment_settings.format_comment(
                            raw_comment.as_deref(),
                            item.include_date_tag,
                            &date_ymd,
                        );
                        if let Some(formatted_comment) = comment.clone() {
                            metadata_edits
                                .get_or_insert_with(MetadataEdits::default)
                                .comment = Some(formatted_comment);
                        }
                        let subtitle = item.subtitle.clone();
                        let image_sequence = item.image_sequence.clone();
                        let dcp_item_meta = item.dcp_metadata.clone();
                        let imf_item_meta = item.imf_metadata.clone();
                        let waveform_bg_image = item.waveform_background_image.clone();
                        let source_meta = item.metadata.clone();
                        let has_audio = item
                            .metadata
                            .as_ref()
                            .map(|m| m.has_audio())
                            .unwrap_or(false);
                        let dims = item
                            .metadata
                            .as_ref()
                            .and_then(|m| m.primary_video())
                            .and_then(|v| v.oriented_dimensions());
                        let duration = item
                            .metadata
                            .as_ref()
                            .and_then(|m| m.duration)
                            .or_else(|| image_sequence.as_ref().map(|s| s.estimated_duration()));

                        let source_url = item.source_url.clone();
                        let pending_facts = item
                            .metadata
                            .as_ref()
                            .map(EncodeSourceFacts::from_metadata);
                        let pending_recipe = Some(SavedQueueItem::from_queue_item(item));
                        let pending_in_bytes = std::fs::metadata(&source_path)
                            .map(|m| m.len())
                            .unwrap_or(0);
                        item.status = ConversionStatus::Converting;
                        item.progress = 0.0;
                        item.error_message = None;
                        item.output_path = Some(output_path.clone());
                        let (dev_id, host) = local_history_device_identity();
                        let pending_hist_entry = EncodeHistoryEntry {
                            id: next_id,
                            timestamp_utc: now_utc_secs(),
                            source_path: source_path.clone(),
                            output_path: Some(output_path.clone()),
                            preset_name: preset.resolved_display_name(&opts),
                            outcome: EncodeOutcome::Interrupted,
                            input_size_bytes: pending_in_bytes,
                            output_size_bytes: 0,
                            media_duration_secs: duration,
                            encode_duration_secs: 0.0,
                            error_message: None,
                            device_id: Some(dev_id),
                            machine_name: Some(host),
                            source_paths: Vec::new(),
                            is_merge: false,
                            package_metadata: None,
                            source_url: source_url.clone(),
                            session_id: Some(view.app_session_id),
                            source_facts: pending_facts,
                            recipe: pending_recipe,
                        };
                        view.encode_history.begin_encode(pending_hist_entry);
                        let _ = view.encode_history.save();
                        view.upload_view.update(cx, |uv, cx| {
                            uv.cancel_upload_for_path(&cancel_out, cx);
                        });
                        cx.notify();

                        Some((
                            next_id,
                            source_path,
                            output_path,
                            preset,
                            opts,
                            trim,
                            crop,
                            adjustments,
                            audio_routing,
                            loudness,
                            metadata_edits,
                            comment,
                            subtitle,
                            image_sequence,
                            source_url,
                            source_meta,
                            has_audio,
                            dims,
                            duration,
                            force_upload,
                            force_transcribe,
                            force_analytics,
                            keep_subtitles,
                            dcp_item_meta,
                            imf_item_meta,
                            waveform_bg_image,
                            recursive_generations,
                            settings_snapshot.avc_intra_mca_defaults.clone(),
                        ))
                    })
                    .ok()
                    .flatten();

                let Some((
                    item_id,
                    source_path,
                    output_path,
                    preset,
                    options,
                    trim,
                    crop,
                    adjustments,
                    audio_routing,
                    loudness,
                    metadata_edits,
                    comment,
                    subtitle,
                    image_sequence,
                    source_url,
                    source_meta,
                    has_audio,
                    dims,
                    duration,
                    force_upload,
                    force_transcribe,
                    force_analytics,
                    keep_subtitles,
                    dcp_item_meta,
                    imf_item_meta,
                    waveform_bg_image,
                    recursive_generations,
                    mca_defaults_for_mxf,
                )) = next_job
                else {
                    break;
                };
                let job_started = std::time::Instant::now();
                let item_cancel = Arc::new(AtomicBool::new(false));
                let _ = this.update(cx, |view, _| {
                    view.active_item_cancel_flag = Some((item_id, item_cancel.clone()));
                });

                // Optional Pass 1 loudness measurement when 2-pass normalization is enabled
                let needs_two_pass = loudness.is_enabled()
                    && loudness.two_pass
                    && !matches!(
                        preset,
                        ExportPreset::StreamCopy
                            | ExportPreset::VideoLoop
                            | ExportPreset::AnimatedStill
                            | ExportPreset::WaveformVideo
                            | ExportPreset::Av2
                            | ExportPreset::ImageSequence
                            | ExportPreset::Dcp
                            | ExportPreset::Imf
                    )
                    && !audio_routing.as_ref().is_some_and(|r| r.mute_all);

                let measured_loudness = if needs_two_pass {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.speed_label = Some("Pass 1: Measuring LUFS…".to_string());
                            item.eta_label = None;
                        }
                        cx.notify();
                    });
                    let ff_pass1 = ffmpeg_path.clone();
                    let src_pass1 = source_path.clone();
                    let loud_pass1 = loudness.clone();
                    let trim_pass1 = trim.clone();
                    let cancel_pass1 = item_cancel.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            analyze_loudness(
                                &ff_pass1,
                                &src_pass1,
                                &loud_pass1,
                                Some(&trim_pass1),
                                cancel_pass1,
                            )
                        })
                        .await;
                    match res {
                        Ok(m) => Some(m),
                        Err(amc_media::AnalyticsError::Cancelled) => {
                            let _ = this.update(cx, |view, cx| {
                                view.active_item_cancel_flag = None;
                                if let Some(item) = view.find_item_mut(item_id) {
                                    item.status = ConversionStatus::Cancelled;
                                    item.speed_label = None;
                                }
                                cx.notify();
                            });
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            continue;
                        }
                        // Fallback gracefully to single-pass if file has no audio or measurement fails
                        Err(_) => None,
                    }
                } else {
                    None
                };

                let (tx, rx) = mpsc::channel();
                let ffmpeg_for_worker = ffmpeg_path.clone();
                let cancel_for_worker = item_cancel.clone();

                let worker = if preset == ExportPreset::Av2 {
                    let avm_bin = avmenc_path.clone();
                    let src_clone = source_path.clone();
                    let out_clone = output_path.clone();
                    let trim_plan = Av2TrimPlan::new(trim.start, trim.end);
                    let crop_clone = crop.clone();
                    let av2_opts = options.av2.clone();
                    let pv = source_meta.as_ref().and_then(|m| m.primary_video());
                    let (w, h) = dims.unwrap_or((1920, 1080));
                    let (fps_num, fps_den) = pv
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| (f.numerator.max(1) as u32, f.denominator.max(1) as u32))
                        .unwrap_or((30, 1));
                    let geometry = Av2SourceGeometry {
                        width: w,
                        height: h,
                        bit_depth: pv.and_then(|v| v.bit_depth),
                        fps_numerator: fps_num,
                        fps_denominator: fps_den,
                        duration_secs: duration,
                    };
                    let mkv_meta = if metadata_edits.is_some() || source_url.is_some() {
                        Some(MatroskaMetadata {
                            comment: metadata_edits
                                .as_ref()
                                .and_then(|m| m.comment.clone())
                                .or_else(|| comment.clone()),
                            timecode: metadata_edits
                                .as_ref()
                                .and_then(|m| m.timecode_override.clone()),
                            description: None,
                            title: metadata_edits.as_ref().and_then(|m| m.title.clone()),
                            artist: metadata_edits.as_ref().and_then(|m| m.artist.clone()),
                            source_url: source_url.clone(),
                        })
                    } else {
                        None
                    };
                    cx.background_executor().spawn(async move {
                        let Some(avm) = avm_bin else {
                            return Err(ConversionError::FfmpegFailed {
                                code: None,
                                stderr: "avmenc binary not found (install AVM or set path in Settings → Tools)".into(),
                            });
                        };
                        run_av2_conversion(
                            &ffmpeg_for_worker,
                            &avm,
                            &src_clone,
                            &out_clone,
                            &geometry,
                            trim_plan,
                            crop_clone.as_ref(),
                            &av2_opts,
                            mkv_meta.as_ref(),
                            cancel_for_worker,
                            |prog| {
                                let _ = tx.send(prog);
                            },
                        )
                        .map(|()| out_clone)
                        .map_err(|e| match e {
                            amc_media::Av2RunError::Cancelled => ConversionError::Cancelled,
                            other => ConversionError::FfmpegFailed {
                                code: None,
                                stderr: other.to_string(),
                            },
                        })
                    })
                } else if preset == ExportPreset::WaveformVideo
                    && options.waveform_style.is_native()
                {
                    let (w, h) = options.waveform_resolution.dimensions();
                    let (fg_r, fg_g, fg_b) = options.effective_waveform_fg_rgb();
                    let (bg_r, bg_g, bg_b) = options.effective_waveform_bg_rgb();
                    let wf_cfg = NativeWaveformRenderConfig {
                        style: options.waveform_style,
                        width: w,
                        height: h,
                        fps: options.waveform_fps.clamp(15, 60),
                        band_count: (options.waveform_bands as usize).clamp(8, 128),
                        normalize: options.waveform_normalize,
                        foreground: Rgb::new(fg_r, fg_g, fg_b),
                        foreground_gradient_end: options
                            .effective_waveform_fg_gradient_rgb()
                            .map(|(r, g, b)| Rgb::new(r, g, b)),
                        background: Rgb::new(bg_r, bg_g, bg_b),
                        background_gradient_end: options
                            .effective_waveform_bg_gradient_rgb()
                            .map(|(r, g, b)| Rgb::new(r, g, b)),
                        transparent_background: options.waveform_transparent,
                        opacity: options.waveform_opacity.clamp(0.1, 1.0),
                        ..Default::default()
                    };
                    let src_clone = source_path.clone();
                    let out_clone = output_path.clone();
                    let trim_clone = trim.clone();
                    let bg_clone = waveform_bg_image.clone();
                    cx.background_executor().spawn(async move {
                        render_native_waveform_video_with_background(
                            &ffmpeg_for_worker,
                            &src_clone,
                            &out_clone,
                            &wf_cfg,
                            &trim_clone,
                            bg_clone.as_deref(),
                            cancel_for_worker,
                            |prog| {
                                let _ = tx.send(prog);
                            },
                        )
                        .map(|()| out_clone)
                        .map_err(|e| match e {
                            amc_media::WaveformError::Cancelled => ConversionError::Cancelled,
                            other => ConversionError::FfmpegFailed {
                                code: None,
                                stderr: other.to_string(),
                            },
                        })
                    })
                } else if matches!(
                    preset,
                    ExportPreset::Dcp | ExportPreset::Imf | ExportPreset::ImageSequence
                ) {
                    let pkg_dir = output_path.with_extension("");
                    let src_clone = source_path.clone();
                    let trim_clone = trim.clone();
                    let opts_clone = options.clone();
                    let pkg_meta = pkg_meta_cfg.clone();
                    let dcp_override = dcp_item_meta.clone();
                    let imf_override = imf_item_meta.clone();
                    cx.background_executor().spawn(async move {
                        match preset {
                            ExportPreset::Dcp => {
                                let resolved = pkg_meta
                                    .resolve_dcp_metadata(dcp_override.as_ref(), &src_clone);
                                run_dcp_package(
                                    &ffmpeg_for_worker,
                                    &src_clone,
                                    &pkg_dir,
                                    &DcpConfig {
                                        resolution: opts_clone.dcp_resolution,
                                        fps: opts_clone.dcp_fps,
                                        max_bitrate_mbps: opts_clone.dcp_max_bitrate_mbps,
                                        content_title: resolved.content_title,
                                        content_kind: resolved.content_kind.as_str().to_string(),
                                        issuer: pkg_meta.issuer,
                                        annotation: resolved.annotation,
                                        rating_label: resolved.rating_label,
                                        audio_language: resolved.audio_language,
                                        keep_intermediate_files: opts_clone.dcp_keep_intermediate_files,
                                    },
                                    &trim_clone,
                                    has_audio,
                                    duration,
                                    cancel_for_worker,
                                    |prog| {
                                        let _ = tx.send(prog);
                                    },
                                )
                            }
                            ExportPreset::Imf => {
                                let resolved = pkg_meta
                                    .resolve_imf_metadata(imf_override.as_ref(), &src_clone);
                                run_imf_package(
                                    &ffmpeg_for_worker,
                                    &src_clone,
                                    &pkg_dir,
                                    &ImfConfig {
                                        profile: opts_clone.imf_profile,
                                        content_title: resolved.content_title,
                                        content_kind: resolved.content_kind.as_str().to_string(),
                                        issuer: pkg_meta.issuer,
                                        annotation: resolved.annotation,
                                        audio_language: resolved.audio_language,
                                        keep_intermediate_files: opts_clone.imf_keep_intermediate_files,
                                    },
                                    &trim_clone,
                                    has_audio,
                                    duration,
                                    cancel_for_worker,
                                    |prog| {
                                        let _ = tx.send(prog);
                                    },
                                )
                            }
                            _ => run_image_sequence_export_with_options(
                                &ffmpeg_for_worker,
                                &src_clone,
                                &pkg_dir,
                                opts_clone.image_sequence_format,
                                opts_clone.image_sequence_jpeg_quality,
                                opts_clone.image_sequence_padding,
                                &trim_clone,
                                duration,
                                cancel_for_worker,
                                |prog| {
                                    let _ = tx.send(prog);
                                },
                            ),
                        }
                    })
                } else {
                    let probed_end_cut = if preset == ExportPreset::StreamCopy
                        && image_sequence.is_none()
                        && let Some(end) = trim.end
                    {
                        let requested_end = end - trim.start.unwrap_or(0.0);
                        if requested_end.is_finite() && requested_end > 0.0 {
                            let seek_args = trim
                                .start
                                .map(|s| vec!["-ss".to_string(), format!("{s:.3}")])
                                .unwrap_or_default();
                            let ff_probe = ffmpeg_for_worker.clone();
                            let src_probe = source_path.clone();
                            let cancel_probe = cancel_for_worker.clone();
                            let cut = cx
                                .background_executor()
                                .spawn(async move {
                                    probe_stream_copy_clean_end_cut(
                                        &ff_probe,
                                        &src_probe,
                                        &seek_args,
                                        requested_end,
                                        &cancel_probe,
                                    )
                                })
                                .await;
                            Some(cut)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let cmd = match FfmpegCommandBuilder::build_with_extras(
                        &source_path,
                        &output_path,
                        preset,
                        &options,
                        &trim,
                        &CommandExtras {
                            crop: crop.as_ref(),
                            adjustments: adjustments.as_ref(),
                            audio_routing: audio_routing.as_ref(),
                            loudness: Some(&loudness),
                            loudness_measurement: measured_loudness.as_ref(),
                            metadata_edits: metadata_edits.as_ref(),
                            comment: comment.as_deref(),
                            subtitle: subtitle.as_ref(),
                            image_sequence: image_sequence.as_ref(),
                            keep_subtitles,
                            source_attachment_count: source_meta
                                .as_ref()
                                .map(|m| m.ffmpeg_attachment_stream_count())
                                .filter(|&n| n > 0),
                            source_fps: source_meta
                                .as_ref()
                                .and_then(|m| m.primary_video())
                                .and_then(|v| v.frame_rate.as_ref())
                                .map(|f| f.as_f64()),
                            stream_copy_end_cut: probed_end_cut,
                            source_subtitle_codecs: source_meta
                                .as_ref()
                                .map(|m| {
                                    m.subtitle_streams
                                        .iter()
                                        .filter_map(|s| s.codec.clone())
                                        .collect()
                                })
                                .unwrap_or_default(),
                            source_metadata: source_meta.as_ref(),
                        },
                        dims,
                        duration,
                    ) {
                        Ok(c) => c,
                        Err(err) => {
                            let _ = this.update(cx, |view, cx| {
                                view.active_item_cancel_flag = None;
                                if let Some(item) = view.find_item_mut(item_id) {
                                    item.status = ConversionStatus::Failed;
                                    item.error_message = Some(err.to_string());
                                }
                                cx.notify();
                            });
                            continue;
                        }
                    };
                    let is_mxf_output = output_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
                    let bmx_clip_type = if is_mxf_output {
                        options.mxf_wrapper.bmx_type_for_preset(preset)
                    } else {
                        None
                    };
                    let bmx_strict = options.mxf_wrapper != MxfWrapperMode::AutoBmx;
                    let bmx_bin = bmxtranswrap_path.clone();
                    let out_path_worker = output_path.clone();
                    let tc_override = metadata_edits
                        .as_ref()
                        .and_then(|e| e.timecode_override.clone())
                        .filter(|tc| validate_timecode(tc));
                    let clip_name = metadata_edits
                        .as_ref()
                        .and_then(|e| e.title.clone())
                        .or_else(|| {
                            output_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .map(str::to_string)
                        });
                    let needs_streamcopy_mxf_gop_fix = preset == ExportPreset::StreamCopy
                        && trim.start.is_some_and(|s| s > 0.0005)
                        && is_mxf_output;
                    let opts_for_mxf = options.clone();
                    let meta_for_mxf = source_meta.clone();
                    let routing_for_mxf = audio_routing.clone();
                    let recursive_gens = recursive_generations
                        .filter(|&n| n >= 2 && preset.supports_recursive_encoding());
                    let eff_gen_duration = trim.effective_duration(duration).or(duration);
                    cx.background_executor().spawn(async move {
                        if let Some(total_gens) = recursive_gens {
                            // Swift `FFMPEGConverter.swift` multi-generation recursive encoding:
                            // creates `<stem>_generations/` and iteratively re-encodes `_gen001.._genNNN`,
                            // stripping trim/crop/source edits after generation 1.
                            let parent_dir = out_path_worker
                                .parent()
                                .unwrap_or_else(|| std::path::Path::new("."));
                            let stem = out_path_worker
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("output");
                            let ext = out_path_worker
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("mp4");
                            let gen_dir = amc_media::prepare_recursive_generation_dir(parent_dir, stem)?;
                            let mut current_out = amc_media::recursive_generation_output_path(&gen_dir, stem, 1, ext);

                            // Generation 1 uses full user command targeted at `_gen001.<ext>`
                            let mut gen1_cmd = cmd.clone();
                            if let Some(last_arg) = gen1_cmd.args.last_mut() {
                                *last_arg = current_out.to_string_lossy().into_owned();
                            }
                            gen1_cmd.output_path = current_out.clone();
                            run_conversion(
                                &ffmpeg_for_worker,
                                &gen1_cmd,
                                cancel_for_worker.clone(),
                                |mut prog| {
                                    prog.fraction = prog.fraction.clamp(0.0, 1.0) / total_gens as f64;
                                    prog.finished = false;
                                    let _ = tx.send(prog);
                                },
                            )?;

                            for gen_idx in 2..=total_gens {
                                let next_out = amc_media::recursive_generation_output_path(
                                    &gen_dir, stem, gen_idx, ext,
                                );
                                let gen_cmd = FfmpegCommandBuilder::build_with_extras(
                                    &current_out,
                                    &next_out,
                                    preset,
                                    &opts_for_mxf,
                                    &TrimPlan::default(),
                                    &CommandExtras::default(),
                                    dims,
                                    eff_gen_duration,
                                )
                                .map_err(|e| ConversionError::FfmpegFailed {
                                    code: None,
                                    stderr: e.to_string(),
                                })?;
                                run_conversion(
                                    &ffmpeg_for_worker,
                                    &gen_cmd,
                                    cancel_for_worker.clone(),
                                    |mut prog| {
                                        let base = (gen_idx - 1) as f64 / total_gens as f64;
                                        prog.fraction =
                                            (base + prog.fraction.clamp(0.0, 1.0) / total_gens as f64)
                                                .clamp(0.0, 1.0);
                                        prog.finished = gen_idx == total_gens && prog.finished;
                                        let _ = tx.send(prog);
                                    },
                                )?;
                                current_out = next_out;
                            }
                            return Ok(current_out);
                        }

                        run_conversion(
                            &ffmpeg_for_worker,
                            &cmd,
                            cancel_for_worker.clone(),
                            |mut prog| {
                                if bmx_clip_type.is_some() && bmx_bin.is_some() {
                                    prog.fraction *= 0.90;
                                    // Keep poll_task alive for the upcoming `bmxtranswrap` pass.
                                    prog.finished = false;
                                }
                                let _ = tx.send(prog);
                            },
                        )?;

                        if needs_streamcopy_mxf_gop_fix {
                            let _ = amc_core::renumber_mxf_mpeg2_first_gop(&out_path_worker);
                        }

                        if is_mxf_output {
                            let mxf_res = apply_post_encode_mxf_processing_with_mca_defaults(
                                Some(&ffmpeg_for_worker),
                                bmx_bin.as_deref(),
                                preset,
                                &opts_for_mxf,
                                &out_path_worker,
                                meta_for_mxf.as_ref(),
                                routing_for_mxf.as_ref(),
                                Some(&mca_defaults_for_mxf),
                                tc_override.as_deref(),
                                clip_name.as_deref(),
                                cancel_for_worker,
                                |frac| {
                                    let _ = tx.send(amc_core::FfmpegProgress {
                                        fraction: 0.90 + frac * 0.10,
                                        finished: frac >= 1.0,
                                        ..Default::default()
                                    });
                                },
                            );
                            match mxf_res {
                                Ok(_) => {}
                                Err(amc_media::BmxError::Cancelled) => {
                                    return Err(ConversionError::Cancelled);
                                }
                                Err(err) if bmx_strict => {
                                    return Err(ConversionError::FfmpegFailed {
                                        code: None,
                                        stderr: err.to_string(),
                                    });
                                }
                                Err(_) => {
                                    // AutoBmx falls back gracefully to FFmpeg's MXF output if essence is not bmx-supported.
                                }
                            }
                        }

                        Ok(out_path_worker)
                    })
                };

                let poll_this = this.clone();
                let poll_task = cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(120))
                            .await;
                        let mut latest = None;
                        while let Ok(p) = rx.try_recv() {
                            latest = Some(p);
                        }
                        if let Some(p) = latest {
                            let done = p.finished;
                            let ok = poll_this.update(cx, |view, cx| {
                                if let Some(item) = view.find_item_mut(item_id) {
                                    item.progress = p.fraction;
                                    if let Some(total) =
                                        item.recursive_generations.filter(|&n| n >= 2)
                                    {
                                        let cur = ((p.fraction.clamp(0.0, 0.9999) * total as f64)
                                            .floor() as u32)
                                            + 1;
                                        item.recursive_current_generation = Some(cur.min(total));
                                    }
                                    item.speed_label = p.speed_label();
                                    item.eta_label = p.eta_label();
                                    cx.notify();
                                }
                            });
                            if ok.is_err() || done {
                                break;
                            }
                        }
                    }
                });

                let result = worker.await;
                drop(poll_task);
                if let Ok(ref final_path) = result {
                    let reveal_dir = if final_path.is_dir() {
                        Some(final_path.clone())
                    } else {
                        final_path.parent().map(std::path::Path::to_path_buf)
                    };
                    if reveal_dir.is_some() {
                        last_completed_output_dir = reveal_dir;
                    }
                }
                let elapsed_secs = job_started.elapsed().as_secs_f64();

                let _ = this.update(cx, |view, cx| {
                    view.active_item_cancel_flag = None;
                    let mut probed_output = None;
                    let input_size = std::fs::metadata(&source_path)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let (outcome, final_out_opt, err_msg) = match result {
                        Ok(final_path) => {
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.status = ConversionStatus::Done;
                                item.progress = 1.0;
                                item.eta_label = None;
                                item.output_path = Some(final_path.clone());
                            }
                            if final_path.is_file() || final_path.is_dir() {
                                if final_path.is_file()
                                    && let Ok(mut guard) = view.watch_scanner.lock()
                                {
                                    guard.mark_processed(final_path.clone());
                                }
                                probed_output = Some(final_path.clone());
                            }
                            if view.settings.post_conversion.generate_metadata_sidecar {
                                let fmt = view.settings.post_conversion.sidecar_format;
                                let sidecar_body = render_metadata_sidecar(
                                    &source_path,
                                    &final_path,
                                    &preset.resolved_display_name(&options),
                                    source_meta.as_ref(),
                                    comment.as_deref(),
                                    fmt,
                                );
                                let _ = std::fs::write(
                                    sidecar_path_for(&final_path, fmt),
                                    sidecar_body,
                                );
                            }
                            (EncodeOutcome::Succeeded, Some(final_path), None)
                        }
                        Err(ConversionError::Cancelled) => {
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.status = ConversionStatus::Cancelled;
                                item.progress = 0.0;
                                item.eta_label = None;
                            }
                            (EncodeOutcome::Cancelled, None, None)
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.status = ConversionStatus::Failed;
                                item.error_message = Some(msg.clone());
                                item.eta_label = None;
                            }
                            (EncodeOutcome::Failed, None, Some(msg))
                        }
                    };
                    if view.settings.post_conversion.record_encode_history {
                        let (dev_id, host) = local_history_device_identity();
                        let output_size = final_out_opt
                            .as_ref()
                            .map(|p| {
                                if p.is_dir() {
                                    amc_media::measure_dir_bytes(p)
                                } else {
                                    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
                                }
                            })
                            .unwrap_or(0);
                        let package_metadata = match preset {
                            ExportPreset::Dcp => Some(format!(
                                "DCP {} {}fps {}Mbps ({})",
                                options.dcp_resolution.label(),
                                options.dcp_fps,
                                options.dcp_max_bitrate_mbps,
                                view.settings.package_metadata.dcp_content_kind
                            )),
                            ExportPreset::Imf => Some(format!(
                                "{} ({})",
                                options.imf_profile.label(),
                                view.settings.package_metadata.imf_content_kind
                            )),
                            ExportPreset::ImageSequence => Some(format!(
                                "Image Sequence ({})",
                                options.image_sequence_format.label()
                            )),
                            _ => None,
                        };
                        view.encode_history.complete_encode(
                            item_id,
                            EncodeHistoryEntry {
                                id: uuid::Uuid::new_v4(),
                                timestamp_utc: now_utc_secs(),
                                source_path: source_path.clone(),
                                output_path: final_out_opt,
                                preset_name: preset.resolved_display_name(&options),
                                outcome,
                                input_size_bytes: input_size,
                                output_size_bytes: output_size,
                                media_duration_secs: duration,
                                encode_duration_secs: elapsed_secs,
                                error_message: err_msg,
                                device_id: Some(dev_id),
                                machine_name: Some(host),
                                source_paths: Vec::new(),
                                is_merge: false,
                                package_metadata,
                                source_url: source_url.clone(),
                                session_id: Some(view.app_session_id),
                                source_facts: view
                                    .find_item(item_id)
                                    .and_then(|i| i.metadata.as_ref())
                                    .map(EncodeSourceFacts::from_metadata),
                                recipe: view.find_item(item_id).map(SavedQueueItem::from_queue_item),
                            },
                        );
                        if view.settings.history_retention_days > 0 {
                            view.encode_history.prune_by_retention_days(
                                view.settings.history_retention_days,
                                now_utc_secs(),
                            );
                        }
                        let _ = view.encode_history.save();
                        view.sync_history_view(cx);
                        view.sync_encode_history_if_enabled(cx);
                    }
                    if let Some(out_path) = probed_output {
                        {
                            let ledger_path = amc_media::CompletedOutputLedger::default_path();
                            let mut ledger = amc_media::CompletedOutputLedger::load_from(&ledger_path);
                            if ledger.mark_completed(&out_path) {
                                let _ = ledger.save_to(&ledger_path);
                            }
                        }
                        let (
                            item_auto_analytics,
                            item_auto_transcribe,
                            item_embed_sub,
                            item_auto_upload,
                            item_upload_source,
                        ) = view
                            .find_item(item_id)
                            .map(|i| {
                                (
                                    i.auto_analytics,
                                    i.auto_transcribe,
                                    i.embed_subtitles,
                                    i.auto_upload,
                                    i.upload_source_file,
                                )
                            })
                            .unwrap_or((false, false, false, false, false));

                        let eff_auto_analytics = item_auto_analytics || force_analytics;
                        let eff_auto_transcribe = item_auto_transcribe || force_transcribe;
                        let eff_embed_sub = item_embed_sub
                            || (force_transcribe && view.settings.post_conversion.embed_generated_subtitles);
                        let wants_upload = (item_auto_upload
                            || force_upload
                            || view.settings.rclone.auto_upload_converted)
                            && view.settings.rclone.is_ready()
                            && view.binaries.rclone.is_some();
                        let upload_target = if item_upload_source {
                            source_path.clone()
                        } else {
                            out_path.clone()
                        };
                        // Output uploads wait for transcription if subtitles will be embedded OR
                        // if subtitle sidecars will be uploaded alongside the output.
                        let defer_upload = wants_upload
                            && !item_upload_source
                            && view
                                .settings
                                .rclone
                                .output_upload_waits_for_subtitles(eff_auto_transcribe, eff_embed_sub);

                        if wants_upload && !defer_upload {
                            let up_path = upload_target.clone();
                            view.upload_view.update(cx, |uv, cx| {
                                uv.enqueue_upload(up_path, cx);
                            });
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.upload_status = FollowUpStatus::Done("Upload queued".into());
                            }
                        }
                        if eff_auto_analytics {
                            view.spawn_post_conversion_analytics(
                                item_id,
                                source_path.clone(),
                                out_path.clone(),
                                cx,
                            );
                        }
                        if eff_auto_transcribe {
                            view.spawn_post_conversion_transcription(
                                item_id,
                                out_path.clone(),
                                eff_embed_sub,
                                defer_upload,
                                upload_target,
                                cx,
                            );
                        }
                        view.spawn_probe_output(item_id, out_path, cx);
                    }
                    cx.notify();
                });
            }

            let _ = this.update(cx, |view, cx| {
                let done_count = view
                    .items
                    .iter()
                    .filter(|i| i.status == ConversionStatus::Done)
                    .count()
                    + view
                        .groups
                        .iter()
                        .filter(|g| g.effective_status() == ConversionStatus::Done)
                        .count();
                let failed_count = view
                    .items
                    .iter()
                    .filter(|i| i.status == ConversionStatus::Failed)
                    .count()
                    + view
                        .groups
                        .iter()
                        .filter(|g| g.effective_status() == ConversionStatus::Failed)
                        .count();
                let any_done = done_count > 0;
                let was_cancelled = cancel_flag.load(Ordering::Relaxed);
                view.is_converting = false;
                view.batch_started_at = None;
                view.cancel_flag = None;
                view.active_item_cancel_flag = None;
                view.conversion_power_guard = None;
                if any_done && view.settings.post_conversion.open_output_folder_on_complete {
                    let reveal = last_completed_output_dir
                        .as_deref()
                        .unwrap_or(&view.settings.output_dir);
                    Self::reveal_path_on_disk(reveal);
                }
                if !was_cancelled && (any_done || failed_count > 0) {
                    if view.settings.post_conversion.notify_on_complete {
                        let summary = if failed_count > 0 {
                            format!("{done_count} finished, {failed_count} failed.")
                        } else {
                            format!("{done_count} item(s) converted successfully.")
                        };
                        send_desktop_notification("Aagedal Media Converter", &summary);
                    }
                    if failed_count > 0 {
                        if view.settings.post_conversion.play_sound_on_error {
                            play_completion_sound(true);
                        }
                    } else if any_done && view.settings.post_conversion.play_sound_on_success {
                        play_completion_sound(false);
                    }
                }
                if any_done
                    && !was_cancelled
                    && view.settings.post_conversion.auto_clear_completed
                {
                    if view.active_followups > 0 {
                        view.pending_auto_clear_done = true;
                    } else {
                        view.perform_auto_clear_completed(cx);
                    }
                }
                if view.quit_on_complete && !was_cancelled {
                    if view.active_followups > 0 {
                        view.pending_quit_after_followups = true;
                    } else {
                        cx.quit();
                        return;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_conversion(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some((_, flag)) = &self.active_item_cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        for flag in &self.followup_cancel_flags {
            flag.store(true, Ordering::Relaxed);
        }
        self.pending_auto_clear_done = false;
        self.pending_quit_after_followups = false;
        QueueState::cancel_active_and_waiting(&mut self.items);
        for grp in &mut self.groups {
            if matches!(
                grp.status,
                ConversionStatus::Waiting | ConversionStatus::Converting
            ) {
                grp.status = ConversionStatus::Cancelled;
            }
            QueueState::cancel_active_and_waiting(&mut grp.items);
        }
        self.status_notice = Some("Conversion cancelled.".to_string());
        cx.notify();
    }

    fn reset_item_with_policy(item: &mut QueueItem, clear_edits: bool) {
        item.reset();
        if clear_edits {
            item.trim = TrimPlan::default();
            item.crop = None;
            item.audio_routing = None;
        }
    }

    fn reset_all_items_with_policy(&mut self, clear_edits: bool, cx: &mut Context<Self>) {
        for item in &mut self.items {
            if item.status != ConversionStatus::Converting {
                Self::reset_item_with_policy(item, clear_edits);
            }
        }
        for grp in &mut self.groups {
            if grp.effective_status() != ConversionStatus::Converting {
                grp.reset();
                if clear_edits {
                    for item in &mut grp.items {
                        Self::reset_item_with_policy(item, true);
                    }
                }
            }
        }
        if clear_edits
            && let Some(sel_id) = self.selected_item_id
            && let Some(item) = self.find_item(sel_id)
        {
            let trim = item.trim.clone();
            let crop = item.crop.clone();
            self.mpv_preview.update(cx, |pv, cx| {
                pv.sync_item_edits(sel_id, trim, crop, cx);
            });
        }
        cx.notify();
    }

    fn pick_output_folder_and_start_conversion(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.output_dir.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Output Folder and Start Conversion")
                        .set_directory(current)
                        .pick_folder()
                })
                .await;
            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.settings.output_dir = dir;
                    let _ = view.settings.save();
                    view.start_conversion(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn clear_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        self.items.clear();
        self.groups.clear();
        self.thumbnails.clear();
        self.selected_item_id = None;
        self.selected_item_ids.clear();
        self.selected_group_id = None;
        self.inline_comment_item_id = None;
        self.queue_search_query.clear();
        self.queue_search_input
            .update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
        self.clear_inspector_inputs(window, cx);
        self.persist_last_session();
        cx.notify();
    }

    #[allow(dead_code)]
    fn option_group(&self, label: &'static str, buttons: Vec<AnyElement>, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().text_xs().text_color(muted).mr_1().child(label))
            .children(buttons)
            .into_any_element()
    }

    #[allow(dead_code)]
    fn render_preset_options_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let opts = &self.settings.preset_options;
        let mut groups: Vec<AnyElement> = Vec::new();

        match self.selected_preset {
            ExportPreset::H264 | ExportPreset::H265 => {
                groups.push(self.option_group(
                    "Encoder:",
                    HardwareAccel::all()
                        .iter()
                        .copied()
                        .map(|hw| {
                            let active = opts.hardware_accel == hw;
                            let btn = Button::new(SharedString::from(format!("hw-{hw:?}")))
                                .xsmall()
                                .label(hw.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.hardware_accel = hw, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Container:",
                    CodecContainer::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.container == c;
                            let btn = Button::new(SharedString::from(format!("cont-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.container = c, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Quality:",
                    CodecQualityLevel::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let active = opts.quality == q;
                            let btn = Button::new(SharedString::from(format!("qual-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.quality = q, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Speed:",
                    EncodingSpeed::ALL
                        .iter()
                        .copied()
                        .map(|sp| {
                            let active = opts.speed == sp;
                            let btn = Button::new(SharedString::from(format!("spd-{sp:?}")))
                                .xsmall()
                                .label(sp.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.speed = sp, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Max Res:",
                    CodecResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let active = opts.resolution_limit == r;
                            let btn = Button::new(SharedString::from(format!("res-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.resolution_limit = r,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Audio:",
                    CodecAudioFormat::ALL
                        .iter()
                        .copied()
                        .map(|af| {
                            let active = opts.audio_format == af;
                            let btn = Button::new(SharedString::from(format!("aud-{af:?}")))
                                .xsmall()
                                .label(af.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.audio_format = af, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                if matches!(
                    opts.audio_format,
                    CodecAudioFormat::Aac | CodecAudioFormat::Opus
                ) {
                    groups.push(self.option_group(
                        "Audio Bitrate:",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|br| {
                                let active = opts.audio_bitrate == br;
                                let btn = Button::new(SharedString::from(format!("habr-{br:?}")))
                                    .xsmall()
                                    .label(br.label());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(
                                        |s| s.preset_options.audio_bitrate = br,
                                        cx,
                                    );
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                }
            }
            ExportPreset::Av2 => {
                groups.push(self.option_group(
                    "Container:",
                    Av2Container::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.av2.container == c;
                            let btn = Button::new(SharedString::from(format!("av2c-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.av2.container = c, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Rate Control:",
                    Av2RateControl::ALL
                        .iter()
                        .copied()
                        .map(|rc| {
                            let active = opts.av2.rate_control == rc;
                            let btn = Button::new(SharedString::from(format!("av2rc-{rc:?}")))
                                .xsmall()
                                .label(rc.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.av2.rate_control = rc, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                if opts.av2.rate_control == Av2RateControl::ConstantQuality {
                    groups.push(self.option_group(
                        "Quality (QP):",
                        [95u32, 115, 135, 155, 175]
                            .into_iter()
                            .map(|qp| {
                                let active = opts.av2.quality_qp == qp;
                                let btn = Button::new(SharedString::from(format!("av2qp-{qp}")))
                                    .xsmall()
                                    .label(format!("QP {qp}"));
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(
                                        |s| s.preset_options.av2.quality_qp = qp,
                                        cx,
                                    );
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                } else {
                    groups.push(self.option_group(
                        "Bitrate:",
                        [1500u32, 3000, 6000, 12000, 20000]
                            .into_iter()
                            .map(|kbps| {
                                let active = opts.av2.target_bitrate_kbps == kbps;
                                let lbl = if kbps >= 1000 && kbps % 1000 == 0 {
                                    format!("{} Mbps", kbps / 1000)
                                } else {
                                    format!("{:.1} Mbps", kbps as f32 / 1000.0)
                                };
                                let btn = Button::new(SharedString::from(format!("av2br-{kbps}")))
                                    .xsmall()
                                    .label(lbl);
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(
                                        |s| s.preset_options.av2.target_bitrate_kbps = kbps,
                                        cx,
                                    );
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                }
                groups.push(self.option_group(
                    "Audio:",
                    Av2AudioCodec::ALL
                        .iter()
                        .copied()
                        .map(|ac| {
                            let active = opts.av2.audio_codec == ac;
                            let btn = Button::new(SharedString::from(format!("av2ac-{ac:?}")))
                                .xsmall()
                                .label(ac.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.av2.audio_codec = ac,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                if opts.av2.audio_codec != Av2AudioCodec::None {
                    groups.push(self.option_group(
                        "Audio Bitrate:",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|ab| {
                                let active = opts.av2.audio_bitrate == ab;
                                let btn = Button::new(SharedString::from(format!("av2ab-{ab:?}")))
                                    .xsmall()
                                    .label(ab.label());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(
                                        |s| s.preset_options.av2.audio_bitrate = ab,
                                        cx,
                                    );
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                }
                groups.push(self.option_group(
                    "Max Res:",
                    CodecResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|rl| {
                            let active = opts.av2.resolution_limit == rl;
                            let btn = Button::new(SharedString::from(format!("av2rl-{rl:?}")))
                                .xsmall()
                                .label(rl.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.av2.resolution_limit = rl,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Bit Depth:",
                    Av2BitDepth::ALL
                        .iter()
                        .copied()
                        .map(|bd| {
                            let active = opts.av2.bit_depth == bd;
                            let btn = Button::new(SharedString::from(format!("av2bd-{bd:?}")))
                                .xsmall()
                                .label(bd.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.av2.bit_depth = bd, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Speed:",
                    [4u32, 6, 8, 9]
                        .into_iter()
                        .map(|sp| {
                            let active = opts.av2.speed == sp;
                            let btn = Button::new(SharedString::from(format!("av2sp-{sp}")))
                                .xsmall()
                                .label(format!("cpu-{sp}"));
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.av2.speed = sp, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Chunks:",
                    [(0u32, "Auto"), (1, "Single"), (2, "2x"), (4, "4x")]
                        .into_iter()
                        .map(|(ch, lbl)| {
                            let active = opts.av2.parallel_chunks == ch;
                            let btn = Button::new(SharedString::from(format!("av2ch-{ch}")))
                                .xsmall()
                                .label(lbl);
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.av2.parallel_chunks = ch,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Tiles / Threads:",
                    [
                        (0u32, 0u32, "Tiles:Auto"),
                        (1, 0, "2×1"),
                        (1, 1, "2×2"),
                        (2, 1, "4×2"),
                    ]
                    .into_iter()
                    .map(|(tc, tr, lbl)| {
                        let active = opts.av2.tile_columns == tc && opts.av2.tile_rows == tr;
                        let btn = Button::new(SharedString::from(format!("av2t-{tc}-{tr}")))
                            .xsmall()
                            .label(lbl);
                        let btn = if active { btn.primary() } else { btn.ghost() };
                        btn.on_click(cx.listener(move |this, _, _, cx| {
                            this.update_options(
                                |s| {
                                    s.preset_options.av2.tile_columns = tc;
                                    s.preset_options.av2.tile_rows = tr;
                                },
                                cx,
                            );
                        }))
                        .into_any_element()
                    })
                    .chain([0u32, 4, 8].into_iter().map(|th| {
                        let active = opts.av2.threads == th;
                        let lbl = if th == 0 {
                            "Thr:Auto".to_string()
                        } else {
                            format!("{th}T")
                        };
                        let btn = Button::new(SharedString::from(format!("av2th-{th}")))
                            .xsmall()
                            .label(lbl);
                        let btn = if active { btn.primary() } else { btn.ghost() };
                        btn.on_click(cx.listener(move |this, _, _, cx| {
                            this.update_options(|s| s.preset_options.av2.threads = th, cx);
                        }))
                        .into_any_element()
                    }))
                    .collect(),
                    cx,
                ));
            }
            ExportPreset::Av1 => {
                groups.push(self.option_group(
                    "Container:",
                    CodecContainer::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.container == c;
                            let btn = Button::new(SharedString::from(format!("avc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.container = c, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Quality:",
                    CodecQualityLevel::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let active = opts.quality == q;
                            let btn = Button::new(SharedString::from(format!("avq-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.quality = q, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Speed:",
                    EncodingSpeed::ALL
                        .iter()
                        .copied()
                        .map(|sp| {
                            let active = opts.speed == sp;
                            let btn = Button::new(SharedString::from(format!("avsp-{sp:?}")))
                                .xsmall()
                                .label(sp.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.speed = sp, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Max Res:",
                    CodecResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let active = opts.resolution_limit == r;
                            let btn = Button::new(SharedString::from(format!("avr-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.resolution_limit = r,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Audio:",
                    CodecAudioFormat::ALL
                        .iter()
                        .copied()
                        .map(|af| {
                            let active = opts.audio_format == af;
                            let btn = Button::new(SharedString::from(format!("avau-{af:?}")))
                                .xsmall()
                                .label(af.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.audio_format = af,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Audio Bitrate:",
                    AudioBitrate::ALL
                        .iter()
                        .copied()
                        .map(|br| {
                            let active = opts.audio_bitrate == br;
                            let btn = Button::new(SharedString::from(format!("avbr-{br:?}")))
                                .xsmall()
                                .label(br.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.audio_bitrate = br, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::Vp9 => {
                groups.push(self.option_group(
                    "Container:",
                    Vp9Container::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.vp9_container == c;
                            let btn = Button::new(SharedString::from(format!("vp9c-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.vp9_container = c, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Depth:",
                    Vp9BitDepth::ALL
                        .iter()
                        .copied()
                        .map(|d| {
                            let active = opts.vp9_bit_depth == d;
                            let btn = Button::new(SharedString::from(format!("vp9d-{d:?}")))
                                .xsmall()
                                .label(d.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.vp9_bit_depth = d, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Speed:",
                    Vp9Speed::ALL
                        .iter()
                        .copied()
                        .map(|sp| {
                            let active = opts.vp9_speed == sp;
                            let btn = Button::new(SharedString::from(format!("vp9s-{sp:?}")))
                                .xsmall()
                                .label(sp.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.vp9_speed = sp, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Quality:",
                    CodecQualityLevel::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let active = opts.quality == q;
                            let btn = Button::new(SharedString::from(format!("vp9q-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.quality = q, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Max Res:",
                    CodecResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let active = opts.resolution_limit == r;
                            let btn = Button::new(SharedString::from(format!("vp9r-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.resolution_limit = r,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Audio Bitrate:",
                    AudioBitrate::ALL
                        .iter()
                        .copied()
                        .map(|br| {
                            let active = opts.audio_bitrate == br;
                            let btn = Button::new(SharedString::from(format!("vp9br-{br:?}")))
                                .xsmall()
                                .label(br.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.audio_bitrate = br, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::CineForm => {
                groups.push(self.option_group(
                    "CineForm Profile:",
                    CineFormProfile::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let active = opts.cineform_profile == p;
                            let btn = Button::new(SharedString::from(format!("cfp-{p:?}")))
                                .xsmall()
                                .label(p.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.cineform_profile = p, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Quality:",
                    CineFormQuality::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let active = opts.cineform_quality == q;
                            let btn = Button::new(SharedString::from(format!("cfq-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.cineform_quality = q, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::ProRes => {
                groups.push(self.option_group(
                    "ProRes Profile:",
                    ProResProfile::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let active = opts.prores_profile == p;
                            let btn = Button::new(SharedString::from(format!("pr-{p:?}")))
                                .xsmall()
                                .label(p.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.prores_profile = p, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::DnxHr => {
                groups.push(self.option_group(
                    "DNxHR Profile:",
                    DnxHrProfile::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let active = opts.dnxhr_profile == p;
                            let btn = Button::new(SharedString::from(format!("dnx-{p:?}")))
                                .xsmall()
                                .label(p.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.dnxhr_profile = p, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Container:",
                    DnxHrContainer::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.dnxhr_container == c;
                            let btn = Button::new(SharedString::from(format!("dnxc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.dnxhr_container = c, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                if opts.dnxhr_container == DnxHrContainer::Mxf {
                    groups.push(self.option_group(
                        "MXF Wrapper:",
                        MxfWrapperMode::ALL
                            .iter()
                            .copied()
                            .map(|w| {
                                let active = opts.mxf_wrapper == w;
                                let btn = Button::new(SharedString::from(format!("dmxf-{w:?}")))
                                    .xsmall()
                                    .label(w.label());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(|s| s.preset_options.mxf_wrapper = w, cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                }
            }
            ExportPreset::TvHevc | ExportPreset::TvAvcIntra => {
                groups.push(self.option_group(
                    "TV Res:",
                    TvResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let active = opts.tv_resolution == r;
                            let btn = Button::new(SharedString::from(format!("tvr-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.tv_resolution = r, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Frame Rate:",
                    TvFramerateMode::ALL
                        .iter()
                        .copied()
                        .map(|f| {
                            let active = opts.tv_framerate == f;
                            let btn = Button::new(SharedString::from(format!("tvf-{f:?}")))
                                .xsmall()
                                .label(f.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.tv_framerate = f, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                if self.selected_preset == ExportPreset::TvAvcIntra {
                    groups.push(self.option_group(
                        "MXF Wrapper:",
                        MxfWrapperMode::ALL
                            .iter()
                            .copied()
                            .map(|w| {
                                let active = opts.mxf_wrapper == w;
                                let btn = Button::new(SharedString::from(format!("tmxf-{w:?}")))
                                    .xsmall()
                                    .label(w.label());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(|s| s.preset_options.mxf_wrapper = w, cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                }
            }
            ExportPreset::XdcamHd422 => {
                groups.push(self.option_group(
                    "Format:",
                    XdcamFormat::ALL
                        .iter()
                        .copied()
                        .map(|f| {
                            let active = opts.xdcam_format == f;
                            let btn = Button::new(SharedString::from(format!("xdf-{f:?}")))
                                .xsmall()
                                .label(f.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.xdcam_format = f, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Audio Tracks:",
                    XdcamAudioChannels::ALL
                        .iter()
                        .copied()
                        .map(|ch| {
                            let active = opts.xdcam_audio_channels == ch;
                            let btn = Button::new(SharedString::from(format!("xda-{ch:?}")))
                                .xsmall()
                                .label(ch.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.xdcam_audio_channels = ch,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "MXF Wrapper (bmxtools):",
                    MxfWrapperMode::ALL
                        .iter()
                        .copied()
                        .map(|w| {
                            let active = opts.mxf_wrapper == w;
                            let btn = Button::new(SharedString::from(format!("xmxf-{w:?}")))
                                .xsmall()
                                .label(w.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.mxf_wrapper = w, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::Proxy => {
                groups.push(self.option_group(
                    "Proxy Codec:",
                    ProxyCodec::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.proxy_codec == c;
                            let btn = Button::new(SharedString::from(format!("pxc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.proxy_codec = c, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Proxy Res:",
                    ProxyResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let active = opts.proxy_resolution == r;
                            let btn = Button::new(SharedString::from(format!("pxr-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.proxy_resolution = r, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::StreamCopy => {
                groups.push(self.option_group(
                    "Container:",
                    StreamCopyContainer::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.stream_copy_container == c;
                            let btn = Button::new(SharedString::from(format!("scc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.stream_copy_container = c,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::AudioOnly => {
                groups.push(self.option_group(
                    "Format:",
                    AudioOnlyFormat::ALL
                        .iter()
                        .copied()
                        .map(|f| {
                            let active = opts.audio_only_format == f;
                            let btn = Button::new(SharedString::from(format!("aof-{f:?}")))
                                .xsmall()
                                .label(f.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.audio_only_format = f, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Bitrate:",
                    AudioBitrate::ALL
                        .iter()
                        .copied()
                        .map(|b| {
                            let active = opts.audio_bitrate == b;
                            let btn = Button::new(SharedString::from(format!("abr-{b:?}")))
                                .xsmall()
                                .label(b.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.audio_bitrate = b, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::AnimatedStill => {
                groups.push(self.option_group(
                    "Format:",
                    AnimatedStillFormat::ALL
                        .iter()
                        .copied()
                        .map(|f| {
                            let active = opts.animated_still_format == f;
                            let btn = Button::new(SharedString::from(format!("asf-{f:?}")))
                                .xsmall()
                                .label(f.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.animated_still_format = f,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                let cur_fps = opts.animated_still.fps;
                groups.push(self.option_group(
                    "FPS:",
                    [8u32, 12, 15, 24, 30]
                        .into_iter()
                        .map(|fps| {
                            let active = cur_fps == fps;
                            let btn = Button::new(SharedString::from(format!("asfps-{fps}")))
                                .xsmall()
                                .label(format!("{fps} fps"));
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.animated_still.fps = fps,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                let cur_dim = opts.animated_still.max_dimension;
                groups.push(self.option_group(
                    "Max Width:",
                    [(0u32, "Source"), (480, "480px"), (720, "720px"), (1080, "1080px")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (dim, lbl))| {
                            let active = cur_dim == dim;
                            let btn = Button::new(("asdim", i)).xsmall().label(lbl);
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.animated_still.max_dimension = dim,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                let cur_q = opts.animated_still.quality;
                let lossless = opts.animated_still.lossless;
                let loop_forever = opts.animated_still.loop_count == 0;
                groups.push(self.option_group(
                    "Quality / Loop:",
                    vec![
                        {
                            let btn = Button::new("as-lossless").xsmall().label(if lossless {
                                "Lossless: On"
                            } else {
                                "Lossless: Off"
                            });
                            let btn = if lossless { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(|this, _, _, cx| {
                                this.update_options(
                                    |s| {
                                        s.preset_options.animated_still.lossless =
                                            !s.preset_options.animated_still.lossless
                                    },
                                    cx,
                                );
                            }))
                            .into_any_element()
                        },
                        Button::new("as-q-cycle")
                            .ghost()
                            .xsmall()
                            .disabled(lossless)
                            .label(format!("Quality: {cur_q}"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.update_options(
                                    |s| {
                                        s.preset_options.animated_still.quality =
                                            match s.preset_options.animated_still.quality {
                                                0..=59 => 60,
                                                60..=74 => 75,
                                                75..=89 => 90,
                                                _ => 50,
                                            };
                                    },
                                    cx,
                                );
                            }))
                            .into_any_element(),
                        {
                            let btn = Button::new("as-loop").xsmall().label(if loop_forever {
                                "Loop: Forever"
                            } else {
                                "Loop: Once"
                            });
                            let btn = if loop_forever { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(|this, _, _, cx| {
                                this.update_options(
                                    |s| {
                                        s.preset_options.animated_still.loop_count =
                                            if s.preset_options.animated_still.loop_count == 0 {
                                                1
                                            } else {
                                                0
                                            };
                                    },
                                    cx,
                                );
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ));
            }
            ExportPreset::WaveformVideo => {
                groups.push(self.option_group(
                    "Style:",
                    WaveformStyle::ALL
                        .iter()
                        .copied()
                        .map(|st| {
                            let active = opts.waveform_style == st;
                            let btn = Button::new(SharedString::from(format!("wfst-{st:?}")))
                                .xsmall()
                                .label(st.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.waveform_style = st,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Color:",
                    WaveformColor::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let active = opts.waveform_color == c;
                            let btn = Button::new(SharedString::from(format!("wfc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.waveform_color = c,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                if opts.waveform_style.is_native() {
                    groups.push(self.option_group(
                        "Gradient:",
                        std::iter::once((None, "Solid"))
                            .chain(WaveformColor::ALL.iter().copied().map(|c| (Some(c), c.label())))
                            .map(|(opt_c, lbl)| {
                                let active = opts.waveform_gradient_color == opt_c;
                                let btn = Button::new(SharedString::from(format!("wfg-{lbl}")))
                                    .xsmall()
                                    .label(lbl);
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(
                                        |s| s.preset_options.waveform_gradient_color = opt_c,
                                        cx,
                                    );
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                    groups.push(self.option_group(
                        "Background:",
                        [(false, "Dark MP4"), (true, "Transparent ProRes 4444")]
                            .into_iter()
                            .map(|(tr, lbl)| {
                                let active = opts.waveform_transparent == tr;
                                let btn = Button::new(SharedString::from(format!("wftr-{tr}")))
                                    .xsmall()
                                    .label(lbl);
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_options(
                                        |s| s.preset_options.waveform_transparent = tr,
                                        cx,
                                    );
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ));
                }
                groups.push(self.option_group(
                    "Resolution:",
                    WaveformResolution::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let active = opts.waveform_resolution == r;
                            let btn = Button::new(SharedString::from(format!("wfr-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.waveform_resolution = r,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::ImageSequence => {
                groups.push(self.option_group(
                    "Frame Format:",
                    ImageSequenceFormat::ALL
                        .iter()
                        .copied()
                        .map(|fmt| {
                            let active = opts.image_sequence_format == fmt;
                            let btn = Button::new(SharedString::from(format!("imgseq-{fmt:?}")))
                                .xsmall()
                                .label(fmt.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.image_sequence_format = fmt,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::Dcp => {
                groups.push(self.option_group(
                    "DCP Container:",
                    DcpResolution::ALL
                        .iter()
                        .copied()
                        .map(|res| {
                            let active = opts.dcp_resolution == res;
                            let btn = Button::new(SharedString::from(format!("dcp-{res:?}")))
                                .xsmall()
                                .label(res.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.dcp_resolution = res, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "FPS:",
                    [24u32, 25, 30, 48]
                        .into_iter()
                        .map(|fps| {
                            let active = opts.dcp_fps == fps;
                            let btn = Button::new(SharedString::from(format!("dcpfps-{fps}")))
                                .xsmall()
                                .label(format!("{fps}"));
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.dcp_fps = fps, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
                groups.push(self.option_group(
                    "Max Bitrate:",
                    [100u32, 150, 200, 250]
                        .into_iter()
                        .map(|mbps| {
                            let active = opts.dcp_max_bitrate_mbps == mbps;
                            let btn = Button::new(SharedString::from(format!("dcpbr-{mbps}")))
                                .xsmall()
                                .label(format!("{mbps}M"));
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(
                                    |s| s.preset_options.dcp_max_bitrate_mbps = mbps,
                                    cx,
                                );
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            ExportPreset::Imf => {
                groups.push(self.option_group(
                    "IMF Profile:",
                    ImfProfile::ALL
                        .iter()
                        .copied()
                        .map(|prof| {
                            let active = opts.imf_profile == prof;
                            let btn = Button::new(SharedString::from(format!("imf-{prof:?}")))
                                .xsmall()
                                .label(prof.label());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_options(|s| s.preset_options.imf_profile = prof, cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ));
            }
            _ => {}
        }

        // Universal options: Loudness Normalization, Metadata & Overwrite
        let loud_target = opts.loudness.target;
        let loud_two_pass = opts.loudness.two_pass;
        let mut loud_buttons: Vec<AnyElement> = LoudnessTarget::ALL
            .iter()
            .copied()
            .map(|t| {
                let active = loud_target == t;
                let btn = Button::new(SharedString::from(format!("loud-{t:?}")))
                    .xsmall()
                    .label(t.short_label());
                let btn = if active { btn.primary() } else { btn.ghost() };
                btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.update_options(
                        |s| {
                            let two_pass = s.preset_options.loudness.two_pass;
                            let mut cfg = if t == LoudnessTarget::Custom {
                                let mut c = s.preset_options.loudness.clone();
                                c.target = LoudnessTarget::Custom;
                                c
                            } else {
                                LoudnessConfig::for_target(t)
                            };
                            cfg.two_pass = two_pass;
                            s.preset_options.loudness = cfg;
                        },
                        cx,
                    );
                }))
                .into_any_element()
            })
            .collect();
        if opts.loudness.is_enabled() {
            let btn = Button::new("loud-2pass").xsmall().label("2-Pass");
            let btn = if loud_two_pass {
                btn.primary()
            } else {
                btn.ghost()
            };
            loud_buttons.push(
                btn.on_click(cx.listener(|this, _, _, cx| {
                    this.update_options(
                        |s| {
                            s.preset_options.loudness.two_pass =
                                !s.preset_options.loudness.two_pass;
                        },
                        cx,
                    );
                }))
                .into_any_element(),
            );
        }
        groups.push(self.option_group("Loudness:", loud_buttons, cx));

        let preserve = opts.preserve_metadata;
        let overwrite = self.settings.overwrite_existing;
        groups.push(self.option_group(
            "Metadata:",
            vec![
                {
                    let btn = Button::new("meta-keep").xsmall().label("Keep");
                    let btn = if preserve { btn.primary() } else { btn.ghost() };
                    btn.on_click(cx.listener(|this, _, _, cx| {
                        this.update_options(|s| s.preset_options.preserve_metadata = true, cx);
                    }))
                    .into_any_element()
                },
                {
                    let btn = Button::new("meta-strip").xsmall().label("Strip");
                    let btn = if !preserve { btn.primary() } else { btn.ghost() };
                    btn.on_click(cx.listener(|this, _, _, cx| {
                        this.update_options(|s| s.preset_options.preserve_metadata = false, cx);
                    }))
                    .into_any_element()
                },
            ],
            cx,
        ));
        groups.push(self.option_group(
            "Collisions:",
            vec![
                {
                    let btn = Button::new("ov-num").xsmall().label("Auto-Number");
                    let btn = if !overwrite { btn.primary() } else { btn.ghost() };
                    btn.on_click(cx.listener(|this, _, _, cx| {
                        this.update_options(|s| s.overwrite_existing = false, cx);
                    }))
                    .into_any_element()
                },
                {
                    let btn = Button::new("ov-yes").xsmall().label("Overwrite");
                    let btn = if overwrite { btn.primary() } else { btn.ghost() };
                    btn.on_click(cx.listener(|this, _, _, cx| {
                        this.update_options(|s| s.overwrite_existing = true, cx);
                    }))
                    .into_any_element()
                },
            ],
            cx,
        ));

        div()
            .w_full()
            .pt_2()
            .border_t(design::HAIRLINE)
            .border_color(design::ring::SUBTLE)
            .flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .children(groups)
            .into_any_element()
    }

    fn open_settings_tab(
        &mut self,
        tab: crate::settings_view::SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_preset_drawer = false;
        self.show_tools_menu = false;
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

    /// SwiftUI-faithful single-column floating preset dropdown menu (`SCR-20261210-qxjp`)
    /// with Quiet.md surface, 0.5px hairline ring, soft elevation shadow, and a quick
    /// sliders shortcut on each row to jump straight to that preset's settings.
    fn render_preset_selector_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;

        let builtin_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| {
                p.custom_slot_index().is_none()
                    && (self.settings.is_preset_visible(*p) || *p == self.selected_preset)
            })
            .collect();
        let custom_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| {
                p.custom_slot_index().is_some_and(|idx| {
                    (self.settings.is_preset_visible(*p)
                        && opts
                            .custom_slots
                            .get(idx)
                            .is_some_and(|slot| slot.active && !slot.ffmpeg_args.trim().is_empty()))
                        || *p == self.selected_preset
                })
            })
            .collect();

        let render_row = |preset: ExportPreset, cx: &mut Context<Self>| {
            let active = preset == self.selected_preset;
            let label = preset.resolved_display_name(opts);
            div()
                .id(SharedString::from(format!("preset-menu-{preset:?}")))
                .w_full()
                .pl_2p5()
                .pr_1p5()
                .py(px(4.0))
                .rounded(design::radius::SM)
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
                .gap_2()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_preset(preset, cx);
                    this.show_preset_drawer = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(active, |el| el.child(icon(AmcIcon::Check, 13.0, rgb(0xffffff)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { Hsla::from(rgb(0xffffff)) } else { fg })
                        .truncate()
                        .child(label),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("preset-menu-cfg-{preset:?}")))
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .rounded(design::radius::XS)
                        .hover(|s| {
                            s.bg(if active {
                                design::c_rgba(0xffffff26)
                            } else {
                                design::surface::PILL_NEUTRAL
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_settings_for_preset(preset, window, cx);
                        }))
                        .child(icon(
                            AmcIcon::Sliders,
                            12.0,
                            if active {
                                Hsla::from(rgb(0xdbeafe))
                            } else {
                                muted
                            },
                        )),
                )
        };

        div()
            .id("preset-menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_preset_drawer = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("preset-menu-scroll")
                    .absolute()
                    .top(px(50.0))
                    .right(px(52.0))
                    .w(px(274.0))
                    .max_h(px(580.0))
                    .overflow_y_scroll()
                    .p_1p5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::popover())
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(builtin_presets.into_iter().map(|p| render_row(p, cx)))
                    .when(!custom_presets.is_empty(), |el| {
                        el.child(div().my_1().child(design::divider_h()))
                            .children(custom_presets.into_iter().map(|p| render_row(p, cx)))
                    }),
            )
    }

    fn render_watch_folder_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let active = self.settings.watch_folder_enabled;
        let auto_conv = self.settings.watch_folder_auto_convert;
        let folder_display = self
            .settings
            .watch_folder_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "No watch folder selected".to_string());

        div()
            .w_full()
            .px_4()
            .py_3()
            .bg(design::surface::DRAWER)
            .border_b(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
            .shadow(design::shadow::drawer())
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child({
                        let tint = if active {
                            design::chip::GREEN
                        } else {
                            design::chip::NEUTRAL
                        };
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded(design::radius::PILL)
                            .bg(tint.bg)
                            .border(design::HAIRLINE)
                            .border_color(tint.border)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tint.fg)
                            .child(if active { "WATCHING" } else { "PAUSED" })
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono)
                            .text_color(fg)
                            .max_w(px(420.0))
                            .truncate()
                            .child(folder_display),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child({
                                let pending_items = self
                                    .watch_scanner
                                    .lock()
                                    .map(|g| g.pending_details())
                                    .unwrap_or_default();
                                if pending_items.is_empty() {
                                    format!("({} ingested)", self.watch_ingested_count)
                                } else {
                                    let preview = pending_items
                                        .iter()
                                        .take(2)
                                        .map(|p| {
                                            let name = p
                                                .path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("file");
                                            let state = if p.is_growing {
                                                "copying"
                                            } else {
                                                "settling"
                                            };
                                            format!("{name} ({}, {state})", format_bytes(p.size_bytes))
                                        })
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    format!(
                                        "({} ingested · {} waiting: {preview})",
                                        self.watch_ingested_count,
                                        pending_items.len()
                                    )
                                }
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("wf-choose")
                            .outline()
                            .xsmall()
                            .label("Choose Folder…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_watch_folder_dialog(cx);
                            })),
                    )
                    .child({
                        let btn = Button::new("wf-auto").xsmall().label(if auto_conv {
                            "Auto-Convert: On"
                        } else {
                            "Auto-Convert: Off"
                        });
                        let btn = if auto_conv {
                            btn.primary()
                        } else {
                            btn.ghost()
                        };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.update_options(
                                |s| s.watch_folder_auto_convert = !s.watch_folder_auto_convert,
                                cx,
                            );
                        }))
                    })
                    .child({
                        let btn = Button::new("wf-toggle").xsmall().label(if active {
                            "Stop Watching"
                        } else {
                            "Start Watching"
                        });
                        let btn = if active { btn.danger() } else { btn.primary() };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_watch_folder(cx);
                        }))
                    })
                    .child(
                        Button::new("wf-close")
                            .ghost()
                            .xsmall()
                            .label("Hide")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_watch_drawer = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_audio_routing_section(
        &self,
        item: &QueueItem,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let meta = item.metadata.as_ref()?;
        if meta.audio_streams.is_empty() {
            return None;
        }
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item_id = item.id;
        let routing = item
            .audio_routing
            .clone()
            .unwrap_or_else(|| AudioRoutingConfig::from_streams(&meta.audio_streams));
        let track_count = routing.tracks.len();
        let is_custom = routing.is_custom();
        let mute_all = routing.mute_all;
        let mixdown = routing.mixdown_to_stereo;

        let track_rows: Vec<AnyElement> = routing
            .tracks
            .iter()
            .enumerate()
            .map(|(pos, route)| {
                let stream = meta.audio_streams.get(route.source_audio_index);
                let label = stream
                    .map(|s| s.display_label(route.source_audio_index + 1))
                    .unwrap_or_else(|| format!("Track {}", route.source_audio_index + 1));
                let details = stream.map(|s| s.technical_details()).unwrap_or_default();
                let enabled = route.enabled && !mute_all;
                let downmix_label = route.downmix.label();

                div()
                    .w_full()
                    .px_2()
                    .py(px(5.0))
                    .rounded(design::radius::SM)
                    .bg(if enabled {
                        design::surface::CARD
                    } else {
                        design::surface::SUBSURFACE
                    })
                    .border(design::HAIRLINE)
                    .border_color(if enabled {
                        design::ring::DEFAULT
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
                            .items_center()
                            .gap_2()
                            .child({
                                let btn = Button::new(SharedString::from(format!(
                                    "ar-en-{item_id}-{pos}"
                                )))
                                .xsmall()
                                .label(if enabled { "On" } else { "Off" });
                                let btn = if enabled { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.mutate_audio_routing(
                                        item_id,
                                        |r| r.toggle_track(pos),
                                        cx,
                                    );
                                }))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if enabled { fg } else { muted })
                                            .truncate()
                                            .child(label),
                                    )
                                    .when(!details.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .truncate()
                                                .child(details),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "ar-dm-{item_id}-{pos}"
                                )))
                                .outline()
                                .xsmall()
                                .label(downmix_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mutate_audio_routing(
                                        item_id,
                                        |r| r.cycle_downmix(pos),
                                        cx,
                                    );
                                })),
                            )
                            .when(track_count > 1, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "ar-up-{item_id}-{pos}"
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .disabled(pos == 0)
                                    .label("↑")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| r.move_up(pos),
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "ar-dn-{item_id}-{pos}"
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .disabled(pos + 1 >= track_count)
                                    .label("↓")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| r.move_down(pos),
                                            cx,
                                        );
                                    })),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(format!("AUDIO ROUTING ({track_count})")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let btn = Button::new("ar-mute")
                                        .xsmall()
                                        .label(if mute_all { "Muted" } else { "Mute All" });
                                    let btn = if mute_all { btn.danger() } else { btn.ghost() };
                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| r.mute_all = !r.mute_all,
                                            cx,
                                        );
                                    }))
                                })
                                .when(track_count >= 2, |el| {
                                    let btn = Button::new("ar-mix")
                                        .xsmall()
                                        .label("Mix → Stereo");
                                    let btn = if mixdown { btn.primary() } else { btn.ghost() };
                                    el.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| {
                                                r.mixdown_to_stereo = !r.mixdown_to_stereo;
                                                if r.mixdown_to_stereo {
                                                    r.mute_all = false;
                                                }
                                            },
                                            cx,
                                        );
                                    })))
                                })
                                .when(is_custom, |el| {
                                    el.child(
                                        Button::new("ar-reset")
                                            .ghost()
                                            .xsmall()
                                            .label("Reset")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(item_id)
                                                    && let Some(m) = &it.metadata
                                                {
                                                    it.audio_routing = Some(
                                                        AudioRoutingConfig::from_streams(
                                                            &m.audio_streams,
                                                        ),
                                                    );
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                }),
                        ),
                )
                .children(track_rows)
                .into_any_element(),
        )
    }

    fn render_inspector_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono_font = cx.theme().mono_font_family.clone();

        let selected = self
            .selected_item_id
            .and_then(|id| self.find_item(id));

        let cmd_preview = selected.and_then(|item| {
            let item_preset = item.effective_preset(self.selected_preset);
            let out_dir = self
                .settings
                .resolved_output_dir_for(&item.source_path, item_preset);
            let eff_proc = self.settings.effective_filename_processing();
            let out = item.expected_output_path_with_processing(
                &out_dir,
                self.selected_preset,
                &self.settings.preset_options,
                self.settings.effective_filename_template(),
                &eff_proc,
                None,
                self.settings.overwrite_existing,
            );
            let date_ymd = amc_core::format_utc_timestamp(now_utc_secs())
                .chars()
                .take(10)
                .collect::<String>();
            let formatted_comment = self.settings.comment_settings.format_comment(
                item.comment.as_deref(),
                item.include_date_tag,
                &date_ymd,
            );
            let mut preview_meta = item.metadata_edits.clone();
            if let Some(ref c) = formatted_comment {
                preview_meta
                    .get_or_insert_with(MetadataEdits::default)
                    .comment = Some(c.clone());
            }
            let dims = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            FfmpegCommandBuilder::build_with_extras(
                &item.source_path,
                &out,
                item.effective_preset(self.selected_preset),
                &self.settings.preset_options,
                &item.trim,
                &CommandExtras {
                    crop: item.crop.as_ref(),
                    adjustments: item.adjustments.as_ref(),
                    audio_routing: item.audio_routing.as_ref(),
                    loudness: Some(item.effective_loudness(&self.settings.preset_options.loudness)),
                    loudness_measurement: None,
                    metadata_edits: preview_meta.as_ref(),
                    comment: formatted_comment.as_deref(),
                    subtitle: item.subtitle.as_ref(),
                    image_sequence: item.image_sequence.as_ref(),
                    keep_subtitles: self.settings.keep_subtitles,
                    source_attachment_count: item
                        .metadata
                        .as_ref()
                        .map(|m| m.ffmpeg_attachment_stream_count())
                        .filter(|&n| n > 0),
                    source_fps: item
                        .metadata
                        .as_ref()
                        .and_then(|m| m.primary_video())
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| f.as_f64()),
                    stream_copy_end_cut: None,
                    source_subtitle_codecs: item
                        .metadata
                        .as_ref()
                        .map(|m| {
                            m.subtitle_streams
                                .iter()
                                .filter_map(|s| s.codec.clone())
                                .collect()
                        })
                        .unwrap_or_default(),
                    source_metadata: item.metadata.as_ref(),
                },
                dims,
                item.metadata.as_ref().and_then(|m| m.duration),
            )
            .ok()
            .map(|c| c.to_shell_string("ffmpeg"))
        });

        let audio_routing_ui = selected.and_then(|item| self.render_audio_routing_section(item, cx));

        let quick_overrides: &[ExportPreset] = &[
            ExportPreset::H264,
            ExportPreset::H265,
            ExportPreset::Av1,
            ExportPreset::ProRes,
            ExportPreset::DnxHr,
            ExportPreset::StreamCopy,
            ExportPreset::AudioOnly,
            ExportPreset::VideoLoop,
        ];
        let visible_overrides: &[ExportPreset] = if self.show_all_item_overrides {
            ExportPreset::ALL
        } else {
            quick_overrides
        };

        div()
            .id("inspector-scroll-pane")
            .w_full()
            .h_full()
            .bg(design::surface::POPOVER)
            .p_4()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child("CLIP OVERRIDES & INSPECTOR"),
            )
            .child(if let Some(item) = selected {
                let item_id = item.id;
                let current_override = item.preset_override;
                let mut rows: Vec<(&'static str, String)> = vec![("File", item.file_name())];
                if let Some(meta) = &item.metadata {
                    if let Some(fmt) = &meta.format_long_name {
                        rows.push(("Container", fmt.clone()));
                    }
                    if let Some(dur) = meta.duration {
                        rows.push(("Duration", format_duration(dur)));
                    }
                    if let Some(size) = meta.size_bytes {
                        rows.push(("Size", format_bytes(size)));
                    }
                    if let Some(v) = meta.primary_video() {
                        if let Some((w, h)) = v.oriented_dimensions() {
                            rows.push(("Resolution", format!("{w}×{h}")));
                        }
                        if let Some(codec) = &v.codec {
                            let prof = v
                                .profile
                                .as_deref()
                                .map(|p| format!(" ({p})"))
                                .unwrap_or_default();
                            rows.push(("Video", format!("{codec}{prof}")));
                        }
                        if let Some(pf) = &v.pixel_format {
                            rows.push(("Pixel Format", pf.clone()));
                        }
                        if let Some(fr) = &v.frame_rate {
                            rows.push(("Frame Rate", fr.display()));
                        }
                        if let Some(dr) = v.dynamic_range_label() {
                            rows.push(("Dynamic Range", dr.to_string()));
                        }
                    }
                    if let Some(a) = meta.audio_summary() {
                        rows.push(("Audio", a));
                    }
                    if let Some(tc) = &meta.timecode {
                        rows.push(("Timecode", tc.clone()));
                    }
                }

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    // Custom output filename input
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Output Filename (stem)"),
                            )
                            .child(Input::new(&self.output_name_input).xsmall()),
                    )
                    // Per-item preset override strip
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Per-Item Preset Override"),
                                    )
                                    .child(
                                        Button::new("ovr-toggle-all")
                                            .ghost()
                                            .xsmall()
                                            .label(if self.show_all_item_overrides {
                                                "Compact ▴"
                                            } else {
                                                "All Presets (26) ▾"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_all_item_overrides =
                                                    !this.show_all_item_overrides;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child({
                                        let active = current_override.is_none();
                                        let btn = Button::new("ovr-global")
                                            .xsmall()
                                            .label("Global");
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.preset_override = None;
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .children(visible_overrides.iter().copied().map(|p| {
                                        let active = current_override == Some(p);
                                        let label = p
                                            .resolved_display_name(&self.settings.preset_options);
                                        let btn =
                                            Button::new(SharedString::from(format!("ovr-{p:?}")))
                                                .xsmall()
                                                .label(label);
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.preset_override = Some(p);
                                                cx.notify();
                                            }
                                        }))
                                    })),
                            ),
                    )
                    // Image Sequence Frame Rate selector (when imported as numbered sequence)
                    .when_some(item.image_sequence.clone(), |el, seq| {
                        let cur_fps = seq.fps;
                        el.child(design::divider_h())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!(
                                                "Image Sequence FPS ({} frames, start #{})",
                                                seq.frame_count, seq.start_number
                                            )),
                                    )
                                    .child(
                                        div().flex().flex_wrap().gap_1().children(
                                            [12u32, 24, 25, 30, 50, 60].into_iter().map(|fps| {
                                                let active = cur_fps == fps;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "seqfps-{fps}"
                                                )))
                                                .xsmall()
                                                .label(format!("{fps} fps"));
                                                let btn =
                                                    if active { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(it) = this.find_item_mut(item_id)
                                                        && let Some(s) = it.image_sequence.as_mut()
                                                    {
                                                        s.fps = fps;
                                                        cx.notify();
                                                    }
                                                }))
                                            }),
                                        ),
                                    ),
                            )
                    })
                    .when_some(audio_routing_ui, |el, section| {
                        el.child(design::divider_h())
                            .child(section)
                    })
                    // Per-item Loudness Override + Analytics shortcut
                    .child(design::divider_h())
                    .child({
                        let current_loud = item.loudness_override.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Per-Item Loudness Normalization"),
                                    )
                                    .child(
                                        Button::new("insp-open-analytics")
                                            .ghost()
                                            .xsmall()
                                            .label("Analyze LUFS / Silence →")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_analytics_for_item(Some(item_id), cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child({
                                        let active = current_loud.is_none();
                                        let btn = Button::new("lovr-global")
                                            .xsmall()
                                            .label("Global");
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.loudness_override = None;
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .children(
                                        [
                                            LoudnessTarget::Off,
                                            LoudnessTarget::EbuR128,
                                            LoudnessTarget::AtscA85,
                                            LoudnessTarget::Streaming,
                                            LoudnessTarget::Podcast,
                                        ]
                                        .into_iter()
                                        .map(|t| {
                                            let active = current_loud
                                                .as_ref()
                                                .is_some_and(|c| c.target == t);
                                            let btn = Button::new(SharedString::from(format!(
                                                "lovr-{t:?}"
                                            )))
                                            .xsmall()
                                            .label(t.short_label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(item_id) {
                                                    let two_pass = it
                                                        .loudness_override
                                                        .as_ref()
                                                        .map(|c| c.two_pass)
                                                        .unwrap_or(true);
                                                    let mut cfg = LoudnessConfig::for_target(t);
                                                    cfg.two_pass = two_pass;
                                                    it.loudness_override = Some(cfg);
                                                    cx.notify();
                                                }
                                            }))
                                        }),
                                    )
                                    .when(
                                        current_loud.as_ref().is_some_and(|c| c.is_enabled()),
                                        |el| {
                                            let tp = current_loud
                                                .as_ref()
                                                .is_some_and(|c| c.two_pass);
                                            let btn = Button::new("lovr-2pass")
                                                .xsmall()
                                                .label("2-Pass");
                                            let btn =
                                                if tp { btn.primary() } else { btn.ghost() };
                                            el.child(btn.on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    if let Some(it) = this.find_item_mut(item_id)
                                                        && let Some(c) =
                                                            it.loudness_override.as_mut()
                                                    {
                                                        c.two_pass = !c.two_pass;
                                                        cx.notify();
                                                    }
                                                },
                                            )))
                                        },
                                    ),
                            )
                    })
                    // Subtitles attachment & mode
                    .child(design::divider_h())
                    .child({
                        let current_sub = item.subtitle.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Subtitles (.srt / .vtt / .ass)"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new("insp-attach-sub")
                                                    .outline()
                                                    .xsmall()
                                                    .label(if current_sub.is_some() {
                                                        "Change…"
                                                    } else {
                                                        "+ Attach…"
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.pick_subtitle_for_item(item_id, cx);
                                                    })),
                                            )
                                            .when(current_sub.is_some(), |el| {
                                                el.child(
                                                    Button::new("insp-clear-sub")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("×")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(it) = this.find_item_mut(item_id) {
                                                                    it.subtitle = None;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            // Embedded text subtitle tracks (when present in source container)
                            .when_some(
                                item.metadata
                                    .as_ref()
                                    .filter(|m| !m.subtitle_streams.is_empty()),
                                |el, meta| {
                                    let active_embedded =
                                        current_sub.as_ref().and_then(|s| s.embedded_stream_index);
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Embedded:"),
                                            )
                                            .children(meta.subtitle_streams.iter().enumerate().map(
                                                |(si, st)| {
                                                    let codec =
                                                        st.codec.as_deref().unwrap_or("sub");
                                                    let is_bmp = is_bitmap_subtitle_codec(codec);
                                                    let lang = st
                                                        .language
                                                        .clone()
                                                        .unwrap_or_else(|| "und".into());
                                                    let is_sel = active_embedded == Some(si);
                                                    let lbl = if is_bmp {
                                                        format!("#{} {} (OCR)", si + 1, lang)
                                                    } else {
                                                        format!("#{} {} ({})", si + 1, lang, codec)
                                                    };
                                                    let btn = Button::new(SharedString::from(
                                                        format!("emb-sub-{si}"),
                                                    ))
                                                    .xsmall()
                                                    .disabled(is_bmp)
                                                    .label(lbl);
                                                    let btn = if is_sel {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(it) =
                                                                this.find_item_mut(item_id)
                                                            {
                                                                it.subtitle = Some(
                                                                    SubtitleAttachment::from_embedded_stream(
                                                                        si,
                                                                        Some(lang.as_str()),
                                                                    ),
                                                                );
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                },
                            )
                            .when_some(current_sub, |el, sub| {
                                let sub_lang = sub.language.clone();
                                let sub_mode = sub.mode;
                                let sub_font_size = sub.burn_style.font_size;
                                let sub_margin_v = sub.burn_style.margin_v;
                                let sub_bg_box = sub.burn_style.background_box;
                                let sub_pos = sub.burn_style.position;
                                let sub_is_embedded = sub.is_embedded();
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .truncate()
                                                .child(sub.file_name()),
                                        )
                                        .when(!sub_is_embedded, |row| {
                                            row.child(
                                                div().flex().items_center().gap_1().children(
                                                    SubtitleMode::ALL.iter().copied().map(|m| {
                                                        let active = sub_mode == m;
                                                        let btn = Button::new(SharedString::from(
                                                            format!("subm-{m:?}"),
                                                        ))
                                                        .xsmall()
                                                        .label(m.short_label());
                                                        let btn = if active {
                                                            btn.primary()
                                                        } else {
                                                            btn.ghost()
                                                        };
                                                        btn.on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(it) =
                                                                    this.find_item_mut(item_id)
                                                                    && let Some(s) =
                                                                        it.subtitle.as_mut()
                                                                {
                                                                    s.mode = m;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                    }),
                                                ),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(div().text_xs().text_color(muted).child("Lang:"))
                                        .children(
                                            ["eng", "nor", "deu", "fra", "spa", "jpn"]
                                                .into_iter()
                                                .map(|code| {
                                                    let active = sub_lang == code;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("subl-{code}"),
                                                    ))
                                                    .xsmall()
                                                    .label(code);
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(it) = this.find_item_mut(item_id)
                                                                && let Some(s) =
                                                                    it.subtitle.as_mut()
                                                            {
                                                                s.language = code.to_string();
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                }),
                                        ),
                                )
                                .when(sub_mode == SubtitleMode::BurnIn, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Font Size:"),
                                            )
                                            .child(
                                                Button::new("subfs-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("−")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(it) =
                                                            this.find_item_mut(item_id)
                                                            && let Some(s) = it.subtitle.as_mut()
                                                        {
                                                            s.burn_style.font_size = s
                                                                .burn_style
                                                                .font_size
                                                                .saturating_sub(2)
                                                                .max(10);
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(fg)
                                                    .px_1()
                                                    .child(format!("{sub_font_size}px")),
                                            )
                                            .child(
                                                Button::new("subfs-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("+")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(it) =
                                                            this.find_item_mut(item_id)
                                                            && let Some(s) = it.subtitle.as_mut()
                                                        {
                                                            s.burn_style.font_size =
                                                                (s.burn_style.font_size + 2)
                                                                    .min(60);
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child({
                                                let btn = Button::new("sub-bgbox")
                                                    .xsmall()
                                                    .label("Bg Box");
                                                let btn = if sub_bg_box {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(it) = this.find_item_mut(item_id)
                                                        && let Some(s) = it.subtitle.as_mut()
                                                    {
                                                        s.burn_style.background_box =
                                                            !s.burn_style.background_box;
                                                        cx.notify();
                                                    }
                                                }))
                                            })
                                            .children(SubtitleBurnPosition::ALL.iter().copied().map(
                                                |pos| {
                                                    let active = sub_pos == pos;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("subpos-{pos:?}"),
                                                    ))
                                                    .xsmall()
                                                    .label(pos.label());
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(it) =
                                                                this.find_item_mut(item_id)
                                                                && let Some(s) =
                                                                    it.subtitle.as_mut()
                                                            {
                                                                s.burn_style.position = pos;
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Margin:"),
                                            )
                                            .children([12u16, 28, 48, 72].into_iter().map(|mv| {
                                                let active = sub_margin_v == mv;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "submv-{mv}"
                                                )))
                                                .xsmall()
                                                .label(format!("{mv}px"));
                                                let btn = if active {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(it) = this.find_item_mut(item_id)
                                                        && let Some(s) = it.subtitle.as_mut()
                                                    {
                                                        s.burn_style.margin_v = mv;
                                                        cx.notify();
                                                    }
                                                }))
                                            })),
                                    )
                                })
                            })
                    })
                    // Media Adjustments (Rotate, Flip, Deinterlace, Speed, Fades, Audio Gain & Sync, Replacement Audio)
                    .child(design::divider_h())
                    .child({
                        let adj = item.adjustments.clone().unwrap_or_default();
                        let active = adj.is_active();
                        let eff_preset = item.effective_preset(self.selected_preset);
                        let preset_warning = adj.validate_for_preset(eff_preset).err();
                        let rep_audio_name = adj
                            .replacement_audio_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .map(str::to_string);
                        let rep_audio_mode = adj.replacement_audio_mode;
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when_some(preset_warning, |el, msg| {
                                el.child(
                                    div()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(design::radius::SM)
                                        .bg(design::banner::WARNING.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::banner::WARNING.border)
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!("⚠ {msg}")),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(muted)
                                            .child("Picture & Sound Adjustments"),
                                    )
                                    .when(active, |el| {
                                        el.child(
                                            Button::new("adj-reset")
                                                .xsmall()
                                                .ghost()
                                                .label("Reset")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| *a = MediaAdjustments::default(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                            // Rotation & Flip & Deinterlace
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .children(VideoRotation::ALL.iter().copied().enumerate().map(
                                        |(i, rot)| {
                                            let is_sel = adj.rotation == rot;
                                            let b = Button::new(("adj-rot", i))
                                                .xsmall()
                                                .label(rot.label());
                                            let b = if is_sel { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.rotation = rot,
                                                    cx,
                                                );
                                            }))
                                        },
                                    ))
                                    .child({
                                        let b = Button::new("adj-fliph").xsmall().label("Flip H");
                                        let b = if adj.flip_horizontal { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.flip_horizontal = !a.flip_horizontal,
                                                cx,
                                            );
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("adj-flipv").xsmall().label("Flip V");
                                        let b = if adj.flip_vertical { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.flip_vertical = !a.flip_vertical,
                                                cx,
                                            );
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("adj-deint").xsmall().label("Deinterlace");
                                        let b = if adj.deinterlace { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.deinterlace = !a.deinterlace,
                                                cx,
                                            );
                                        }))
                                    }),
                            )
                            // Speed multiplier (0.25x..4.0x with fine ±0.05x steppers + presets)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Speed:"))
                                    .child(
                                        Button::new("adj-spd-dec")
                                            .outline()
                                            .xsmall()
                                            .label("−")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.speed = (a.speed - 0.05).clamp(0.25, 4.0),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(if (adj.speed - 1.0).abs() > 0.01 {
                                                Hsla::from(rgb(0x93c5fd))
                                            } else {
                                                muted
                                            })
                                            .child(format!("{:.2}x", adj.speed)),
                                    )
                                    .child(
                                        Button::new("adj-spd-inc")
                                            .outline()
                                            .xsmall()
                                            .label("+")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.speed = (a.speed + 0.05).clamp(0.25, 4.0),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .children(
                                        [0.25f64, 0.5, 1.0, 1.5, 2.0, 4.0]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, spd)| {
                                                let is_sel = (adj.speed - spd).abs() < 0.01;
                                                let b = Button::new(("adj-spd", i))
                                                    .xsmall()
                                                    .label(format!("{spd}x"));
                                                let b = if is_sel { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.speed = spd,
                                                        cx,
                                                    );
                                                }))
                                            }),
                                    ),
                            )
                            // Fades (Video & Audio, fine ±0.25s steppers up to 10s)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Fades:"))
                                    .child(
                                        Button::new("adj-vfi-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_in = (a.video_fade_in - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.video_fade_in > 0.01;
                                        let b = Button::new("adj-vfi").xsmall().label(if on {
                                            format!("V-In {:.2}s", adj.video_fade_in)
                                        } else {
                                            "V-In Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.video_fade_in = if a.video_fade_in < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-vfi-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_in = (a.video_fade_in + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-vfo-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_out = (a.video_fade_out - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.video_fade_out > 0.01;
                                        let b = Button::new("adj-vfo").xsmall().label(if on {
                                            format!("V-Out {:.2}s", adj.video_fade_out)
                                        } else {
                                            "V-Out Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.video_fade_out = if a.video_fade_out < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-vfo-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_out = (a.video_fade_out + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-afi-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_in = (a.audio_fade_in - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.audio_fade_in > 0.01;
                                        let b = Button::new("adj-afi").xsmall().label(if on {
                                            format!("A-In {:.2}s", adj.audio_fade_in)
                                        } else {
                                            "A-In Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.audio_fade_in = if a.audio_fade_in < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-afi-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_in = (a.audio_fade_in + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-afo-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_out = (a.audio_fade_out - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.audio_fade_out > 0.01;
                                        let b = Button::new("adj-afo").xsmall().label(if on {
                                            format!("A-Out {:.2}s", adj.audio_fade_out)
                                        } else {
                                            "A-Out Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.audio_fade_out = if a.audio_fade_out < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-afo-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_out = (a.audio_fade_out + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    ),
                            )
                            // Audio Gain (-30..+24 dB) & Sync Offset (-5000..+5000 ms)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Gain:"))
                                    .child(
                                        Button::new("adj-gain-dec").outline().xsmall().label("−1").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_gain_db = (a.audio_gain_db - 1.0).clamp(-30.0, 24.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(if adj.audio_gain_db.abs() > 0.05 {
                                                Hsla::from(rgb(0x93c5fd))
                                            } else {
                                                muted
                                            })
                                            .child(format!("{:+.1} dB", adj.audio_gain_db)),
                                    )
                                    .child(
                                        Button::new("adj-gain-inc").outline().xsmall().label("+1").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_gain_db = (a.audio_gain_db + 1.0).clamp(-30.0, 24.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .children([-12.0f64, -6.0, 0.0, 6.0, 12.0].into_iter().enumerate().map(
                                        |(i, db)| {
                                            let is_sel = (adj.audio_gain_db - db).abs() < 0.1;
                                            let b = Button::new(("adj-gain", i))
                                                .xsmall()
                                                .label(if db == 0.0 {
                                                    "0".into()
                                                } else {
                                                    format!("{db:+.0}")
                                                });
                                            let b = if is_sel { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_gain_db = db,
                                                    cx,
                                                );
                                            }))
                                        },
                                    ))
                                    .child(div().text_xs().text_color(muted).child("Sync:"))
                                    .child(
                                        Button::new("adj-sync-dec100").outline().xsmall().label("−100").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms - 100).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-sync-dec10").outline().xsmall().label("−10").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms - 10).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(if adj.audio_offset_ms != 0 {
                                                Hsla::from(rgb(0x93c5fd))
                                            } else {
                                                muted
                                            })
                                            .child(format!("{:+}ms", adj.audio_offset_ms)),
                                    )
                                    .child(
                                        Button::new("adj-sync-inc10").outline().xsmall().label("+10").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms + 10).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-sync-inc100").outline().xsmall().label("+100").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms + 100).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .when(adj.audio_offset_ms != 0, |row| {
                                        row.child(
                                            Button::new("adj-sync-zero").ghost().xsmall().label("0ms").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.audio_offset_ms = 0,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                    }),
                            )
                            // External Replacement Audio (Replace or Mix with Original)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Ext Audio:"))
                                    .child(
                                        Button::new("adj-pick-ext-audio")
                                            .outline()
                                            .xsmall()
                                            .label(if rep_audio_name.is_some() {
                                                "Change…"
                                            } else {
                                                "+ Pick Audio…"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.pick_replacement_audio_for_item(item_id, cx);
                                            })),
                                    )
                                    .when_some(rep_audio_name, |el, fname| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .max_w(px(140.0))
                                                .truncate()
                                                .child(fname),
                                        )
                                        .children(ReplacementAudioMode::ALL.iter().copied().map(
                                            |mode| {
                                                let is_sel = rep_audio_mode == mode;
                                                let b = Button::new(SharedString::from(format!(
                                                    "adj-repmode-{mode:?}"
                                                )))
                                                .xsmall()
                                                .label(mode.short_label());
                                                let b = if is_sel { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.replacement_audio_mode = mode,
                                                        cx,
                                                    );
                                                }))
                                            },
                                        ))
                                        .child(
                                            Button::new("adj-clear-ext-audio")
                                                .ghost()
                                                .xsmall()
                                                .label("×")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.replacement_audio_path = None,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                    })
                    // Metadata Editor & Timecode Override
                    .child(design::divider_h())
                    .child({
                        let tc_val = item
                            .metadata_edits
                            .as_ref()
                            .and_then(|e| e.timecode_override.as_deref())
                            .unwrap_or("");
                        let tc_invalid = !tc_val.is_empty() && !validate_timecode(tc_val);
                        let has_edits = item.metadata_edits.is_some();
                        let strip_existing = item
                            .metadata_edits
                            .as_ref()
                            .is_some_and(|e| e.strip_existing_metadata);
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Metadata Tags & Timecode"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child({
                                                let b = Button::new("insp-strip-meta")
                                                    .xsmall()
                                                    .label("Strip Existing");
                                                let b = if strip_existing {
                                                    b.danger()
                                                } else {
                                                    b.ghost()
                                                };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_metadata_edits(
                                                        |e| {
                                                            e.strip_existing_metadata =
                                                                !e.strip_existing_metadata;
                                                        },
                                                        cx,
                                                    );
                                                }))
                                            })
                                            .when(has_edits, |el| {
                                                let is_isobmff = item
                                                    .source_path
                                                    .extension()
                                                    .and_then(|e| e.to_str())
                                                    .is_some_and(|e| {
                                                        matches!(
                                                            e.to_ascii_lowercase().as_str(),
                                                            "mp4" | "mov" | "m4v" | "m4a"
                                                        )
                                                    });
                                                el.when(is_isobmff, |b| {
                                                    b.child(
                                                        Button::new("insp-write-xmp")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Write XMP")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.apply_lossless_mp4_xmp_write(
                                                                        item_id, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    Button::new("insp-remux-meta")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Fast Remux")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.apply_fast_metadata_remux(
                                                                    item_id, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_title_input).xsmall()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_artist_input).xsmall()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_album_input).xsmall()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_copyright_input).xsmall()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_comment_input).xsmall()),
                                    )
                                    .when(self.settings.show_date_tag_button, |el| {
                                        let date_on = item.include_date_tag;
                                        let dt_item_id = item.id;
                                        let btn = Button::new("inspector-date-tag-btn")
                                            .xsmall()
                                            .label(if date_on { "Date ✓" } else { "Date" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(dt_item_id) {
                                                    it.include_date_tag = !it.include_date_tag;
                                                    cx.notify();
                                                }
                                            }));
                                        el.child(if date_on { btn.primary() } else { btn.outline() })
                                    })
                                    .child(
                                        div()
                                            .w(px(116.0))
                                            .child(Input::new(&self.meta_timecode_input).xsmall()),
                                    ),
                            )
                            .when(tc_invalid, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0xfca5a5))
                                        .child("Timecode format: HH:MM:SS:FF (e.g. 01:00:00:00)"),
                                )
                            })
                    })
                    .child(design::divider_h())
                    // Per-item Post-Conversion Follow-Ups (Analytics / Whisper SRT / Embed / Upload)
                    .child({
                        let auto_an = item.auto_analytics;
                        let auto_tr = item.auto_transcribe;
                        let embed_sub = item.embed_subtitles;
                        let auto_up = item.auto_upload;
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(muted)
                                    .child("Post-Conversion Follow-Ups"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child({
                                        let b = Button::new("insp-fu-analytics")
                                            .xsmall()
                                            .label(if auto_an {
                                                "Quality Analytics ✓"
                                            } else {
                                                "Quality Analytics"
                                            });
                                        let b = if auto_an { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.auto_analytics = !it.auto_analytics;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("insp-fu-transcribe")
                                            .xsmall()
                                            .label(if auto_tr {
                                                "Auto SRT ✓"
                                            } else {
                                                "Auto SRT"
                                            });
                                        let b = if auto_tr { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.auto_transcribe = !it.auto_transcribe;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .when(auto_tr, |el| {
                                        let b = Button::new("insp-fu-embed")
                                            .xsmall()
                                            .label(if embed_sub {
                                                "Embed SRT ✓"
                                            } else {
                                                "Embed SRT"
                                            });
                                        let b = if embed_sub { b.primary() } else { b.ghost() };
                                        el.child(b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.embed_subtitles = !it.embed_subtitles;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        })))
                                    })
                                    .child({
                                        let b = Button::new("insp-fu-upload")
                                            .xsmall()
                                            .label(if auto_up {
                                                "Auto Upload ✓"
                                            } else {
                                                "Auto Upload"
                                            });
                                        let b = if auto_up { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.auto_upload = !it.auto_upload;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                    })
                    .child(design::divider_h())
                    // Metadata rows
                    .child(div().flex().flex_col().gap_1().children(rows.into_iter().map(
                        |(k, v)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .child(div().text_color(muted).child(k))
                                .child(
                                    div()
                                        .text_color(fg)
                                        .max_w(px(250.0))
                                        .truncate()
                                        .child(v),
                                )
                        },
                    )))
                    // Generated FFmpeg command preview (copyable)
                    .when_some(cmd_preview, |el, cmd| {
                        let cmd_copy = cmd.clone();
                        el.child(
                            div()
                                .mt_1()
                                .p_2()
                                .rounded(design::radius::SM)
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
                                .shadow(design::shadow::well_inset())
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(muted)
                                                .child("FFmpeg Command"),
                                        )
                                        .child(
                                            Button::new("copy-ffmpeg-cmd")
                                                .ghost()
                                                .xsmall()
                                                .label("Copy Command")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(cmd_copy.clone()),
                                                    );
                                                    this.status_notice = Some(
                                                        "Copied FFmpeg command to clipboard."
                                                            .into(),
                                                    );
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono_font)
                                        .text_color(muted)
                                        .child(cmd),
                                ),
                        )
                    })
                    .into_any_element()
            } else if let Some(grp) = self
                .selected_group_id
                .and_then(|gid| self.groups.iter().find(|g| g.id == gid))
                .cloned()
            {
                let gid = grp.id;
                let compat = grp.merge_compatibility();
                let group_presets: Vec<Option<ExportPreset>> = std::iter::once(None)
                    .chain(
                        ExportPreset::ALL
                            .iter()
                            .copied()
                            .filter(|p| p.custom_slot_index().is_none())
                            .map(Some),
                    )
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Encoding Group · {} clip(s)", grp.items.len())),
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
                                    .child("Group Master Name:"),
                            )
                            .child(Input::new(&self.group_name_input).small()),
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
                                    .child("Group Preset Override:"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(group_presets.iter().copied().map(|opt_p| {
                                        let active = grp.preset == opt_p;
                                        let lbl = match opt_p {
                                            None => "Follow Global".to_string(),
                                            Some(p) => p.display_name().to_string(),
                                        };
                                        let btn = Button::new(SharedString::from(format!(
                                            "ginsp-p-{opt_p:?}"
                                        )))
                                        .xsmall()
                                        .label(lbl);
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(g) =
                                                this.groups.iter_mut().find(|g| g.id == gid)
                                            {
                                                g.preset = opt_p;
                                                cx.notify();
                                            }
                                        }))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .child({
                                let on = grp.concat_enabled;
                                let btn = Button::new("ginsp-concat").xsmall().label(if on {
                                    "☑ Merge into Single File"
                                } else {
                                    "☐ Merge into Single File"
                                });
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                        g.concat_enabled = !g.concat_enabled;
                                        cx.notify();
                                    }
                                }))
                            })
                            .child({
                                let on = grp.sequential_naming_enabled;
                                let btn = Button::new("ginsp-seq").xsmall().label(if on {
                                    "☑ Sequential Naming (#001)"
                                } else {
                                    "☐ Sequential Naming (#001)"
                                });
                                let btn = if on { btn.outline() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                        g.sequential_naming_enabled =
                                            !g.sequential_naming_enabled;
                                        g.normalize_sequential_naming();
                                        cx.notify();
                                    }
                                }))
                            })
                            .child({
                                let on = grp.upload_enabled;
                                let btn = Button::new("ginsp-upload").xsmall().label(if on {
                                    "☑ Auto-Upload (rclone)"
                                } else {
                                    "☐ Auto-Upload (rclone)"
                                });
                                let btn = if on { btn.outline() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                        g.upload_enabled = !g.upload_enabled;
                                        cx.notify();
                                    }
                                }))
                            }),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .text_xs()
                            .text_color(match &compat {
                                MergeCompatibility::Compatible => rgb(0x86efac),
                                MergeCompatibility::Incompatible { .. } => rgb(0xfcd34d),
                                MergeCompatibility::Unknown => rgb(0xd4d4d8),
                            })
                            .child(format!("Merge check: {}", compat.summary())),
                    )
                    .child(
                        Button::new("ginsp-open-timeline")
                            .primary()
                            .small()
                            .label("Open Group in Timeline Editor →")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_group_in_timeline(gid, window, cx);
                            })),
                    )
                    .into_any_element()
            } else {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Select any file or encoding group in the queue to customize its filename, preset override, trim/crop, or merge settings.")
                    .into_any_element()
            })
    }
    fn request_quit(&mut self, cx: &mut Context<Self>) {
        if self.is_converting && self.settings.confirm_quit_while_encoding {
            self.confirm_action = Some(ConfirmAction::QuitWhileEncoding);
            cx.notify();
        } else {
            cx.quit();
        }
    }

    fn handle_global_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cmd_mod = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let alt_mod = event.keystroke.modifiers.alt;
        let shift_mod = event.keystroke.modifiers.shift;

        if cmd_mod
            && !alt_mod
            && !shift_mod
            && event.keystroke.key.eq_ignore_ascii_case("q")
        {
            self.request_quit(cx);
            return;
        }

        if event.keystroke.key.as_str() == "escape" {
            if self.show_about_modal {
                self.show_about_modal = false;
                cx.notify();
            } else if self.context_menu.is_some() {
                self.context_menu = None;
                cx.notify();
            } else if self.confirm_action.is_some() {
                self.confirm_action = None;
                cx.notify();
            } else if self.inline_rename_item_id.is_some() || self.inline_rename_group_id.is_some() {
                self.inline_rename_item_id = None;
                self.inline_rename_group_id = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.show_url_overlay {
                self.show_url_overlay = false;
                self.url_overlay_error = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.preset_override_target.is_some() {
                self.preset_override_target = None;
                cx.notify();
            } else if self.show_watch_pending_popover {
                self.show_watch_pending_popover = false;
                cx.notify();
            } else if self.show_preset_quick_select {
                self.show_preset_quick_select = false;
                cx.notify();
            } else if self.show_tools_menu {
                self.show_tools_menu = false;
                cx.notify();
            } else if self.active_sheet.is_some() {
                match self.active_sheet {
                    Some(ActiveSheet::Preview(_)) => {
                        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                    }
                    Some(ActiveSheet::DcpMetadata(id)) => {
                        self.save_dcp_metadata_sheet(id, cx);
                    }
                    Some(ActiveSheet::ImfMetadata(id)) => {
                        self.save_imf_metadata_sheet(id, cx);
                    }
                    _ => {}
                }
                self.active_sheet = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.show_preset_drawer {
                self.show_preset_drawer = false;
                cx.notify();
            } else if self.show_watch_drawer {
                self.show_watch_drawer = false;
                cx.notify();
            } else if self.inline_comment_item_id.is_some() {
                self.inline_comment_item_id = None;
            self.inline_rename_item_id = None;
            self.inline_rename_group_id = None;
            self.context_menu = None;
            self.confirm_action = None;
            self.tc_sheet_error = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.active_page == ActivePage::Queue && !self.queue_search_query.is_empty() {
                self.queue_search_query.clear();
                self.queue_search_input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.active_page == ActivePage::Queue && self.selected_item_ids.len() > 1 {
                self.selected_item_ids.clear();
                if let Some(sel) = self.selected_item_id {
                    self.selected_item_ids.insert(sel);
                }
                cx.notify();
            } else if self.active_page == ActivePage::Metadata
                && !self.metadata_view.search_query.is_empty()
            {
                self.metadata_view.search_query.clear();
                self.metadata_search_input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                cx.notify();
            } else if self.active_page == ActivePage::Settings
                && self.settings_view.read(cx).is_recording_shortcut()
            {
                // Only exit shortcut recording mode; keep Settings open.
                self.settings_view
                    .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                cx.notify();
            } else if self.active_page != ActivePage::Queue {
                if self.active_page == ActivePage::Merge {
                    self.merge_view.update(cx, |mv, cx| mv.pause_playback(cx));
                } else if self.active_page == ActivePage::Settings {
                    self.settings_view
                        .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                }
                self.active_page = ActivePage::Queue;
                cx.notify();
            }
            return;
        }

        // Block global shortcuts while modal overlays are open (Swift 4.8 modal isolation),
        // and route keyboard navigation directly to active overlays.
        if self.show_about_modal || self.preset_override_target.is_some() {
            cx.stop_propagation();
            return;
        }

        // Sheet-scoped keyboard shortcuts for Audio Routing & Timecode sheets (Swift parity).
        if let Some(ActiveSheet::AudioRouting(item_id)) = self.active_sheet {
            let key = event.keystroke.key.as_str();
            if event.keystroke.modifiers.control
                && !alt_mod
                && !shift_mod
                && key.eq_ignore_ascii_case("m")
            {
                self.mutate_audio_routing(
                    item_id,
                    |r| r.mute_all = !r.mute_all,
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if cmd_mod && alt_mod && !shift_mod && key.eq_ignore_ascii_case("s") {
                let streams = self
                    .find_item(item_id)
                    .and_then(|i| i.metadata.as_ref())
                    .map(|m| m.audio_streams.clone())
                    .unwrap_or_default();
                self.mutate_audio_routing(
                    item_id,
                    |r| r.toggle_all_surround_downmix(&streams),
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if cmd_mod && alt_mod && !shift_mod && key.len() == 1
                && let Some(d) = key.chars().next().and_then(|c| c.to_digit(10))
                && (1..=9).contains(&d)
            {
                let out_idx = (d - 1) as usize;
                self.mutate_audio_routing(
                    item_id,
                    |r| {
                        let enabled_positions: Vec<usize> = r
                            .tracks
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| t.enabled)
                            .map(|(idx, _)| idx)
                            .collect();
                        if let Some(&raw_pos) = enabled_positions.get(out_idx)
                            && let Some(track) = r.tracks.get_mut(raw_pos)
                        {
                            track.downmix = if track.downmix == ChannelDownmix::Stereo {
                                ChannelDownmix::Original
                            } else {
                                ChannelDownmix::Stereo
                            };
                        }
                    },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if cmd_mod && !alt_mod && !shift_mod && key.len() == 1
                && let Some(d) = key.chars().next().and_then(|c| c.to_digit(10))
                && (1..=8).contains(&d)
            {
                let in_idx = (d - 1) as usize;
                self.mutate_audio_routing(
                    item_id,
                    |r| {
                        if let Some(pos) = r
                            .tracks
                            .iter()
                            .position(|t| t.source_audio_index == in_idx)
                        {
                            r.toggle_track(pos);
                        }
                    },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if !cmd_mod && !alt_mod && (key == "backspace" || key == "delete")
                && !self.audio_routing_selected_tracks.is_empty()
            {
                let selected: Vec<usize> = self.audio_routing_selected_tracks.drain().collect();
                self.mutate_audio_routing(
                    item_id,
                    |r| {
                        for pos in selected {
                            if let Some(t) = r.tracks.get_mut(pos) {
                                t.enabled = false;
                            }
                        }
                    },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
        }

        if let Some(ActiveSheet::Timecode(item_id)) = self.active_sheet {
            let key = event.keystroke.key.as_str();
            if cmd_mod && !alt_mod && !shift_mod && matches!(key, "1" | "2" | "3") {
                let target_mode = match key {
                    "1" => TimecodeMode::PreserveSource,
                    "2" => TimecodeMode::Manual,
                    _ => TimecodeMode::Disable,
                };
                self.tc_sheet_error = None;
                let default_tc = self.settings.default_manual_timecode.clone();
                let mut sync_val: Option<String> = None;
                if let Some(it) = self.find_item_mut(item_id) {
                    let edits = it.metadata_edits.get_or_insert_with(MetadataEdits::default);
                    edits.timecode_mode = target_mode;
                    if target_mode != TimecodeMode::Manual {
                        edits.timecode_override = None;
                    } else if edits.timecode_override.is_none() {
                        let initial = it
                            .metadata
                            .as_ref()
                            .and_then(|m| m.timecode.clone())
                            .unwrap_or_else(|| default_tc.clone());
                        edits.timecode_override = Some(initial.clone());
                        sync_val = Some(initial);
                    }
                }
                if let Some(val) = sync_val {
                    self.tc_sheet_input.update(cx, |inp, cx| {
                        inp.set_value(val, window, cx);
                    });
                }
                if target_mode == TimecodeMode::Manual {
                    self.tc_sheet_input.update(cx, |inp, cx| inp.focus(window, cx));
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
            // Instant digit typing while in Preserve/Disable switches to Manual Override & enters digit
            if !cmd_mod && !alt_mod && !shift_mod && key.len() == 1
                && key.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                let cur_mode = self
                    .find_item(item_id)
                    .and_then(|i| i.metadata_edits.as_ref())
                    .map(|e| e.effective_timecode_mode())
                    .unwrap_or(TimecodeMode::PreserveSource);
                if cur_mode != TimecodeMode::Manual {
                    let digit = key.to_string();
                    if let Some(it) = self.find_item_mut(item_id) {
                        let edits = it.metadata_edits.get_or_insert_with(MetadataEdits::default);
                        edits.timecode_mode = TimecodeMode::Manual;
                        edits.timecode_override = Some(digit.clone());
                    }
                    self.tc_sheet_input.update(cx, |inp, cx| {
                        inp.set_value(digit, window, cx);
                        inp.focus(window, cx);
                    });
                    self.tc_sheet_error = None;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
        }

        if self.show_url_overlay {
            let key = event.keystroke.key.as_str();
            if !cmd_mod && !alt_mod && !shift_mod && (key == "up" || key == "down") {
                self.cycle_url_overlay_history(key == "up", window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if self.show_preset_quick_select {
            let visible = self.settings.visible_presets();
            let count = visible.len();
            if count > 0 {
                let key_norm = amc_core::normalize_key(event.keystroke.key.as_str());
                let key = key_norm.as_str();
                match key {
                    "right" | "down" => {
                        self.preset_quick_select_index =
                            (self.preset_quick_select_index + 1) % count;
                        cx.notify();
                    }
                    "left" | "up" => {
                        self.preset_quick_select_index =
                            (self.preset_quick_select_index + count - 1) % count;
                        cx.notify();
                    }
                    "enter" | "return" => {
                        if let Some(&preset) = visible.get(self.preset_quick_select_index) {
                            self.select_preset(preset, cx);
                            self.show_preset_quick_select = false;
                            cx.notify();
                        }
                    }
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "0" => {
                        let digit_idx = match key {
                            "0" => 9,
                            d => d.parse::<usize>().unwrap_or(1).saturating_sub(1),
                        };
                        if let Some(&preset) = visible.get(digit_idx) {
                            self.select_preset(preset, cx);
                            self.show_preset_quick_select = false;
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }
            cx.stop_propagation();
            return;
        }

        if event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && event.keystroke.key.eq_ignore_ascii_case("m")
            && let Some(sel_id) = self.selected_item_id
        {
            self.toggle_mute_for_item(sel_id, cx);
            cx.stop_propagation();
            return;
        }

        if let Some(cmd) = self.settings.shortcuts.resolve(
            ShortcutScope::Global,
            &event.keystroke.key,
            cmd_mod,
            alt_mod,
            shift_mod,
        ) {
            match cmd {
                ShortcutCommand::OpenFiles => {
                    self.open_add_files_dialog(cx);
                }
                ShortcutCommand::StartOrCancelConversion => {
                    if self.is_converting {
                        self.cancel_conversion(cx);
                    } else {
                        self.start_conversion(cx);
                    }
                }
                ShortcutCommand::TogglePresetQuickSelect => {
                    self.show_preset_quick_select = !self.show_preset_quick_select;
                    if self.show_preset_quick_select {
                        let visible = self.settings.visible_presets();
                        self.preset_quick_select_index = visible
                            .iter()
                            .position(|&p| p == self.selected_preset)
                            .unwrap_or(0);
                    }
                    cx.notify();
                }
                ShortcutCommand::ToggleSettings => {
                    if self.active_page == ActivePage::Settings {
                        self.settings_view
                            .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                        self.active_page = ActivePage::Queue;
                    } else {
                        let s = self.settings.clone();
                        let b = self.binaries.clone();
                        let mpv = self.mpv_preview.read(cx).is_available();
                        self.settings_view.update(cx, |sv, cx| {
                            sv.sync_from_app(s, b, mpv, window, cx);
                        });
                        self.active_page = ActivePage::Settings;
                    }
                    cx.notify();
                }
                ShortcutCommand::ToggleInspector => {
                    if self.active_sheet == Some(ActiveSheet::Inspector) {
                        self.active_sheet = None;
                    } else {
                        self.active_sheet = Some(ActiveSheet::Inspector);
                    }
                    cx.notify();
                }
                ShortcutCommand::ToggleWatchDrawer => {
                    self.show_watch_drawer = !self.show_watch_drawer;
                    cx.notify();
                }
                ShortcutCommand::FocusSearch => {
                    if self.active_page == ActivePage::Queue {
                        self.queue_search_input.update(cx, |inp, cx| {
                            inp.focus(window, cx);
                        });
                    } else if self.active_page == ActivePage::Metadata {
                        self.metadata_search_input.update(cx, |inp, cx| {
                            inp.focus(window, cx);
                        });
                    } else if self.active_page == ActivePage::History {
                        self.history_view.update(cx, |hv, cx| {
                            hv.focus_search(window, cx);
                        });
                    } else if self.active_page == ActivePage::Settings {
                        self.settings_view.update(cx, |sv, cx| {
                            sv.focus_search(window, cx);
                        });
                    }
                }
                ShortcutCommand::ToggleDateTag => {
                    if let Some(sel_id) = self.selected_item_id
                        && let Some(item) = self.find_item_mut(sel_id)
                    {
                        item.include_date_tag = !item.include_date_tag;
                        let state = if item.include_date_tag { "On" } else { "Off" };
                        self.status_notice = Some(format!(
                            "Date tag {state} for {}",
                            item.file_name()
                        ));
                        cx.notify();
                    }
                }
                ShortcutCommand::OpenQuickUrlOverlay => {
                    if self.show_url_overlay {
                        self.show_url_overlay = false;
                        self.url_overlay_error = None;
                        self.focus_handle.focus(window, cx);
                        cx.notify();
                    } else {
                        self.open_url_overlay(window, cx);
                    }
                }
                ShortcutCommand::NextTip => {
                    self.tip_index = (self.tip_index + 1) % WORKFLOW_TIPS.len();
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }

        // Tab / Shift+Tab cycles inline comment editing across visible queue items (SwiftUI parity)
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && !cmd_mod
            && !alt_mod
            && event.keystroke.key.as_str() == "tab"
            && !self.settings.compact_queue_view
            && !self.items.is_empty()
            && (self.inline_comment_item_id.is_some()
                || !self.any_inspector_input_focused(window, cx))
        {
            self.cycle_inline_comment(shift_mod, window, cx);
            cx.stop_propagation();
            return;
        }

        // Cmd/Ctrl+A (select all visible) & Cmd/Ctrl+G (group selected) on Queue page
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && cmd_mod
            && !alt_mod
            && !shift_mod
            && !self.any_inspector_input_focused(window, cx)
        {
            let norm = amc_core::normalize_key(&event.keystroke.key);
            if norm == "a" && !self.items.is_empty() {
                let visible = self.visible_queue_item_ids();
                if !visible.is_empty() {
                    self.selected_item_ids = visible.iter().copied().collect();
                    if self.selected_item_id.is_none() {
                        self.selected_item_id = visible.first().copied();
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            } else if norm == "g" && !self.is_converting {
                if self.selected_item_ids.len() >= 2 {
                    self.group_selected_items(window, cx);
                } else {
                    self.create_group_from_queue_or_picker(window, cx);
                }
                cx.stop_propagation();
                return;
            }
        }

        // Queue navigation shortcuts when on the Queue page without modifiers
        if self.active_page == ActivePage::Queue
            && !cmd_mod
            && !alt_mod
            && !shift_mod
            && !self.any_inspector_input_focused(window, cx)
        {
            match event.keystroke.key.as_str() {
                "down" if !self.items.is_empty() => {
                    let visible = self.visible_queue_item_ids();
                    if !visible.is_empty() {
                        let next_idx = self
                            .selected_item_id
                            .and_then(|id| visible.iter().position(|&v| v == id))
                            .map(|idx| (idx + 1).min(visible.len() - 1))
                            .unwrap_or(0);
                        let next_id = visible[next_idx];
                        self.selected_item_ids.clear();
                        self.selected_item_ids.insert(next_id);
                        self.select_item(next_id, window, cx);
                        cx.stop_propagation();
                    }
                }
                "up" if !self.items.is_empty() => {
                    let visible = self.visible_queue_item_ids();
                    if !visible.is_empty() {
                        let prev_idx = self
                            .selected_item_id
                            .and_then(|id| visible.iter().position(|&v| v == id))
                            .map(|idx| idx.saturating_sub(1))
                            .unwrap_or(0);
                        let prev_id = visible[prev_idx];
                        self.selected_item_ids.clear();
                        self.selected_item_ids.insert(prev_id);
                        self.select_item(prev_id, window, cx);
                        cx.stop_propagation();
                    }
                }
                "delete" | "backspace" => {
                    if self.selected_item_ids.len() > 1 {
                        self.batch_remove_selected(window, cx);
                        cx.stop_propagation();
                    } else if let Some(sel_id) = self.selected_item_id
                        && let Some(pos) = self.items.iter().position(|i| i.id == sel_id)
                        && self.items[pos].status != ConversionStatus::Converting
                    {
                        self.items.remove(pos);
                        self.thumbnails.remove(&sel_id);
                        self.selected_item_ids.remove(&sel_id);
                        if self.inline_comment_item_id == Some(sel_id) {
                            self.inline_comment_item_id = None;
            self.inline_rename_item_id = None;
            self.inline_rename_group_id = None;
            self.context_menu = None;
            self.confirm_action = None;
            self.tc_sheet_error = None;
                        }
                        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                        let next_id = self
                            .items
                            .get(pos)
                            .or_else(|| self.items.last())
                            .map(|i| i.id);
                        if let Some(nid) = next_id {
                            self.selected_item_ids.insert(nid);
                            self.select_item(nid, window, cx);
                        } else {
                            self.selected_item_id = None;
                            self.clear_inspector_inputs(window, cx);
                        }
                        self.persist_last_session();
                        cx.notify();
                        cx.stop_propagation();
                    }
                }
                _ => {}
            }
        }
    }

    fn toggle_mute_for_item(&mut self, id: QueueItemId, cx: &mut Context<Self>) {
        if let Some(item) = self.find_item_mut(id) {
            let streams = item
                .metadata
                .as_ref()
                .map(|m| m.audio_streams.clone())
                .unwrap_or_default();
            let routing = item
                .audio_routing
                .get_or_insert_with(|| AudioRoutingConfig::from_streams(&streams));
            routing.mute_all = !routing.mute_all;
            let muted = routing.mute_all;
            let name = item.file_name();
            self.status_notice = Some(if muted {
                format!("Muted audio for {name}")
            } else {
                format!("Unmuted audio for {name}")
            });
            self.persist_last_session();
            cx.notify();
        }
    }

    fn open_audio_routing_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.show_tools_menu = false;
        self.active_sheet = Some(ActiveSheet::AudioRouting(id));
        cx.notify();
    }

    fn start_inline_rename_item(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id) else {
            return;
        };
        let eff_preset = item.effective_preset(self.selected_preset);
        let out_dir = self
            .settings
            .resolved_output_dir_for(&item.source_path, eff_preset);
        let current_stem = item
            .custom_output_stem
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let eff_proc = self.settings.effective_filename_processing();
                item.expected_output_path_with_processing(
                    &out_dir,
                    self.selected_preset,
                    &self.settings.preset_options,
                    self.settings.effective_filename_template(),
                    &eff_proc,
                    None,
                    self.settings.overwrite_existing,
                )
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output")
                .to_string()
            });
        self.inline_comment_item_id = None;
        self.inline_rename_group_id = None;
        self.inline_rename_item_id = Some(id);
        self.syncing_output_input = true;
        self.inline_rename_input.update(cx, |inp, cx| {
            inp.set_value(current_stem, window, cx);
            inp.focus(window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    fn start_inline_rename_group(
        &mut self,
        gid: EncodingGroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .groups
            .iter()
            .find(|g| g.id == gid)
            .map(|g| g.name.clone())
        else {
            return;
        };
        self.inline_comment_item_id = None;
        self.inline_rename_item_id = None;
        self.inline_rename_group_id = Some(gid);
        self.syncing_output_input = true;
        self.inline_rename_input.update(cx, |inp, cx| {
            inp.set_value(name, window, cx);
            inp.focus(window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    fn commit_inline_rename(
        &mut self,
        raw: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(item_id) = self.inline_rename_item_id.take() {
            let opt = if raw.is_empty() { None } else { Some(raw.clone()) };
            if let Some(it) = self.find_item_mut(item_id) {
                it.custom_output_stem = opt;
            }
            if self.selected_item_id == Some(item_id) {
                self.syncing_output_input = true;
                self.output_name_input.update(cx, |inp, cx| {
                    inp.set_value(raw, window, cx);
                });
                self.syncing_output_input = false;
            }
            self.persist_last_session();
            self.focus_handle.focus(window, cx);
            cx.notify();
        } else if let Some(gid) = self.inline_rename_group_id.take() {
            if !raw.is_empty()
                && let Some(grp) = self.groups.iter_mut().find(|g| g.id == gid)
            {
                grp.name = raw.clone();
                if grp.sequential_naming_enabled {
                    grp.normalize_sequential_naming();
                }
                if self.selected_group_id == Some(gid) {
                    self.syncing_output_input = true;
                    self.group_name_input.update(cx, |inp, cx| {
                        inp.set_value(raw, window, cx);
                    });
                    self.syncing_output_input = false;
                }
                self.persist_last_session();
            }
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    fn open_timecode_sheet(
        &mut self,
        item_id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_tc = self
            .find_item(item_id)
            .and_then(|it| {
                it.metadata_edits
                    .as_ref()
                    .and_then(|e| e.timecode_override.clone())
                    .or_else(|| it.metadata.as_ref().and_then(|m| m.timecode.clone()))
            })
            .unwrap_or_else(|| self.settings.default_manual_timecode.clone());
        self.context_menu = None;
        self.show_tools_menu = false;
        self.tc_sheet_error = None;
        self.active_sheet = Some(ActiveSheet::Timecode(item_id));
        self.syncing_output_input = true;
        self.tc_sheet_input.update(cx, |inp, cx| {
            inp.set_value(initial_tc, window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    fn apply_tc_sheet_value(
        &mut self,
        item_id: QueueItemId,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let fps = self
            .find_item(item_id)
            .and_then(|it| it.metadata.as_ref())
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64());
        // Sanitize non-timecode characters and auto-clamp out-of-range fields (Swift `TimecodeView.swift`).
        let cleaned: String = raw
            .chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, ':' | ';'))
            .take(11)
            .collect();
        let clamped = sanitize_and_clamp_timecode(&cleaned, fps).unwrap_or(cleaned);
        match validate_timecode_with_fps(&clamped, fps) {
            Ok(()) => {
                self.tc_sheet_error = None;
                if let Some(it) = self.find_item_mut(item_id) {
                    let edits = it.metadata_edits.get_or_insert_with(MetadataEdits::default);
                    edits.timecode_mode = TimecodeMode::Manual;
                    edits.timecode_override = Some(clamped);
                }
                self.persist_last_session();
            }
            Err(err) => {
                self.tc_sheet_error = Some(err);
            }
        }
        cx.notify();
    }

    fn step_tc_sheet(
        &mut self,
        item_id: QueueItemId,
        delta_frames: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fps = self
            .find_item(item_id)
            .and_then(|it| it.metadata.as_ref())
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64())
            .unwrap_or(25.0);
        let current = self.tc_sheet_input.read(cx).value().trim().to_string();
        let seed = if validate_timecode(&current) {
            current
        } else {
            "01:00:00:00".to_string()
        };
        if let Some(next_tc) = step_timecode(&seed, delta_frames, fps) {
            self.syncing_output_input = true;
            self.tc_sheet_input.update(cx, |inp, cx| {
                inp.set_value(next_tc.clone(), window, cx);
            });
            self.syncing_output_input = false;
            self.apply_tc_sheet_value(item_id, next_tc, cx);
        }
    }

    fn pick_replacement_audio_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            rfd::FileDialog::new()
                .set_title("Choose External Audio File")
                .add_filter(
                    "Audio / Media",
                    &["wav", "aiff", "aif", "flac", "mp3", "m4a", "aac", "ogg", "opus", "mov", "mp4"],
                )
                .pick_file()
        });
        cx.spawn(async move |this, cx| {
            if let Some(path) = task.await {
                let _ = this.update(cx, |view, cx| {
                    if let Some(it) = view.find_item_mut(item_id) {
                        let adj = it.adjustments.get_or_insert_with(MediaAdjustments::default);
                        adj.replacement_audio_path = Some(path.clone());
                        view.status_notice = Some(format!(
                            "Attached replacement audio: {}",
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("audio")
                        ));
                        view.persist_last_session();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn delete_group_confirmed(
        &mut self,
        gid: EncodingGroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pos) = self.groups.iter().position(|g| g.id == gid) {
            if self.groups[pos].effective_status() == ConversionStatus::Converting {
                self.status_notice =
                    Some("Cannot remove a group while it is actively encoding.".into());
                cx.notify();
                return;
            }
            let grp = self.groups.remove(pos);
            let mut removed_selected_child = false;
            for it in grp.items {
                if self.selected_item_id == Some(it.id) {
                    removed_selected_child = true;
                }
                self.thumbnails.remove(&it.id);
            }
            if self.selected_group_id == Some(gid) {
                self.selected_group_id = None;
            }
            if removed_selected_child {
                self.selected_item_id = None;
                self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                self.clear_inspector_inputs(window, cx);
            }
            self.persist_last_session();
            cx.notify();
        }
    }

    fn clear_queue_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            self.status_notice = Some("Stop active conversion before clearing the queue.".into());
            cx.notify();
            return;
        }
        self.items.clear();
        self.groups.clear();
        self.thumbnails.clear();
        self.selected_item_id = None;
        self.selected_item_ids.clear();
        self.selected_group_id = None;
        self.inline_comment_item_id = None;
        self.inline_rename_item_id = None;
        self.inline_rename_group_id = None;
        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
        self.clear_inspector_inputs(window, cx);
        self.persist_last_session();
        self.status_notice = Some("Cleared queue.".into());
        cx.notify();
    }

    fn open_inspector_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.show_tools_menu = false;
        self.active_sheet = Some(ActiveSheet::Inspector);
        cx.notify();
    }

    fn apply_preset_override(
        &mut self,
        target: PresetOverrideTarget,
        preset: Option<ExportPreset>,
        cx: &mut Context<Self>,
    ) {
        let effective_override = preset.filter(|&p| p != self.selected_preset);
        let global_preset = self.selected_preset;
        let mute_default = self.settings.videoloop_mute_by_default;
        match target {
            PresetOverrideTarget::Item(id) => {
                if let Some(item) = self.find_item_mut(id) {
                    let prev_eff = item.effective_preset(global_preset);
                    item.preset_override = effective_override;
                    let next_eff = item.effective_preset(global_preset);
                    Self::apply_videoloop_auto_mute_transition(
                        item,
                        prev_eff,
                        next_eff,
                        mute_default,
                    );
                    if !next_eff.supports_recursive_encoding() {
                        item.recursive_generations = None;
                    }
                    let name = item.file_name();
                    self.status_notice = Some(match effective_override {
                        Some(p) => format!(
                            "Preset override for {name}: {}",
                            p.resolved_display_name(&self.settings.preset_options)
                        ),
                        None => format!("{name} now uses the queue preset."),
                    });
                }
            }
            PresetOverrideTarget::Group(gid) => {
                if let Some(grp) = self.groups.iter_mut().find(|g| g.id == gid) {
                    let prev_grp_eff = grp.effective_preset(global_preset);
                    grp.preset = effective_override;
                    let next_grp_eff = grp.effective_preset(global_preset);
                    for it in &mut grp.items {
                        if it.preset_override.is_none() {
                            Self::apply_videoloop_auto_mute_transition(
                                it,
                                prev_grp_eff,
                                next_grp_eff,
                                mute_default,
                            );
                        }
                    }
                    let name = grp.name.clone();
                    self.status_notice = Some(match effective_override {
                        Some(p) => format!(
                            "Preset for group \"{name}\": {}",
                            p.resolved_display_name(&self.settings.preset_options)
                        ),
                        None => format!("Group \"{name}\" now uses the queue preset."),
                    });
                }
            }
            PresetOverrideTarget::BatchSelected => {
                let ids = self.selected_item_ids.clone();
                let mut count = 0usize;
                for item in &mut self.items {
                    if ids.contains(&item.id) && item.status != ConversionStatus::Converting {
                        let prev_eff = item.effective_preset(global_preset);
                        item.preset_override = effective_override;
                        let next_eff = item.effective_preset(global_preset);
                        Self::apply_videoloop_auto_mute_transition(
                            item,
                            prev_eff,
                            next_eff,
                            mute_default,
                        );
                        if !next_eff.supports_recursive_encoding() {
                            item.recursive_generations = None;
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    self.status_notice = Some(match effective_override {
                        Some(p) => format!(
                            "Set preset override ({}) on {count} selected clip(s).",
                            p.resolved_display_name(&self.settings.preset_options)
                        ),
                        None => format!("Reset {count} selected clip(s) to queue preset."),
                    });
                }
            }
        }
        self.preset_override_target = None;
        self.persist_last_session();
        cx.notify();
    }

    fn open_package_metadata_for_item(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id).cloned() else {
            return;
        };
        let eff = item.effective_preset(self.selected_preset);
        self.show_tools_menu = false;
        self.preset_override_target = None;
        match eff {
            ExportPreset::Dcp => self.open_dcp_metadata_sheet(id, window, cx),
            ExportPreset::Imf => self.open_imf_metadata_sheet(id, window, cx),
            _ => {}
        }
    }

    fn open_dcp_metadata_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id).cloned() else {
            return;
        };
        let resolved = self
            .settings
            .package_metadata
            .resolve_dcp_metadata(item.dcp_metadata.as_ref(), &item.source_path);
        self.dcp_draft_kind = resolved.content_kind;
        self.pkg_title_input.update(cx, |inp, cx| {
            inp.set_value(resolved.content_title, window, cx);
        });
        self.pkg_annotation_input.update(cx, |inp, cx| {
            inp.set_value(resolved.annotation, window, cx);
        });
        self.pkg_rating_input.update(cx, |inp, cx| {
            inp.set_value(resolved.rating_label, window, cx);
        });
        self.pkg_lang_input.update(cx, |inp, cx| {
            inp.set_value(resolved.audio_language, window, cx);
        });
        self.active_sheet = Some(ActiveSheet::DcpMetadata(id));
        cx.notify();
    }

    fn save_dcp_metadata_sheet(&mut self, id: QueueItemId, cx: &mut Context<Self>) {
        let title = self.pkg_title_input.read(cx).value().trim().to_string();
        let annotation = self.pkg_annotation_input.read(cx).value().trim().to_string();
        let rating = self.pkg_rating_input.read(cx).value().trim().to_string();
        let lang_raw = self.pkg_lang_input.read(cx).value().trim().to_string();
        let audio_language = if lang_raw.is_empty() {
            "en".to_string()
        } else {
            lang_raw
        };
        let kind = self.dcp_draft_kind;
        if let Some(item) = self.find_item_mut(id) {
            item.dcp_metadata = Some(DcpItemMetadata {
                content_title: title,
                content_kind: kind,
                annotation,
                rating_label: rating,
                audio_language,
            });
        }
        self.settings.package_metadata.dcp_content_kind = kind.as_str().to_string();
        self.save_settings_safely();
    }

    fn open_imf_metadata_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id).cloned() else {
            return;
        };
        let resolved = self
            .settings
            .package_metadata
            .resolve_imf_metadata(item.imf_metadata.as_ref(), &item.source_path);
        self.imf_draft_kind = resolved.content_kind;
        self.pkg_title_input.update(cx, |inp, cx| {
            inp.set_value(resolved.content_title, window, cx);
        });
        self.pkg_annotation_input.update(cx, |inp, cx| {
            inp.set_value(resolved.annotation, window, cx);
        });
        self.pkg_lang_input.update(cx, |inp, cx| {
            inp.set_value(resolved.audio_language, window, cx);
        });
        self.active_sheet = Some(ActiveSheet::ImfMetadata(id));
        cx.notify();
    }

    fn save_imf_metadata_sheet(&mut self, id: QueueItemId, cx: &mut Context<Self>) {
        let title = self.pkg_title_input.read(cx).value().trim().to_string();
        let annotation = self.pkg_annotation_input.read(cx).value().trim().to_string();
        let lang_raw = self.pkg_lang_input.read(cx).value().trim().to_string();
        let audio_language = if lang_raw.is_empty() {
            "en".to_string()
        } else {
            lang_raw
        };
        let kind = self.imf_draft_kind;
        if let Some(item) = self.find_item_mut(id) {
            item.imf_metadata = Some(ImfItemMetadata {
                content_title: title,
                content_kind: kind,
                annotation,
                audio_language,
            });
        }
        self.settings.package_metadata.imf_content_kind = kind.as_str().to_string();
        self.save_settings_safely();
    }

    fn open_url_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tools_menu = false;
        self.show_preset_drawer = false;
        self.show_watch_pending_popover = false;
        self.preset_override_target = None;
        self.show_url_overlay = true;
        self.url_overlay_error = None;
        self.url_overlay_history_idx = None;
        self.url_overlay_auto_enqueue = self.settings.ytdlp_auto_enqueue;
        self.url_overlay_auto_encode = self.settings.ytdlp_auto_encode;
        self.url_overlay_auto_upload = self.settings.ytdlp_auto_upload;
        self.url_overlay_pasted_from_clipboard = false;
        self.url_overlay_schedule_delay_secs = None;
        self.url_overlay_inspect = None;
        self.url_overlay_inspecting = false;

        // Auto-prefill from clipboard if input is currently empty and clipboard holds an HTTP(S) URL.
        let mut auto_probe_url: Option<String> = None;
        let current_val = self.url_overlay_input.read(cx).value().trim().to_string();
        if current_val.is_empty()
            && let Some(clip) = cx.read_from_clipboard()
            && let Some(text) = clip.text()
        {
            let trimmed = text.trim();
            let lower = trimmed.to_ascii_lowercase();
            if (lower.starts_with("http://") || lower.starts_with("https://"))
                && !trimmed.contains('\n')
            {
                self.url_overlay_input.update(cx, |inp, cx| {
                    inp.set_value(trimmed.to_string(), window, cx);
                });
                self.url_overlay_pasted_from_clipboard = true;
                auto_probe_url = Some(trimmed.to_string());
            }
        } else if !current_val.is_empty() {
            let lower = current_val.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                auto_probe_url = Some(current_val);
            }
        }
        self.url_overlay_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
        });
        if let Some(probe_url) = auto_probe_url {
            self.probe_url_overlay(probe_url, cx);
        }
        cx.notify();
    }

    fn probe_url_overlay(&mut self, url: String, cx: &mut Context<Self>) {
        let trimmed = url.trim().to_string();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty()
            || (!lower.starts_with("http://") && !lower.starts_with("https://"))
            || (self.binaries.yt_dlp.is_none() && self.binaries.yt_dlp_rs.is_none())
        {
            return;
        }
        self.url_overlay_inspecting = true;
        self.url_overlay_inspect = None;
        let yt_dlp = self.binaries.yt_dlp.clone();
        let yt_dlp_rs = self.binaries.yt_dlp_rs.clone();
        let prefer_rs = self.settings.prefer_ytdlp_rs;
        let cookies = self.settings.ytdlp_cookie_source;
        let allow_priv = self.settings.ytdlp_allow_private_network;
        let expected_url = trimmed.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    amc_media::inspect_ytdlp_url_routed_with_policy(
                        yt_dlp.as_deref(),
                        yt_dlp_rs.as_deref(),
                        prefer_rs,
                        &trimmed,
                        cookies,
                        allow_priv,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let current = view.url_overlay_input.read(cx).value().trim().to_string();
                if current != expected_url {
                    return;
                }
                view.url_overlay_inspecting = false;
                if let Ok((info, _engine)) = res {
                    view.url_overlay_inspect = Some(info);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cycle_url_overlay_history(
        &mut self,
        older: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let urls: Vec<String> = self
            .download_view
            .read(cx)
            .recent_history_entries()
            .iter()
            .map(|e| e.url.clone())
            .collect();
        if urls.is_empty() {
            return;
        }
        let next_idx = match (self.url_overlay_history_idx, older) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(i), true) => Some((i + 1).min(urls.len() - 1)),
            (Some(0), false) => None,
            (Some(i), false) => Some(i - 1),
        };
        self.url_overlay_history_idx = next_idx;
        let next_val = next_idx.and_then(|i| urls.get(i).cloned()).unwrap_or_default();
        self.url_overlay_input.update(cx, |inp, cx| {
            inp.set_value(next_val, window, cx);
        });
        cx.notify();
    }

    fn submit_url_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url_overlay_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.url_overlay_error = Some("Enter a video or stream URL first.".into());
            cx.notify();
            return;
        }
        let section = if self.url_overlay_clip_enabled && !self.url_overlay_live_from_start {
            let start = self.url_overlay_clip_start.read(cx).value().to_string();
            let end = self.url_overlay_clip_end.read(cx).value().to_string();
            match DownloadSection::from_text_fields(&start, &end) {
                Ok(sec) => {
                    if let (Some(s), Some(dur)) = (
                        sec.as_ref(),
                        self.url_overlay_inspect.as_ref().and_then(|i| i.duration_secs),
                    ) && let Err(err) = s.validate(Some(dur))
                    {
                        self.url_overlay_error = Some(err);
                        cx.notify();
                        return;
                    }
                    sec
                }
                Err(err) => {
                    self.url_overlay_error = Some(err);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let audio_only = self.url_overlay_audio_only;
        let live_from_start = self.url_overlay_live_from_start;
        let auto_enqueue = self.url_overlay_auto_enqueue;
        let auto_encode = self.url_overlay_auto_encode;
        let auto_upload = self.url_overlay_auto_upload;
        let sched_delay = self.url_overlay_schedule_delay_secs;

        let res = self.download_view.update(cx, |dv, cx| {
            if let Some(delay_secs) = sched_delay {
                dv.schedule_quick_download(
                    url.clone(),
                    delay_secs,
                    audio_only,
                    live_from_start,
                    section,
                    auto_enqueue,
                    auto_encode,
                    auto_upload,
                    cx,
                )
            } else {
                dv.enqueue_quick_download(
                    url.clone(),
                    audio_only,
                    live_from_start,
                    section,
                    auto_enqueue,
                    auto_encode,
                    auto_upload,
                    cx,
                )
            }
        });
        match res {
            Ok(()) => {
                self.url_overlay_input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.url_overlay_clip_start.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.url_overlay_clip_end.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.url_overlay_error = None;
                self.show_url_overlay = false;
                self.status_notice = Some(format!(
                    "Started download ({}) — progress visible in Web Downloader.",
                    if audio_only { "Audio Only" } else { "Video" }
                ));
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.url_overlay_error = Some(err);
                cx.notify();
            }
        }
    }

    /// SwiftUI-style Preview & Trim modal sheet (`SCR-20261210-qdnz`) with Quiet polish.
    fn render_preview_sheet(&self, item_id: QueueItemId, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Preview".to_string());
        let dur_summary = item
            .and_then(|i| {
                let dur = i.metadata.as_ref()?.duration?;
                let start = i.trim.start.unwrap_or(0.0);
                let end = i.trim.end.unwrap_or(dur);
                let trimmed = (end - start).max(0.0);
                Some(format!(
                    "Input Duration: {}  |  Trimmed duration: {}",
                    format_duration(dur),
                    format_duration(trimmed)
                ))
            })
            .unwrap_or_else(|| "J/K/L scrub · I/O set trim in/out".to_string());

        div()
            .id("preview-sheet-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .p_5()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(960.0))
                    .max_h_full()
                    .p_4()
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .id("preview-sheet-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(self.mpv_preview.clone()),
                    )
                    .child(design::divider_h())
                    .child(
                        div()
                            .w_full()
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
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .truncate()
                                            .child(file_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(dur_summary),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .items_end()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Keyboard shortcuts:"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("J/K/L: reverse · pause · play  |  I/O: in/out  |  S: screenshot"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("preview-sheet-close")
                                            .w(px(30.0))
                                            .h(px(30.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::surface::CAPSULE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                                this.active_sheet = None;
                                                cx.notify();
                                            }))
                                            .child(icon(AmcIcon::Close, 14.0, fg)),
                                    ),
                            ),
                    ),
            )
    }

    /// SwiftUI-style 2-column Audio Track Routing sheet (`SCR-20261210-qdrq`) with Quiet polish.
    fn render_audio_routing_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let thumb = self.thumbnails.get(&item_id).cloned();
        let streams = item
            .and_then(|i| i.metadata.as_ref())
            .map(|m| m.audio_streams.clone())
            .unwrap_or_default();
        let routing = item
            .and_then(|i| i.audio_routing.clone())
            .unwrap_or_else(|| AudioRoutingConfig::from_streams(&streams));
        let eff_preset = item
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let mute_all = routing.mute_all;
        let mixdown = routing.mixdown_to_stereo;
        let active_op = routing.channel_operation.clone();
        let surround_unmixed = routing.surround_tracks_without_downmix(&streams);
        let validation_messages = routing.validate_for_preset(eff_preset, &streams);
        let mono_indices: Vec<usize> = streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.channels == Some(1))
            .map(|(i, _)| i)
            .collect();
        let first_stereo: Option<(usize, String)> = streams
            .iter()
            .enumerate()
            .find(|(_, s)| s.channels == Some(2))
            .map(|(i, s)| (i, s.channel_layout.clone().unwrap_or_else(|| "stereo".into())));
        let enabled_routes: Vec<(usize, amc_core::AudioTrackRoute)> = routing
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.enabled)
            .map(|(idx, t)| (idx, t.clone()))
            .collect();
        let enabled_count = enabled_routes.len();

        div()
            .id("audio-routing-sheet-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(860.0))
                    .max_h(px(620.0))
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    // Header: Title + Filename + Description on left, Thumbnail on right
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_4()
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
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Audio Track Routing"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .truncate()
                                            .child(file_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Configure which audio tracks to include in the output and their order"),
                                    ),
                            )
                            .when_some(thumb, |el, t| {
                                el.child(
                                    div()
                                        .w(px(108.0))
                                        .h(px(62.0))
                                        .flex_shrink_0()
                                        .rounded(design::radius::MD)
                                        .overflow_hidden()
                                        .bg(design::surface::WELL)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::DEFAULT)
                                        .child(img(t).size_full().object_fit(ObjectFit::Cover)),
                                )
                            }),
                    )
                    .child(design::divider_h())
                    // Mute Audio + Mixdown bar
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(icon(
                                        if mute_all {
                                            AmcIcon::VolumeOff
                                        } else {
                                            AmcIcon::VolumeOn
                                        },
                                        18.0,
                                        if mute_all {
                                            rgb(0xf87171)
                                        } else {
                                            rgb(0x3b82f6)
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Mute Audio"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(if mute_all {
                                                        "All audio tracks will be stripped from output"
                                                    } else {
                                                        "Audio tracks will be included in output"
                                                    }),
                                            ),
                                    )
                                    // macOS-style sliding toggle pill
                                    .child(
                                        div()
                                            .id("ar-sheet-mute-toggle")
                                            .w(px(40.0))
                                            .h(px(22.0))
                                            .px(px(2.0))
                                            .rounded(design::radius::PILL)
                                            .bg(if mute_all {
                                                rgb(0xef4444)
                                            } else {
                                                design::surface::PILL_NEUTRAL
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .when(mute_all, |el| el.justify_end())
                                            .when(!mute_all, |el| el.justify_start())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.mutate_audio_routing(
                                                    item_id,
                                                    |r| r.mute_all = !r.mute_all,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .w(px(17.0))
                                                    .h(px(17.0))
                                                    .rounded(design::radius::PILL)
                                                    .bg(rgb(0xffffff)),
                                            ),
                                    ),
                            )
                            .when(streams.len() >= 2, |el| {
                                let btn = Button::new("ar-sheet-mixdown")
                                    .xsmall()
                                    .label("Mix All → Stereo");
                                let btn = if mixdown { btn.primary() } else { btn.outline() };
                                el.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.mutate_audio_routing(
                                        item_id,
                                        |r| {
                                            r.mixdown_to_stereo = !r.mixdown_to_stereo;
                                            if r.mixdown_to_stereo {
                                                r.mute_all = false;
                                                r.channel_operation = None;
                                            }
                                        },
                                        cx,
                                    );
                                })))
                            }),
                    )
                    // Surround Audio Warning Banner + Channel Operations Bar (SwiftUI AudioRoutingView parity)
                    .when(surround_unmixed > 0, |el| {
                        let streams_for_btn = streams.clone();
                        el.child(
                            div()
                                .mx_5()
                                .mb_2()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!(
                                            "Surround Audio Detected ({surround_unmixed} track{} >2ch) — Downmix to Stereo for universal playback.",
                                            if surround_unmixed == 1 { "" } else { "s" }
                                        )),
                                )
                                .child(
                                    Button::new("ar-downmix-all-surround")
                                        .outline()
                                        .xsmall()
                                        .label("Downmix Surround → Stereo")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let st = streams_for_btn.clone();
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| r.toggle_all_surround_downmix(&st),
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    .when(
                        mono_indices.len() >= 2 || first_stereo.is_some() || active_op.is_some(),
                        |el| {
                            let merge_idxs = mono_indices.iter().copied().take(2).collect::<Vec<_>>();
                            let stereo_info = first_stereo.clone();
                            let stereo_swap_idx = first_stereo.as_ref().map(|(i, _)| *i);
                            let is_merge = matches!(
                                active_op,
                                Some(AudioChannelOperation::MergeToStereo(_))
                            );
                            let is_split = matches!(
                                active_op,
                                Some(AudioChannelOperation::SplitToMono { .. })
                            );
                            let is_swap = matches!(
                                active_op,
                                Some(AudioChannelOperation::SwapChannels(_))
                            );
                            el.child(
                                div()
                                    .w_full()
                                    .px_5()
                                    .pb_2()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Channel Ops:"),
                                    )
                                    .when(merge_idxs.len() >= 2, |row| {
                                        let idxs = merge_idxs.clone();
                                        let b = Button::new("ar-op-merge")
                                            .xsmall()
                                            .label("Merge 2 Mono → Stereo");
                                        let b = if is_merge { b.primary() } else { b.outline() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            let idxs = idxs.clone();
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| {
                                                    r.mute_all = false;
                                                    r.mixdown_to_stereo = false;
                                                    r.channel_operation = if is_merge {
                                                        None
                                                    } else {
                                                        Some(AudioChannelOperation::MergeToStereo(
                                                            idxs.clone(),
                                                        ))
                                                    };
                                                },
                                                cx,
                                            );
                                        })))
                                    })
                                    .when_some(stereo_info, |row, (s_idx, layout)| {
                                        let b = Button::new("ar-op-split")
                                            .xsmall()
                                            .label("Split Stereo → 2× Mono");
                                        let b = if is_split { b.primary() } else { b.outline() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            let layout = layout.clone();
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| {
                                                    r.mute_all = false;
                                                    r.mixdown_to_stereo = false;
                                                    r.channel_operation = if is_split {
                                                        None
                                                    } else {
                                                        Some(AudioChannelOperation::SplitToMono {
                                                            stream_index: s_idx,
                                                            layout: layout.clone(),
                                                        })
                                                    };
                                                },
                                                cx,
                                            );
                                        })))
                                    })
                                    .when_some(stereo_swap_idx, |row, s_idx| {
                                        let b = Button::new("ar-op-swap")
                                            .xsmall()
                                            .label("Swap L/R");
                                        let b = if is_swap { b.primary() } else { b.outline() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| {
                                                    r.mute_all = false;
                                                    r.mixdown_to_stereo = false;
                                                    r.channel_operation = if is_swap {
                                                        None
                                                    } else {
                                                        Some(AudioChannelOperation::SwapChannels(
                                                            s_idx,
                                                        ))
                                                    };
                                                },
                                                cx,
                                            );
                                        })))
                                    })
                                    .when_some(active_op.clone(), |row, op| {
                                        row.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .text_xs()
                                                .text_color(design::chip::BLUE.fg)
                                                .child(format!("Active: {}", op.label())),
                                        )
                                        .child(
                                            Button::new("ar-op-clear")
                                                .ghost()
                                                .xsmall()
                                                .label("Clear Op")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.mutate_audio_routing(
                                                        item_id,
                                                        |r| r.channel_operation = None,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                        },
                    )
                    .child(design::divider_h())
                    // 2-Column Split: Input Tracks (left) | Output Tracks (right)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            // Left Column: Input Tracks
                            .child(
                                div()
                                    .id("ar-sheet-inputs")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .mb_1()
                                            .child("Input Tracks"),
                                    )
                                    .when(streams.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child("No audio streams detected in this file."),
                                        )
                                    })
                                    .children(streams.iter().enumerate().map(|(s_idx, stream)| {
                                        let label = stream.display_label(s_idx + 1);
                                        let details = stream.technical_details();
                                        div()
                                            .w_full()
                                            .px_3()
                                            .py_2p5()
                                            .rounded(design::radius::LG)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .child(icon(AmcIcon::Waveform, 15.0, rgb(0x3b82f6)))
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
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .text_color(fg)
                                                                    .truncate()
                                                                    .child(label),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .truncate()
                                                                    .child(details),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "ar-add-in-{s_idx}"
                                                    )))
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded(design::radius::PILL)
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(design::chip::BLUE.bg))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.mutate_audio_routing(
                                                            item_id,
                                                            |r| {
                                                                r.mute_all = false;
                                                                if let Some(existing) = r
                                                                    .tracks
                                                                    .iter_mut()
                                                                    .find(|t| {
                                                                        t.source_audio_index
                                                                            == s_idx
                                                                            && !t.enabled
                                                                    })
                                                                {
                                                                    existing.enabled = true;
                                                                } else {
                                                                    r.tracks.push(
                                                                        amc_core::AudioTrackRoute {
                                                                            source_audio_index:
                                                                                s_idx,
                                                                            enabled: true,
                                                                            downmix:
                                                                                amc_core::ChannelDownmix::Original,
                                                                            custom_title: None,
                                                                            encoding: amc_core::AudioTrackEncoding::Preset,
                                                                            mca_override: amc_core::AudioTrackMcaOverride::Auto,
                                                                            mca_audio_element: None,
                                                                        },
                                                                    );
                                                                }
                                                            },
                                                            cx,
                                                        );
                                                    }))
                                                    .child(icon(
                                                        AmcIcon::PlusFilled,
                                                        17.0,
                                                        rgb(0x3b82f6),
                                                    )),
                                            )
                                    })),
                            )
                            // Vertical 0.5px divider
                            .child(div().w(design::HAIRLINE).h_full().bg(design::ring::SUBTLE))
                            // Right Column: Output Tracks
                            .child(
                                div()
                                    .id("ar-sheet-outputs")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .mb_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Output Tracks"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "{} track{}",
                                                        if mute_all { 0 } else { enabled_count },
                                                        if enabled_count == 1 { "" } else { "s" }
                                                    )),
                                            ),
                                    )
                                    // Multi-select bulk output track toolbar (Swift AudioRoutingView parity)
                                    .when(!mute_all && !self.audio_routing_selected_tracks.is_empty(), |el| {
                                        let sel_count = self.audio_routing_selected_tracks.len();
                                        let sel_vec: Vec<usize> = {
                                            let mut v: Vec<usize> = self
                                                .audio_routing_selected_tracks
                                                .iter()
                                                .copied()
                                                .collect();
                                            v.sort_unstable();
                                            v
                                        };
                                        let sel_up = sel_vec.clone();
                                        let sel_dn = sel_vec.clone();
                                        let sel_copy = sel_vec.clone();
                                        let sel_aac = sel_vec.clone();
                                        let sel_preset = sel_vec.clone();
                                        let sel_aac128 = sel_vec.clone();
                                        let sel_aac256 = sel_vec.clone();
                                        let sel_aac320 = sel_vec.clone();
                                        let sel_rm = sel_vec;
                                        el.child(
                                            div()
                                                .w_full()
                                                .px_2p5()
                                                .py_1p5()
                                                .mb_1()
                                                .rounded(design::radius::MD)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(design::chip::BLUE.fg)
                                                        .child(format!("{sel_count} selected")),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            Button::new("ar-bulk-up")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("↑")
                                                                .tooltip("Move selected tracks up")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    let mut next_sel = HashSet::new();
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_up {
                                                                                if pos > 0 {
                                                                                    r.move_up(pos);
                                                                                    next_sel.insert(pos - 1);
                                                                                } else {
                                                                                    next_sel.insert(pos);
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                    this.audio_routing_selected_tracks = next_sel;
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-dn")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("↓")
                                                                .tooltip("Move selected tracks down")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    let mut next_sel = HashSet::new();
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            let len = r.tracks.len();
                                                                            for &pos in sel_dn.iter().rev() {
                                                                                if pos + 1 < len {
                                                                                    r.move_down(pos);
                                                                                    next_sel.insert(pos + 1);
                                                                                } else {
                                                                                    next_sel.insert(pos);
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                    this.audio_routing_selected_tracks = next_sel;
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-preset")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Preset")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_preset {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Preset;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-copy")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Copy")
                                                                .tooltip("Copy audio stream (skipped for downmixed tracks)")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_copy {
                                                                                if let Some(t) = r.tracks.get_mut(pos)
                                                                                    && t.downmix == amc_core::ChannelDownmix::Original
                                                                                {
                                                                                    t.encoding = AudioTrackEncoding::Copy;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac128")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("128k")
                                                                .tooltip("Set selected tracks to AAC 128k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac128 {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac128;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("192k")
                                                                .tooltip("Set selected tracks to AAC 192k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac192;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac256")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("256k")
                                                                .tooltip("Set selected tracks to AAC 256k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac256 {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac256;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac320")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("320k")
                                                                .tooltip("Set selected tracks to AAC 320k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac320 {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac320;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-rm")
                                                                .danger()
                                                                .xsmall()
                                                                .label("Remove")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.audio_routing_selected_tracks.clear();
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_rm {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.enabled = false;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        ),
                                                ),
                                        )
                                    })
                                    .when(mute_all || enabled_routes.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .p_4()
                                                .rounded(design::radius::MD)
                                                .bg(design::surface::SUBSURFACE)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::SUBTLE)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if mute_all {
                                                    "Audio is muted. Toggle Mute Audio off to include output tracks."
                                                } else {
                                                    "No output tracks active. Click + on an Input Track to add it."
                                                }),
                                        )
                                    })
                                    .when(!mute_all, |el| {
                                        el.children(enabled_routes.into_iter().enumerate().map(
                                            |(display_idx, (raw_pos, route))| {
                                                let stream = streams.get(route.source_audio_index);
                                                let label = stream
                                                    .map(|s| {
                                                        s.display_label(
                                                            route.source_audio_index + 1,
                                                        )
                                                    })
                                                    .unwrap_or_else(|| {
                                                        format!(
                                                            "Track {}",
                                                            route.source_audio_index + 1
                                                        )
                                                    });
                                                let details = stream
                                                    .map(|s| s.technical_details())
                                                    .unwrap_or_default();
                                                let downmix_lbl = route.downmix.label();
                                                let is_downmixed =
                                                    route.downmix != amc_core::ChannelDownmix::Original;
                                                let enc_lbl = route.encoding.label();
                                                let mca_lbl = route.mca_override.label();
                                                let mca_elem_lbl = route
                                                    .mca_audio_element
                                                    .map(|e| format!("El: {}", e.short_label()))
                                                    .unwrap_or_else(|| "El: Auto".to_string());
                                                let total_tracks = routing.tracks.len();
                                                let is_row_selected = self
                                                    .audio_routing_selected_tracks
                                                    .contains(&raw_pos);
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "ar-out-row-{raw_pos}"
                                                    )))
                                                    .w_full()
                                                    .px_3()
                                                    .py_2p5()
                                                    .rounded(design::radius::LG)
                                                    .bg(if is_row_selected {
                                                        design::surface::CARD_SELECTED
                                                    } else {
                                                        design::surface::CARD
                                                    })
                                                    .border(design::HAIRLINE)
                                                    .border_color(if is_row_selected {
                                                        design::ring::SELECTED
                                                    } else {
                                                        design::ring::DEFAULT
                                                    })
                                                    .shadow(design::shadow::card())
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                        let mods = ev.modifiers();
                                                        if mods.shift
                                                            && let Some(anchor) = this.audio_routing_last_clicked_track
                                                        {
                                                            let (lo, hi) = if anchor <= raw_pos {
                                                                (anchor, raw_pos)
                                                            } else {
                                                                (raw_pos, anchor)
                                                            };
                                                            for idx in lo..=hi {
                                                                this.audio_routing_selected_tracks.insert(idx);
                                                            }
                                                        } else if mods.platform || mods.control {
                                                            if !this.audio_routing_selected_tracks.remove(&raw_pos) {
                                                                this.audio_routing_selected_tracks.insert(raw_pos);
                                                            }
                                                            this.audio_routing_last_clicked_track = Some(raw_pos);
                                                        } else if this.audio_routing_selected_tracks.len() == 1
                                                            && this.audio_routing_selected_tracks.contains(&raw_pos)
                                                        {
                                                            this.audio_routing_selected_tracks.clear();
                                                            this.audio_routing_last_clicked_track = None;
                                                        } else {
                                                            this.audio_routing_selected_tracks.clear();
                                                            this.audio_routing_selected_tracks.insert(raw_pos);
                                                            this.audio_routing_last_clicked_track = Some(raw_pos);
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2p5()
                                                            // Blue numbered output badge
                                                            .child(
                                                                div()
                                                                    .w(px(22.0))
                                                                    .h(px(22.0))
                                                                    .flex_shrink_0()
                                                                    .rounded(design::radius::PILL)
                                                                    .bg(rgb(0x2563eb))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .text_xs()
                                                                    .font_weight(FontWeight::BOLD)
                                                                    .text_color(rgb(0xffffff))
                                                                    .child(format!(
                                                                        "{}",
                                                                        display_idx + 1
                                                                    )),
                                                            )
                                                            .child(icon(
                                                                AmcIcon::Waveform,
                                                                14.0,
                                                                rgb(0xa1a1aa),
                                                            ))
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
                                                                            .font_weight(
                                                                                FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(fg)
                                                                            .truncate()
                                                                            .child(label),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(muted)
                                                                            .truncate()
                                                                            .child(details),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .flex_shrink_0()
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-dm-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(downmix_lbl)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                r.cycle_downmix(
                                                                                    raw_pos,
                                                                                );
                                                                                // Copy codec is invalid when downmixing channels in FFmpeg
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos)
                                                                                    && t.downmix != amc_core::ChannelDownmix::Original
                                                                                    && t.encoding == AudioTrackEncoding::Copy
                                                                                {
                                                                                    t.encoding = AudioTrackEncoding::Preset;
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-enc-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(enc_lbl)
                                                                .tooltip(if is_downmixed {
                                                                    "Audio codec (Copy disabled while downmixed)"
                                                                } else {
                                                                    "Cycle per-track audio codec"
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                r.cycle_encoding(
                                                                                    raw_pos,
                                                                                );
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos)
                                                                                    && t.downmix != amc_core::ChannelDownmix::Original
                                                                                    && t.encoding == AudioTrackEncoding::Copy
                                                                                {
                                                                                    t.encoding = t.encoding.next();
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-mca-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(mca_lbl)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                r.cycle_mca_override(
                                                                                    raw_pos,
                                                                                )
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-mca-el-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(mca_elem_lbl)
                                                                .tooltip("Cycle broadcast MXF MCA Audio Element (MP / M&E / DX / AD / DVS)")
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                    let all = amc_core::McaStandardAudioElement::ALL;
                                                                                    t.mca_audio_element = match t.mca_audio_element {
                                                                                        None => Some(all[0]),
                                                                                        Some(cur) => {
                                                                                            let idx = all.iter().position(|e| *e == cur).unwrap_or(0);
                                                                                            all.get(idx + 1).copied()
                                                                                        }
                                                                                    };
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .when(total_tracks > 1, |row| {
                                                                row.child(
                                                                    Button::new(
                                                                        SharedString::from(format!(
                                                                            "ar-s-up-{raw_pos}"
                                                                        )),
                                                                    )
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .disabled(raw_pos == 0)
                                                                    .label("↑")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_audio_routing(
                                                                                item_id,
                                                                                |r| r.move_up(raw_pos),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                                .child(
                                                                    Button::new(
                                                                        SharedString::from(format!(
                                                                            "ar-s-dn-{raw_pos}"
                                                                        )),
                                                                    )
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .disabled(
                                                                        raw_pos + 1 >= total_tracks,
                                                                    )
                                                                    .label("↓")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_audio_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    r.move_down(
                                                                                        raw_pos,
                                                                                    )
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                            })
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!(
                                                                            "ar-s-rm-{raw_pos}"
                                                                        ),
                                                                    ))
                                                                    .w(px(24.0))
                                                                    .h(px(24.0))
                                                                    .rounded(design::radius::PILL)
                                                                    .cursor_pointer()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .hover(|s| {
                                                                        s.bg(design::chip::RED.bg)
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_audio_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    r.toggle_track(
                                                                                        raw_pos,
                                                                                    )
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child(icon(
                                                                        AmcIcon::MinusFilled,
                                                                        17.0,
                                                                        rgb(0xef4444),
                                                                    )),
                                                            ),
                                                    )
                                            },
                                        ))
                                    }),
                            ),
                    )
                    .when(!validation_messages.is_empty(), |el| {
                        el.child(design::divider_h()).child(
                            div()
                                .w_full()
                                .px_5()
                                .py_2()
                                .bg(design::surface::SUBSURFACE)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(validation_messages.into_iter().map(|msg| {
                                    let is_warn = msg.starts_with("Warning:");
                                    div()
                                        .text_xs()
                                        .text_color(if is_warn {
                                            design::banner::WARNING.fg
                                        } else {
                                            design::banner::INFO.fg
                                        })
                                        .child(msg)
                                })),
                        )
                    })
                    .child(design::divider_h())
                    // Bottom bar: Reset circle + Close circle (matching SCR-20261210-qdrq)
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("ar-sheet-reset")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(it) = this.find_item_mut(item_id)
                                            && let Some(m) = &it.metadata
                                        {
                                            it.audio_routing = Some(
                                                AudioRoutingConfig::from_streams(&m.audio_streams),
                                            );
                                            cx.notify();
                                        }
                                    }))
                                    .child(icon(AmcIcon::ResetCircle, 14.0, fg)),
                            )
                            .child(
                                div()
                                    .id("ar-sheet-close")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    }))
                                    .child(icon(AmcIcon::Close, 14.0, fg)),
                            ),
                    ),
            )
    }

    /// Floating Quiet modal sheet for Clip Overrides, Comment, Metadata Tags & FFmpeg Command.
    fn render_inspector_sheet(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        div()
            .id("inspector-sheet-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(540.0))
                    .max_w_full()
                    .max_h_full()
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .bg(design::surface::CHROME)
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Clip Overrides & Inspector"),
                            )
                            .child(
                                div()
                                    .id("inspector-sheet-close")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    }))
                                    .child(icon(AmcIcon::Close, 13.0, fg)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(self.render_inspector_panel(cx)),
                    ),
            )
    }

    /// Quiet AffectUI floating popover menu for Queue & Pro Tools (reachable from the Layers capsule).
    fn render_tools_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let has_items = !self.items.is_empty() || !self.groups.is_empty();
        let compact = self.settings.compact_queue_view;
        let active_uploads = self.upload_view.read(cx).active_count();

        let menu_row = |id: &'static str,
                        ic: AmcIcon,
                        ic_color: Rgba,
                        label: String,
                        subtitle: &'static str| {
            div()
                .id(id)
                .w_full()
                .px_2p5()
                .py_1p5()
                .rounded(design::radius::SM)
                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(ic, 14.0, ic_color))
                        .child(div().text_xs().text_color(fg).child(label)),
                )
                .when(!subtitle.is_empty(), |el| {
                    el.child(div().text_xs().text_color(muted).child(subtitle))
                })
        };

        div()
            .id("tools-popover-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_tools_menu = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(52.0))
                    .right(px(140.0))
                    .w(px(264.0))
                    .p_1p5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::popover())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px_2p5()
                            .py_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("IMPORT & QUEUE"),
                    )
                    .child(
                        menu_row(
                            "tm-new-group",
                            AmcIcon::Layers,
                            rgb(0x60a5fa),
                            "New Encoding Group".into(),
                            "",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_tools_menu = false;
                            if !this.is_converting {
                                this.create_group_from_queue_or_picker(window, cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-img-seq",
                            AmcIcon::FilmStack,
                            rgb(0xa5b4fc),
                            "Import Image Sequence…".into(),
                            "",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            this.open_add_image_sequence_dialog(cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-card",
                            AmcIcon::Camera,
                            rgb(0x38bdf8),
                            "Memory Card Import".into(),
                            "XAVC / P2",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            let bins = this.binaries.clone();
                            this.camera_card_view.update(cx, |cv, cx| {
                                cv.sync_binaries(bins, cx);
                            });
                            this.active_page = ActivePage::CameraCard;
                            cx.notify();
                        })),
                    )
                    .child(div().my_1().child(design::divider_h()))
                    .child(
                        div()
                            .px_2p5()
                            .py_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("PRO WORKFLOWS"),
                    )
                    .child(
                        menu_row(
                            "tm-merge",
                            AmcIcon::Timeline,
                            rgb(0x4ade80),
                            "Timeline / Merge".into(),
                            "",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            let bins = this.binaries.clone();
                            let out_dir = this.settings.output_dir.clone();
                            let opts = this.settings.preset_options.clone();
                            let has_clips = this.merge_view.read(cx).has_clips();
                            this.merge_view.update(cx, |mv, cx| {
                                mv.sync_config(bins, out_dir, opts, cx);
                            });
                            if !has_clips && !this.items.is_empty() {
                                this.sync_merge_clips_from_queue(cx);
                            }
                            this.active_page = ActivePage::Merge;
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-analytics",
                            AmcIcon::BarChart,
                            rgb(0x38bdf8),
                            "Audio & Video Analytics".into(),
                            "LUFS / VMAF",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            this.open_analytics_for_item(None, cx);
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-transcribe",
                            AmcIcon::Subtitles,
                            rgb(0xc084fc),
                            "Transcribe & Subtitle OCR".into(),
                            "Whisper",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            this.open_transcription_for_item(None, cx);
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-upload",
                            AmcIcon::CloudUpload,
                            rgb(0x22d3ee),
                            if active_uploads > 0 {
                                format!("Cloud Upload ({active_uploads})")
                            } else {
                                "Cloud Upload (rclone)".into()
                            },
                            "",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            this.active_page = ActivePage::Upload;
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-metadata",
                            AmcIcon::Info,
                            rgb(0x93c5fd),
                            "Metadata Viewer & Compare".into(),
                            "",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            let all_meta_items: Vec<QueueItem> = this
                                .items
                                .iter()
                                .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                                .cloned()
                                .collect();
                            if this.selected_item_ids.len() >= 2 {
                                let ordered: Vec<QueueItemId> = this
                                    .items
                                    .iter()
                                    .filter(|i| this.selected_item_ids.contains(&i.id))
                                    .map(|i| i.id)
                                    .collect();
                                this.metadata_view
                                    .open_for_selection(&ordered, &all_meta_items);
                            } else if let Some(sel) = this
                                .selected_item_id
                                .or_else(|| all_meta_items.first().map(|i| i.id))
                            {
                                this.metadata_view.open_for_item(sel, &all_meta_items);
                            } else {
                                this.metadata_view.open = true;
                            }
                            this.active_page = ActivePage::Metadata;
                            cx.notify();
                        })),
                    )
                    .child(div().my_1().child(design::divider_h()))
                    .child(
                        menu_row(
                            "tm-compact",
                            AmcIcon::Sliders,
                            rgb(0xa1a1aa),
                            if compact {
                                "Compact Queue: On".into()
                            } else {
                                "Compact Queue: Off".into()
                            },
                            "",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.compact_queue_view = !this.settings.compact_queue_view;
                            this.save_settings_safely();
                            this.show_tools_menu = false;
                            cx.notify();
                        })),
                    )
                    .when(has_items && !self.is_converting, |el| {
                        el.child(
                            menu_row(
                                "tm-clear",
                                AmcIcon::Trash,
                                rgb(0xf87171),
                                "Clear Queue".into(),
                                "",
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_tools_menu = false;
                                this.clear_queue(window, cx);
                            })),
                        )
                    })
                    .child(
                        menu_row(
                            "tm-about",
                            AmcIcon::Sparkles,
                            rgb(0xa1a1aa),
                            "About Aagedal Media Converter".into(),
                            "",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            this.show_about_modal = true;
                            cx.notify();
                        })),
                    ),
            )
    }

    fn render_about_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let version = env!("CARGO_PKG_VERSION");

        let tool_badges: Vec<(&str, bool)> = vec![
            ("FFmpeg", self.binaries.ffmpeg.is_some()),
            ("FFprobe", self.binaries.ffprobe.is_some()),
            ("bmxtools", self.binaries.bmxtranswrap.is_some()),
            ("libmpv", self.mpv_preview.read(cx).is_available()),
            ("yt-dlp", self.binaries.yt_dlp.is_some()),
            ("yt-dlp-rs", self.binaries.yt_dlp_rs.is_some()),
            ("AVM (AV2)", self.binaries.avmenc.is_some()),
            ("Whisper", self.binaries.whisper.is_some()),
            ("Tesseract", self.binaries.tesseract.is_some()),
            ("rclone", self.binaries.rclone.is_some()),
        ];

        div()
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_about_modal = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(520.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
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
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Aagedal Media Converter"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("Version {version}  •  Rust + GPUI")),
                                    ),
                            )
                            .child(
                                Button::new("about-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_about_modal = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Cross-platform broadcast & post-production FFmpeg frontend for Linux (Wayland/Vulkan) and macOS (Metal), ported from Aagedal Media Converter (Swift)."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(tool_badges.into_iter().map(|(name, ok)| {
                                let tint = if ok {
                                    design::chip::GREEN
                                } else {
                                    design::chip::NEUTRAL
                                };
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(design::radius::SM)
                                    .text_xs()
                                    .bg(tint.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(tint.border)
                                    .text_color(if ok { Hsla::from(tint.fg) } else { muted })
                                    .child(format!("{name}: {}", if ok { "ok" } else { "—" }))
                            })),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .text_color(muted)
                            .child("Licensed under GPL-3.0-or-later.")
                            .child("Uses FFmpeg, libmpv, BBC bmxtools, AVM, SSIMULACRA2, yt-dlp / yt-dlp-rs, Whisper, Silero VAD, wav2vec2, Tesseract OCR, rclone, and GPUI. Each component is distributed under its respective license."),
                    )
                    // Collapsible Bundled Licenses viewer (Swift AboutView / BundledLicensesView parity)
                    .when(self.show_about_licenses, |el| {
                        const LICENSES: &[(&str, &str, &str)] = &[
                            (
                                "Aagedal Media Converter",
                                "GPL-3.0-or-later",
                                "Copyright © Truls Aagedal and contributors. Distributed under the GNU General Public License v3.0 or later. Full source code and LICENSE text are included with the repository.",
                            ),
                            (
                                "FFmpeg",
                                "GPL-3.0-or-later / LGPL-2.1+",
                                "FFmpeg is a trademark of Fabrice Bellard. Bundled and system FFmpeg binaries provide decoding, filtering, loudness analysis, and encoding under the GNU General Public License v3 (or later).",
                            ),
                            (
                                "libmpv",
                                "GPL-2.0-or-later / LGPL-2.1+",
                                "mpv media player library (https://mpv.io) powers hardware/software frame rendering, JKL shuttle playback, and track selection via dynamic libmpv FFI.",
                            ),
                            (
                                "GPUI / gpui-kit",
                                "Apache-2.0",
                                "GPUI GPU-accelerated desktop UI framework (Zed Industries) and gpui-kit components render the cross-platform Linux (Wayland/Vulkan) and macOS (Metal) interface.",
                            ),
                            (
                                "BBC bmxtools",
                                "BSD-3-Clause",
                                "BBC Research & Development bmx (bmxtranswrap, raw2bmx, mxf2raw) provides broadcast SMPTE OP1a, RDD9, AS-11, and Avid OP-Atom MXF rewrapping and inspection.",
                            ),
                            (
                                "AVM (AV2)",
                                "BSD-3-Clause-Clear",
                                "Alliance for Open Media AVM reference encoder/decoder (`avmenc` / `avmdec`) powers experimental AV2 video encoding with pure-Rust IVF & Matroska muxing.",
                            ),
                            (
                                "Tesseract OCR",
                                "Apache-2.0",
                                "Tesseract OCR engine converts Blu-ray PGS (.sup) and DVD VOBSUB (.idx/.sub) bitmap subtitle streams into UTF-8 SRT files.",
                            ),
                            (
                                "SSIMULACRA2",
                                "BSD-3-Clause",
                                "Perceptual image quality metric (`ssimulacra2_rs` / libjxl SSIMULACRA2) used for sampled perceptual frame quality analytics.",
                            ),
                            (
                                "whisper.cpp & Silero VAD",
                                "MIT / Apache-2.0",
                                "Local speech-to-text transcription and GGML Whisper model inference (Georgi Gerganov / contributors), Silero VAD (MIT), and Candle wav2vec2 CTC forced alignment (Apache-2.0).",
                            ),
                            (
                                "yt-dlp / yt-dlp-rs / rclone",
                                "Unlicense / MIT",
                                "yt-dlp (Unlicense), yt-dlp-rs, and Deno (MIT) handle web media inspection & downloading; rclone (MIT) handles multi-protocol cloud uploads (S3, SFTP, FTP/FTPS, SMB, rclone remotes).",
                            ),
                        ];
                        let sel = self.about_license_idx.min(LICENSES.len() - 1);
                        let (comp_name, comp_lic, comp_body) = LICENSES[sel];
                        el.child(
                            div()
                                .p_2p5()
                                .rounded(design::radius::MD)
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .children(LICENSES.iter().enumerate().map(|(idx, (name, _, _))| {
                                            let b = Button::new(SharedString::from(format!(
                                                "about-lic-{idx}"
                                            )))
                                            .xsmall()
                                            .label(*name);
                                            let b = if idx == sel { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.about_license_idx = idx;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(format!("{comp_name} — {comp_lic}")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(comp_body),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("about-check-updates")
                                    .primary()
                                    .xsmall()
                                    .label("Check for Updates")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_about_modal = false;
                                        this.open_settings_tab(
                                            crate::settings_view::SettingsTab::Tools,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("about-licenses-toggle")
                                    .outline()
                                    .xsmall()
                                    .label(if self.show_about_licenses {
                                        "Hide Licenses"
                                    } else {
                                        "Licenses…"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_about_licenses = !this.show_about_licenses;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("about-open-repo")
                                    .outline()
                                    .xsmall()
                                    .label("GitHub ↗")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.open_url(
                                            "https://github.com/aagedal/aagedal-media-converter-rs",
                                        );
                                    })),
                            )
                            .child(
                                Button::new("about-open-home")
                                    .ghost()
                                    .xsmall()
                                    .label("Homepage ↗")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.open_url("https://mediaconverter.aagedal.me");
                                    })),
                            ),
                    ),
            )
    }

    fn render_preset_quick_select_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;

        div()
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_preset_quick_select = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(680.0))
                    .max_h(px(540.0))
                    .p_4()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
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
                                    .child("Quick-Select Export Preset  (Ctrl+P)"),
                            )
                            .child(
                                Button::new("pqs-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Close [Esc]")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_preset_quick_select = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("pqs-grid-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(self.settings.visible_presets().into_iter().enumerate().map(
                                |(idx, preset)| {
                                    let active = self.selected_preset == preset;
                                    let focused = self.preset_quick_select_index == idx;
                                    let name = preset.resolved_display_name(opts);
                                    let label = if idx < 9 {
                                        format!("[{}] {}", idx + 1, name)
                                    } else if idx == 9 {
                                        format!("[0] {name}")
                                    } else {
                                        name
                                    };
                                    let b = Button::new(("pqs-item", idx)).small().label(label);
                                    let b = if active { b.primary() } else { b.outline() };
                                    div()
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(if focused {
                                            Hsla::from(rgb(0x38bdf8))
                                        } else {
                                            Hsla::transparent_black()
                                        })
                                        .child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_preset(preset, cx);
                                            this.preset_quick_select_index = idx;
                                            this.show_preset_quick_select = false;
                                            cx.notify();
                                        })))
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("↑↓←→ Navigate · Enter Confirm · 1–9, 0 Instant Select · Esc Close"),
                    ),
            )
    }

    /// SwiftUI `PresetOverridePopoverView`: compact per-item (or multi-select batch) preset picker.
    fn render_preset_override_popover(
        &self,
        target: PresetOverrideTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;
        let queue_preset = self.selected_preset;
        let queue_preset_name = queue_preset.resolved_display_name(opts);

        let (heading, current_override) = match target {
            PresetOverrideTarget::Item(id) => {
                let item = self.find_item(id);
                let title = item
                    .map(|i| format!("Preset for {}", i.file_name()))
                    .unwrap_or_else(|| "Preset for This Item".to_string());
                (title, item.and_then(|i| i.preset_override))
            }
            PresetOverrideTarget::Group(gid) => {
                let grp = self.groups.iter().find(|g| g.id == gid);
                let title = grp
                    .map(|g| format!("Preset for \"{}\"", g.name))
                    .unwrap_or_else(|| "Preset for Group".to_string());
                (title, grp.and_then(|g| g.preset))
            }
            PresetOverrideTarget::BatchSelected => (
                format!("Preset for {} Selected Clips", self.selected_item_ids.len()),
                None,
            ),
        };

        div()
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.preset_override_target = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(340.0))
                    .max_h(px(520.0))
                    .p_4()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .truncate()
                                    .child(heading),
                            )
                            .child(
                                Button::new("preset-ovr-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Esc")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.preset_override_target = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Queue preset (clear override) row
                    .child({
                        let is_sel = current_override.is_none()
                            && matches!(target, PresetOverrideTarget::Item(_));
                        div()
                            .id("preset-ovr-queue-default")
                            .px_2p5()
                            .py_1p5()
                            .rounded(design::radius::MD)
                            .bg(if is_sel {
                                design::chip::BLUE.bg
                            } else {
                                design::surface::SUBSURFACE
                            })
                            .border(design::HAIRLINE)
                            .border_color(if is_sel {
                                design::ring::SELECTED
                            } else {
                                design::ring::SUBTLE
                            })
                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_preset_override(target, None, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .text_xs()
                                            .text_color(rgb(0x60a5fa))
                                            .child(if is_sel { "✓" } else { "" }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .child("Use Queue Preset"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(queue_preset_name),
                            )
                    })
                    .child(design::divider_h())
                    .child(
                        div()
                            .id("preset-ovr-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(
                                ExportPreset::ALL
                                    .iter()
                                    .copied()
                                    .filter(|p| {
                                        self.settings.is_preset_visible(*p)
                                            || current_override == Some(*p)
                                            || *p == queue_preset
                                    })
                                    .enumerate()
                                    .map(|(idx, preset)| {
                                        let is_override = current_override == Some(preset);
                                    let is_queue = preset == queue_preset;
                                    let name = preset.resolved_display_name(opts);
                                    div()
                                        .id(SharedString::from(format!("preset-ovr-row-{idx}")))
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(design::radius::SM)
                                        .bg(if is_override {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.apply_preset_override(target, Some(preset), cx);
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .w(px(14.0))
                                                        .text_xs()
                                                        .text_color(rgb(0x60a5fa))
                                                        .child(if is_override { "✓" } else { "" }),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(fg)
                                                        .truncate()
                                                        .child(name),
                                                ),
                                        )
                                        .when(is_queue, |el| {
                                            el.child(
                                                div()
                                                    .px_1p5()
                                                    .py(px(1.0))
                                                    .rounded(design::radius::PILL)
                                                    .bg(design::chip::NEUTRAL.bg)
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Queue"),
                                            )
                                        })
                                },
                            )),
                    ),
            )
    }

    /// SwiftUI `TimecodeView.swift`: per-item SMPTE start timecode modal sheet with
    /// Preserve Source / Manual Override / Disable modes, source TC copy, and drop-frame nudges.
    fn render_timecode_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let source_tc = item
            .and_then(|i| i.metadata.as_ref())
            .and_then(|m| m.timecode.clone());
        let fps = item
            .and_then(|i| i.metadata.as_ref())
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64());
        let current_mode = item
            .and_then(|i| i.metadata_edits.as_ref())
            .map(|e| e.effective_timecode_mode())
            .unwrap_or(TimecodeMode::PreserveSource);
        let tc_error = self.tc_sheet_error.clone();

        div()
            .id("tc-sheet-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    this.tc_sheet_error = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(460.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Timecode Configuration"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(format!(
                                                "{file_name}{}",
                                                fps.map(|r| format!("  •  {r:.3} fps"))
                                                    .unwrap_or_default()
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("tc-sheet-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Done")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        this.tc_sheet_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(design::divider_h())
                    // 3-way Mode selector
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .children(TimecodeMode::ALL.iter().copied().map(|mode| {
                                let is_sel = current_mode == mode;
                                let b = Button::new(SharedString::from(format!(
                                    "tc-mode-{mode:?}"
                                )))
                                .xsmall()
                                .label(mode.label());
                                let b = if is_sel { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, window, cx| {
                                    this.tc_sheet_error = None;
                                    let current_val =
                                        this.tc_sheet_input.read(cx).value().trim().to_string();
                                    let mut sync_val: Option<String> = None;
                                    if let Some(it) = this.find_item_mut(item_id) {
                                        let edits = it
                                            .metadata_edits
                                            .get_or_insert_with(MetadataEdits::default);
                                        edits.timecode_mode = mode;
                                        if mode != TimecodeMode::Manual {
                                            edits.timecode_override = None;
                                        } else {
                                            let val = if validate_timecode(&current_val) {
                                                current_val
                                            } else {
                                                "01:00:00:00".to_string()
                                            };
                                            edits.timecode_override = Some(val.clone());
                                            sync_val = Some(val);
                                        }
                                    }
                                    if let Some(val) = sync_val {
                                        this.syncing_output_input = true;
                                        this.tc_sheet_input.update(cx, |inp, cx| {
                                            inp.set_value(val, window, cx);
                                        });
                                        this.syncing_output_input = false;
                                    }
                                    this.persist_last_session();
                                    cx.notify();
                                }))
                            })),
                    )
                    // Source Timecode readout + Copy into manual field
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::MD)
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
                                    .text_color(muted)
                                    .child(match source_tc.as_deref() {
                                        Some(tc) => format!("Source Timecode: {tc}"),
                                        None => "Source Timecode: None detected".to_string(),
                                    }),
                            )
                            .when_some(source_tc.clone(), |row, src| {
                                row.child(
                                    Button::new("tc-copy-source")
                                        .ghost()
                                        .xsmall()
                                        .label("Copy to Manual")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let val = src.clone();
                                            this.syncing_output_input = true;
                                            this.tc_sheet_input.update(cx, |inp, cx| {
                                                inp.set_value(val.clone(), window, cx);
                                            });
                                            this.syncing_output_input = false;
                                            this.apply_tc_sheet_value(item_id, val, cx);
                                        })),
                                )
                            }),
                    )
                    // Manual input + drop-frame-aware nudge buttons
                    .when(current_mode == TimecodeMode::Manual, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .child(Input::new(&self.tc_sheet_input).small()),
                                        )
                                        .children(
                                            [(-10i64, "-10f"), (-1, "-1f"), (1, "+1f"), (10, "+10f")]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(idx, (delta, lbl))| {
                                                    Button::new(("tc-nudge", idx))
                                                        .outline()
                                                        .xsmall()
                                                        .label(lbl)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.step_tc_sheet(
                                                                    item_id, delta, window, cx,
                                                                );
                                                            },
                                                        ))
                                                }),
                                        ),
                                )
                                .when_some(tc_error, |col, err| {
                                    col.child(
                                        div()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(design::radius::SM)
                                            .bg(design::banner::DANGER.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::banner::DANGER.border)
                                            .text_xs()
                                            .text_color(design::banner::DANGER.fg)
                                            .child(err),
                                    )
                                }),
                        )
                    })
                    .when(current_mode == TimecodeMode::Disable, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Start timecode metadata and QuickTime tmcd tracks will be omitted from the exported file."),
                        )
                    }),
            )
    }

    fn open_metadata_popover(
        &mut self,
        item_id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_item_id = Some(item_id);
        self.show_tools_menu = false;
        self.show_preset_drawer = false;
        self.context_menu = None;
        let (title, artist, comment, desc) = self
            .find_item(item_id)
            .map(|it| {
                let ed = it.metadata_edits.as_ref();
                let src = it.metadata.as_ref();
                let title = ed
                    .and_then(|e| e.title.clone())
                    .or_else(|| src.and_then(|m| m.title.clone()))
                    .unwrap_or_default();
                let artist = ed.and_then(|e| e.artist.clone()).unwrap_or_default();
                let comment = it
                    .comment
                    .clone()
                    .or_else(|| ed.and_then(|e| e.comment.clone()))
                    .or_else(|| src.and_then(|m| m.comment.clone()))
                    .unwrap_or_default();
                let desc = ed.and_then(|e| e.description.clone()).unwrap_or_default();
                (title, artist, comment, desc)
            })
            .unwrap_or_default();
        self.syncing_output_input = true;
        self.meta_title_input
            .update(cx, |i, cx| i.set_value(title, window, cx));
        self.meta_artist_input
            .update(cx, |i, cx| i.set_value(artist, window, cx));
        self.meta_comment_input
            .update(cx, |i, cx| i.set_value(comment, window, cx));
        self.meta_desc_input
            .update(cx, |i, cx| i.set_value(desc, window, cx));
        self.syncing_output_input = false;
        self.active_sheet = Some(ActiveSheet::MetadataPopover(item_id));
        cx.notify();
    }

    fn pick_waveform_bg_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Waveform Video Background Image")
                        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "tif", "tiff"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(it) = view.find_item_mut(item_id) {
                        it.waveform_background_image = Some(path.clone());
                        it.waveform_video_enabled = true;
                    }
                    view.status_notice = Some(format!(
                        "Set waveform background image: {}",
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("image")
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// SwiftUI `MetadataEditorPopoverView`: tabbed per-item Comment / Description / Title / Artist
    /// editor with master Write toggle, per-field Write/Preserve toggle, Source URL display, and
    /// live Output Comment preview.
    fn render_metadata_popover_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".into());
        let edits = item
            .and_then(|i| i.metadata_edits.clone())
            .unwrap_or_default();
        let write_master = edits.write_edited_metadata;
        let include_date = item.is_some_and(|i| i.include_date_tag);
        let source_url = item.and_then(|i| i.source_url.clone());
        let date_ymd = amc_core::format_utc_timestamp(now_utc_secs())
            .chars()
            .take(10)
            .collect::<String>();
        let raw_comment = item
            .and_then(|i| i.comment.as_deref())
            .or(edits.comment.as_deref());
        let live_comment_preview = self
            .settings
            .comment_settings
            .format_comment(raw_comment, include_date, &date_ymd)
            .unwrap_or_else(|| "(empty — preserves source unless explicitly cleared)".into());

        let active_tab = self.meta_popover_tab;
        let field_write_state = match active_tab {
            MetadataPopoverTab::Comment => edits.write_comment,
            MetadataPopoverTab::Description => edits.write_description,
            MetadataPopoverTab::Title => edits.write_title,
            MetadataPopoverTab::Artist => edits.write_artist,
        };
        let field_write_label = match field_write_state {
            None => "Field Policy: Auto (Write if non-empty)",
            Some(true) => "Field Policy: Always Write (Clears if empty)",
            Some(false) => "Field Policy: Preserve Source Tag",
        };

        div()
            .id("meta-popover-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_sheet = None;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(540.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .child("Metadata Tag Editor"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(file_name),
                                    ),
                            )
                            .child({
                                let b = Button::new("mp-master-write").xsmall().label(
                                    if write_master {
                                        "Write Edited Tags: On"
                                    } else {
                                        "Write Edited Tags: Off"
                                    },
                                );
                                let b = if write_master { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(it) = this.find_item_mut(item_id) {
                                        let e = it
                                            .metadata_edits
                                            .get_or_insert_with(MetadataEdits::default);
                                        e.write_edited_metadata = !e.write_edited_metadata;
                                    }
                                    cx.notify();
                                }))
                            }),
                    )
                    // Tab bar: Comment / Description / Title / Artist
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .children(MetadataPopoverTab::ALL.iter().copied().map(|tab| {
                                let active = tab == active_tab;
                                let b = Button::new(SharedString::from(format!("mp-tab-{tab:?}")))
                                    .xsmall()
                                    .label(tab.label());
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.meta_popover_tab = tab;
                                    cx.notify();
                                }))
                            })),
                    )
                    // Active field input + per-field policy toggle
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(match active_tab {
                                MetadataPopoverTab::Comment => {
                                    Input::new(&self.meta_comment_input).small().into_any_element()
                                }
                                MetadataPopoverTab::Description => {
                                    Input::new(&self.meta_desc_input).small().into_any_element()
                                }
                                MetadataPopoverTab::Title => {
                                    Input::new(&self.meta_title_input).small().into_any_element()
                                }
                                MetadataPopoverTab::Artist => {
                                    Input::new(&self.meta_artist_input).small().into_any_element()
                                }
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        Button::new("mp-field-policy")
                                            .outline()
                                            .xsmall()
                                            .label(field_write_label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(item_id) {
                                                    let e = it
                                                        .metadata_edits
                                                        .get_or_insert_with(MetadataEdits::default);
                                                    let slot = match active_tab {
                                                        MetadataPopoverTab::Comment => {
                                                            &mut e.write_comment
                                                        }
                                                        MetadataPopoverTab::Description => {
                                                            &mut e.write_description
                                                        }
                                                        MetadataPopoverTab::Title => {
                                                            &mut e.write_title
                                                        }
                                                        MetadataPopoverTab::Artist => {
                                                            &mut e.write_artist
                                                        }
                                                    };
                                                    *slot = match *slot {
                                                        None => Some(true),
                                                        Some(true) => Some(false),
                                                        Some(false) => None,
                                                    };
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .when(active_tab == MetadataPopoverTab::Comment, |row| {
                                        let b = Button::new("mp-date-tag").xsmall().label(
                                            if include_date {
                                                "Date Tag: On"
                                            } else {
                                                "Date Tag: Off"
                                            },
                                        );
                                        let b = if include_date { b.primary() } else { b.ghost() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.include_date_tag = !it.include_date_tag;
                                            }
                                            cx.notify();
                                        })))
                                    }),
                            ),
                    )
                    // Live Output Comment preview box
                    .child(
                        div()
                            .p_2p5()
                            .rounded(design::radius::MD)
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Output Comment Preview (with prefix / date tag / suffix):"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x93c5fd))
                                    .child(live_comment_preview),
                            ),
                    )
                    .when_some(source_url, |el, url| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(format!("Source URL: {url}")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("mp-done")
                                    .primary()
                                    .small()
                                    .label("Done")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        this.persist_last_session();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `TrackPickerSheet` modal for picking an audio track (Whisper transcription) or
    /// bitmap subtitle track (PGS/VOBSUB OCR) on a specific queue item.
    fn render_track_picker_sheet(
        &self,
        item_id: QueueItemId,
        mode: TrackPickerMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let (title, message) = match mode {
            TrackPickerMode::WhisperAudio => (
                "Select Audio Track for Transcription",
                format!("Choose which audio stream in {file_name} Whisper should transcribe."),
            ),
            TrackPickerMode::BitmapOcr => (
                "Select Bitmap Subtitle Track for OCR",
                format!("Choose which PGS/VOBSUB track in {file_name} Tesseract should OCR to SRT."),
            ),
        };

        let mut rows: Vec<(Option<usize>, String, bool)> = Vec::new();
        if let Some(it) = item {
            match mode {
                TrackPickerMode::WhisperAudio => {
                    rows.push((
                        None,
                        "Default (First Audio Stream)".to_string(),
                        it.selected_audio_stream_index.is_none(),
                    ));
                    if let Some(meta) = &it.metadata {
                        for (idx, a) in meta.audio_streams.iter().enumerate() {
                            let mut parts = vec![format!("Track {}", idx + 1)];
                            if let Some(lang) = a.language.as_deref().filter(|s| !s.trim().is_empty()) {
                                parts.push(lang.to_uppercase());
                            }
                            if let Some(t) = a.title.as_deref().filter(|s| !s.trim().is_empty()) {
                                parts.push(t.to_string());
                            }
                            if let Some(ch) = a.channels {
                                parts.push(format!("{ch}ch"));
                            }
                            if let Some(codec) = a.codec.as_deref() {
                                parts.push(codec.to_string());
                            }
                            rows.push((
                                Some(idx),
                                parts.join(" · "),
                                it.selected_audio_stream_index == Some(idx),
                            ));
                        }
                    }
                }
                TrackPickerMode::BitmapOcr => {
                    if let Some(meta) = &it.metadata {
                        for (sub_idx, s) in meta.subtitle_streams.iter().enumerate() {
                            let Some(codec) = s.codec.as_deref() else {
                                continue;
                            };
                            if !is_bitmap_subtitle_codec(codec) {
                                continue;
                            }
                            let mut parts = vec![format!("Subtitle #{}", sub_idx + 1)];
                            if let Some(lang) = s.language.as_deref().filter(|l| !l.trim().is_empty()) {
                                parts.push(lang.to_uppercase());
                            }
                            if let Some(t) = s.title.as_deref().filter(|t| !t.trim().is_empty()) {
                                parts.push(t.to_string());
                            }
                            parts.push(codec.to_string());
                            rows.push((
                                Some(sub_idx),
                                parts.join(" · "),
                                it.selected_bitmap_subtitle_stream_index == Some(sub_idx),
                            ));
                        }
                    }
                }
            }
        }

        div()
            .id("track-picker-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_sheet = None;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(420.0))
                    .max_h(px(480.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px_5()
                            .py_3()
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(title),
                            )
                            .child(div().text_xs().text_color(muted).child(message)),
                    )
                    .child(
                        div()
                            .id("track-picker-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(rows.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p_3()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("No matching tracks detected on this clip."),
                                )
                            })
                            .children(rows.into_iter().enumerate().map(|(i, (idx_opt, label, selected))| {
                                let btn = Button::new(SharedString::from(format!("tp-row-{i}")))
                                    .small()
                                    .label(if selected {
                                        format!("✓  {label}")
                                    } else {
                                        label
                                    });
                                let btn = if selected { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(it) = this.find_item_mut(item_id) {
                                        match mode {
                                            TrackPickerMode::WhisperAudio => {
                                                it.selected_audio_stream_index = idx_opt;
                                                it.subtitle_method = SubtitleConversionMethod::Whisper;
                                                it.auto_transcribe = true;
                                            }
                                            TrackPickerMode::BitmapOcr => {
                                                it.selected_bitmap_subtitle_stream_index = idx_opt;
                                                it.subtitle_method = SubtitleConversionMethod::BitmapOcr;
                                                it.auto_transcribe = true;
                                            }
                                        }
                                    }
                                    this.active_sheet = None;
                                    this.persist_last_session();
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .px_4()
                            .py_2p5()
                            .border_t(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("tp-cancel")
                                    .ghost()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `VideoFileCellView` Error Details diagnostic modal with Copy Diagnostics button.
    fn render_error_details_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Failed Item".to_string());
        let source_path = item
            .map(|i| i.source_path.display().to_string())
            .unwrap_or_default();
        // Aggregate errors across all stages (conversion, subtitle, upload, analytics) matching Swift `QueueFailureDiagnostics`.
        let mut stage_errors: Vec<String> = Vec::new();
        if let Some(it) = item {
            if let Some(err) = &it.error_message {
                stage_errors.push(format!("[Conversion] {err}"));
            }
            if let FollowUpStatus::Failed(msg) = &it.subtitle_status {
                stage_errors.push(format!("[Subtitles] {msg}"));
            }
            if let FollowUpStatus::Failed(msg) = &it.upload_status {
                stage_errors.push(format!("[Upload] {msg}"));
            }
            if let FollowUpStatus::Failed(msg) = &it.analytics_status {
                stage_errors.push(format!("[Analytics] {msg}"));
            }
        }
        let error_text = if stage_errors.is_empty() {
            "Unknown conversion error.".to_string()
        } else {
            stage_errors.join("\n\n")
        };
        let eff_preset = item
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let preset_name = eff_preset.resolved_display_name(&self.settings.preset_options);
        let redacted_error = redact_diagnostic_text(&error_text);
        let redacted_path = redact_diagnostic_text(&source_path);
        let diag_report = format!(
            "Aagedal Media Converter v{} ({}/{})\nFile: {file_name}\nPath: {redacted_path}\nPreset: {preset_name}\nErrors:\n{redacted_error}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let diag_copy = diag_report.clone();

        div()
            .id("err-details-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(560.0))
                    .max_h(px(480.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DANGER)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xfca5a5))
                                    .child(format!("Error Details — {file_name}")),
                            )
                            .child(
                                Button::new("err-details-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("err-details-scroll")
                            .flex_1()
                            .max_h(px(300.0))
                            .p_3()
                            .rounded(design::radius::MD)
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .overflow_y_scroll()
                            .text_xs()
                            .text_color(fg)
                            .child(diag_report),
                    )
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
                                    .child("Copy diagnostics to share in a bug report."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("err-details-copy")
                                            .outline()
                                            .xsmall()
                                            .label("Copy Diagnostics")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    diag_copy.clone(),
                                                ));
                                                this.status_notice =
                                                    Some("Copied error diagnostics to clipboard.".into());
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("err-details-reset")
                                            .primary()
                                            .xsmall()
                                            .label("Reset Item")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let clear_edits = this.settings.reset_clears_edits;
                                                if let Some(it) = this.find_item_mut(item_id) {
                                                    Self::reset_item_with_policy(it, clear_edits);
                                                }
                                                this.active_sheet = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
    }

    /// SwiftUI confirmation modal for destructive queue actions (Clear Queue, Delete Group).
    fn render_confirm_modal(
        &self,
        action: ConfirmAction,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let (title, body, confirm_label) = match action {
            ConfirmAction::ClearQueue => (
                "Clear Queue?".to_string(),
                format!(
                    "Remove all {} clip(s) and {} group(s) from the encoding queue? Source files on disk will not be deleted.",
                    self.items.len(),
                    self.groups.len()
                ),
                "Clear All",
            ),
            ConfirmAction::DeleteGroup(gid) => {
                let grp = self.groups.iter().find(|g| g.id == gid);
                let name = grp.map(|g| g.name.as_str()).unwrap_or("Group");
                let count = grp.map(|g| g.items.len()).unwrap_or(0);
                (
                    format!("Delete Group \"{name}\"?"),
                    format!(
                        "Remove this encoding group and its {count} clip(s) from the queue? Use Ungroup instead to keep clips in the queue."
                    ),
                    "Delete Group",
                )
            }
            ConfirmAction::QuitWhileEncoding => (
                "Encoding in Progress".to_string(),
                "Active media conversions are still running. Quitting now will cancel them and discard incomplete output files.".to_string(),
                "Stop & Quit",
            ),
        };

        div()
            .id("confirm-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.confirm_action = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(420.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::BOLD)
                            .text_color(fg)
                            .child(title),
                    )
                    .child(div().text_xs().text_color(muted).child(body))
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("confirm-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_action = None;
                                        cx.notify();
                                    })),
                            )
                            .when_some(
                                match action {
                                    ConfirmAction::DeleteGroup(gid) => Some(gid),
                                    _ => None,
                                },
                                |row, gid| {
                                    row.child(
                                        Button::new("confirm-ungroup-instead")
                                            .outline()
                                            .xsmall()
                                            .label("Ungroup Instead")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_action = None;
                                                if let Some(pos) =
                                                    this.groups.iter().position(|g| g.id == gid)
                                                {
                                                    let grp = this.groups.remove(pos);
                                                    let was_seq = grp.sequential_naming_enabled;
                                                    if this.selected_group_id == Some(gid) {
                                                        this.selected_group_id = None;
                                                    }
                                                    for mut item in grp.items {
                                                        if was_seq {
                                                            item.custom_output_stem = None;
                                                        }
                                                        this.items.push(item);
                                                    }
                                                    this.persist_last_session();
                                                }
                                                cx.notify();
                                            })),
                                    )
                                },
                            )
                            .child(
                                Button::new("confirm-proceed")
                                    .danger()
                                    .xsmall()
                                    .label(confirm_label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.confirm_action = None;
                                        match action {
                                            ConfirmAction::ClearQueue => {
                                                this.clear_queue_confirmed(window, cx);
                                            }
                                            ConfirmAction::DeleteGroup(gid) => {
                                                this.delete_group_confirmed(gid, window, cx);
                                            }
                                            ConfirmAction::QuitWhileEncoding => {
                                                this.cancel_conversion(cx);
                                                cx.quit();
                                            }
                                        }
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `VideoFileCellView+Actions.swift` & `EncodingGroupHeaderCellView.swift`:
    /// Floating Quiet right-click context menu anchored at cursor position.
    fn render_queue_context_menu(
        &self,
        menu: QueueContextMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let pos = match menu {
            QueueContextMenu::Item { position, .. } | QueueContextMenu::Group { position, .. } => {
                position
            }
        };
        let x = f32::from(pos.x).clamp(8.0, 760.0);
        let y = f32::from(pos.y).clamp(8.0, 360.0);

        type ContextMenuCallback =
            Box<dyn Fn(&mut ConverterAppView, &mut Window, &mut Context<ConverterAppView>)>;
        let menu_row = |id: &'static str,
                        label: String,
                        danger: bool,
                        on_click: ContextMenuCallback|
         -> AnyElement {
            div()
                .id(id)
                .w_full()
                .px_2p5()
                .py(px(5.0))
                .rounded(design::radius::SM)
                .hover(move |s| {
                    if danger {
                        s.bg(design::chip::RED.bg)
                    } else {
                        s.bg(design::surface::CAPSULE_HOVER)
                    }
                })
                .cursor_pointer()
                .text_xs()
                .text_color(if danger { Hsla::from(rgb(0xfca5a5)) } else { fg })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.context_menu = None;
                    on_click(this, window, cx);
                }))
                .child(label)
                .into_any_element()
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        match menu {
            QueueContextMenu::Item { id, .. } => {
                if let Some(item) = self.find_item(id) {
                    let is_converting = item.status == ConversionStatus::Converting;
                    let is_done = item.status == ConversionStatus::Done;
                    let is_failed = item.status == ConversionStatus::Failed;
                    let is_terminal = item.status.is_terminal();
                    let eff_preset = item.effective_preset(self.selected_preset);
                    let src_path = item.source_path.clone();
                    let out_path = item.output_path.clone();
                    let upload_src = item.upload_source_file;
                    let sidecar_srt = out_path
                        .as_ref()
                        .map(|p| p.with_extension("srt"))
                        .filter(|p| p.is_file())
                        .or_else(|| {
                            let s = src_path.with_extension("srt");
                            s.is_file().then_some(s)
                        });
                    let multi_count = if self.selected_item_ids.contains(&id)
                        && self.selected_item_ids.len() >= 2
                    {
                        self.selected_item_ids.len()
                    } else {
                        1
                    };

                    if item.status == ConversionStatus::Waiting && !self.is_converting {
                        rows.push(menu_row(
                            "ctx-encode-item",
                            "▶ Encode This Item".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                this.start_single_item_conversion(id, cx);
                            }),
                        ));
                    }
                    rows.push(menu_row(
                        "ctx-preview",
                        "Preview / Trim & Crop…".into(),
                        false,
                        Box::new(move |this, window, cx| this.preview_item(id, window, cx)),
                    ));
                    rows.push(menu_row(
                        "ctx-fullscreen",
                        "Play in Fullscreen Player".into(),
                        false,
                        Box::new(move |this, _, cx| this.open_fullscreen_player(id, cx)),
                    ));
                    rows.push(menu_row(
                        "ctx-metadata",
                        "Inspect Metadata…".into(),
                        false,
                        Box::new(move |this, _, cx| {
                            let all_items: Vec<QueueItem> = this
                                .items
                                .iter()
                                .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                                .cloned()
                                .collect();
                            this.metadata_view.open_for_item(id, &all_items);
                            this.active_page = ActivePage::Metadata;
                            cx.notify();
                        }),
                    ));
                    rows.push(design::divider_h().into_any_element());
                    rows.push(menu_row(
                        "ctx-preset",
                        "Preset Override…".into(),
                        false,
                        Box::new(move |this, _, cx| {
                            this.preset_override_target = Some(PresetOverrideTarget::Item(id));
                            cx.notify();
                        }),
                    ));
                    if eff_preset.supports_recursive_encoding() {
                        let cur_gens = self
                            .find_item(id)
                            .and_then(|i| i.recursive_generations);
                        let gen_lbl = match cur_gens {
                            Some(n) => format!("Recursive Encode: ×{n} (cycle)"),
                            None => "Recursive Encode: Off (cycle ×2–×100)".to_string(),
                        };
                        rows.push(menu_row(
                            "ctx-recursive",
                            gen_lbl,
                            false,
                            Box::new(move |this, _, cx| {
                                if let Some(it) = this.find_item_mut(id) {
                                    it.recursive_generations = match it.recursive_generations {
                                        None => Some(2),
                                        Some(2) => Some(3),
                                        Some(3) => Some(5),
                                        Some(5) => Some(10),
                                        Some(10) => Some(25),
                                        Some(25) => Some(50),
                                        Some(50) => Some(100),
                                        _ => None,
                                    };
                                    let msg = match it.recursive_generations {
                                        Some(n) => format!("Recursive encoding set to ×{n} generations."),
                                        None => "Recursive encoding disabled.".to_string(),
                                    };
                                    this.status_notice = Some(msg);
                                }
                                this.persist_last_session();
                                cx.notify();
                            }),
                        ));
                    }
                    rows.push(menu_row(
                        "ctx-timecode",
                        "Timecode Configuration…".into(),
                        false,
                        Box::new(move |this, window, cx| this.open_timecode_sheet(id, window, cx)),
                    ));
                    rows.push(menu_row(
                        "ctx-audio",
                        "Audio Track Routing…".into(),
                        false,
                        Box::new(move |this, window, cx| {
                            this.open_audio_routing_sheet(id, window, cx);
                        }),
                    ));
                    rows.push(menu_row(
                        "ctx-inspector",
                        "Adjustments & Inspector…".into(),
                        false,
                        Box::new(move |this, window, cx| {
                            this.open_inspector_sheet(id, window, cx);
                        }),
                    ));
                    if matches!(eff_preset, ExportPreset::Dcp | ExportPreset::Imf) {
                        rows.push(menu_row(
                            "ctx-pkg-meta",
                            format!("{} Metadata…", eff_preset.display_name()),
                            false,
                            Box::new(move |this, window, cx| {
                                this.open_package_metadata_for_item(id, window, cx);
                            }),
                        ));
                    }
                    rows.push(menu_row(
                        "ctx-sub",
                        "Attach Subtitle File…".into(),
                        false,
                        Box::new(move |this, _, cx| this.pick_subtitle_for_item(id, cx)),
                    ));
                    let (audio_count, bitmap_sub_count, sub_method) = self
                        .find_item(id)
                        .map(|i| {
                            let ac = i
                                .metadata
                                .as_ref()
                                .map(|m| m.audio_streams.len())
                                .unwrap_or(0);
                            let bc = i
                                .metadata
                                .as_ref()
                                .map(|m| {
                                    m.subtitle_streams
                                        .iter()
                                        .filter(|s| {
                                            s.codec
                                                .as_deref()
                                                .is_some_and(is_bitmap_subtitle_codec)
                                        })
                                        .count()
                                })
                                .unwrap_or(0);
                            (ac, bc, i.subtitle_method)
                        })
                        .unwrap_or((0, 0, SubtitleConversionMethod::Whisper));
                    if audio_count > 1 {
                        rows.push(menu_row(
                            "ctx-pick-audio-trk",
                            "Select Transcription Audio Track…".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                this.active_sheet =
                                    Some(ActiveSheet::TrackPicker(id, TrackPickerMode::WhisperAudio));
                                cx.notify();
                            }),
                        ));
                    }
                    if bitmap_sub_count > 0 {
                        rows.push(menu_row(
                            "ctx-pick-ocr-trk",
                            "Select Bitmap Subtitle Track (OCR)…".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                this.active_sheet =
                                    Some(ActiveSheet::TrackPicker(id, TrackPickerMode::BitmapOcr));
                                cx.notify();
                            }),
                        ));
                        rows.push(menu_row(
                            "ctx-toggle-sub-method",
                            format!(
                                "Post-Encode Subtitles: {} (Click to Switch)",
                                sub_method.short_label()
                            ),
                            false,
                            Box::new(move |this, _, cx| {
                                if let Some(item) = this.find_item_mut(id) {
                                    item.subtitle_method = match item.subtitle_method {
                                        SubtitleConversionMethod::Whisper => {
                                            SubtitleConversionMethod::BitmapOcr
                                        }
                                        SubtitleConversionMethod::BitmapOcr => {
                                            SubtitleConversionMethod::Whisper
                                        }
                                    };
                                    item.auto_transcribe = true;
                                }
                                cx.notify();
                            }),
                        ));
                    }
                    rows.push(menu_row(
                        "ctx-upload-src",
                        if upload_src {
                            "✓ Upload Original Source File".into()
                        } else {
                            "Upload Original Source File".into()
                        },
                        false,
                        Box::new(move |this, _, cx| {
                            if let Some(item) = this.find_item_mut(id) {
                                item.upload_source_file = !item.upload_source_file;
                                if item.upload_source_file {
                                    item.auto_upload = true;
                                }
                                this.persist_last_session();
                                cx.notify();
                            }
                        }),
                    ));
                    if let Some(srt_path) = sidecar_srt {
                        rows.push(menu_row(
                            "ctx-show-srt",
                            "Show Subtitle File in File Manager".into(),
                            false,
                            Box::new(move |_, _, _| {
                                Self::reveal_path_on_disk(&srt_path);
                            }),
                        ));
                    }
                    rows.push(design::divider_h().into_any_element());
                    if !is_converting {
                        rows.push(menu_row(
                            "ctx-rename",
                            "Rename Output…".into(),
                            false,
                            Box::new(move |this, window, cx| {
                                this.start_inline_rename_item(id, window, cx);
                            }),
                        ));
                    }
                    rows.push(menu_row(
                        "ctx-show-src",
                        "Reveal Source in File Manager".into(),
                        false,
                        Box::new(move |_, _, _| {
                            Self::reveal_path_on_disk(&src_path);
                        }),
                    ));
                    if is_done && let Some(out) = out_path {
                        rows.push(menu_row(
                            "ctx-show-out",
                            "Reveal Output in File Manager".into(),
                            false,
                            Box::new(move |_, _, _| {
                                Self::reveal_path_on_disk(&out);
                            }),
                        ));
                    }
                    if is_failed {
                        rows.push(menu_row(
                            "ctx-err-details",
                            "View Error Diagnostics…".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                this.active_sheet = Some(ActiveSheet::ErrorDetails(id));
                                cx.notify();
                            }),
                        ));
                    }
                    if !is_converting {
                        rows.push(menu_row(
                            "ctx-group",
                            if multi_count > 1 {
                                format!("Move {multi_count} Selected to New Group")
                            } else {
                                "Move to New Encoding Group".into()
                            },
                            false,
                            Box::new(move |this, window, cx| {
                                if !this.selected_item_ids.contains(&id) {
                                    this.selected_item_ids.clear();
                                    this.selected_item_ids.insert(id);
                                }
                                this.group_selected_items(window, cx);
                            }),
                        ));
                    }
                    if is_terminal {
                        rows.push(menu_row(
                            "ctx-reset",
                            "Reset Status".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                let clear_edits = this.settings.reset_clears_edits;
                                if let Some(it) = this.find_item_mut(id) {
                                    Self::reset_item_with_policy(it, clear_edits);
                                }
                                cx.notify();
                            }),
                        ));
                    }
                    if !is_converting {
                        rows.push(design::divider_h().into_any_element());
                        rows.push(menu_row(
                            "ctx-remove",
                            "Remove from Queue".into(),
                            true,
                            Box::new(move |this, window, cx| {
                                this.items.retain(|i| i.id != id);
                                this.thumbnails.remove(&id);
                                this.selected_item_ids.remove(&id);
                                if this.selected_item_id == Some(id) {
                                    this.selected_item_id = this.items.first().map(|i| i.id);
                                    if let Some(next) = this.selected_item_id {
                                        this.select_item(next, window, cx);
                                    } else {
                                        this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                        this.clear_inspector_inputs(window, cx);
                                    }
                                }
                                this.persist_last_session();
                                cx.notify();
                            }),
                        ));
                    }
                }
            }
            QueueContextMenu::Group { id: gid, .. } => {
                if let Some(grp) = self.groups.iter().find(|g| g.id == gid) {
                    let is_busy = grp.effective_status() == ConversionStatus::Converting;
                    if grp.has_waiting_work() && !self.is_converting {
                        rows.push(menu_row(
                            "gctx-encode",
                            "▶ Encode Group".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                this.start_single_group_conversion(gid, cx);
                            }),
                        ));
                    }
                    rows.push(menu_row(
                        "gctx-timeline",
                        "Open in Merge / Stitching Timeline".into(),
                        false,
                        Box::new(move |this, window, cx| {
                            this.open_group_in_timeline(gid, window, cx);
                        }),
                    ));
                    rows.push(menu_row(
                        "gctx-preset",
                        "Preset Override…".into(),
                        false,
                        Box::new(move |this, _, cx| {
                            this.preset_override_target = Some(PresetOverrideTarget::Group(gid));
                            cx.notify();
                        }),
                    ));
                    if !is_busy {
                        rows.push(menu_row(
                            "gctx-rename",
                            "Rename Group…".into(),
                            false,
                            Box::new(move |this, window, cx| {
                                this.start_inline_rename_group(gid, window, cx);
                            }),
                        ));
                        rows.push(menu_row(
                            "gctx-add",
                            "Add Files to Group…".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                this.open_add_files_to_group_dialog(gid, cx);
                            }),
                        ));
                        rows.push(menu_row(
                            "gctx-sort",
                            "Sort Clips".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                    let next = g
                                        .last_sort_mode
                                        .map(GroupSortMode::next)
                                        .unwrap_or(GroupSortMode::NameAsc);
                                    g.sort_items(next);
                                    this.status_notice = Some(format!(
                                        "Sorted \"{}\" by {}.",
                                        g.name,
                                        next.label()
                                    ));
                                    cx.notify();
                                }
                            }),
                        ));
                        rows.push(design::divider_h().into_any_element());
                        rows.push(menu_row(
                            "gctx-reset",
                            "Reset Group".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                    g.reset();
                                    cx.notify();
                                }
                            }),
                        ));
                        rows.push(menu_row(
                            "gctx-ungroup",
                            "Ungroup Clips".into(),
                            false,
                            Box::new(move |this, _, cx| {
                                if let Some(pos) = this.groups.iter().position(|g| g.id == gid) {
                                    let grp = this.groups.remove(pos);
                                    let was_seq = grp.sequential_naming_enabled;
                                    if this.selected_group_id == Some(gid) {
                                        this.selected_group_id = None;
                                    }
                                    for mut item in grp.items {
                                        if was_seq {
                                            item.custom_output_stem = None;
                                        }
                                        this.items.push(item);
                                    }
                                    this.persist_last_session();
                                    cx.notify();
                                }
                            }),
                        ));
                        rows.push(menu_row(
                            "gctx-delete",
                            "Delete Group…".into(),
                            true,
                            Box::new(move |this, _, cx| {
                                this.confirm_action = Some(ConfirmAction::DeleteGroup(gid));
                                cx.notify();
                            }),
                        ));
                    }
                }
            }
        }

        div()
            .id("queue-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(236.0))
                    .p_1p5()
                    .rounded(design::radius::LG)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::popover())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(rows),
            )
    }

    /// SwiftUI `DCPMetadataView.swift`: per-item DCP CPL/PKL metadata modal sheet.
    fn render_dcp_metadata_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item_name = self
            .find_item(item_id)
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Clip".to_string());

        div()
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.save_dcp_metadata_sheet(item_id, cx);
                    this.active_sheet = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(620.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("DCP Metadata"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(item_name),
                                    ),
                            )
                            .child(
                                Button::new("dcp-meta-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Done")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_dcp_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("Content Title"))
                            .child(Input::new(&self.pkg_title_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child("Content Kind"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(DcpContentKind::ALL.iter().copied().enumerate().map(
                                        |(i, kind)| {
                                            let active = self.dcp_draft_kind == kind;
                                            let btn = Button::new(("dcp-kind", i))
                                                .xsmall()
                                                .label(kind.display_name());
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.dcp_draft_kind = kind;
                                                cx.notify();
                                            }))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Rating (e.g. PG-13)"))
                                    .child(Input::new(&self.pkg_rating_input).small()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Audio Language (RFC 5646)"))
                                    .child(Input::new(&self.pkg_lang_input).small()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("Annotation"))
                            .child(Input::new(&self.pkg_annotation_input).small()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("These fields are embedded in the DCP's Composition Playlist (CPL) and Packing List (PKL)."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("dcp-meta-reset")
                                    .ghost()
                                    .xsmall()
                                    .label("Reset to Defaults")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(it) = this.find_item_mut(item_id) {
                                            it.dcp_metadata = None;
                                        }
                                        this.open_dcp_metadata_sheet(item_id, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dcp-meta-save")
                                    .primary()
                                    .small()
                                    .label("Save DCP Metadata")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_dcp_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.status_notice = Some("Saved DCP package metadata.".into());
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `IMFMetadataView.swift`: per-item IMF CPL/PKL metadata modal sheet.
    fn render_imf_metadata_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item_name = self
            .find_item(item_id)
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Clip".to_string());

        div()
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.save_imf_metadata_sheet(item_id, cx);
                    this.active_sheet = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(600.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("IMF Metadata"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(item_name),
                                    ),
                            )
                            .child(
                                Button::new("imf-meta-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Done")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_imf_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("Content Title"))
                            .child(Input::new(&self.pkg_title_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child("Content Kind"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(ImfContentKind::ALL.iter().copied().enumerate().map(
                                        |(i, kind)| {
                                            let active = self.imf_draft_kind == kind;
                                            let btn = Button::new(("imf-kind", i))
                                                .xsmall()
                                                .label(kind.display_name());
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.imf_draft_kind = kind;
                                                cx.notify();
                                            }))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(200.0))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Audio Language (RFC 5646)"))
                                    .child(Input::new(&self.pkg_lang_input).small()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Annotation"))
                                    .child(Input::new(&self.pkg_annotation_input).small()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("These fields are embedded in the SMPTE ST 2067-3 Composition Playlist (CPL) and Packing List (PKL)."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("imf-meta-reset")
                                    .ghost()
                                    .xsmall()
                                    .label("Reset to Defaults")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(it) = this.find_item_mut(item_id) {
                                            it.imf_metadata = None;
                                        }
                                        this.open_imf_metadata_sheet(item_id, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("imf-meta-save")
                                    .primary()
                                    .small()
                                    .label("Save IMF Metadata")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_imf_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.status_notice = Some("Saved IMF package metadata.".into());
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `URLInputOverlay.swift`: fast keyboard-driven URL downloader modal (`Ctrl/Cmd+U`).
    fn render_url_input_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let recent: Vec<(String, String)> = self
            .download_view
            .read(cx)
            .recent_history_entries()
            .iter()
            .take(6)
            .map(|e| {
                let title = if e.title.trim().is_empty() {
                    e.url.clone()
                } else {
                    e.title.clone()
                };
                (e.url.clone(), title)
            })
            .collect();
        let active_dl = self.download_view.read(cx).active_count();
        let has_tool = self.binaries.yt_dlp.is_some() || self.binaries.yt_dlp_rs.is_some();

        div()
            .absolute()
            .inset_0()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.show_url_overlay = false;
                    this.url_overlay_error = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(640.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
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
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon(AmcIcon::DownloadCircle, 18.0, rgb(0x2dd4bf)))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Quick Download URL"),
                                    )
                                    .when(active_dl > 0, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::chip::CYAN.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::CYAN.border)
                                                .text_xs()
                                                .text_color(design::chip::CYAN.fg)
                                                .child(format!("{active_dl} active")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("url-ov-open-full")
                                            .ghost()
                                            .xsmall()
                                            .label("Full Downloader →")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let draft = this
                                                    .url_overlay_input
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                if !draft.is_empty() {
                                                    this.download_view.update(cx, |dv, cx| {
                                                        dv.prefill_url(draft, window, cx);
                                                    });
                                                }
                                                this.show_url_overlay = false;
                                                this.active_page = ActivePage::Downloads;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("url-ov-close")
                                            .ghost()
                                            .xsmall()
                                            .label("Esc")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.show_url_overlay = false;
                                                this.url_overlay_error = None;
                                                this.focus_handle.focus(window, cx);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.url_overlay_input).small()))
                            .child(
                                Button::new("url-ov-paste")
                                    .outline()
                                    .small()
                                    .label("Paste")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(clip) = cx.read_from_clipboard()
                                            && let Some(text) = clip.text()
                                        {
                                            let trimmed = text.trim().to_string();
                                            if !trimmed.is_empty() {
                                                this.url_overlay_input.update(cx, |inp, cx| {
                                                    inp.set_value(trimmed.clone(), window, cx);
                                                });
                                                this.url_overlay_error = None;
                                                this.probe_url_overlay(trimmed, cx);
                                                cx.notify();
                                            }
                                        }
                                    })),
                            )
                            .child(
                                Button::new("url-ov-inspect")
                                    .ghost()
                                    .small()
                                    .disabled(self.url_overlay_inspecting || !has_tool)
                                    .label(if self.url_overlay_inspecting {
                                        "Probing…"
                                    } else {
                                        "Inspect"
                                    })
                                    .tooltip("Probe title, duration, and playlist entries before downloading")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let u = this.url_overlay_input.read(cx).value().trim().to_string();
                                        this.probe_url_overlay(u, cx);
                                    })),
                            ),
                    )
                    // Probed URL metadata / playlist preview card (Swift URLInputOverlay parity)
                    .when_some(self.url_overlay_inspect.clone(), |el, info| {
                        let is_pl = info.is_playlist || info.entries.len() > 1;
                        let pl_count = info.entries.len();
                        let unavail_cnt = info
                            .entries
                            .iter()
                            .filter(|e| e.unavailability.is_some())
                            .count();
                        let mut meta_parts = Vec::new();
                        if let Some(up) = info.uploader.as_deref().filter(|s| !s.is_empty()) {
                            meta_parts.push(up.to_string());
                        }
                        if let Some(dur) = info.duration_secs {
                            meta_parts.push(format_duration(dur));
                        }
                        if let Some(res) = info.resolution.as_deref() {
                            meta_parts.push(res.to_string());
                        }
                        if is_pl {
                            meta_parts.push(format!("{pl_count} items"));
                        }
                        if unavail_cnt > 0 {
                            meta_parts.push(format!("{unavail_cnt} unavailable"));
                        }
                        let url_for_full = info.url.clone();
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::surface::SUBSURFACE)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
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
                                                        .truncate()
                                                        .child(info.title.clone()),
                                                )
                                                .when(info.is_upcoming_or_live(), |r| {
                                                    r.child(
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded(design::radius::PILL)
                                                            .bg(design::chip::RED.bg)
                                                            .text_xs()
                                                            .text_color(design::chip::RED.fg)
                                                            .child("LIVE"),
                                                    )
                                                })
                                                .when(is_pl, |r| {
                                                    r.child(
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded(design::radius::PILL)
                                                            .bg(design::chip::BLUE.bg)
                                                            .text_xs()
                                                            .text_color(design::chip::BLUE.fg)
                                                            .child(format!("Playlist ({pl_count})")),
                                                    )
                                                }),
                                        )
                                        .when(!meta_parts.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .truncate()
                                                    .child(meta_parts.join("  •  ")),
                                            )
                                        }),
                                )
                                .when(is_pl, |row| {
                                    row.child(
                                        Button::new("url-ov-open-pl")
                                            .outline()
                                            .xsmall()
                                            .label("Pick Items…")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.show_url_overlay = false;
                                                this.download_view.update(cx, |dv, cx| {
                                                    dv.prefill_url(url_for_full.clone(), window, cx);
                                                });
                                                this.active_page = ActivePage::Downloads;
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                    })
                    // Options row: Audio Only · Record from Start · Clip Section · Auto-Enqueue
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .child({
                                let on = self.url_overlay_audio_only;
                                let btn = Button::new("url-ov-audio")
                                    .xsmall()
                                    .label("Audio Only");
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay_audio_only = !this.url_overlay_audio_only;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay_live_from_start;
                                let btn = Button::new("url-ov-live")
                                    .xsmall()
                                    .label("Record from Start");
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay_live_from_start =
                                        !this.url_overlay_live_from_start;
                                    if this.url_overlay_live_from_start {
                                        this.url_overlay_clip_enabled = false;
                                    }
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay_clip_enabled
                                    && !self.url_overlay_live_from_start;
                                let btn = Button::new("url-ov-clip")
                                    .xsmall()
                                    .disabled(self.url_overlay_live_from_start)
                                    .label("Clip Section");
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay_clip_enabled = !this.url_overlay_clip_enabled;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay_auto_enqueue;
                                let btn = Button::new("url-ov-autoq")
                                    .xsmall()
                                    .label(if on {
                                        "Auto-Add: On"
                                    } else {
                                        "Auto-Add: Off"
                                    });
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay_auto_enqueue = !this.url_overlay_auto_enqueue;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay_auto_encode;
                                let btn = Button::new("url-ov-autoenc")
                                    .xsmall()
                                    .label(if on { "Encode: On" } else { "Encode: Off" });
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay_auto_encode = !this.url_overlay_auto_encode;
                                    if this.url_overlay_auto_encode {
                                        this.url_overlay_auto_enqueue = true;
                                    }
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay_auto_upload;
                                let btn = Button::new("url-ov-autoup")
                                    .xsmall()
                                    .label(if on { "Upload: On" } else { "Upload: Off" });
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay_auto_upload = !this.url_overlay_auto_upload;
                                    if this.url_overlay_auto_upload {
                                        this.url_overlay_auto_enqueue = true;
                                    }
                                    cx.notify();
                                }))
                            }),
                    )
                    // Schedule selector row (Now / +15m / +1h / +6h / +24h) + clipboard / URL validation badges
                    .child({
                        let raw_url = self.url_overlay_input.read(cx).value().trim().to_string();
                        let invalid_url = !raw_url.is_empty()
                            && !raw_url.to_ascii_lowercase().starts_with("http://")
                            && !raw_url.to_ascii_lowercase().starts_with("https://");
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
                                    .child(div().text_xs().text_color(muted).child("Schedule:"))
                                    .children(
                                        [
                                            (None, "Now"),
                                            (Some(15 * 60), "+15m"),
                                            (Some(3600), "+1h"),
                                            (Some(6 * 3600), "+6h"),
                                            (Some(24 * 3600), "+24h"),
                                        ]
                                        .into_iter()
                                        .map(|(delay, lbl)| {
                                            let active = self.url_overlay_schedule_delay_secs == delay;
                                            let b = Button::new(SharedString::from(format!(
                                                "url-ov-sched-{lbl}"
                                            )))
                                            .xsmall()
                                            .label(lbl);
                                            let b = if active { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.url_overlay_schedule_delay_secs = delay;
                                                cx.notify();
                                            }))
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .when(self.url_overlay_pasted_from_clipboard, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::banner::SUCCESS.bg)
                                                .text_xs()
                                                .text_color(design::banner::SUCCESS.fg)
                                                .child("Pasted from clipboard"),
                                        )
                                    })
                                    .when(invalid_url, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::banner::DANGER.bg)
                                                .text_xs()
                                                .text_color(design::banner::DANGER.fg)
                                                .child("Invalid URL (expected http:// or https://)"),
                                        )
                                    }),
                            )
                    })
                    // Optional Clip Section start/end inputs + live duration validation & speed hint
                    .when(
                        self.url_overlay_clip_enabled && !self.url_overlay_live_from_start,
                        |el| {
                            let url_txt = self.url_overlay_input.read(cx).value().trim().to_string();
                            let s_txt = self.url_overlay_clip_start.read(cx).value().to_string();
                            let e_txt = self.url_overlay_clip_end.read(cx).value().to_string();
                            let probed_dur = self
                                .url_overlay_inspect
                                .as_ref()
                                .and_then(|i| i.duration_secs);
                            let clip_hint: Option<(bool, String)> =
                                match DownloadSection::from_text_fields(&s_txt, &e_txt) {
                                    Err(err) => Some((true, err)),
                                    Ok(Some(sec)) => {
                                        if let Err(err) = sec.validate(probed_dur) {
                                            Some((true, err))
                                        } else if let Some(dur) = probed_dur
                                            && sec.is_whole_download_likely_faster(
                                                dur,
                                                None,
                                                &url_txt,
                                                self.url_overlay_audio_only,
                                            )
                                        {
                                            Some((
                                                false,
                                                "Tip: downloading the full video may be faster than streaming a large section."
                                                    .to_string(),
                                            ))
                                        } else {
                                            probed_dur.map(|d| {
                                                (false, format!("Source duration: {}", format_duration(d)))
                                            })
                                        }
                                    }
                                    Ok(None) => probed_dur.map(|d| {
                                        (false, format!("Source duration: {}", format_duration(d)))
                                    }),
                                };
                            el.child(
                                div()
                                    .p_2p5()
                                    .rounded(design::radius::MD)
                                    .bg(design::surface::WELL)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(div().text_xs().text_color(muted).child("Section:"))
                                            .child(
                                                div()
                                                    .w(px(140.0))
                                                    .child(Input::new(&self.url_overlay_clip_start).xsmall()),
                                            )
                                            .child(div().text_xs().text_color(muted).child("→"))
                                            .child(
                                                div()
                                                    .w(px(140.0))
                                                    .child(Input::new(&self.url_overlay_clip_end).xsmall()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("MM:SS or HH:MM:SS"),
                                            ),
                                    )
                                    .when_some(clip_hint, |col, (is_err, msg)| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_err {
                                                    design::banner::DANGER.fg
                                                } else {
                                                    design::banner::WARNING.fg
                                                })
                                                .child(msg),
                                        )
                                    }),
                            )
                        },
                    )
                    .when(!has_tool, |el| {
                        el.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded(design::radius::SM)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .text_xs()
                                .text_color(design::banner::WARNING.fg)
                                .child("Neither yt-dlp nor yt-dlp-rs was detected on PATH. Configure binary paths in Settings → Tools."),
                        )
                    })
                    .when_some(self.url_overlay_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded(design::radius::SM)
                                .bg(design::banner::DANGER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::DANGER.border)
                                .text_xs()
                                .text_color(design::banner::DANGER.fg)
                                .child(err),
                        )
                    })
                    // Recent download history quick-pick list
                    .when(!recent.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(muted)
                                        .child("Recent URLs (click or press ↑/↓)"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(recent.into_iter().enumerate().map(
                                            |(idx, (url, title))| {
                                                let url_click = url.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "url-ov-hist-{idx}"
                                                    )))
                                                    .px_2()
                                                    .py_1()
                                                    .rounded(design::radius::SM)
                                                    .bg(design::surface::SUBSURFACE)
                                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.url_overlay_input.update(
                                                                cx,
                                                                |inp, cx| {
                                                                    inp.set_value(
                                                                        url_click.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            );
                                                            this.url_overlay_error = None;
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(fg)
                                                            .truncate()
                                                            .child(title),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(muted)
                                                            .max_w(px(220.0))
                                                            .truncate()
                                                            .child(url),
                                                    )
                                            },
                                        )),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Enter Download · ↑/↓ History · Esc Close"),
                            )
                            .child(
                                Button::new("url-ov-submit")
                                    .primary()
                                    .small()
                                    .disabled(!has_tool)
                                    .label("Download")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_url_overlay(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `WatchFolderPendingView.swift`: popover listing watch-folder files currently copying or settling.
    fn render_watch_pending_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let watch_root = self.settings.watch_folder_path.as_deref();
        let pending = self
            .watch_scanner
            .lock()
            .map(|g| g.pending_details())
            .unwrap_or_default();
        let now = now_utc_secs();

        div()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_watch_pending_popover = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(50.0))
                    .left(px(16.0))
                    .w(px(400.0))
                    .max_h(px(380.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::popover())
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .px_3p5()
                            .py_2p5()
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Waiting in Watch Folder"),
                            )
                            .child(
                                Button::new("wf-pending-open-drawer")
                                    .ghost()
                                    .xsmall()
                                    .label("Watch Controls")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_watch_pending_popover = false;
                                        this.show_watch_drawer = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(if pending.is_empty() {
                        div()
                            .p_4()
                            .text_xs()
                            .text_color(muted)
                            .child("All files have been imported.")
                            .into_any_element()
                    } else {
                        div()
                            .id("wf-pending-list")
                            .flex_1()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(pending.into_iter().enumerate().map(|(i, file)| {
                                let rel = file.relative_display(watch_root);
                                let status_text = if file.is_growing {
                                    "Copying…".to_string()
                                } else {
                                    let elapsed = now.saturating_sub(file.last_changed_utc);
                                    let remaining = 3u64.saturating_sub(elapsed);
                                    if remaining > 0 {
                                        format!("Unchanged, importing in ~{remaining}s")
                                    } else {
                                        "Importing shortly".to_string()
                                    }
                                };
                                let icon_color = if file.is_growing {
                                    rgb(0x60a5fa)
                                } else {
                                    rgb(0xfbbf24)
                                };
                                div()
                                    .id(SharedString::from(format!("wf-pend-row-{i}")))
                                    .px_3p5()
                                    .py_2()
                                    .when(i > 0, |el| {
                                        el.border_t(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                    })
                                    .flex()
                                    .items_start()
                                    .gap_2p5()
                                    .child(
                                        div().pt(px(2.0)).child(icon(
                                            if file.is_growing {
                                                AmcIcon::DownloadCircle
                                            } else {
                                                AmcIcon::Clock
                                            },
                                            14.0,
                                            icon_color,
                                        )),
                                    )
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
                                                    .truncate()
                                                    .child(rel),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "{status_text} · {}",
                                                        format_bytes(file.size_bytes)
                                                    )),
                                            ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }
}

impl Render for ConverterAppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let has_waiting_groups = self.groups.iter().any(|g| g.has_waiting_work());
        let has_resettable_groups = self
            .groups
            .iter()
            .any(|g| g.effective_status().is_terminal() || g.items.iter().any(|i| i.status.is_terminal()));
        let can_start = (QueueState::has_waiting(&self.items) || has_waiting_groups)
            && !self.is_converting;
        let has_resettable = QueueState::has_resettable(&self.items) || has_resettable_groups;

        let overall =
            (QueueState::overall_progress_with_groups(&self.items, &self.groups) * 100.0) as f32;

        let desired_title = if self.is_converting {
            format!("{overall:.0}% · Converting — Aagedal Media Converter")
        } else {
            "Aagedal Media Converter".to_string()
        };
        if self.last_window_title != desired_title {
            window.set_window_title(&desired_title);
            self.last_window_title = desired_title;
        }

        let waiting_count = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Waiting)
            .count()
            + self.groups.iter().filter(|g| g.has_waiting_work()).count();
        let done_count = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Done)
            .count()
            + self
                .groups
                .iter()
                .filter(|g| g.effective_status() == ConversionStatus::Done)
                .count();

        let watch_pending_count = self
            .watch_scanner
            .lock()
            .map(|g| g.pending_files().len())
            .unwrap_or(0);
        let entity = cx.entity().clone();
        let group_cards: Vec<AnyElement> = self
            .groups
            .iter()
            .filter(|g| {
                self.queue_filter.matches(g.effective_status())
                    && self.group_matches_queue_search(g)
            })
            .map(|group| {
                let e_sel = entity.clone();
                let e_enc_grp = entity.clone();
                let e_exp = entity.clone();
                let e_con = entity.clone();
                let e_seq = entity.clone();
                let e_tl = entity.clone();
                let e_add = entity.clone();
                let e_sort = entity.clone();
                let e_ung = entity.clone();
                let e_rev = entity.clone();
                let e_cp = entity.clone();
                let e_rst = entity.clone();
                let e_rm = entity.clone();
                let e_drop_card = entity.clone();
                let e_drop_ext = entity.clone();
                let e_cprev = entity.clone();
                let e_crst = entity.clone();
                let e_cext = entity.clone();
                let e_crm = entity.clone();
                let e_cmv = entity.clone();
                let e_crev = entity.clone();

                let e_ctx = entity.clone();
                let e_ren = entity.clone();
                let e_gpreset = entity.clone();
                let e_gup = entity.clone();
                let e_gup_cancel = entity.clone();
                let e_gsrt = entity.clone();
                let e_gqc = entity.clone();
                let callbacks = GroupCardCallbacks {
                    on_select: Box::new(move |gid, window, cx| {
                        e_sel.update(cx, |this, cx| {
                            this.select_group(gid, window, cx);
                        });
                    }),
                    on_context_menu: Box::new(move |gid, pos, _, cx| {
                        e_ctx.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.context_menu = Some(QueueContextMenu::Group {
                                id: gid,
                                position: pos,
                            });
                            cx.notify();
                        });
                    }),
                    on_encode_group: Box::new(move |gid, _, cx| {
                        e_enc_grp.update(cx, |this, cx| {
                            this.start_single_group_conversion(gid, cx);
                        });
                    }),
                    on_start_inline_rename: Box::new(move |gid, window, cx| {
                        e_ren.update(cx, |this, cx| {
                            this.start_inline_rename_group(gid, window, cx);
                        });
                    }),
                    on_preset_override: Box::new(move |gid, _, cx| {
                        e_gpreset.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.show_preset_drawer = false;
                            this.preset_override_target = Some(PresetOverrideTarget::Group(gid));
                            cx.notify();
                        });
                    }),
                    on_toggle_expand: Box::new(move |gid, _, cx| {
                        e_exp.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.is_expanded = !g.is_expanded;
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_concat: Box::new(move |gid, _, cx| {
                        e_con.update(cx, |this, cx| {
                            let global_preset = this.selected_preset;
                            let opts = this.settings.preset_options.clone();
                            let eff_tpl = this.settings.effective_filename_template().to_string();
                            let eff_proc = this.settings.effective_filename_processing();
                            let fallback_out = this.settings.output_dir.clone();
                            let out_dir = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.items.first().map(|i| (i.source_path.clone(), g.effective_preset(global_preset))))
                                .map(|(src, p)| this.settings.resolved_output_dir_for(&src, p))
                                .unwrap_or(fallback_out);
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.concat_enabled = !g.concat_enabled;
                                if g.concat_enabled {
                                    g.sequential_naming_enabled = false;
                                }
                                g.normalize_sequential_naming();
                                g.assign_collision_indices_with_processing(
                                    &out_dir,
                                    global_preset,
                                    &opts,
                                    &eff_tpl,
                                    &eff_proc,
                                );
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_sequential: Box::new(move |gid, _, cx| {
                        e_seq.update(cx, |this, cx| {
                            let global_preset = this.selected_preset;
                            let opts = this.settings.preset_options.clone();
                            let eff_tpl = this.settings.effective_filename_template().to_string();
                            let eff_proc = this.settings.effective_filename_processing();
                            let fallback_out = this.settings.output_dir.clone();
                            let out_dir = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.items.first().map(|i| (i.source_path.clone(), g.effective_preset(global_preset))))
                                .map(|(src, p)| this.settings.resolved_output_dir_for(&src, p))
                                .unwrap_or(fallback_out);
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.sequential_naming_enabled = !g.sequential_naming_enabled;
                                if g.sequential_naming_enabled {
                                    g.concat_enabled = false;
                                }
                                g.normalize_sequential_naming();
                                g.assign_collision_indices_with_processing(
                                    &out_dir,
                                    global_preset,
                                    &opts,
                                    &eff_tpl,
                                    &eff_proc,
                                );
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_upload: Box::new(move |gid, _, cx| {
                        e_gup.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.upload_enabled = !g.upload_enabled;
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_cancel_upload: Box::new(move |gid, _, cx| {
                        e_gup_cancel.update(cx, |this, cx| {
                            let paths: Vec<PathBuf> = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .map(|g| {
                                    let mut ps: Vec<PathBuf> = g
                                        .items
                                        .iter()
                                        .filter_map(|i| i.output_path.clone())
                                        .collect();
                                    if let Some(out) = &g.output_path {
                                        ps.push(out.clone());
                                    }
                                    ps
                                })
                                .unwrap_or_default();
                            if !paths.is_empty() {
                                this.upload_view.update(cx, |uv, cx| {
                                    uv.cancel_uploads_for_paths(&paths, cx);
                                });
                            }
                            cx.notify();
                        });
                    }),
                    on_toggle_transcription: Box::new(move |gid, _, cx| {
                        e_gsrt.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.transcription_enabled = !g.transcription_enabled;
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_analytics: Box::new(move |gid, _, cx| {
                        e_gqc.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.analytics_enabled = !g.analytics_enabled;
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_open_timeline: Box::new(move |gid, window, cx| {
                        e_tl.update(cx, |this, cx| {
                            this.open_group_in_timeline(gid, window, cx);
                        });
                    }),
                    on_add_files: Box::new(move |gid, _, cx| {
                        e_add.update(cx, |this, cx| {
                            this.open_add_files_to_group_dialog(gid, cx);
                        });
                    }),
                    on_sort: Box::new(move |gid, _, cx| {
                        e_sort.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                let next = g
                                    .last_sort_mode
                                    .map(GroupSortMode::next)
                                    .unwrap_or(GroupSortMode::NameAsc);
                                g.sort_items(next);
                                this.status_notice =
                                    Some(format!("Sorted \"{}\" by {}.", g.name, next.label()));
                                cx.notify();
                            }
                        });
                    }),
                    on_ungroup: Box::new(move |gid, _, cx| {
                        e_ung.update(cx, |this, cx| {
                            if let Some(pos) = this.groups.iter().position(|g| g.id == gid) {
                                let grp = this.groups.remove(pos);
                                let was_seq = grp.sequential_naming_enabled;
                                if this.selected_group_id == Some(gid) {
                                    this.selected_group_id = None;
                                }
                                for mut item in grp.items {
                                    if was_seq {
                                        item.custom_output_stem = None;
                                    }
                                    this.items.push(item);
                                }
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_reveal_output: Box::new(move |gid, _, cx| {
                        e_rev.update(cx, |this, _| {
                            if let Some(path) = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.output_path.as_ref())
                            {
                                Self::reveal_path_on_disk(path);
                            }
                        });
                    }),
                    on_copy_output: Box::new(move |gid, _, cx| {
                        e_cp.update(cx, |this, cx| {
                            if let Some(path) = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.output_path.as_ref())
                            {
                                let s = path.display().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                                this.status_notice = Some(format!("Copied path: {s}"));
                                cx.notify();
                            }
                        });
                    }),
                    on_reset: Box::new(move |gid, _, cx| {
                        e_rst.update(cx, |this, cx| {
                            let clear_edits = this.settings.reset_clears_edits;
                            let sel_id = this.selected_item_id;
                            let mut synced_selected = None;
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid)
                                && g.effective_status() != ConversionStatus::Converting
                            {
                                g.reset();
                                if clear_edits {
                                    for item in &mut g.items {
                                        Self::reset_item_with_policy(item, true);
                                        if sel_id == Some(item.id) {
                                            synced_selected =
                                                Some((item.id, item.trim.clone(), item.crop.clone()));
                                        }
                                    }
                                }
                                if let Some((id, trim, crop)) = synced_selected {
                                    this.mpv_preview.update(cx, |pv, cx| {
                                        pv.sync_item_edits(id, trim, crop, cx);
                                    });
                                }
                                cx.notify();
                            }
                        });
                    }),
                    on_remove: Box::new(move |gid, _, cx| {
                        e_rm.update(cx, |this, cx| {
                            this.confirm_action = Some(ConfirmAction::DeleteGroup(gid));
                            cx.notify();
                        });
                    }),
                    on_drop_queue_card: Box::new(move |gid, item_id, window, cx| {
                        e_drop_card.update(cx, |this, cx| {
                            if this
                                .groups
                                .iter()
                                .any(|g| g.id == gid && g.effective_status() == ConversionStatus::Converting)
                            {
                                return;
                            }
                            if let Some(pos) = this.items.iter().position(|i| i.id == item_id) {
                                if this.items[pos].status == ConversionStatus::Converting {
                                    return;
                                }
                                let moved = this.items.remove(pos);
                                if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                    g.items.push(moved);
                                    if g.sequential_naming_enabled {
                                        g.normalize_sequential_naming();
                                    }
                                    if this.selected_item_id == Some(item_id) {
                                        this.selected_item_id = None;
                                        this.clear_inspector_inputs(window, cx);
                                    }
                                    this.persist_last_session();
                                    cx.notify();
                                }
                            }
                        });
                    }),
                    on_drop_external_paths: Box::new(move |gid, paths, _, cx| {
                        e_drop_ext.update(cx, |this, cx| {
                            this.add_paths_to_group(gid, paths, cx);
                        });
                    }),
                    on_child_preview: Rc::new(move |_, cid, window, cx| {
                        e_cprev.update(cx, |this, cx| {
                            this.preview_item(cid, window, cx);
                        });
                    }),
                    on_child_reset: Rc::new(move |gid, cid, _, cx| {
                        e_crst.update(cx, |this, cx| {
                            let clear_edits = this.settings.reset_clears_edits;
                            let sel_id = this.selected_item_id;
                            let mut synced_selected = None;
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid)
                                && let Some(item) = g.items.iter_mut().find(|i| i.id == cid)
                                && item.status.is_terminal()
                            {
                                Self::reset_item_with_policy(item, clear_edits);
                                if clear_edits && sel_id == Some(cid) {
                                    synced_selected =
                                        Some((cid, item.trim.clone(), item.crop.clone()));
                                }
                                if let Some((id, trim, crop)) = synced_selected {
                                    this.mpv_preview.update(cx, |pv, cx| {
                                        pv.sync_item_edits(id, trim, crop, cx);
                                    });
                                }
                                cx.notify();
                            }
                        });
                    }),
                    on_child_extract: Rc::new(move |gid, cid, _, cx| {
                        e_cext.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid)
                                && let Some(pos) = g.items.iter().position(|i| i.id == cid)
                            {
                                let was_seq = g.sequential_naming_enabled;
                                let mut item = g.items.remove(pos);
                                if was_seq {
                                    item.custom_output_stem = None;
                                }
                                if g.sequential_naming_enabled {
                                    g.normalize_sequential_naming();
                                }
                                let is_empty = g.items.is_empty();
                                this.items.push(item);
                                if is_empty {
                                    this.groups.retain(|grp| grp.id != gid);
                                    if this.selected_group_id == Some(gid) {
                                        this.selected_group_id = None;
                                    }
                                }
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_child_remove: Rc::new(move |gid, cid, window, cx| {
                        e_crm.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                if g.items
                                    .iter()
                                    .any(|i| i.id == cid && i.status == ConversionStatus::Converting)
                                {
                                    return;
                                }
                                g.items.retain(|i| i.id != cid);
                                if g.sequential_naming_enabled {
                                    g.normalize_sequential_naming();
                                }
                                let is_empty = g.items.is_empty();
                                this.thumbnails.remove(&cid);
                                if this.selected_item_id == Some(cid) {
                                    this.selected_item_id = None;
                                    this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                    this.clear_inspector_inputs(window, cx);
                                }
                                if is_empty {
                                    this.groups.retain(|grp| grp.id != gid);
                                    if this.selected_group_id == Some(gid) {
                                        this.selected_group_id = None;
                                    }
                                }
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_child_move: Rc::new(move |gid, idx, delta, _, cx| {
                        e_cmv.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                let new_idx = idx as isize + delta;
                                if new_idx >= 0 && (new_idx as usize) < g.items.len() {
                                    g.items.swap(idx, new_idx as usize);
                                    if g.sequential_naming_enabled {
                                        g.normalize_sequential_naming();
                                    }
                                    cx.notify();
                                }
                            }
                        });
                    }),
                    on_child_reveal: Rc::new(move |gid, cid, _, cx| {
                        e_crev.update(cx, |this, _| {
                            if let Some(path) = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.items.iter().find(|i| i.id == cid))
                                .and_then(|i| i.output_path.as_ref())
                            {
                                Self::reveal_path_on_disk(path);
                            }
                        });
                    }),
                };

                let grp_preset = group.effective_preset(self.selected_preset);
                let grp_out_dir = group
                    .items
                    .first()
                    .map(|i| self.settings.resolved_output_dir_for(&i.source_path, grp_preset))
                    .unwrap_or_else(|| self.settings.output_dir.clone());
                let grp_rename_input = (self.inline_rename_group_id == Some(group.id))
                    .then_some(&self.inline_rename_input);
                let grp_upload_paths: Vec<PathBuf> = if group.concat_enabled {
                    group.output_path.iter().cloned().collect()
                } else {
                    group
                        .items
                        .iter()
                        .filter_map(|i| i.output_path.clone())
                        .collect()
                };
                let grp_upload_summary = (!grp_upload_paths.is_empty()).then(|| {
                    self.upload_view
                        .read(cx)
                        .upload_summary_for_paths(&grp_upload_paths)
                });
                render_group_card(
                    group,
                    &self.thumbnails,
                    self.selected_group_id == Some(group.id),
                    self.is_converting,
                    self.settings.compact_queue_view,
                    grp_upload_summary,
                    grp_rename_input,
                    &grp_out_dir,
                    self.selected_preset,
                    &self.settings.preset_options,
                    self.settings.overwrite_existing,
                    callbacks,
                    cx,
                )
                .into_any_element()
            })
            .collect();

        let multi_select_active = self.selected_item_ids.len() >= 2;
        let cards: Vec<AnyElement> = self
            .items
            .iter()
            .filter(|item| {
                self.queue_filter.matches(item.status) && self.item_matches_queue_search(item)
            })
            .map(|item| {
                let e_select = entity.clone();
                let e_ctx = entity.clone();
                let e_encode_item = entity.clone();
                let e_preset_ovr = entity.clone();
                let e_pkg_meta = entity.clone();
                let e_preview = entity.clone();
                let e_fs_play = entity.clone();
                let e_tc = entity.clone();
                let e_audio = entity.clone();
                let e_inspector = entity.clone();
                let e_meta_pop = entity.clone();
                let e_ocr_pick = entity.clone();
                let e_wf_toggle = entity.clone();
                let e_wf_bg = entity.clone();
                let e_inline_comment = entity.clone();
                let e_inline_rename = entity.clone();
                let e_err_details = entity.clone();
                let e_mute = entity.clone();
                let e_transcribe = entity.clone();
                let e_analytics = entity.clone();
                let e_upload = entity.clone();
                let e_metadata = entity.clone();
                let e_reveal = entity.clone();
                let e_copy = entity.clone();
                let e_reorder = entity.clone();
                let e_reset = entity.clone();
                let e_cancel = entity.clone();
                let e_cancel_sub = entity.clone();
                let e_reencode = entity.clone();
                let e_date = entity.clone();
                let e_remove = entity.clone();

                let callbacks = QueueCardCallbacks {
                    on_select: Box::new(move |id, modifiers, window, cx| {
                        e_select.update(cx, |this, cx| {
                            this.handle_card_select(id, modifiers, window, cx);
                        });
                    }),
                    on_context_menu: Box::new(move |id, pos, _, cx| {
                        e_ctx.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.context_menu = Some(QueueContextMenu::Item { id, position: pos });
                            cx.notify();
                        });
                    }),
                    on_encode_item: Box::new(move |id, _, cx| {
                        e_encode_item.update(cx, |this, cx| {
                            this.start_single_item_conversion(id, cx);
                        });
                    }),
                    on_preset_override: Box::new(move |id, _, cx| {
                        e_preset_ovr.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.show_preset_drawer = false;
                            this.preset_override_target = Some(PresetOverrideTarget::Item(id));
                            cx.notify();
                        });
                    }),
                    on_package_metadata: Box::new(move |id, window, cx| {
                        e_pkg_meta.update(cx, |this, cx| {
                            this.open_package_metadata_for_item(id, window, cx);
                        });
                    }),
                    on_preview: Box::new(move |id, window, cx| {
                        e_preview.update(cx, |this, cx| {
                            this.preview_item(id, window, cx);
                        });
                    }),
                    on_fullscreen_play: Box::new(move |id, _, cx| {
                        e_fs_play.update(cx, |this, cx| {
                            this.open_fullscreen_player(id, cx);
                        });
                    }),
                    on_timecode: Box::new(move |id, window, cx| {
                        e_tc.update(cx, |this, cx| {
                            this.open_timecode_sheet(id, window, cx);
                        });
                    }),
                    on_audio_routing: Box::new(move |id, window, cx| {
                        e_audio.update(cx, |this, cx| {
                            this.open_audio_routing_sheet(id, window, cx);
                        });
                    }),
                    on_inspector: Box::new(move |id, window, cx| {
                        e_inspector.update(cx, |this, cx| {
                            this.open_inspector_sheet(id, window, cx);
                        });
                    }),
                    on_open_metadata_popover: Box::new(move |id, window, cx| {
                        e_meta_pop.update(cx, |this, cx| {
                            this.open_metadata_popover(id, window, cx);
                        });
                    }),
                    on_open_ocr_picker: Box::new(move |id, mods, window, cx| {
                        e_ocr_pick.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Integrations, window, cx);
                            } else if mods.alt {
                                if let Some(src) = this.find_item(id).map(|i| i.source_path.clone()) {
                                    if let Some(it) = this.find_item_mut(id) {
                                        it.subtitle_method = SubtitleConversionMethod::BitmapOcr;
                                    }
                                    this.spawn_post_conversion_transcription(
                                        id,
                                        src.clone(),
                                        false,
                                        false,
                                        src,
                                        cx,
                                    );
                                    this.status_notice = Some("Started standalone Bitmap OCR SRT generation.".into());
                                }
                            } else {
                                this.active_sheet =
                                    Some(ActiveSheet::TrackPicker(id, TrackPickerMode::BitmapOcr));
                            }
                            cx.notify();
                        });
                    }),
                    on_toggle_waveform_video: Box::new(move |id, _, cx| {
                        e_wf_toggle.update(cx, |this, cx| {
                            if let Some(it) = this.find_item_mut(id) {
                                it.waveform_video_enabled = !it.waveform_video_enabled;
                            }
                            this.persist_last_session();
                            cx.notify();
                        });
                    }),
                    on_pick_waveform_bg: Box::new(move |id, _, cx| {
                        e_wf_bg.update(cx, |this, cx| {
                            this.pick_waveform_bg_for_item(id, cx);
                        });
                    }),
                    on_start_inline_comment: Box::new(move |id, window, cx| {
                        e_inline_comment.update(cx, |this, cx| {
                            this.start_inline_comment(id, window, cx);
                        });
                    }),
                    on_start_inline_rename: Box::new(move |id, window, cx| {
                        e_inline_rename.update(cx, |this, cx| {
                            this.start_inline_rename_item(id, window, cx);
                        });
                    }),
                    on_error_details: Box::new(move |id, _, cx| {
                        e_err_details.update(cx, |this, cx| {
                            this.active_sheet = Some(ActiveSheet::ErrorDetails(id));
                            cx.notify();
                        });
                    }),
                    on_toggle_mute: Box::new(move |id, _, cx| {
                        e_mute.update(cx, |this, cx| {
                            this.toggle_mute_for_item(id, cx);
                        });
                    }),
                    on_transcribe: Box::new(move |id, mods, window, cx| {
                        e_transcribe.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Integrations, window, cx);
                            } else if mods.alt {
                                if let Some(src) = this.find_item(id).map(|i| i.source_path.clone()) {
                                    if let Some(it) = this.find_item_mut(id) {
                                        it.subtitle_method = SubtitleConversionMethod::Whisper;
                                    }
                                    this.spawn_post_conversion_transcription(
                                        id,
                                        src.clone(),
                                        false,
                                        false,
                                        src,
                                        cx,
                                    );
                                    this.status_notice = Some("Started standalone Whisper SRT generation.".into());
                                }
                            } else {
                                this.open_transcription_for_item(Some(id), cx);
                            }
                        });
                    }),
                    on_analytics: Box::new(move |id, mods, window, cx| {
                        e_analytics.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::General, window, cx);
                            } else {
                                this.open_analytics_for_item(Some(id), cx);
                            }
                        });
                    }),
                    on_upload: Box::new(move |id, mods, window, cx| {
                        e_upload.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Integrations, window, cx);
                            } else if mods.alt {
                                if let Some(it) = this.find_item_mut(id) {
                                    it.upload_source_file = !it.upload_source_file;
                                    if it.upload_source_file {
                                        it.auto_upload = true;
                                    }
                                    let on = it.upload_source_file;
                                    this.status_notice = Some(if on {
                                        "Upload switched to original source file.".into()
                                    } else {
                                        "Upload switched to encoded output file.".into()
                                    });
                                }
                                this.persist_last_session();
                                cx.notify();
                            } else {
                                this.active_page = ActivePage::Upload;
                                cx.notify();
                            }
                        });
                    }),
                    on_metadata: Box::new(move |id, _, cx| {
                        e_metadata.update(cx, |this, cx| {
                            let all_meta_items: Vec<QueueItem> = this
                                .items
                                .iter()
                                .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                                .cloned()
                                .collect();
                            this.metadata_view.open_for_item(id, &all_meta_items);
                            this.active_page = ActivePage::Metadata;
                            cx.notify();
                        });
                    }),
                    on_reveal: Box::new(move |id, _, cx| {
                        e_reveal.update(cx, |this, cx| {
                            this.reveal_output_for_item(id, cx);
                        });
                    }),
                    on_copy_path: Box::new(move |id, _, cx| {
                        e_copy.update(cx, |this, cx| {
                            if let Some(path) = this
                                .items
                                .iter()
                                .find(|i| i.id == id)
                                .and_then(|i| i.output_path.as_ref())
                            {
                                let text = path.display().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                this.status_notice = Some(format!("Copied path: {text}"));
                                cx.notify();
                            }
                        });
                    }),
                    on_reorder: Box::new(move |dragged_id, target_id, _, cx| {
                        e_reorder.update(cx, |this, cx| {
                            let from = this.items.iter().position(|i| i.id == dragged_id);
                            let to = this.items.iter().position(|i| i.id == target_id);
                            if let (Some(from_idx), Some(to_idx)) = (from, to)
                                && from_idx != to_idx
                            {
                                let moved = this.items.remove(from_idx);
                                this.items.insert(to_idx, moved);
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_date_tag: Box::new(move |id, _, cx| {
                        e_date.update(cx, |this, cx| {
                            if let Some(it) = this.find_item_mut(id) {
                                it.include_date_tag = !it.include_date_tag;
                                cx.notify();
                            }
                        });
                    }),
                    on_cancel_item: Box::new(move |id, _, cx| {
                        e_cancel.update(cx, |this, cx| {
                            this.cancel_single_item(id, cx);
                        });
                    }),
                    on_cancel_subtitle: Box::new(move |id, _, cx| {
                        e_cancel_sub.update(cx, |this, cx| {
                            if let Some(flag) = this.item_subtitle_cancel_flags.get(&id) {
                                flag.store(true, Ordering::Relaxed);
                            }
                            if let Some(it) = this.find_item_mut(id)
                                && matches!(
                                    it.subtitle_status,
                                    FollowUpStatus::Running(_) | FollowUpStatus::Pending
                                )
                            {
                                it.subtitle_status = FollowUpStatus::Running("Cancelling...".into());
                                cx.notify();
                            }
                        });
                    }),
                    on_reencode_output: Box::new(move |id, _, cx| {
                        e_reencode.update(cx, |this, cx| {
                            this.reencode_completed_output(id, cx);
                        });
                    }),
                    on_reset: Box::new(move |id, alt_held, _, cx| {
                        e_reset.update(cx, |this, cx| {
                            let clear_edits = this.settings.reset_clears_edits ^ alt_held;
                            let sel_id = this.selected_item_id;
                            let mut synced_selected = None;
                            if let Some(it) = this.find_item_mut(id)
                                && it.status.is_terminal()
                            {
                                Self::reset_item_with_policy(it, clear_edits);
                                if clear_edits && sel_id == Some(id) {
                                    synced_selected =
                                        Some((id, it.trim.clone(), it.crop.clone()));
                                }
                                if let Some((sid, trim, crop)) = synced_selected {
                                    this.mpv_preview.update(cx, |pv, cx| {
                                        pv.sync_item_edits(sid, trim, crop, cx);
                                    });
                                }
                                cx.notify();
                            }
                        });
                    }),
                    on_remove: Box::new(move |id, window, cx| {
                        e_remove.update(cx, |this, cx| {
                            if this
                                .items
                                .iter()
                                .any(|i| i.id == id && i.status == ConversionStatus::Converting)
                            {
                                this.status_notice = Some(
                                    "Cannot remove an item while it is actively encoding. Stop conversion first."
                                        .to_string(),
                                );
                                cx.notify();
                                return;
                            }
                            this.items.retain(|i| i.id != id);
                            this.thumbnails.remove(&id);
                            this.selected_item_ids.remove(&id);
                            if this.inline_comment_item_id == Some(id) {
                                this.inline_comment_item_id = None;
                            }
                            if this.selected_item_id == Some(id) {
                                this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                if let Some(next_id) = this.items.first().map(|i| i.id) {
                                    this.select_item(next_id, window, cx);
                                } else {
                                    this.selected_item_id = None;
                                    this.clear_inspector_inputs(window, cx);
                                }
                            }
                            this.persist_last_session();
                            cx.notify();
                        });
                    }),
                };

                let item_preset = item.effective_preset(self.selected_preset);
                let item_out_dir = self
                    .settings
                    .resolved_output_dir_for(&item.source_path, item_preset);
                let is_multi_sel = multi_select_active && self.selected_item_ids.contains(&item.id);
                let inline_editor = (self.inline_comment_item_id == Some(item.id))
                    .then_some(&self.inline_comment_input);
                let inline_rename = (self.inline_rename_item_id == Some(item.id))
                    .then_some(&self.inline_rename_input);
                let eff_proc = self.settings.effective_filename_processing();
                render_queue_card(
                    item,
                    self.thumbnails.get(&item.id).cloned(),
                    self.selected_item_id == Some(item.id),
                    is_multi_sel,
                    self.is_converting,
                    inline_editor,
                    inline_rename,
                    &item_out_dir,
                    self.selected_preset,
                    &self.settings.preset_options,
                    self.settings.effective_filename_template(),
                    &eff_proc,
                    self.settings.overwrite_existing,
                    self.settings.compact_queue_view,
                    self.settings.show_date_tag_button,
                    self.settings.show_comment_field,
                    callbacks,
                    cx,
                )
                .into_any_element()
            })
            .collect();

        let watch_drawer = self
            .show_watch_drawer
            .then(|| self.render_watch_folder_drawer(cx).into_any_element());
        let metadata_panel = (self.active_page == ActivePage::Metadata).then(|| {
            let e_close = entity.clone();
            let e_mode = entity.clone();
            let e_left = entity.clone();
            let e_right = entity.clone();
            let e_extra = entity.clone();
            let e_diffs = entity.clone();
            let e_sec = entity.clone();
            let e_exp = entity.clone();
            let e_col = entity.clone();
            let e_copy = entity.clone();
            let e_copy_txt = entity.clone();
            let e_export = entity.clone();
            let e_clear = entity.clone();
            let all_meta_items: Vec<QueueItem> = self
                .items
                .iter()
                .chain(self.groups.iter().flat_map(|g| g.items.iter()))
                .cloned()
                .collect();
            render_metadata_viewer(
                &self.metadata_view,
                &self.metadata_search_input,
                &all_meta_items,
                MetadataViewerCallbacks {
                    on_close: Box::new(move |_, cx| {
                        e_close.update(cx, |this, cx| {
                            this.metadata_view.open = false;
                            this.active_page = ActivePage::Queue;
                            cx.notify();
                        });
                    }),
                    on_set_mode: Box::new(move |mode, _, cx| {
                        e_mode.update(cx, |this, cx| {
                            this.metadata_view.mode = mode;
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_set_left: Box::new(move |target, _, cx| {
                        e_left.update(cx, |this, cx| {
                            this.metadata_view.left = Some(target);
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_set_right: Box::new(move |target, _, cx| {
                        e_right.update(cx, |this, cx| {
                            this.metadata_view.right = Some(target);
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_toggle_extra_target: Box::new(move |target, _, cx| {
                        e_extra.update(cx, |this, cx| {
                            this.metadata_view.toggle_extra_target(target);
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_toggle_diffs_only: Box::new(move |_, cx| {
                        e_diffs.update(cx, |this, cx| {
                            this.metadata_view.diffs_only = !this.metadata_view.diffs_only;
                            cx.notify();
                        });
                    }),
                    on_toggle_section: Box::new(move |section, _, cx| {
                        e_sec.update(cx, |this, cx| {
                            this.metadata_view.toggle_section(&section);
                            this.settings.metadata_collapsed_sections =
                                this.metadata_view.collapsed_sections.iter().cloned().collect();
                            this.save_settings_safely();
                            cx.notify();
                        });
                    }),
                    on_expand_all: Box::new(move |_, cx| {
                        e_exp.update(cx, |this, cx| {
                            this.metadata_view.collapsed_sections.clear();
                            this.settings.metadata_collapsed_sections.clear();
                            this.save_settings_safely();
                            cx.notify();
                        });
                    }),
                    on_collapse_all: Box::new(move |sections, _, cx| {
                        e_col.update(cx, |this, cx| {
                            this.metadata_view.collapsed_sections =
                                sections.into_iter().collect();
                            this.settings.metadata_collapsed_sections =
                                this.metadata_view.collapsed_sections.iter().cloned().collect();
                            this.save_settings_safely();
                            cx.notify();
                        });
                    }),
                    on_copy_json: Box::new(move |json, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(json));
                        e_copy.update(cx, |this, cx| {
                            this.metadata_view.copied_notice = true;
                            cx.notify();
                        });
                    }),
                    on_copy_text: Box::new(move |txt, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        e_copy_txt.update(cx, |this, cx| {
                            this.metadata_view.copied_notice = true;
                            cx.notify();
                        });
                    }),
                    on_export_report: Box::new(move |default_name, contents, _, cx| {
                        e_export.update(cx, |_, cx| {
                            cx.spawn(async move |this, cx| {
                                let picked = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let mut dialog = rfd::FileDialog::new()
                                            .set_title("Export Metadata Report")
                                            .set_file_name(&default_name);
                                        if default_name
                                            .to_ascii_lowercase()
                                            .ends_with(".json")
                                        {
                                            dialog = dialog.add_filter("JSON Report", &["json"]);
                                        } else {
                                            dialog = dialog.add_filter("HTML Report", &["html"]);
                                        }
                                        dialog.save_file()
                                    })
                                    .await;
                                if let Some(path) = picked {
                                    let path_bg = path.clone();
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move { std::fs::write(&path_bg, contents) })
                                        .await;
                                    let _ = this.update(cx, |view, cx| {
                                        view.status_notice = Some(match res {
                                            Ok(()) => format!(
                                                "Exported metadata report to {}",
                                                path.display()
                                            ),
                                            Err(e) => format!("Metadata export failed: {e}"),
                                        });
                                        cx.notify();
                                    });
                                }
                            })
                            .detach();
                        });
                    }),
                    on_clear_search: Box::new(move |window, cx| {
                        e_clear.update(cx, |this, cx| {
                            this.metadata_view.search_query.clear();
                            this.metadata_search_input.update(cx, |inp, cx| {
                                inp.set_value(String::new(), window, cx);
                            });
                            cx.notify();
                        });
                    }),
                },
                cx,
            )
            .into_any_element()
        });
        let watch_active = self.settings.watch_folder_enabled;
        let cap_is_recording = self.capture_view.read(cx).is_recording();
        let active_page = self.active_page;
        let active_downloads = self.download_view.read(cx).active_count();
        let preset_label = self
            .selected_preset
            .resolved_display_name(&self.settings.preset_options);
        let title_left_inset = if cfg!(target_os = "macos") {
            px(92.0)
        } else {
            px(12.0)
        };
        let capsule_btn = |id: &'static str, active: bool| {
            div()
                .id(id)
                .w(px(30.0))
                .h(px(28.0))
                .rounded(design::radius::PILL)
                .bg(if active {
                    design::surface::CAPSULE_HOVER
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
        };

        div()
            .relative()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &crate::Quit, _, cx| {
                this.request_quit(cx);
            }))
            .on_key_down(cx.listener(Self::handle_global_key_down))
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            .drag_over::<ExternalPaths>(|style, _, _, _| {
                style
                    .border_2()
                    .border_color(design::ring::DRAG_OVER)
                    .bg(design::surface::CARD_DRAG_OVER)
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let list = paths.paths();
                if list.len() == 1 && is_camera_card_directory(&list[0]) {
                    let card_dir = list[0].clone();
                    let bins = this.binaries.clone();
                    this.camera_card_view.update(cx, |cv, cx| {
                        cv.sync_binaries(bins, cx);
                        cv.scan_folder(card_dir, window, cx);
                    });
                    this.active_page = ActivePage::CameraCard;
                    cx.notify();
                } else {
                    this.enqueue_paths(list.to_vec(), cx);
                }
            }))
            // Unified SwiftUI-style Titlebar + Grouped Icon Toolbar Capsules (Quiet polish)
            .child(
                div()
                    .w_full()
                    .h(px(52.0))
                    .pl(title_left_inset)
                    .pr_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    // Left: Window Title (click returns to Queue; drags window)
                    .child(
                        div()
                            .id("titlebar-brand")
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.active_page != ActivePage::Queue {
                                    this.active_page = ActivePage::Queue;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme_fg)
                                    .truncate()
                                    .child("Aagedal Media Converter"),
                            )
                            .when(self.is_converting, |el| {
                                el.child(
                                    div()
                                        .px_2()
                                        .py(px(1.0))
                                        .rounded(design::radius::PILL)
                                        .bg(design::chip::BLUE.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::chip::BLUE.border)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(design::chip::BLUE.fg)
                                        .child(format!("{overall:.0}%")),
                                )
                            })
                            .when(watch_pending_count > 0, |el| {
                                let tip = if watch_pending_count == 1 {
                                    "1 watch-folder file is waiting to finish copying"
                                } else {
                                    "Watch-folder files are waiting to finish copying"
                                };
                                el.child(
                                    div()
                                        .id("watch-pending-pill")
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(design::radius::PILL)
                                        .bg(design::chip::AMBER.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(if self.show_watch_pending_popover {
                                            design::ring::SELECTED
                                        } else {
                                            design::chip::AMBER.border
                                        })
                                        .hover(|s| s.bg(design::c_rgba(0xf59e0b38)))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools_menu = false;
                                            this.show_preset_drawer = false;
                                            this.show_watch_pending_popover =
                                                !this.show_watch_pending_popover;
                                            cx.notify();
                                        }))
                                        .tooltip(design::tooltip(tip))
                                        .child(icon(AmcIcon::Clock, 12.0, rgb(0xfbbf24)))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(design::chip::AMBER.fg)
                                                .child(format!("{watch_pending_count} Waiting")),
                                        ),
                                )
                            }),
                    )
                    // Right: Grouped Icon Toolbar Capsules matching SwiftUI (SCR-20261210-qckc / qdko)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            // Capsule 1: Convert / Stop + Output Folder
                            .child(
                                div()
                                    .px_1()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(if self.is_converting {
                                        capsule_btn("cancel-encode", true)
                                            .tooltip(design::tooltip("Stop conversion (Ctrl/Cmd+Enter)"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_conversion(cx);
                                            }))
                                            .child(icon(AmcIcon::StopCircle, 16.0, rgb(0xf87171)))
                                    } else {
                                        capsule_btn("start-encode", false)
                                            .tooltip(design::tooltip(
                                                "Start batch conversion (Ctrl/Cmd+Enter · Alt+Click to pick output folder first)",
                                            ))
                                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                if can_start {
                                                    if ev.modifiers().alt {
                                                        this.pick_output_folder_and_start_conversion(cx);
                                                    } else {
                                                        this.start_conversion(cx);
                                                    }
                                                }
                                            }))
                                            .child(icon(
                                                AmcIcon::PlayCircle,
                                                16.0,
                                                if can_start {
                                                    rgb(0x4ade80)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            ))
                                    })
                                    .child(
                                        capsule_btn("output-dir", false)
                                            .tooltip(design::tooltip("Choose output folder"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_output_folder_dialog(cx);
                                            }))
                                            .child(icon(
                                                AmcIcon::FolderOutput,
                                                15.0,
                                                design::c_rgb(0x9a9aa4),
                                            )),
                                    ),
                            )
                            // Capsule 2: Watch Folder (yellow) | Capture (red) | Add Files (blue) | Download URL (teal)
                            .child(
                                div()
                                    .px_1()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        capsule_btn(
                                            "watch-drawer-toggle",
                                            self.show_watch_drawer || watch_active,
                                        )
                                        .tooltip(design::tooltip("Watch folder monitoring"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools_menu = false;
                                            this.show_watch_drawer = !this.show_watch_drawer;
                                            cx.notify();
                                        }))
                                        .child(icon(AmcIcon::Eye, 16.0, rgb(0xfacc15))),
                                    )
                                    .child(
                                        capsule_btn(
                                            "capture-toggle",
                                            active_page == ActivePage::Capture || cap_is_recording,
                                        )
                                        .tooltip(design::tooltip("Screen & audio capture"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools_menu = false;
                                            if this.active_page == ActivePage::Capture {
                                                this.active_page = ActivePage::Queue;
                                            } else {
                                                let bins = this.binaries.clone();
                                                let cap_cfg = this.settings.capture.clone();
                                                this.capture_view.update(cx, |cv, cx| {
                                                    cv.sync_config(bins, cap_cfg, cx);
                                                    cv.refresh_devices(cx);
                                                });
                                                this.active_page = ActivePage::Capture;
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon(AmcIcon::RecordCircle, 16.0, rgb(0xef4444))),
                                    )
                                    .child(
                                        capsule_btn("add-files", false)
                                            .tooltip(design::tooltip("Import media files (Ctrl/Cmd+O)"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_tools_menu = false;
                                                this.open_add_files_dialog(cx);
                                            }))
                                            .child(icon(AmcIcon::PlusCircle, 16.0, rgb(0x3b82f6))),
                                    )
                                    .child(
                                        capsule_btn(
                                            "downloads-toggle",
                                            active_page == ActivePage::Downloads
                                                || self.show_url_overlay
                                                || active_downloads > 0,
                                        )
                                        .tooltip(design::tooltip(
                                            "Quick download URL overlay (Ctrl/Cmd+U)",
                                        ))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.show_tools_menu = false;
                                            if this.active_page == ActivePage::Downloads {
                                                this.active_page = ActivePage::Queue;
                                                cx.notify();
                                            } else if this.show_url_overlay {
                                                this.show_url_overlay = false;
                                                cx.notify();
                                            } else {
                                                this.open_url_overlay(window, cx);
                                            }
                                        }))
                                        .child(icon(
                                            AmcIcon::DownloadCircle,
                                            16.0,
                                            rgb(0x2dd4bf),
                                        )),
                                    ),
                            )
                            // Capsule 3: Reset All + Layers / Tools Popover
                            .child(
                                div()
                                    .px_1()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        capsule_btn("reset-all", false)
                                            .tooltip(design::tooltip(
                                                "Reset all completed & failed items (Alt+Click to invert clear-edits policy)",
                                            ))
                                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                if has_resettable {
                                                    let policy = if ev.modifiers().alt {
                                                        !this.settings.reset_clears_edits
                                                    } else {
                                                        this.settings.reset_clears_edits
                                                    };
                                                    this.reset_all_items_with_policy(policy, cx);
                                                }
                                            }))
                                            .child(icon(
                                                AmcIcon::ResetCircle,
                                                15.0,
                                                if has_resettable {
                                                    rgb(0xe4e4e7)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            )),
                                    )
                                    .child(
                                        capsule_btn("merge-quick", active_page == ActivePage::Merge)
                                            .tooltip(design::tooltip(
                                                "Merge / Stitch queue clips in timeline",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_tools_menu = false;
                                                if this.active_page == ActivePage::Merge {
                                                    this.active_page = ActivePage::Queue;
                                                } else {
                                                    this.sync_merge_clips_from_queue(cx);
                                                    this.active_page = ActivePage::Merge;
                                                }
                                                cx.notify();
                                            }))
                                            .child(icon(
                                                AmcIcon::FilmStack,
                                                15.0,
                                                if active_page == ActivePage::Merge {
                                                    rgb(0x4ade80)
                                                } else if self.items.len() >= 2 {
                                                    rgb(0x86efac)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            )),
                                    )
                                    .child(
                                        capsule_btn("clear-all-toolbar", false)
                                            .tooltip(design::tooltip("Clear entire queue…"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.is_converting
                                                    && (!this.items.is_empty()
                                                        || !this.groups.is_empty())
                                                {
                                                    this.show_tools_menu = false;
                                                    this.confirm_action =
                                                        Some(ConfirmAction::ClearQueue);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(icon(
                                                AmcIcon::RemoveCircle,
                                                15.0,
                                                if !self.is_converting
                                                    && (!self.items.is_empty()
                                                        || !self.groups.is_empty())
                                                {
                                                    rgb(0xf87171)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            )),
                                    )
                                    .child(
                                        capsule_btn("tools-menu-toggle", self.show_tools_menu)
                                            .tooltip(design::tooltip("Groups, Timeline, Analytics & Pro Tools"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_tools_menu = !this.show_tools_menu;
                                                cx.notify();
                                            }))
                                            .child(icon(
                                                AmcIcon::Layers,
                                                15.0,
                                                if self.show_tools_menu {
                                                    rgb(0x60a5fa)
                                                } else {
                                                    design::c_rgb(0xb4b4be)
                                                },
                                            )),
                                    ),
                            )
                            // Capsule 4: Preset Picker Dropdown Pill (`VideoLoop ⇕ | 🎚`)
                            .child(
                                div()
                                    .h(px(32.0))
                                    .p(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(if self.show_preset_drawer {
                                        design::ring::SELECTED
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .id("preset-toggle")
                                            .h(px(28.0))
                                            .min_w(px(136.0))
                                            .max_w(px(192.0))
                                            .pl_2p5()
                                            .pr_2()
                                            .rounded(design::radius::PILL)
                                            .bg(if self.show_preset_drawer {
                                                design::surface::CAPSULE_HOVER
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_tools_menu = false;
                                                this.show_preset_drawer = !this.show_preset_drawer;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme_fg)
                                                    .truncate()
                                                    .child(preset_label.clone()),
                                            )
                                            .child(icon(
                                                AmcIcon::ChevronsUpDown,
                                                13.0,
                                                theme_muted,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .w(design::HAIRLINE)
                                            .h(px(14.0))
                                            .bg(design::ring::DEFAULT),
                                    )
                                    .child(
                                        div()
                                            .id("preset-open-settings")
                                            .w(px(28.0))
                                            .h(px(28.0))
                                            .rounded(design::radius::PILL)
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(design::tooltip("Configure active preset options"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let active = this.selected_preset;
                                                this.open_settings_for_preset(active, window, cx);
                                            }))
                                            .child(icon(AmcIcon::Sliders, 13.0, theme_muted)),
                                    ),
                            )
                            // Circle Button: Settings (`⚙`, blue)
                            .child(
                                div()
                                    .id("settings-toggle")
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded(design::radius::PILL)
                                    .bg(if active_page == ActivePage::Settings {
                                        design::surface::CAPSULE_HOVER
                                    } else {
                                        design::surface::CAPSULE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if active_page == ActivePage::Settings {
                                        design::ring::SELECTED
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .shadow(design::shadow::card())
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(design::tooltip("Settings & Preferences (Ctrl/Cmd+,)"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_tools_menu = false;
                                        if this.active_page == ActivePage::Settings {
                                            this.settings_view.update(cx, |sv, cx| {
                                                sv.cancel_shortcut_recording(cx)
                                            });
                                            this.active_page = ActivePage::Queue;
                                        } else {
                                            let s = this.settings.clone();
                                            let b = this.binaries.clone();
                                            let mpv = this.mpv_preview.read(cx).is_available();
                                            this.settings_view.update(cx, |sv, cx| {
                                                sv.sync_from_app(s, b, mpv, window, cx);
                                            });
                                            this.active_page = ActivePage::Settings;
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon(AmcIcon::Settings, 16.0, rgb(0x3b82f6))),
                            ),
                    ),
            )
            // Collapsible Watch Folder Drawer
            .when_some(watch_drawer, |el, drawer| el.child(drawer))
            // Notice banner (if any)
            .when_some(self.status_notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_4()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(design::banner::WARNING.fg)
                                .child(msg),
                        )
                        .child(
                            Button::new("dismiss-status-notice")
                                .ghost()
                                .xsmall()
                                .label("×")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.status_notice = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            // Main Split Area (Queue + Inspector | Metadata | Downloads | Settings)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when_some(metadata_panel, |el, panel| el.child(panel))
                    .when(active_page == ActivePage::CameraCard, |el| {
                        el.child(self.camera_card_view.clone())
                    })
                    .when(active_page == ActivePage::Capture, |el| {
                        el.child(self.capture_view.clone())
                    })
                    .when(active_page == ActivePage::Merge, |el| {
                        el.child(self.merge_view.clone())
                    })
                    .when(active_page == ActivePage::Analytics, |el| {
                        el.child(self.analytics_view.clone())
                    })
                    .when(active_page == ActivePage::Transcribe, |el| {
                        el.child(self.transcription_view.clone())
                    })
                    .when(active_page == ActivePage::Upload, |el| {
                        el.child(self.upload_view.clone())
                    })
                    .when(active_page == ActivePage::Downloads, |el| {
                        el.child(self.download_view.clone())
                    })
                    .when(active_page == ActivePage::History, |el| {
                        el.child(self.history_view.clone())
                    })
                    .when(active_page == ActivePage::Settings, |el| {
                        el.child(self.settings_view.clone())
                    })
                    .when(active_page == ActivePage::Queue, |el| {
                        let total_items = self.items.len() + self.groups.len();
                        let waiting_cnt = self
                            .items
                            .iter()
                            .filter(|i| {
                                matches!(
                                    i.status,
                                    ConversionStatus::Waiting | ConversionStatus::Converting
                                )
                            })
                            .count()
                            + self
                                .groups
                                .iter()
                                .filter(|g| {
                                    matches!(
                                        g.effective_status(),
                                        ConversionStatus::Waiting | ConversionStatus::Converting
                                    )
                                })
                                .count();
                        let done_cnt = self
                            .items
                            .iter()
                            .filter(|i| i.status == ConversionStatus::Done)
                            .count()
                            + self
                                .groups
                                .iter()
                                .filter(|g| g.effective_status() == ConversionStatus::Done)
                                .count();
                        let failed_cnt = self
                            .items
                            .iter()
                            .filter(|i| {
                                matches!(
                                    i.status,
                                    ConversionStatus::Failed | ConversionStatus::Cancelled
                                )
                            })
                            .count()
                            + self
                                .groups
                                .iter()
                                .filter(|g| {
                                    matches!(
                                        g.effective_status(),
                                        ConversionStatus::Failed | ConversionStatus::Cancelled
                                    )
                                })
                                .count();
                        let queue_is_truly_empty = self.items.is_empty() && self.groups.is_empty();
                        el.child(
                            div()
                                .id("queue-scroll-pane")
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .p_4()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .when(!queue_is_truly_empty, |el| {
                                    el.child(
                                        div()
                                            .w_full()
                                            .px_2()
                                            .py_1()
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .shadow(design::shadow::well_inset())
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
                                                    .children(
                                                        [
                                                            (QueueFilter::All, format!("All ({total_items})")),
                                                            (QueueFilter::Waiting, format!("Waiting ({waiting_cnt})")),
                                                            (QueueFilter::Done, format!("Done ({done_cnt})")),
                                                            (QueueFilter::Failed, format!("Failed ({failed_cnt})")),
                                                        ]
                                                        .into_iter()
                                                        .map(|(flt, lbl)| {
                                                            let active = self.queue_filter == flt;
                                                            let btn = Button::new(SharedString::from(format!(
                                                                "qflt-{flt:?}"
                                                            )))
                                                            .xsmall()
                                                            .label(lbl);
                                                            let btn = if active {
                                                                btn.primary()
                                                            } else {
                                                                btn.ghost()
                                                            };
                                                            btn.on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.queue_filter = flt;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                        }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .w(px(164.0))
                                                            .child(
                                                                Input::new(&self.queue_search_input)
                                                                    .xsmall(),
                                                            ),
                                                    )
                                                    .when(!self.queue_search_query.is_empty(), |el| {
                                                        el.child(
                                                            Button::new("queue-clear-search")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("×")
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.queue_search_query.clear();
                                                                        this.queue_search_input
                                                                            .update(cx, |inp, cx| {
                                                                                inp.set_value(
                                                                                    String::new(),
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            });
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .when(self.items.len() >= 2 && !self.is_converting, |el| {
                                                        el.child(
                                                            Button::new("queue-sort-cycle")
                                                                .ghost()
                                                                .xsmall()
                                                                .label(self.queue_sort.label())
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        let next = this.queue_sort.next();
                                                                        this.apply_queue_sort(next, cx);
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .child({
                                                        let compact = self.settings.compact_queue_view;
                                                        let btn = Button::new("queue-compact-toggle")
                                                            .xsmall()
                                                            .label(if compact {
                                                                "Compact: On"
                                                            } else {
                                                                "Compact"
                                                            });
                                                        let btn = if compact {
                                                            btn.primary()
                                                        } else {
                                                            btn.ghost()
                                                        };
                                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                                            this.settings.compact_queue_view =
                                                                !this.settings.compact_queue_view;
                                                            this.save_settings_safely();
                                                            cx.notify();
                                                        }))
                                                    })
                                                    .when(failed_cnt > 0 && !self.is_converting, |el| {
                                                        el.child(
                                                            Button::new("queue-retry-failed")
                                                                .outline()
                                                                .xsmall()
                                                                .label(format!("Retry Failed ({failed_cnt})"))
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    for item in &mut this.items {
                                                                        if matches!(
                                                                            item.status,
                                                                            ConversionStatus::Failed
                                                                                | ConversionStatus::Cancelled
                                                                        ) {
                                                                            item.reset();
                                                                        }
                                                                    }
                                                                    for grp in &mut this.groups {
                                                                        if matches!(
                                                                            grp.effective_status(),
                                                                            ConversionStatus::Failed
                                                                                | ConversionStatus::Cancelled
                                                                        ) {
                                                                            grp.reset();
                                                                        }
                                                                    }
                                                                    this.queue_filter = QueueFilter::All;
                                                                    cx.notify();
                                                                })),
                                                        )
                                                    })
                                                    .when(done_cnt > 0 && !self.is_converting, |el| {
                                                        el.child(
                                                            Button::new("queue-clear-done")
                                                                .ghost()
                                                                .xsmall()
                                                                .label(format!("Clear Done ({done_cnt})"))
                                                                .on_click(cx.listener(|this, _, window, cx| {
                                                                    let removed_ids: Vec<QueueItemId> = this
                                                                        .items
                                                                        .iter()
                                                                        .filter(|i| i.status == ConversionStatus::Done)
                                                                        .map(|i| i.id)
                                                                        .chain(
                                                                            this.groups
                                                                                .iter()
                                                                                .filter(|g| g.effective_status() == ConversionStatus::Done)
                                                                                .flat_map(|g| g.items.iter().map(|i| i.id)),
                                                                        )
                                                                        .collect();
                                                                    this.items.retain(|i| i.status != ConversionStatus::Done);
                                                                    this.groups.retain(|g| g.effective_status() != ConversionStatus::Done);
                                                                    for id in removed_ids {
                                                                        this.thumbnails.remove(&id);
                                                                    }
                                                                    if this.selected_group_id.is_some_and(|gid| {
                                                                        !this.groups.iter().any(|g| g.id == gid)
                                                                    }) {
                                                                        this.selected_group_id = None;
                                                                    }
                                                                    if this.selected_item_id.is_some_and(|sel| {
                                                                        this.find_item(sel).is_none()
                                                                    }) {
                                                                        this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                                                        if let Some(next_id) = this.items.first().map(|i| i.id) {
                                                                            this.select_item(next_id, window, cx);
                                                                        } else {
                                                                            this.selected_item_id = None;
                                                                            this.clear_inspector_inputs(window, cx);
                                                                        }
                                                                    }
                                                                    this.persist_last_session();
                                                                    cx.notify();
                                                                })),
                                                        )
                                                    }),
                                            ),
                                    )
                                })
                                // Multi-Select Batch Action Bar (Shift/Cmd-click or Cmd/Ctrl+A)
                                .when(multi_select_active, |el| {
                                    let sel_count = self.selected_item_ids.len();
                                    el.child(
                                        div()
                                            .w_full()
                                            .px_3()
                                            .py_1p5()
                                            .rounded(design::radius::MD)
                                            .bg(design::chip::BLUE.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SELECTED)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(0xbfdbfe))
                                                    .child(format!("{sel_count} clips selected")),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("batch-group-sel")
                                                            .primary()
                                                            .xsmall()
                                                            .disabled(self.is_converting)
                                                            .label("Group Selected (Ctrl/Cmd+G)")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.group_selected_items(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-preset-sel")
                                                            .outline()
                                                            .xsmall()
                                                            .disabled(self.is_converting)
                                                            .label("Set Preset…")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.preset_override_target =
                                                                        Some(PresetOverrideTarget::BatchSelected);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-mute-sel")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Toggle Mute")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.batch_toggle_mute_selected(
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-date-sel")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Toggle Date Tag")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.batch_toggle_date_tag_selected(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-reset-sel")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Reset")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.batch_reset_selected(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-remove-sel")
                                                            .danger()
                                                            .xsmall()
                                                            .disabled(self.is_converting)
                                                            .label("Remove")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.batch_remove_selected(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-clear-sel")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Clear")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.selected_item_ids.clear();
                                                                    if let Some(s) =
                                                                        this.selected_item_id
                                                                    {
                                                                        this.selected_item_ids
                                                                            .insert(s);
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    )
                                })
                                .when(queue_is_truly_empty, |el| {
                                    // SwiftUI-faithful borderless empty state (SCR-20261210-qckc)
                                    el.items_center()
                                        .justify_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                if ev.click_count >= 2 {
                                                    this.open_add_files_dialog(cx);
                                                }
                                            }),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .max_w(px(520.0))
                                                .px_6()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div().mb_2().child(icon(
                                                        AmcIcon::FilmStack,
                                                        48.0,
                                                        design::c_rgb(0x8e8e98),
                                                    )),
                                                )
                                                .child(
                                                    div()
                                                        .text_lg()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(design::c_rgb(0xc8c8d0))
                                                        .child("Drag and drop video files here"),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child("or double click to import"),
                                                )
                                                .child(
                                                    div()
                                                        .mt_5()
                                                        .w_full()
                                                        .text_center()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(
                                                            WORKFLOW_TIPS[self.tip_index
                                                                % WORKFLOW_TIPS.len()],
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("empty-cycle-tip")
                                                        .mt_1()
                                                        .text_xs()
                                                        .text_color(design::c_rgb(0x6e6e78))
                                                        .hover(|s| s.text_color(theme_muted))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.tip_index = (this.tip_index + 1)
                                                                % WORKFLOW_TIPS.len();
                                                            cx.notify();
                                                        }))
                                                        .child("Control + R to load a new random tip"),
                                                )
                                                .when_some(
                                                    self.last_session
                                                        .clone()
                                                        .filter(|s| s.existing_clip_count() > 0),
                                                    |el, snap| {
                                                        let cnt = snap.existing_clip_count();
                                                        el.child(
                                                            div().mt_4().child(
                                                                Button::new("empty-restore-session")
                                                                    .outline()
                                                                    .xsmall()
                                                                    .label(format!(
                                                                        "Restore Last Session ({cnt})"
                                                                    ))
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.restore_last_session(
                                                                                snap.clone(),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            ),
                                                        )
                                                    },
                                                ),
                                        )
                                })
                                .children(group_cards)
                                .children(cards),
                        )
                    }),
            )
            // Floating bottom-left History & Last Session corner controls (Swift HistoryCornerButtons)
            .when(active_page == ActivePage::Queue, |el| {
                let last_sess_count = (!self.last_session_dismissed)
                    .then(|| self.last_session.as_ref().map(|s| s.total_clip_count()))
                    .flatten()
                    .filter(|&n| n > 0);
                el.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .left_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("floating-history-btn")
                                .w(px(34.0))
                                .h(px(34.0))
                                .rounded(design::radius::LG)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(design::tooltip("Encode History & Statistics"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_tools_menu = false;
                                    this.sync_history_view(cx);
                                    this.active_page = ActivePage::History;
                                    cx.notify();
                                }))
                                .child(icon(AmcIcon::History, 16.0, design::c_rgb(0xb4b4be))),
                        )
                        .when_some(last_sess_count, |el, cnt| {
                            el.child(
                                div()
                                    .id("floating-last-session-pill")
                                    .h(px(34.0))
                                    .px_3()
                                    .rounded(design::radius::LG)
                                    .bg(design::surface::POPOVER)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::ACCENT_SUBTLE)
                                    .shadow(design::shadow::popover())
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0x93c5fd))
                                    .tooltip(design::tooltip(
                                        "Review and selectively restore clips from your previous session",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_tools_menu = false;
                                        this.sync_history_view(cx);
                                        this.history_view.update(cx, |hv, cx| {
                                            hv.open_last_session_tab(cx);
                                        });
                                        this.active_page = ActivePage::History;
                                        cx.notify();
                                    }))
                                    .child(format!("Last Session · {cnt}")),
                            )
                        }),
                )
            })
            // Floating bottom-center Conversion Progress Pill (only visible while converting)
            .when(self.is_converting && active_page == ActivePage::Queue, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded(design::radius::PILL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_3()
                                .child({
                                    let active_clip = self
                                        .items
                                        .iter()
                                        .chain(self.groups.iter().flat_map(|g| g.items.iter()))
                                        .find(|i| i.status == ConversionStatus::Converting);
                                    let total_batch = done_count + waiting_count + usize::from(active_clip.is_some());
                                    let current_num = (done_count + 1).min(total_batch.max(1));
                                    let queue_eta = self
                                        .batch_started_at
                                        .and_then(|started| {
                                            let elapsed = started.elapsed().as_secs_f64();
                                            let gained = overall as f64 - self.batch_start_progress;
                                            if elapsed > 5.0 && gained > 1.0 && overall < 99.5 {
                                                let rem =
                                                    elapsed * ((100.0 - overall as f64) / gained);
                                                Some(format!(" · Queue ~{}", format_duration(rem)))
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or_default();
                                    let clip_caption = if let Some(ac) = active_clip {
                                        let eta_part = ac
                                            .eta_label
                                            .as_deref()
                                            .map(|e| format!(" · File {e}"))
                                            .unwrap_or_default();
                                        format!(
                                            "{current_num}/{total_batch} · {} · {overall:.0}%{eta_part}{queue_eta}",
                                            ac.file_name()
                                        )
                                    } else {
                                        format!(
                                            "Converting · {overall:.0}%{queue_eta} ({done_count} done · {waiting_count} waiting)"
                                        )
                                    };
                                    div()
                                        .max_w(px(480.0))
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme_fg)
                                        .child(clip_caption)
                                })
                                .child(
                                    div().w(px(140.0)).child(
                                        Progress::new("overall-progress").value(overall),
                                    ),
                                )
                                .child(
                                    Button::new("floating-stop-btn")
                                        .danger()
                                        .xsmall()
                                        .label("Stop")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_conversion(cx);
                                        })),
                                ),
                        ),
                )
            })
            .when(self.show_preset_drawer, |el| {
                el.child(self.render_preset_selector_drawer(cx))
            })
            .when(self.show_tools_menu, |el| {
                el.child(self.render_tools_popover(cx))
            })
            .when_some(self.active_sheet, |el, sheet| match sheet {
                ActiveSheet::Preview(id) => el.child(self.render_preview_sheet(id, cx)),
                ActiveSheet::AudioRouting(id) => el.child(self.render_audio_routing_sheet(id, cx)),
                ActiveSheet::Inspector => el.child(self.render_inspector_sheet(cx)),
                ActiveSheet::DcpMetadata(id) => el.child(self.render_dcp_metadata_sheet(id, cx)),
                ActiveSheet::ImfMetadata(id) => el.child(self.render_imf_metadata_sheet(id, cx)),
                ActiveSheet::Timecode(id) => el.child(self.render_timecode_sheet(id, cx)),
                ActiveSheet::ErrorDetails(id) => el.child(self.render_error_details_sheet(id, cx)),
                ActiveSheet::TrackPicker(id, mode) => {
                    el.child(self.render_track_picker_sheet(id, mode, cx))
                }
                ActiveSheet::MetadataPopover(id) => {
                    el.child(self.render_metadata_popover_sheet(id, cx))
                }
            })
            // Floating P2 Import Progress Overlay (Swift P2ImportProgressOverlay.swift)
            .when_some(self.p2_import_progress.clone(), |el, (frac, msg)| {
                el.child(
                    div()
                        .absolute()
                        .bottom_12()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_4()
                                .py_2()
                                .rounded(design::radius::PILL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme_fg)
                                        .child(msg),
                                )
                                .child(
                                    div()
                                        .w(px(120.0))
                                        .child(Progress::new("p2-import-prog").value(frac * 100.0)),
                                )
                                .child(
                                    Button::new("p2-import-cancel")
                                        .danger()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(flag) = &this.p2_import_cancel {
                                                flag.store(true, Ordering::Relaxed);
                                            }
                                            this.p2_import_progress = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            // Floating P2 Import Failure Capsule (Swift P2ImportProgressOverlay.failureMessage)
            .when_some(self.p2_import_failure_message.clone(), |el, msg| {
                el.child(
                    div()
                        .absolute()
                        .bottom_12()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_4()
                                .py_2()
                                .rounded(design::radius::PILL)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!("⚠ {msg}")),
                                )
                                .child(
                                    Button::new("p2-fail-dismiss")
                                        .ghost()
                                        .xsmall()
                                        .label("Dismiss")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.p2_import_failure_message = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            // Floating Group Created Toast (Swift VideoFileListView GroupCreatedOverlay)
            .when_some(self.group_created_toast.clone(), |el, (gid, gname)| {
                el.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .right_3()
                        .px_3()
                        .py_2()
                        .rounded(design::radius::LG)
                        .bg(design::surface::POPOVER)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::ACCENT_SUBTLE)
                        .shadow(design::shadow::popover())
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0x93c5fd))
                                .child(format!("Group \"{gname}\" created")),
                        )
                        .child(
                            Button::new("grp-toast-show")
                                .outline()
                                .xsmall()
                                .label("Select")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_group(gid, window, cx);
                                    this.group_created_toast = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("grp-toast-dismiss")
                                .ghost()
                                .xsmall()
                                .label("✕")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.group_created_toast = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when_some(self.preset_override_target, |el, target| {
                el.child(self.render_preset_override_popover(target, cx))
            })
            .when_some(self.context_menu, |el, menu| {
                el.child(self.render_queue_context_menu(menu, cx))
            })
            .when_some(self.confirm_action, |el, action| {
                el.child(self.render_confirm_modal(action, cx))
            })
            .when(self.show_watch_pending_popover, |el| {
                el.child(self.render_watch_pending_popover(cx))
            })
            .when(self.show_url_overlay, |el| {
                el.child(self.render_url_input_overlay(cx))
            })
            .when(self.show_preset_quick_select, |el| {
                el.child(self.render_preset_quick_select_overlay(cx))
            })
            .when(self.show_about_modal, |el| {
                el.child(self.render_about_modal(cx))
            })
            // Floating Update Notification Banner (Swift UpdateNotificationView parity)
            .when_some(
                (!self.update_banner_dismissed)
                    .then(|| self.update_banner_release.clone())
                    .flatten(),
                |el, rel| {
                    let rel_url = rel.release_url.clone();
                    el.child(
                        div()
                            .id("update-notif-banner")
                            .absolute()
                            .top(px(58.0))
                            .right_4()
                            .w(px(340.0))
                            .p_3()
                            .rounded(design::radius::LG)
                            .bg(design::surface::POPOVER)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SELECTED)
                            .shadow(design::shadow::popover())
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0x93c5fd))
                                            .child(format!("Update Available: v{}", rel.latest_version)),
                                    )
                                    .child(
                                        Button::new("update-banner-dismiss")
                                            .ghost()
                                            .xsmall()
                                            .label("Dismiss")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.update_banner_dismissed = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "Current: v{} → Latest: v{}",
                                        rel.current_version, rel.latest_version
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("update-banner-open")
                                            .primary()
                                            .xsmall()
                                            .label("Release Notes & Download ↗")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.open_url(&rel_url);
                                                this.update_banner_dismissed = true;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                },
            )
    }
}

/// Auto-clamps a sanitized SMPTE timecode (`HH:MM:SS:FF` or `HH:MM:SS;FF`) into valid field bounds
/// and repairs invalid drop-frame `:00`/`:01` on non-10th minutes (Swift `TimecodeView.swift`).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn queue_filter_matches_expected_statuses() {
        assert!(QueueFilter::All.matches(ConversionStatus::Waiting));
        assert!(QueueFilter::All.matches(ConversionStatus::Failed));
        assert!(QueueFilter::Waiting.matches(ConversionStatus::Waiting));
        assert!(QueueFilter::Waiting.matches(ConversionStatus::Converting));
        assert!(!QueueFilter::Waiting.matches(ConversionStatus::Done));
        assert!(QueueFilter::Done.matches(ConversionStatus::Done));
        assert!(QueueFilter::Failed.matches(ConversionStatus::Failed));
        assert!(QueueFilter::Failed.matches(ConversionStatus::Cancelled));
        assert!(!QueueFilter::Failed.matches(ConversionStatus::Done));
    }

    #[::core::prelude::v1::test]
    fn reset_item_with_policy_respects_clear_edits_flag() {
        let mut item = QueueItem::new(PathBuf::from("/tmp/sample.mov"));
        item.status = ConversionStatus::Failed;
        item.error_message = Some("error".into());
        item.trim = TrimPlan {
            start: Some(2.0),
            end: Some(8.0),
        };
        item.crop = Some(amc_core::CropRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
            preset: None,
        });

        ConverterAppView::reset_item_with_policy(&mut item, false);
        assert_eq!(item.status, ConversionStatus::Waiting);
        assert!(item.error_message.is_none());
        assert_eq!(item.trim.start, Some(2.0));
        assert!(item.crop.is_some());

        item.status = ConversionStatus::Done;
        ConverterAppView::reset_item_with_policy(&mut item, true);
        assert_eq!(item.status, ConversionStatus::Waiting);
        assert!(item.trim.start.is_none());
        assert!(item.crop.is_none());
    }

    #[::core::prelude::v1::test]
    fn sanitizes_and_clamps_timecode_and_redacts_diagnostics() {
        assert_eq!(
            sanitize_and_clamp_timecode("29:99:75:45", Some(25.0)).as_deref(),
            Some("23:59:59:24")
        );
        // Drop-frame skips frames 00 and 01 on non-10th minutes
        assert_eq!(
            sanitize_and_clamp_timecode("01:01:00;00", Some(29.97)).as_deref(),
            Some("01:01:00;02")
        );
        // 10th minutes keep frame 00
        assert_eq!(
            sanitize_and_clamp_timecode("01:10:00;00", Some(29.97)).as_deref(),
            Some("01:10:00;00")
        );
        let red = redact_diagnostic_text("Download failed https://example.com/v?token=secret123 now");
        assert!(red.contains("https://example.com/v?<redacted>"));
        assert!(!red.contains("secret123"));
    }
}

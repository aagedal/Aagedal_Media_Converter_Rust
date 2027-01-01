use crate::design;
use amc_core::{
    DownloadHistoryEntry, DownloadHistoryStore, DownloadRequestOptions, DownloadSection,
    ScheduledDownloadItem, ScheduledDownloadQueue, YtDlpCookieSource, YtDlpEngine,
    YtDlpFilenameRestrictionMode, YtDlpQuality, download_keeps_system_awake, format_duration,
    format_utc_timestamp, now_utc_secs,
};
use amc_media::{
    CancelFlag, MediaBinaries, PowerAssertionGuard, YtDlpError, YtDlpInspectResult,
    YtDlpPlaylistEntry,
    YtDlpStopLevel, YtDlpStopSignal, ensure_ytdlp_and_deno, fetch_upcoming_stream_start,
    inspect_ytdlp_url_routed_with_options, run_download_routed_with_control,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    Running,
    Done,
    Failed,
    Cancelled,
}

impl DownloadStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Downloading",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

pub struct DownloadJob {
    pub id: Uuid,
    pub url: String,
    pub quality: YtDlpQuality,
    pub options: DownloadRequestOptions,
    pub status: DownloadStatus,
    pub progress: f64,
    pub stage: String,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub output_path: Option<PathBuf>,
    pub error: Option<String>,
    pub cancel_flag: CancelFlag,
    /// Graceful stop that keeps the file (Swift Stop); `cancel_flag` discards it.
    pub stop_signal: YtDlpStopSignal,
    /// Waiting for a scheduled stream or premiere to start.
    pub waiting_for_stream: bool,
    pub stream_starts_at_utc: Option<u64>,
    /// `--no-overwrites` found the file already downloaded here (offer Redownload).
    pub existing_path: Option<PathBuf>,
    /// Keeps the system from idle-sleeping while this download runs (Swift "Downloading a
    /// video" assertion), dropped while waiting far ahead of an announced stream start.
    power_guard: Option<PowerAssertionGuard>,
}

impl DownloadJob {
    /// Holds or drops this download's keep-awake guard to match its current state.
    fn refresh_power_guard(&mut self, keep_awake_while_waiting: bool) {
        let wanted = self.status == DownloadStatus::Running
            && download_keeps_system_awake(
                self.waiting_for_stream,
                self.stream_starts_at_utc,
                now_utc_secs(),
                keep_awake_while_waiting,
            );
        if wanted && self.power_guard.is_none() {
            self.power_guard = Some(PowerAssertionGuard::acquire("Downloading a video"));
        } else if !wanted {
            self.power_guard = None;
        }
    }
}

/// A playlist entry waiting for a download slot; its queue row already exists.
struct PendingPlaylistEntry {
    /// Job id of the queue row, reused when the download starts.
    placeholder_id: Uuid,
    url: String,
    title: String,
    quality: YtDlpQuality,
    options: DownloadRequestOptions,
}

pub const CLIP_SECTION_PADDING_SECS: f64 = 5.0;

#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Scheduled {
        job_id: Uuid,
        url: String,
        title: String,
        scheduled_at_utc: u64,
        thumbnail_url: Option<String>,
        requested_section: Option<DownloadSection>,
        audio_only: bool,
        auto_encode: bool,
        auto_upload: bool,
    },
    Started {
        job_id: Uuid,
        /// Row to reuse: the scheduled placeholder, or the failed row being retried.
        scheduled_id: Option<Uuid>,
        url: String,
        title: String,
        thumbnail_url: Option<String>,
        requested_section: Option<DownloadSection>,
        section_padding_secs: f64,
        audio_only: bool,
        auto_encode: bool,
        auto_upload: bool,
    },
    Progress {
        job_id: Uuid,
        progress: f64,
        stage: String,
        speed: Option<String>,
        eta: Option<String>,
        filename: Option<String>,
        engine_label: Option<String>,
        fallback_reason: Option<String>,
        is_live: Option<bool>,
        recorded_secs: Option<f64>,
        recorded_bytes: Option<u64>,
        growing_file: Option<PathBuf>,
        waiting_for_stream: Option<bool>,
    },
    Completed {
        job_id: Uuid,
        path: PathBuf,
        url: String,
        engine_label: String,
        requested_section: Option<DownloadSection>,
        section_padding_secs: f64,
        auto_enqueue: bool,
        auto_encode: bool,
        auto_upload: bool,
        fallback_reason: Option<String>,
        /// The user stopped the download; this is the partial file recovered from disk.
        recovered_partial: bool,
    },
    Failed {
        job_id: Uuid,
        error: String,
        /// `--no-overwrites` found the file already downloaded here.
        existing_path: Option<PathBuf>,
    },
    Cancelled {
        job_id: Uuid,
    },
    EnqueueFile(PathBuf),
    SettingsChanged {
        quality: YtDlpQuality,
        cookie_source: YtDlpCookieSource,
        auto_enqueue: bool,
        prefer_ytdlp_rs: bool,
        download_dir: PathBuf,
    },
    BinariesUpdated,
    Close,
    /// Stop was pressed; `forced` on the second press.
    Stopping {
        job_id: Uuid,
        forced: bool,
    },
    /// Announced start, title and thumbnail of a stream the download is waiting for.
    UpcomingStreamInfo {
        job_id: Uuid,
        starts_at_utc: Option<u64>,
        title: Option<String>,
        thumbnail_url: Option<String>,
    },
    /// A playlist entry waits for its turn; its row is added to the queue right away
    /// (Swift `startPlaylistDownload`).
    PlaylistEntryQueued {
        job_id: Uuid,
        batch_id: Uuid,
        url: String,
        title: String,
        audio_only: bool,
        auto_encode: bool,
        auto_upload: bool,
    },
}

pub struct DownloadView {
    binaries: MediaBinaries,
    download_dir: PathBuf,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    cookie_profile: String,
    filename_restriction: YtDlpFilenameRestrictionMode,
    auto_enqueue: bool,
    auto_encode: bool,
    auto_upload: bool,
    keep_awake_while_waiting: bool,
    growing_file_recording: bool,
    prefer_ytdlp_rs: bool,
    allow_private_network: bool,
    pending_playlist_queue: Vec<PendingPlaylistEntry>,
    selected_playlist_urls: HashSet<String>,
    url_input: Entity<InputState>,
    clip_enabled: bool,
    clip_start_input: Entity<InputState>,
    clip_end_input: Entity<InputState>,
    live_from_start: bool,
    jobs: Vec<DownloadJob>,
    history: DownloadHistoryStore,
    history_storage_warning: Option<String>,
    scheduled: ScheduledDownloadQueue,
    scheduled_storage_warning: Option<String>,
    inspect_result: Option<YtDlpInspectResult>,
    last_engine: Option<YtDlpEngine>,
    is_inspecting: bool,
    is_installing_tools: bool,
    tool_install_cancel: Option<CancelFlag>,
    _schedule_guard: Option<PowerAssertionGuard>,
    _schedule_task: Option<Task<()>>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for DownloadView {
    fn drop(&mut self) {
        if let Some(flag) = &self.tool_install_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        for job in &self.jobs {
            if job.status == DownloadStatus::Running {
                job.cancel_flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl EventEmitter<DownloadEvent> for DownloadView {}

impl DownloadView {
    pub fn new(
        binaries: MediaBinaries,
        download_dir: PathBuf,
        quality: YtDlpQuality,
        cookie_source: YtDlpCookieSource,
        auto_enqueue: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste video or audio URL (YouTube, Vimeo, Twitch, etc.)…")
        });
        let clip_start_input = cx.new(|cx| InputState::new(window, cx).placeholder("00:00"));
        let clip_end_input = cx.new(|cx| InputState::new(window, cx).placeholder("01:30"));

        let sub = cx.subscribe_in(&url_input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.start_download_from_input(window, cx);
            }
        });
        let sub_clip_start = cx.subscribe_in(&clip_start_input, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_clip_end = cx.subscribe_in(&clip_end_input, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        let (history, history_storage_warning) = DownloadHistoryStore::load_default_checked();
        let (scheduled, scheduled_storage_warning) = ScheduledDownloadQueue::load_default_checked();
        let mut view = Self {
            binaries,
            download_dir,
            quality,
            cookie_source,
            cookie_profile: String::new(),
            filename_restriction: YtDlpFilenameRestrictionMode::WindowsSafe,
            auto_enqueue,
            auto_encode: false,
            auto_upload: false,
            keep_awake_while_waiting: true,
            growing_file_recording: false,
            prefer_ytdlp_rs: true,
            allow_private_network: false,
            pending_playlist_queue: Vec::new(),
            selected_playlist_urls: HashSet::new(),
            url_input,
            clip_enabled: false,
            clip_start_input,
            clip_end_input,
            live_from_start: false,
            jobs: Vec::new(),
            history,
            history_storage_warning,
            scheduled,
            scheduled_storage_warning,
            inspect_result: None,
            last_engine: None,
            is_inspecting: false,
            is_installing_tools: false,
            tool_install_cancel: None,
            _schedule_guard: None,
            _schedule_task: None,
            notice: None,
            _subscriptions: vec![sub, sub_clip_start, sub_clip_end],
        };
        if !view.scheduled.is_empty() {
            view.ensure_schedule_timer(cx);
        }
        view
    }

    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.status == DownloadStatus::Running)
            .count()
    }

    pub fn sync_config(
        &mut self,
        binaries: MediaBinaries,
        download_dir: PathBuf,
        quality: YtDlpQuality,
        cookie_source: YtDlpCookieSource,
        auto_enqueue: bool,
        cx: &mut Context<Self>,
    ) {
        self.binaries = binaries;
        self.download_dir = download_dir;
        self.quality = quality;
        self.cookie_source = cookie_source;
        self.auto_enqueue = auto_enqueue;
        cx.notify();
    }

    pub fn set_prefer_ytdlp_rs(&mut self, prefer: bool, cx: &mut Context<Self>) {
        self.prefer_ytdlp_rs = prefer;
        cx.notify();
    }

    pub fn set_allow_private_network(&mut self, allow: bool, cx: &mut Context<Self>) {
        self.allow_private_network = allow;
        cx.notify();
    }

    pub fn set_growing_file_recording(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.growing_file_recording = enabled;
        cx.notify();
    }

    pub fn set_extended_options(
        &mut self,
        filename_restriction: YtDlpFilenameRestrictionMode,
        cookie_profile: String,
        auto_encode: bool,
        auto_upload: bool,
        keep_awake_while_waiting: bool,
        cx: &mut Context<Self>,
    ) {
        self.filename_restriction = filename_restriction;
        self.cookie_profile = cookie_profile;
        self.auto_encode = auto_encode;
        self.auto_upload = auto_upload;
        self.keep_awake_while_waiting = keep_awake_while_waiting;
        if !self.keep_awake_while_waiting {
            self._schedule_guard = None;
        } else if !self.scheduled.is_empty() && self._schedule_guard.is_none() {
            self._schedule_guard = Some(PowerAssertionGuard::acquire(
                "Waiting for scheduled download",
            ));
        }
        cx.notify();
    }

    /// Schedules a quick download initiated from the global `URLInputOverlay` (`Cmd/Ctrl+D`).
    #[allow(clippy::too_many_arguments)]
    pub fn schedule_quick_download(
        &mut self,
        url: String,
        delay_secs: u64,
        audio_only: bool,
        live_from_start: bool,
        section: Option<DownloadSection>,
        auto_enqueue: bool,
        auto_encode: bool,
        auto_upload: bool,
        hint_title: Option<String>,
        hint_thumbnail_url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let trimmed = url.trim().to_string();
        let lower = trimmed.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return Err("URL must start with http:// or https://".to_string());
        }
        self.auto_enqueue = auto_enqueue;
        let quality = if audio_only {
            YtDlpQuality::AudioM4a
        } else {
            self.quality
        };
        let options = DownloadRequestOptions {
            section: section.clone(),
            live_from_start,
            force_overwrite: false,
            filename_restriction: self.filename_restriction,
            cookie_profile: (!self.cookie_profile.trim().is_empty())
                .then(|| self.cookie_profile.clone()),
            auto_encode,
            auto_upload,
            deno_path: self.binaries.deno.clone(),
            growing_file_recording: self.growing_file_recording,
        };
        let item = ScheduledDownloadItem::with_options(trimmed.clone(), quality, delay_secs, options);
        let sched_id = item.id;
        let scheduled_at_utc = item.scheduled_at_utc;
        self.scheduled.schedule(item);
        if self.scheduled_storage_warning.is_none() {
            let _ = self.scheduled.save_default();
        }
        cx.emit(DownloadEvent::Scheduled {
            job_id: sched_id,
            url: trimmed.clone(),
            title: hint_title.unwrap_or(trimmed),
            scheduled_at_utc,
            thumbnail_url: hint_thumbnail_url,
            requested_section: section,
            audio_only,
            auto_encode,
            auto_upload,
        });
        self.ensure_schedule_timer(cx);
        cx.notify();
        Ok(())
    }

    /// Announces persisted scheduled downloads again so they return to the queue as rows
    /// after a relaunch (Swift `restoreScheduledDownloads`).
    pub fn restore_scheduled_placeholders(&mut self, cx: &mut Context<Self>) {
        for item in &self.scheduled.items {
            cx.emit(DownloadEvent::Scheduled {
                job_id: item.id,
                url: item.url.clone(),
                title: item.url.clone(),
                scheduled_at_utc: item.scheduled_at_utc,
                thumbnail_url: None,
                requested_section: item.options.section.clone(),
                audio_only: matches!(
                    item.quality,
                    YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
                ),
                auto_encode: item.options.auto_encode,
                auto_upload: item.options.auto_upload,
            });
        }
    }

    pub fn recent_history_entries(&self) -> &[amc_core::DownloadHistoryEntry] {
        &self.history.entries
    }

    pub fn prefill_url(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.url_input.update(cx, |input, cx| {
            input.set_value(url, window, cx);
        });
        cx.notify();
    }

    /// Starts a quick download initiated from the global `URLInputOverlay` (`Cmd/Ctrl+D`).
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_quick_download(
        &mut self,
        url: String,
        audio_only: bool,
        live_from_start: bool,
        section: Option<DownloadSection>,
        auto_enqueue: bool,
        auto_encode: bool,
        auto_upload: bool,
        hint_title: Option<String>,
        hint_thumbnail_url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let trimmed = url.trim().to_string();
        let lower = trimmed.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return Err("URL must start with http:// or https://".to_string());
        }
        self.auto_enqueue = auto_enqueue;
        let quality = if audio_only {
            match self.quality {
                YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus => {
                    self.quality
                }
                _ => YtDlpQuality::AudioM4a,
            }
        } else if matches!(
            self.quality,
            YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
        ) {
            YtDlpQuality::Best
        } else {
            self.quality
        };
        let options = DownloadRequestOptions {
            section,
            live_from_start,
            force_overwrite: false,
            filename_restriction: self.filename_restriction,
            cookie_profile: (!self.cookie_profile.trim().is_empty())
                .then(|| self.cookie_profile.clone()),
            auto_encode,
            auto_upload,
            deno_path: self.binaries.deno.clone(),
            growing_file_recording: self.growing_file_recording,
        };
        if self.start_download_url_with_context(
            trimmed,
            quality,
            options,
            None,
            hint_title,
            hint_thumbnail_url,
            cx,
        ) {
            Ok(())
        } else {
            Err(self
                .notice
                .clone()
                .unwrap_or_else(|| "Could not start download.".to_string()))
        }
    }

    /// Cancels an active download job or a scheduled download matching `id`.
    pub fn cancel_job_or_scheduled(&mut self, id: Uuid, cx: &mut Context<Self>) {
        // A playlist entry still waiting for its turn is skipped.
        if let Some(pos) = self
            .pending_playlist_queue
            .iter()
            .position(|e| e.placeholder_id == id)
        {
            self.pending_playlist_queue.remove(pos);
            cx.emit(DownloadEvent::Cancelled { job_id: id });
            cx.notify();
            return;
        }
        if self.scheduled.cancel(id) {
            if self.scheduled_storage_warning.is_none() {
                let _ = self.scheduled.save_default();
            }
            if self.scheduled.is_empty() {
                self._schedule_task = None;
                self._schedule_guard = None;
            }
            cx.emit(DownloadEvent::Cancelled { job_id: id });
            cx.notify();
            return;
        }
        self.cancel_job(id, cx);
    }

    /// Stops a running download and keeps what it wrote (Swift `stopLiveDownload`): the first
    /// press asks the downloader to finish the file, a second one forces it. A download still
    /// waiting for its stream has recorded nothing, so Stop cancels it.
    pub fn stop_job(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(job) = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id && j.status == DownloadStatus::Running)
        else {
            return;
        };
        if job.waiting_for_stream {
            self.cancel_job(id, cx);
            return;
        }
        let forced = job.stop_signal.request() == YtDlpStopLevel::Force;
        job.stage = if forced {
            "Stopping immediately…".to_string()
        } else {
            "Stopping…".to_string()
        };
        cx.emit(DownloadEvent::Stopping { job_id: id, forced });
        cx.notify();
    }

    /// Whether Stop was already pressed for a running download (the next press forces it).
    pub fn is_job_stopping(&self, id: Uuid) -> bool {
        self.jobs
            .iter()
            .any(|j| j.id == id && j.stop_signal.is_requested())
    }

    /// Retries a failed or cancelled download in the same queue row (Swift `retryDownload`),
    /// or re-downloads over an existing file when `force_overwrite` is set (Swift
    /// `forceRedownload`). `fallback` describes the download when this view no longer has
    /// the job (e.g. after a relaunch): URL, audio-only and clip section.
    pub fn retry_download(
        &mut self,
        previous_job_id: Uuid,
        force_overwrite: bool,
        fallback: Option<(String, bool, Option<DownloadSection>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let known = self
            .jobs
            .iter()
            .find(|j| j.id == previous_job_id && j.status != DownloadStatus::Running)
            .map(|j| (j.url.clone(), j.quality, j.options.clone()));
        let (url, quality, mut options) = match (known, fallback) {
            (Some(k), _) => k,
            (None, Some((url, audio_only, section))) => {
                let quality = if audio_only {
                    YtDlpQuality::AudioM4a
                } else if matches!(
                    self.quality,
                    YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
                ) {
                    YtDlpQuality::Best
                } else {
                    self.quality
                };
                let options = DownloadRequestOptions {
                    section,
                    filename_restriction: self.filename_restriction,
                    cookie_profile: (!self.cookie_profile.trim().is_empty())
                        .then(|| self.cookie_profile.clone()),
                    auto_encode: self.auto_encode,
                    auto_upload: self.auto_upload,
                    deno_path: self.binaries.deno.clone(),
                    growing_file_recording: self.growing_file_recording,
                    ..Default::default()
                };
                (url, quality, options)
            }
            (None, None) => return false,
        };
        options.force_overwrite = force_overwrite;
        options.deno_path = self.binaries.deno.clone();
        self.jobs.retain(|j| j.id != previous_job_id);
        self.start_download_url_with_context(
            url,
            quality,
            options,
            Some(previous_job_id),
            None,
            None,
            cx,
        )
    }

    /// Per-row "encode after download" toggle (Swift `autoEncodeAfterDownload`), for a
    /// running or scheduled download.
    pub fn set_auto_encode_for(&mut self, id: Uuid, enabled: bool, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.options.auto_encode = enabled;
        }
        if let Some(entry) = self
            .pending_playlist_queue
            .iter_mut()
            .find(|e| e.placeholder_id == id)
        {
            entry.options.auto_encode = enabled;
        }
        if let Some(item) = self.scheduled.items.iter_mut().find(|i| i.id == id) {
            item.options.auto_encode = enabled;
            if self.scheduled_storage_warning.is_none() {
                let _ = self.scheduled.save_default();
            }
        }
        cx.notify();
    }

    /// Flips "auto-encode after download" on a running, scheduled or queued playlist job
    /// (Swift ⌘E on a pending download row). Returns the new value, or `None` when no
    /// pending job matches.
    pub fn toggle_job_auto_encode(&mut self, id: Uuid, cx: &mut Context<Self>) -> Option<bool> {
        let current = self
            .scheduled
            .items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.options.auto_encode)
            .or_else(|| {
                self.jobs
                    .iter()
                    .find(|j| j.id == id && j.status == DownloadStatus::Running)
                    .map(|j| j.options.auto_encode)
            })
            .or_else(|| {
                self.pending_playlist_queue
                    .iter()
                    .find(|e| e.placeholder_id == id)
                    .map(|e| e.options.auto_encode)
            })?;
        self.set_auto_encode_for(id, !current, cx);
        Some(!current)
    }

    fn emit_settings(&self, cx: &mut Context<Self>) {
        cx.emit(DownloadEvent::SettingsChanged {
            quality: self.quality,
            cookie_source: self.cookie_source,
            auto_enqueue: self.auto_enqueue,
            prefer_ytdlp_rs: self.prefer_ytdlp_rs,
            download_dir: self.download_dir.clone(),
        });
    }

    /// Adds one queue row per available playlist entry right away and downloads them in
    /// order, at most two at a time (Swift `startPlaylistDownload`). The encode and upload
    /// choices are taken now, so changing them later doesn't affect queued entries.
    pub fn queue_playlist_entries(
        &mut self,
        entries: Vec<YtDlpPlaylistEntry>,
        audio_only: bool,
        auto_encode: bool,
        auto_upload: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        let batch_id = Uuid::new_v4();
        let is_audio_quality = matches!(
            self.quality,
            YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
        );
        let quality = match (audio_only, is_audio_quality) {
            (true, true) => self.quality,
            (true, false) => YtDlpQuality::AudioM4a,
            (false, true) => YtDlpQuality::Best,
            (false, false) => self.quality,
        };
        let options = DownloadRequestOptions {
            filename_restriction: self.filename_restriction,
            cookie_profile: (!self.cookie_profile.trim().is_empty())
                .then(|| self.cookie_profile.clone()),
            auto_encode,
            auto_upload,
            deno_path: self.binaries.deno.clone(),
            growing_file_recording: self.growing_file_recording,
            ..Default::default()
        };
        let mut queued = 0;
        for entry in entries.into_iter().filter(|e| e.unavailability.is_none()) {
            queued += 1;
            let placeholder_id = Uuid::new_v4();
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            cx.emit(DownloadEvent::PlaylistEntryQueued {
                job_id: placeholder_id,
                batch_id,
                url: entry.url.clone(),
                title: title.clone(),
                audio_only,
                auto_encode: options.auto_encode,
                auto_upload: options.auto_upload,
            });
            self.pending_playlist_queue.push(PendingPlaylistEntry {
                placeholder_id,
                url: entry.url,
                title,
                quality,
                options: options.clone(),
            });
        }
        self.pump_playlist_queue(cx);
        queued
    }

    fn has_web_downloader(&self) -> bool {
        self.binaries.yt_dlp.is_some() || self.binaries.yt_dlp_rs.is_some()
    }

    /// After a yt-dlp/Deno install: starts the playlist entries that waited for it, or fails
    /// them with the install's error.
    fn finish_tools_install_for_playlist(&mut self, error: Option<&str>, cx: &mut Context<Self>) {
        match error {
            None => self.pump_playlist_queue(cx),
            Some(err) => {
                let msg = format!("Auto-download of yt-dlp/Deno failed: {err}");
                for entry in std::mem::take(&mut self.pending_playlist_queue) {
                    cx.emit(DownloadEvent::Failed {
                        job_id: entry.placeholder_id,
                        error: msg.clone(),
                        existing_path: None,
                    });
                }
            }
        }
    }

    fn pump_playlist_queue(&mut self, cx: &mut Context<Self>) {
        const MAX_CONCURRENT_PLAYLIST_DOWNLOADS: usize = 2;
        while self.active_count() < MAX_CONCURRENT_PLAYLIST_DOWNLOADS
            && !self.pending_playlist_queue.is_empty()
        {
            // While yt-dlp is being downloaded the rest wait; the install resumes or fails
            // them (`finish_tools_install_for_playlist`).
            if self.is_installing_tools && !self.has_web_downloader() {
                break;
            }
            // An entry that cannot start fails its row and the loop moves on to the next one
            // (no job was added, so the active count is unchanged).
            let entry = self.pending_playlist_queue.remove(0);
            let mut options = entry.options;
            options.deno_path = self.binaries.deno.clone();
            self.start_download_url_with_context(
                entry.url,
                entry.quality,
                options,
                Some(entry.placeholder_id),
                Some(entry.title),
                None,
                cx,
            );
        }
    }

    fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                self.url_input.update(cx, |input, cx| {
                    input.set_value(trimmed, window, cx);
                });
                cx.notify();
            }
        }
    }

    fn pick_download_dir(&mut self, cx: &mut Context<Self>) {
        let current = self.download_dir.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut d = rfd::FileDialog::new().set_title("Select Download Folder");
                    if current.is_dir() {
                        d = d.set_directory(&current);
                    }
                    d.pick_folder()
                })
                .await;
            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.download_dir = dir;
                    view.emit_settings(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn install_or_update_web_tools(&mut self, force_update: bool, cx: &mut Context<Self>) {
        if self.is_installing_tools {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.is_installing_tools = true;
        self.tool_install_cancel = Some(Arc::clone(&cancel));
        self.notice = Some(if force_update {
            "Updating yt-dlp & Deno…".into()
        } else {
            "Downloading yt-dlp & Deno…".into()
        });
        cx.notify();

        enum ToolInstallMsg {
            Stage(String),
            Done(Result<(PathBuf, Option<PathBuf>), String>),
        }

        let bins = self.binaries.clone();
        let (tx, rx) = mpsc::channel::<ToolInstallMsg>();
        let tx_bg = tx.clone();
        cx.background_executor()
            .spawn(async move {
                let res = ensure_ytdlp_and_deno(&bins, force_update, cancel, |prog| {
                    let pct = (prog.fraction * 100.0).round() as u32;
                    let _ = tx_bg.send(ToolInstallMsg::Stage(format!("{} ({pct}%)", prog.stage)));
                })
                .map_err(|e| e.to_string());
                let _ = tx_bg.send(ToolInstallMsg::Done(res));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            loop {
                let mut finished = false;
                loop {
                    match rx.try_recv() {
                        Ok(ToolInstallMsg::Stage(stage)) => {
                            if this
                                .update(cx, |view, cx| {
                                    view.notice = Some(stage);
                                    cx.notify();
                                })
                                .is_err()
                            {
                                finished = true;
                                break;
                            }
                        }
                        Ok(ToolInstallMsg::Done(res)) => {
                            let _ = this.update(cx, |view, cx| {
                                view.is_installing_tools = false;
                                view.tool_install_cancel = None;
                                match res {
                                    Ok((ytdlp_path, deno_path)) => {
                                        view.binaries.yt_dlp = Some(ytdlp_path);
                                        if deno_path.is_some() {
                                            view.binaries.deno = deno_path;
                                        }
                                        view.notice =
                                            Some("yt-dlp & Deno are installed and ready.".into());
                                        cx.emit(DownloadEvent::BinariesUpdated);
                                        view.finish_tools_install_for_playlist(None, cx);
                                    }
                                    Err(err) => {
                                        view.notice = Some(format!("Tool install failed: {err}"));
                                        view.finish_tools_install_for_playlist(Some(&err), cx);
                                    }
                                }
                                cx.notify();
                            });
                            finished = true;
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update(cx, |view, cx| {
                                view.is_installing_tools = false;
                                view.tool_install_cancel = None;
                                view.notice = Some("Tool install stopped unexpectedly.".into());
                                view.finish_tools_install_for_playlist(
                                    Some("the install stopped unexpectedly"),
                                    cx,
                                );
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

    fn inspect_url_from_input(&mut self, cx: &mut Context<Self>) {
        let url = self.url_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            return;
        }
        if self.binaries.yt_dlp.is_none() && self.binaries.yt_dlp_rs.is_none() {
            if self.is_installing_tools {
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.is_installing_tools = true;
            self.tool_install_cancel = Some(Arc::clone(&cancel));
            self.notice = Some("yt-dlp not installed — auto-downloading yt-dlp & Deno…".into());
            cx.notify();
            let bins = self.binaries.clone();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { ensure_ytdlp_and_deno(&bins, false, cancel, |_| {}) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.is_installing_tools = false;
                    view.tool_install_cancel = None;
                    match res {
                        Ok((ytdlp_path, deno_path)) => {
                            view.binaries.yt_dlp = Some(ytdlp_path);
                            if deno_path.is_some() {
                                view.binaries.deno = deno_path;
                            }
                            cx.emit(DownloadEvent::BinariesUpdated);
                            view.finish_tools_install_for_playlist(None, cx);
                            view.inspect_url_from_input(cx);
                        }
                        Err(err) => {
                            view.notice = Some(format!("Auto-download of yt-dlp/Deno failed: {err}"));
                            view.finish_tools_install_for_playlist(Some(&err.to_string()), cx);
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            return;
        }
        let ytdlp = self.binaries.yt_dlp.clone();
        let ytdlp_rs = self.binaries.yt_dlp_rs.clone();
        let prefer_rs = self.prefer_ytdlp_rs;
        let allow_private = self.allow_private_network;
        let cookie_source = self.cookie_source;
        let cookie_profile = (!self.cookie_profile.trim().is_empty())
            .then(|| self.cookie_profile.clone());
        let deno_path = self.binaries.deno.clone();
        self.is_inspecting = true;
        self.inspect_result = None;
        self.notice = Some("Inspecting URL metadata…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    inspect_ytdlp_url_routed_with_options(
                        ytdlp.as_deref(),
                        ytdlp_rs.as_deref(),
                        prefer_rs,
                        &url,
                        cookie_source,
                        cookie_profile.as_deref(),
                        deno_path.as_deref(),
                        allow_private,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.is_inspecting = false;
                match res {
                    Ok((info, engine)) => {
                        view.last_engine = Some(engine);
                        view.selected_playlist_urls = info
                            .entries
                            .iter()
                            .filter(|e| e.unavailability.is_none())
                            .map(|e| e.url.clone())
                            .collect();
                        view.notice = if info.is_playlist {
                            Some(format!(
                                "Playlist '{}' ({} entries) ready via {}.",
                                info.title,
                                info.entries.len(),
                                engine.label()
                            ))
                        } else {
                            let preview_note = info
                                .preview_streams
                                .first()
                                .and_then(|s| s.height)
                                .map(|h| format!(" · {h}p preview stream ready"))
                                .unwrap_or_default();
                            Some(format!(
                                "Inspected '{}' via {}{preview_note}.",
                                info.title,
                                engine.label()
                            ))
                        };
                        view.inspect_result = Some(info);
                    }
                    Err(err) => {
                        view.notice = Some(format!("Inspect failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn current_download_options(&self, cx: &App) -> Result<DownloadRequestOptions, String> {
        let section = if self.clip_enabled {
            let start = self.clip_start_input.read(cx).value().to_string();
            let end = self.clip_end_input.read(cx).value().to_string();
            let parsed = DownloadSection::from_text_fields(&start, &end)?;
            if let (Some(sec), Some(dur)) = (
                parsed.as_ref(),
                self.inspect_result.as_ref().and_then(|r| r.duration_secs),
            ) {
                sec.validate(Some(dur))?;
            }
            parsed
        } else {
            None
        };
        Ok(DownloadRequestOptions {
            section,
            live_from_start: self.live_from_start,
            force_overwrite: false,
            filename_restriction: self.filename_restriction,
            cookie_profile: (!self.cookie_profile.trim().is_empty())
                .then(|| self.cookie_profile.clone()),
            auto_encode: self.auto_encode,
            auto_upload: self.auto_upload,
            deno_path: self.binaries.deno.clone(),
            growing_file_recording: self.growing_file_recording,
        })
    }

    fn start_download_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            return;
        }
        let options = match self.current_download_options(cx) {
            Ok(o) => o,
            Err(err) => {
                self.notice = Some(err);
                cx.notify();
                return;
            }
        };
        let quality = self.quality;
        if self.start_download_url_with_options(url, quality, options, cx) {
            self.url_input.update(cx, |i, cx| {
                i.set_value(String::new(), window, cx);
            });
        }
    }

    fn schedule_download_from_input(
        &mut self,
        delay_secs: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = self.url_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            return;
        }
        let url_lower = url.to_ascii_lowercase();
        if !url_lower.starts_with("http://") && !url_lower.starts_with("https://") {
            self.notice = Some("URL must start with http:// or https://".to_string());
            cx.notify();
            return;
        }
        let options = match self.current_download_options(cx) {
            Ok(o) => o,
            Err(err) => {
                self.notice = Some(err);
                cx.notify();
                return;
            }
        };
        let audio_only = matches!(
            self.quality,
            YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
        );
        let hint_title = self
            .inspect_result
            .as_ref()
            .filter(|i| i.url == url)
            .map(|i| i.title.clone())
            .unwrap_or_else(|| url.clone());
        let hint_thumb = self
            .inspect_result
            .as_ref()
            .filter(|i| i.url == url)
            .and_then(|i| i.thumbnail.clone());
        let requested_section = options.section.clone();
        let auto_encode = options.auto_encode;
        let auto_upload = options.auto_upload;
        let item = ScheduledDownloadItem::with_options(url.clone(), self.quality, delay_secs, options);
        let sched_id = item.id;
        let scheduled_at_utc = item.scheduled_at_utc;
        self.scheduled.schedule(item);
        if self.scheduled_storage_warning.is_none() {
            let _ = self.scheduled.save_default();
        }
        cx.emit(DownloadEvent::Scheduled {
            job_id: sched_id,
            url,
            title: hint_title,
            scheduled_at_utc,
            thumbnail_url: hint_thumb,
            requested_section,
            audio_only,
            auto_encode,
            auto_upload,
        });
        self.url_input.update(cx, |i, cx| {
            i.set_value(String::new(), window, cx);
        });
        self.notice = Some(format!(
            "Scheduled download in {} min.",
            (delay_secs / 60).max(1)
        ));
        self.ensure_schedule_timer(cx);
        cx.notify();
    }

    fn ensure_schedule_timer(&mut self, cx: &mut Context<Self>) {
        if self.scheduled.is_empty() {
            self._schedule_task = None;
            self._schedule_guard = None;
            return;
        }
        if self.keep_awake_while_waiting && self._schedule_guard.is_none() {
            self._schedule_guard = Some(PowerAssertionGuard::acquire("Waiting for scheduled download"));
        }
        if self._schedule_task.is_some() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(1))
                    .await;
                let keep_going = this.update(cx, |view, cx| {
                    let due = view.scheduled.take_due(now_utc_secs());
                    if !due.is_empty() && view.scheduled_storage_warning.is_none() {
                        let _ = view.scheduled.save_default();
                    }
                    for item in due {
                        view.start_download_url_with_context(
                            item.url,
                            item.quality,
                            item.options,
                            Some(item.id),
                            None,
                            None,
                            cx,
                        );
                    }
                    if view.scheduled.is_empty() {
                        view._schedule_task = None;
                        view._schedule_guard = None;
                        cx.notify();
                        false
                    } else {
                        cx.notify();
                        true
                    }
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        });
        self._schedule_task = Some(task);
    }

    fn cancel_scheduled(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.scheduled.cancel(id);
        if self.scheduled_storage_warning.is_none() {
            let _ = self.scheduled.save_default();
        }
        if self.scheduled.is_empty() {
            self._schedule_task = None;
            self._schedule_guard = None;
        }
        cx.emit(DownloadEvent::Cancelled { job_id: id });
        cx.notify();
    }

    fn start_download_url_with_options(
        &mut self,
        url: String,
        quality: YtDlpQuality,
        options: DownloadRequestOptions,
        cx: &mut Context<Self>,
    ) -> bool {
        let (hint_title, hint_thumb) = self
            .inspect_result
            .as_ref()
            .filter(|i| i.url == url)
            .map(|i| (Some(i.title.clone()), i.thumbnail.clone()))
            .unwrap_or((None, None));
        self.start_download_url_with_context(url, quality, options, None, hint_title, hint_thumb, cx)
    }

    /// A download that could not start: shows why, and fails the scheduled or playlist row
    /// waiting for it (no job exists for Cancel or Skip to find).
    fn reject_start(&mut self, scheduled_id: Option<Uuid>, msg: &str, cx: &mut Context<Self>) {
        self.notice = Some(msg.to_string());
        if let Some(sid) = scheduled_id {
            cx.emit(DownloadEvent::Failed {
                job_id: sid,
                error: msg.to_string(),
                existing_path: None,
            });
        }
        cx.notify();
    }

    /// Starts a download. `scheduled_id` is the scheduled download or playlist placeholder
    /// row this job replaces; every early `false` return fails that row.
    #[allow(clippy::too_many_arguments)]
    fn start_download_url_with_context(
        &mut self,
        url: String,
        quality: YtDlpQuality,
        options: DownloadRequestOptions,
        scheduled_id: Option<Uuid>,
        hint_title: Option<String>,
        hint_thumbnail_url: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let url_lower = url.to_ascii_lowercase();
        if !url_lower.starts_with("http://") && !url_lower.starts_with("https://") {
            self.reject_start(scheduled_id, "URL must start with http:// or https://", cx);
            return false;
        }
        if self.binaries.yt_dlp.is_none() && self.binaries.yt_dlp_rs.is_none() {
            if self.is_installing_tools {
                self.reject_start(scheduled_id, "Downloading yt-dlp & Deno… please wait.", cx);
                return false;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.is_installing_tools = true;
            self.tool_install_cancel = Some(Arc::clone(&cancel));
            self.notice = Some("yt-dlp not installed — auto-downloading yt-dlp & Deno…".into());
            cx.notify();
            let bins = self.binaries.clone();
            let url_retry = url.clone();
            let mut opts_retry = options.clone();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { ensure_ytdlp_and_deno(&bins, false, cancel, |_| {}) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.is_installing_tools = false;
                    view.tool_install_cancel = None;
                    match res {
                        Ok((ytdlp_path, deno_path)) => {
                            view.binaries.yt_dlp = Some(ytdlp_path);
                            if deno_path.is_some() {
                                view.binaries.deno = deno_path.clone();
                            }
                            opts_retry.deno_path = view.binaries.deno.clone();
                            cx.emit(DownloadEvent::BinariesUpdated);
                            view.start_download_url_with_context(
                                url_retry,
                                quality,
                                opts_retry,
                                scheduled_id,
                                hint_title,
                                hint_thumbnail_url,
                                cx,
                            );
                            view.finish_tools_install_for_playlist(None, cx);
                        }
                        Err(err) => {
                            view.finish_tools_install_for_playlist(Some(&err.to_string()), cx);
                            let msg = format!("Auto-download of yt-dlp/Deno failed: {err}");
                            view.notice = Some(msg.clone());
                            if let Some(sid) = scheduled_id {
                                cx.emit(DownloadEvent::Failed {
                                    job_id: sid,
                                    error: msg,
                                    existing_path: None,
                                });
                            }
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            return true;
        }
        let ytdlp_path = self.binaries.yt_dlp.clone();
        let ytdlp_rs_path = self.binaries.yt_dlp_rs.clone();
        let prefer_rs = self.prefer_ytdlp_rs;
        let allow_private = self.allow_private_network;

        self.notice = None;

        // Apply 5s padding on each side for clip-section downloads so keyframe cuts cover the
        // exact requested range; the exact in/out points are then applied as trim points in queue.
        let requested_section = options.section.clone();
        let section_padding_secs = if requested_section.is_some() {
            CLIP_SECTION_PADDING_SECS
        } else {
            0.0
        };
        let mut effective_options = options.clone();
        if let Some(sec) = &requested_section {
            effective_options.section = Some(sec.with_padding(section_padding_secs));
        }

        let job_id = Uuid::new_v4();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cookie_source = self.cookie_source;
        let download_dir = self.download_dir.clone();
        let ffmpeg_path = self.binaries.ffmpeg.clone();
        let ffprobe_path = self.binaries.ffprobe.clone();
        let audio_only = matches!(
            quality,
            YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
        );
        let initial_title = hint_title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| url.clone());

        let stop_signal = YtDlpStopSignal::new();
        let mut job = DownloadJob {
            id: job_id,
            url: url.clone(),
            quality,
            // Store unpadded user options so Retry pads exactly once from the true section.
            options: options.clone(),
            status: DownloadStatus::Running,
            progress: 0.0,
            stage: "Starting download…".to_string(),
            speed: None,
            eta: None,
            output_path: None,
            error: None,
            cancel_flag: cancel_flag.clone(),
            stop_signal: stop_signal.clone(),
            waiting_for_stream: false,
            stream_starts_at_utc: None,
            existing_path: None,
            power_guard: None,
        };
        job.refresh_power_guard(self.keep_awake_while_waiting);
        self.jobs.insert(0, job);
        cx.emit(DownloadEvent::Started {
            job_id,
            scheduled_id,
            url: url.clone(),
            title: initial_title,
            thumbnail_url: hint_thumbnail_url,
            requested_section: requested_section.clone(),
            section_padding_secs,
            audio_only,
            auto_encode: effective_options.auto_encode,
            auto_upload: effective_options.auto_upload,
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel_flag.clone();
            let worker_url = url.clone();
            let worker_options = effective_options.clone();

            let worker = cx.background_executor().spawn(async move {
                run_download_routed_with_control(
                    ytdlp_path.as_deref(),
                    ytdlp_rs_path.as_deref(),
                    prefer_rs,
                    &worker_url,
                    &download_dir,
                    quality,
                    cookie_source,
                    ffmpeg_path.as_deref(),
                    ffprobe_path.as_deref(),
                    &worker_options,
                    allow_private,
                    worker_cancel,
                    stop_signal,
                    |prog| {
                        let _ = tx.send(prog);
                    },
                )
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                let mut idle_ticks = 0u32;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    let mut latest_filename: Option<String> = None;
                    let mut latest_engine: Option<YtDlpEngine> = None;
                    let mut fallback_reason: Option<String> = None;
                    let mut is_live: Option<bool> = None;
                    let mut recorded_secs: Option<f64> = None;
                    let mut recorded_bytes: Option<u64> = None;
                    let mut growing_file: Option<PathBuf> = None;
                    let mut waiting: Option<bool> = None;
                    while let Ok(p) = rx.try_recv() {
                        if let Some(f) = p.filename.clone() {
                            latest_filename = Some(f);
                        }
                        if let Some(e) = p.engine {
                            latest_engine = Some(e);
                        }
                        fallback_reason = p.fallback_reason.clone().or(fallback_reason);
                        is_live = p.is_live.or(is_live);
                        recorded_secs = p.recorded_secs.or(recorded_secs);
                        recorded_bytes = p.recorded_bytes.or(recorded_bytes);
                        growing_file = p.growing_file.clone().or(growing_file);
                        waiting = p.waiting_for_stream.or(waiting);
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            let keep_awake_while_waiting = view.keep_awake_while_waiting;
                            let mut fetch_upcoming = false;
                            if let Some(job) = view.jobs.iter_mut().find(|j| j.id == job_id) {
                                // Stats lines of a live recording carry no percentage.
                                if recorded_secs.is_none() || p.fraction > 0.0 {
                                    job.progress = p.fraction;
                                }
                                if !job.stop_signal.is_requested() {
                                    job.stage = p.stage.clone();
                                }
                                job.speed = p.speed.clone();
                                job.eta = p.eta.clone();
                                if let Some(w) = waiting {
                                    fetch_upcoming = w && !job.waiting_for_stream;
                                    job.waiting_for_stream = w;
                                    job.refresh_power_guard(keep_awake_while_waiting);
                                }
                                cx.emit(DownloadEvent::Progress {
                                    job_id,
                                    progress: job.progress,
                                    stage: job.stage.clone(),
                                    speed: p.speed,
                                    eta: p.eta,
                                    filename: latest_filename,
                                    engine_label: latest_engine.map(|e| e.label().to_string()),
                                    fallback_reason,
                                    is_live,
                                    recorded_secs,
                                    recorded_bytes,
                                    growing_file,
                                    waiting_for_stream: waiting,
                                });
                                cx.notify();
                            }
                            if fetch_upcoming {
                                view.fetch_upcoming_stream_info(job_id, cx);
                            }
                        });
                        if ok.is_err() {
                            break;
                        }
                        idle_ticks = 0;
                    } else {
                        // `--wait-for-video` prints nothing between checks: re-evaluate the
                        // keep-awake policy every ~30 s so it wakes up before the start.
                        idle_ticks += 1;
                        if idle_ticks >= 250 {
                            idle_ticks = 0;
                            if poll_this
                                .update(cx, |view, _| view.refresh_waiting_power_guards())
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                let auto = view.auto_enqueue;
                let mut completed: Option<amc_media::YtDlpDownloadOutcome> = None;
                let mut failed: Option<(String, Option<PathBuf>)> = None;
                let mut was_cancelled = false;
                if let Some(job) = view.jobs.iter_mut().find(|j| j.id == job_id) {
                    job.waiting_for_stream = false;
                    match result {
                        Ok(outcome) => {
                            job.status = DownloadStatus::Done;
                            job.progress = 1.0;
                            job.stage = if outcome.recovered_partial {
                                format!("Stopped — partial file kept ({})", outcome.engine.label())
                            } else {
                                format!("Download complete ({})", outcome.engine.label())
                            };
                            job.eta = None;
                            job.output_path = Some(outcome.path.clone());
                            completed = Some(outcome);
                        }
                        Err(YtDlpError::Cancelled) => {
                            job.status = DownloadStatus::Cancelled;
                            job.stage = "Cancelled".to_string();
                            job.eta = None;
                            was_cancelled = true;
                        }
                        Err(err) => {
                            job.status = DownloadStatus::Failed;
                            job.stage = "Failed".to_string();
                            let existing = match &err {
                                YtDlpError::AlreadyDownloaded { path } => Some(path.clone()),
                                _ => None,
                            };
                            let msg = err.to_string();
                            job.error = Some(msg.clone());
                            job.eta = None;
                            job.existing_path = existing.clone();
                            failed = Some((msg, existing));
                        }
                    }
                    job.refresh_power_guard(view.keep_awake_while_waiting);
                }
                if let Some(outcome) = completed {
                    let path = outcome.path.clone();
                    let title = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&url)
                        .to_string();
                    view.history.record(DownloadHistoryEntry::new(
                        url.clone(),
                        title,
                        quality,
                        Some(path.clone()),
                    ));
                    if view.history_storage_warning.is_none() {
                        let _ = view.history.save_default();
                    }
                    let (job_auto_encode, job_auto_upload) = view
                        .jobs
                        .iter()
                        .find(|j| j.id == job_id)
                        .map(|j| (j.options.auto_encode, j.options.auto_upload))
                        .unwrap_or((view.auto_encode, view.auto_upload));
                    cx.emit(DownloadEvent::Completed {
                        job_id,
                        path,
                        url,
                        engine_label: outcome.engine.label().to_string(),
                        requested_section,
                        section_padding_secs,
                        auto_enqueue: auto,
                        // A partial file recovered after Stop is never encoded automatically.
                        auto_encode: job_auto_encode && !outcome.recovered_partial,
                        auto_upload: job_auto_upload,
                        fallback_reason: outcome.fallback_reason,
                        recovered_partial: outcome.recovered_partial,
                    });
                } else if was_cancelled {
                    cx.emit(DownloadEvent::Cancelled { job_id });
                } else if let Some((error, existing_path)) = failed {
                    cx.emit(DownloadEvent::Failed {
                        job_id,
                        error,
                        existing_path,
                    });
                }
                view.pump_playlist_queue(cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// Looks up the announced start of a stream the download waits for (Swift
    /// `fetchUpcomingStreamInfo`), for "Stream starts HH:MM" and the keep-awake policy.
    fn fetch_upcoming_stream_info(&mut self, job_id: Uuid, cx: &mut Context<Self>) {
        let Some(url) = self.jobs.iter().find(|j| j.id == job_id).map(|j| j.url.clone()) else {
            return;
        };
        let ytdlp = self.binaries.yt_dlp.clone();
        let ytdlp_rs = self.binaries.yt_dlp_rs.clone();
        let cookie_source = self.cookie_source;
        let cookie_profile =
            (!self.cookie_profile.trim().is_empty()).then(|| self.cookie_profile.clone());
        cx.spawn(async move |this, cx| {
            let info = cx
                .background_executor()
                .spawn(async move {
                    fetch_upcoming_stream_start(
                        ytdlp.as_deref(),
                        ytdlp_rs.as_deref(),
                        &url,
                        cookie_source,
                        cookie_profile.as_deref(),
                    )
                })
                .await;
            let Some(info) = info else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                let keep_awake_while_waiting = view.keep_awake_while_waiting;
                let Some(job) = view
                    .jobs
                    .iter_mut()
                    .find(|j| j.id == job_id && j.waiting_for_stream)
                else {
                    return;
                };
                job.stream_starts_at_utc = info.starts_at_utc;
                job.refresh_power_guard(keep_awake_while_waiting);
                cx.emit(DownloadEvent::UpcomingStreamInfo {
                    job_id,
                    starts_at_utc: info.starts_at_utc,
                    title: info.title,
                    thumbnail_url: info.thumbnail,
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-evaluates keep-awake guards of downloads waiting for a stream, so one that let the
    /// system sleep wakes it up again an hour before the announced start.
    fn refresh_waiting_power_guards(&mut self) {
        let keep = self.keep_awake_while_waiting;
        for job in self.jobs.iter_mut().filter(|j| j.waiting_for_stream) {
            job.refresh_power_guard(keep);
        }
    }

    fn cancel_job(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.cancel_flag.store(true, Ordering::Relaxed);
            job.stage = "Cancelling…".to_string();
            cx.notify();
        }
    }

    fn remove_job(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.id != id);
        cx.notify();
    }
}

impl Render for DownloadView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let ytdlp_ok = self.binaries.yt_dlp.is_some() || self.binaries.yt_dlp_rs.is_some();

        let job_cards: Vec<AnyElement> = self
            .jobs
            .iter()
            .map(|job| {
                let id = job.id;
                let (badge_bg, badge_fg) = match job.status {
                    DownloadStatus::Running => (rgba(0x2563eb44), rgb(0x93c5fd)),
                    DownloadStatus::Done => (rgba(0x16a34a44), rgb(0x86efac)),
                    DownloadStatus::Failed => (rgba(0xdc262644), rgb(0xfca5a5)),
                    DownloadStatus::Cancelled => (rgba(0xca8a0444), rgb(0xfde047)),
                };
                let title = job
                    .output_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| job.url.clone());

                let mut meta = vec![job.stage.clone()];
                if let Some(sp) = &job.speed {
                    meta.push(sp.clone());
                }
                if let Some(eta) = &job.eta {
                    meta.push(eta.clone());
                }
                let caption = job
                    .error
                    .clone()
                    .unwrap_or_else(|| meta.join("  •  "));
                let out_path = job.output_path.clone();

                div()
                    .w_full()
                    .p_3()
                    .rounded(design::radius::LG)
                    .bg(design::surface::CARD)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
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
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .truncate()
                                    .child(title),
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
                                            .child(job.quality.label()),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(badge_bg)
                                            .text_xs()
                                            .text_color(badge_fg)
                                            .child(job.status.label()),
                                    ),
                            ),
                    )
                    .child(
                        Progress::new(SharedString::from(format!("dl-prog-{id}")))
                            .value((job.progress * 100.0).clamp(0.0, 100.0) as f32),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(if job.status == DownloadStatus::Failed {
                                        Hsla::from(rgb(0xfca5a5))
                                    } else {
                                        muted
                                    })
                                    .truncate()
                                    .child(caption),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(
                                        job.status == DownloadStatus::Running
                                            && !job.waiting_for_stream,
                                        |el| {
                                            let stopping = job.stop_signal.is_requested();
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "dl-stop-{id}"
                                                )))
                                                .outline()
                                                .xsmall()
                                                .label(if stopping { "Force Stop" } else { "Stop" })
                                                .tooltip(if stopping {
                                                    "Stop immediately without finishing the file"
                                                } else {
                                                    "Stop download and keep the file"
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.stop_job(id, cx);
                                                })),
                                            )
                                        },
                                    )
                                    .when(job.status == DownloadStatus::Running, |el| {
                                        el.child(
                                            Button::new(SharedString::from(format!("dl-can-{id}")))
                                                .danger()
                                                .xsmall()
                                                .label("Cancel")
                                                .tooltip("Cancel and discard download")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cancel_job(id, cx);
                                                })),
                                        )
                                    })
                                    .when_some(out_path, |el, path| {
                                        el.child(
                                            Button::new(SharedString::from(format!("dl-enq-{id}")))
                                                .outline()
                                                .xsmall()
                                                .label("Send to Queue")
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(DownloadEvent::EnqueueFile(path.clone()));
                                                })),
                                        )
                                    })
                                    .when(job.status == DownloadStatus::Failed, |el| {
                                        let redownload = job.existing_path.is_some();
                                        el.child(
                                            Button::new(SharedString::from(format!("dl-retry-{id}")))
                                                .outline()
                                                .xsmall()
                                                .label(if redownload { "Redownload" } else { "Retry" })
                                                .tooltip(if redownload {
                                                    "Redownload (overwrite existing file)"
                                                } else {
                                                    "Retry download"
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.retry_download(id, redownload, None, cx);
                                                })),
                                        )
                                    })
                                    .when(job.status != DownloadStatus::Running, |el| {
                                        el.child(
                                            Button::new(SharedString::from(format!("dl-rm-{id}")))
                                                .ghost()
                                                .xsmall()
                                                .label("Remove")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.remove_job(id, cx);
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .size_full()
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
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Web Downloader (yt-dlp)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if ytdlp_ok {
                                        rgb(0x86efac)
                                    } else {
                                        rgb(0xfde047)
                                    })
                                    .child(if self.is_installing_tools {
                                        "Installing yt-dlp & Deno…"
                                    } else if ytdlp_ok && self.binaries.deno.is_some() {
                                        "yt-dlp + Deno ready"
                                    } else if ytdlp_ok {
                                        "yt-dlp ready (Deno missing)"
                                    } else {
                                        "yt-dlp will auto-download on first use"
                                    }),
                            )
                            .child(
                                Button::new("dl-install-tools")
                                    .outline()
                                    .xsmall()
                                    .disabled(self.is_installing_tools)
                                    .label(if self.is_installing_tools {
                                        "Downloading…"
                                    } else if ytdlp_ok && self.binaries.deno.is_some() {
                                        "Update yt-dlp & Deno"
                                    } else {
                                        "Install yt-dlp & Deno"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let force = this.binaries.yt_dlp.is_some()
                                            && this.binaries.deno.is_some();
                                        this.install_or_update_web_tools(force, cx);
                                    })),
                            ),
                    )
                    .child(
                        Button::new("dl-close")
                            .ghost()
                            .xsmall()
                            .label("Back to Queue")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(DownloadEvent::Close);
                            })),
                    ),
            )
            // Input & Options card
            .child(
                div()
                    .w_full()
                    .p_4()
                    .bg(design::surface::PANEL)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.url_input).small()))
                            .child(
                                Button::new("dl-paste")
                                    .outline()
                                    .small()
                                    .label("Paste")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.paste_clipboard(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-inspect")
                                    .outline()
                                    .small()
                                    .disabled(self.is_inspecting || self.is_installing_tools)
                                    .label(if self.is_inspecting {
                                        "Inspecting…"
                                    } else {
                                        "Inspect URL"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.inspect_url_from_input(cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-start")
                                    .primary()
                                    .small()
                                    .disabled(self.is_installing_tools)
                                    .label("Download")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_download_from_input(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-sched-5m")
                                    .outline()
                                    .small()
                                    .disabled(!ytdlp_ok)
                                    .label("+5m")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.schedule_download_from_input(5 * 60, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-sched-15m")
                                    .outline()
                                    .small()
                                    .disabled(!ytdlp_ok)
                                    .label("+15m")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.schedule_download_from_input(15 * 60, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-sched-1h")
                                    .outline()
                                    .small()
                                    .disabled(!ytdlp_ok)
                                    .label("+1h")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.schedule_download_from_input(60 * 60, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-sched-6h")
                                    .outline()
                                    .small()
                                    .disabled(!ytdlp_ok)
                                    .label("+6h")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.schedule_download_from_input(6 * 3600, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dl-sched-24h")
                                    .outline()
                                    .small()
                                    .disabled(!ytdlp_ok)
                                    .label("+24h")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.schedule_download_from_input(24 * 3600, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(div().text_xs().text_color(muted).child("Quality:"))
                            .children(YtDlpQuality::ALL.iter().copied().map(|q| {
                                let b = Button::new(SharedString::from(format!("dlq-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if self.quality == q {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.quality = q;
                                    this.emit_settings(cx);
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .when(self.binaries.yt_dlp_rs.is_some(), |el| {
                                let prefer = self.prefer_ytdlp_rs;
                                el.child(
                                    Button::new("dl-engine-toggle")
                                        .xsmall()
                                        .outline()
                                        .label(if prefer {
                                            "Engine: Smart (yt-dlp-rs)"
                                        } else {
                                            "Engine: Classic (yt-dlp)"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.prefer_ytdlp_rs = !this.prefer_ytdlp_rs;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(div().text_xs().text_color(muted).child("Browser Cookies:"))
                            .children(YtDlpCookieSource::ALL.iter().copied().map(|src| {
                                let b = Button::new(SharedString::from(format!("dlck-{src:?}")))
                                    .xsmall()
                                    .label(src.label());
                                let b = if self.cookie_source == src {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.cookie_source = src;
                                    this.emit_settings(cx);
                                    cx.notify();
                                }))
                            })),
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
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_xs().text_color(muted).child("Save to:"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(mono)
                                            .text_color(fg)
                                            .max_w(px(440.0))
                                            .truncate()
                                            .child(self.download_dir.display().to_string()),
                                    )
                                    .child(
                                        Button::new("dl-folder")
                                            .ghost()
                                            .xsmall()
                                            .label("Change…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_download_dir(cx);
                                            })),
                                    ),
                            )
                            .child({
                                let auto = self.auto_enqueue;
                                let b = Button::new("dl-auto-enq").xsmall().label(if auto {
                                    "Auto-Add to Convert Queue: On"
                                } else {
                                    "Auto-Add to Convert Queue: Off"
                                });
                                let b = if auto { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.auto_enqueue = !this.auto_enqueue;
                                    this.emit_settings(cx);
                                    cx.notify();
                                }))
                            }),
                    )
                    .child({
                        let clip_on = self.clip_enabled;
                        let live_on = self.live_from_start;
                        let clip_btn = Button::new("dl-clip-toggle").xsmall().label(if clip_on {
                            "Clip Section: ON"
                        } else {
                            "Clip Section: OFF"
                        });
                        let clip_btn = if clip_on {
                            clip_btn.primary()
                        } else {
                            clip_btn.outline()
                        };
                        let live_btn = Button::new("dl-live-start").xsmall().label(if live_on {
                            "Live From Start: ON"
                        } else {
                            "Live From Start: OFF"
                        });
                        let live_btn = if live_on {
                            live_btn.primary()
                        } else {
                            live_btn.outline()
                        };
                        let clip_hint = if clip_on {
                            let start_txt = self.clip_start_input.read(cx).value().to_string();
                            let end_txt = self.clip_end_input.read(cx).value().to_string();
                            let url_txt = self.url_input.read(cx).value().trim().to_string();
                            let audio_only = matches!(
                                self.quality,
                                YtDlpQuality::AudioMp3
                                    | YtDlpQuality::AudioM4a
                                    | YtDlpQuality::AudioOpus
                            );
                            match DownloadSection::from_text_fields(&start_txt, &end_txt) {
                                Err(err) => Some((rgb(0xfca5a5), err)),
                                Ok(Some(sec)) => {
                                    if let Some(dur) =
                                        self.inspect_result.as_ref().and_then(|r| r.duration_secs)
                                    {
                                        if let Err(err) = sec.validate(Some(dur)) {
                                            Some((rgb(0xfca5a5), err))
                                        } else if sec.is_whole_download_likely_faster(
                                            dur,
                                            self.last_engine,
                                            &url_txt,
                                            audio_only,
                                        ) {
                                            Some((
                                                rgb(0xfcd34d),
                                                "Tip: For short videos or large clips, downloading the full video is usually faster."
                                                    .to_string(),
                                            ))
                                        } else {
                                            sec.ytdlp_section_arg().map(|arg| {
                                                (rgb(0x93c5fd), format!("Section: {arg}"))
                                            })
                                        }
                                    } else {
                                        sec.ytdlp_section_arg()
                                            .map(|arg| (rgb(0x93c5fd), format!("Section: {arg}")))
                                    }
                                }
                                Ok(None) => Some((
                                    rgb(0x9ca3af),
                                    "Enter start and/or end time (SS, MM:SS, or HH:MM:SS).".into(),
                                )),
                            }
                        } else {
                            None
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(clip_btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.clip_enabled = !this.clip_enabled;
                                        cx.notify();
                                    })))
                                    .when(clip_on, |el| {
                                        el.child(div().text_xs().text_color(muted).child("Start:"))
                                            .child(
                                                div()
                                                    .w(px(90.0))
                                                    .child(Input::new(&self.clip_start_input).xsmall()),
                                            )
                                            .child(div().text_xs().text_color(muted).child("End:"))
                                            .child(
                                                div()
                                                    .w(px(90.0))
                                                    .child(Input::new(&self.clip_end_input).xsmall()),
                                            )
                                    })
                                    .child(live_btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.live_from_start = !this.live_from_start;
                                        cx.notify();
                                    }))),
                            )
                            .when_some(clip_hint, |el, (color, text)| {
                                el.child(div().text_xs().text_color(color).child(text))
                            })
                    })
                    .when_some(self.history_storage_warning.clone(), |el, warn| {
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::SM)
                                .bg(design::banner::DANGER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::DANGER.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::DANGER.fg)
                                        .child(warn),
                                )
                                .child(
                                    Button::new("dl-reset-hist-storage")
                                        .danger()
                                        .xsmall()
                                        .label("Reset History File")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.history = DownloadHistoryStore::default();
                                            this.history_storage_warning = None;
                                            let _ = this.history.save_default();
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when_some(self.scheduled_storage_warning.clone(), |el, warn| {
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::SM)
                                .bg(design::banner::DANGER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::DANGER.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::DANGER.fg)
                                        .child(warn),
                                )
                                .child(
                                    Button::new("dl-reset-sched-storage")
                                        .danger()
                                        .xsmall()
                                        .label("Reset Schedule File")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.scheduled = ScheduledDownloadQueue::default();
                                            this.scheduled_storage_warning = None;
                                            let _ = this.scheduled.save_default();
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when_some(self.notice.clone(), |el, msg| {
                        el.child(div().text_xs().text_color(rgb(0xfcd34d)).child(msg))
                    })
                    .when_some(self.inspect_result.clone(), |el, info| {
                        let live_badge = info.live_status.clone().filter(|s| {
                            matches!(s.as_str(), "is_live" | "is_upcoming")
                        });
                        let meta_line = {
                            let mut parts = Vec::new();
                            if let Some(up) = &info.uploader {
                                parts.push(up.clone());
                            }
                            if let Some(d) = info.duration_secs {
                                parts.push(format_duration(d));
                            }
                            if let Some(r) = &info.resolution {
                                parts.push(r.clone());
                            }
                            if info.is_playlist {
                                parts.push(format!("{} playlist entries", info.entries.len()));
                            }
                            if let Some(rel) = info.release_timestamp_utc {
                                parts.push(format!("Scheduled {}", format_utc_timestamp(rel)));
                            }
                            parts.join(" · ")
                        };
                        let entries_preview = info.entries.clone();
                        let info_url = info.url.clone();
                        let is_playlist = info.is_playlist;
                        el.child(
                            div()
                                .w_full()
                                .p_3()
                                .rounded(design::radius::LG)
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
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
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(fg)
                                                        .truncate()
                                                        .child(info.title.clone()),
                                                )
                                                .when_some(live_badge, |b, status| {
                                                    b.child(
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(rgb(0x7f1d1d))
                                                            .text_xs()
                                                            .text_color(rgb(0xfecaca))
                                                            .child(if status == "is_live" {
                                                                "LIVE"
                                                            } else {
                                                                "UPCOMING"
                                                            }),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .when_some(info.preview_streams.first().cloned(), |b, stream| {
                                                    let stream_url = stream.video_url.clone();
                                                    let res_lbl = stream
                                                        .height
                                                        .map(|h| format!("Copy {h}p Stream"))
                                                        .unwrap_or_else(|| "Copy Preview Stream".into());
                                                    b.child(
                                                        Button::new("dl-copy-preview-stream")
                                                            .ghost()
                                                            .xsmall()
                                                            .label(res_lbl)
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    cx.write_to_clipboard(
                                                                        ClipboardItem::new_string(
                                                                            stream_url.clone(),
                                                                        ),
                                                                    );
                                                                    this.notice = Some(
                                                                        "Copied direct preview stream URL to clipboard."
                                                                            .into(),
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                })
                                                .when(is_playlist && !entries_preview.is_empty(), |b| {
                                                    let avail_urls: Vec<String> = entries_preview
                                                        .iter()
                                                        .filter(|e| e.unavailability.is_none())
                                                        .map(|e| e.url.clone())
                                                        .collect();
                                                    let selected_entries: Vec<YtDlpPlaylistEntry> = entries_preview
                                                        .iter()
                                                        .filter(|e| {
                                                            e.unavailability.is_none()
                                                                && self
                                                                    .selected_playlist_urls
                                                                    .contains(&e.url)
                                                        })
                                                        .cloned()
                                                        .collect();
                                                    let sel_count = selected_entries.len();
                                                    b.child(
                                                        Button::new("dl-pl-sel-all")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Select All")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.selected_playlist_urls =
                                                                        avail_urls
                                                                            .iter()
                                                                            .cloned()
                                                                            .collect();
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("dl-pl-sel-none")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("None")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.selected_playlist_urls
                                                                        .clear();
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("dl-queue-all-playlist")
                                                            .primary()
                                                            .xsmall()
                                                            .disabled(sel_count == 0)
                                                            .label(format!(
                                                                "Download Selected ({sel_count})"
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.inspect_result = None;
                                                                    this.selected_playlist_urls
                                                                        .clear();
                                                                    this.notice = Some(format!(
                                                                        "Queued {sel_count} playlist item(s) (max 2 concurrent)."
                                                                    ));
                                                                    let audio_only = matches!(
                                                                        this.quality,
                                                                        YtDlpQuality::AudioMp3
                                                                            | YtDlpQuality::AudioM4a
                                                                            | YtDlpQuality::AudioOpus
                                                                    );
                                                                    let (encode, upload) =
                                                                        (this.auto_encode, this.auto_upload);
                                                                    this.queue_playlist_entries(
                                                                        selected_entries.clone(),
                                                                        audio_only,
                                                                        encode,
                                                                        upload,
                                                                        cx,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                })
                                                .when_some(
                                                    info.release_timestamp_utc
                                                        .filter(|&rel| rel > now_utc_secs() + 10),
                                                    |b, rel| {
                                                        let sched_url = info_url.clone();
                                                        b.child(
                                                            Button::new("dl-sched-release")
                                                                .outline()
                                                                .xsmall()
                                                                .label("Schedule at Release")
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        let delay = rel.saturating_sub(now_utc_secs());
                                                                        let item = ScheduledDownloadItem::with_options(
                                                                            sched_url.clone(),
                                                                            this.quality,
                                                                            delay,
                                                                            DownloadRequestOptions {
                                                                                section: None,
                                                                                live_from_start: true,
                                                                                filename_restriction: this.filename_restriction,
                                                                                cookie_profile: (!this.cookie_profile.trim().is_empty())
                                                                                    .then(|| this.cookie_profile.clone()),
                                                                                auto_encode: this.auto_encode,
                                                                                auto_upload: this.auto_upload,
                                                                                deno_path: this.binaries.deno.clone(),
                                                                                growing_file_recording: this.growing_file_recording,
                                                                                ..Default::default()
                                                                            },
                                                                        );
                                                                        let sched_id = item.id;
                                                                        let sched_at = item.scheduled_at_utc;
                                                                        let audio_only = matches!(
                                                                            this.quality,
                                                                            YtDlpQuality::AudioMp3
                                                                                | YtDlpQuality::AudioM4a
                                                                                | YtDlpQuality::AudioOpus
                                                                        );
                                                                        let hint_title = this
                                                                            .inspect_result
                                                                            .as_ref()
                                                                            .map(|i| i.title.clone())
                                                                            .unwrap_or_else(|| sched_url.clone());
                                                                        let hint_thumb = this
                                                                            .inspect_result
                                                                            .as_ref()
                                                                            .and_then(|i| i.thumbnail.clone());
                                                                        let auto_encode = this.auto_encode;
                                                                        let auto_upload = this.auto_upload;
                                                                        this.scheduled.schedule(item);
                                                                        if this.scheduled_storage_warning.is_none() {
                                                                            let _ = this.scheduled.save_default();
                                                                        }
                                                                        cx.emit(DownloadEvent::Scheduled {
                                                                            job_id: sched_id,
                                                                            url: sched_url.clone(),
                                                                            title: hint_title,
                                                                            scheduled_at_utc: sched_at,
                                                                            thumbnail_url: hint_thumb,
                                                                            requested_section: None,
                                                                            audio_only,
                                                                            auto_encode,
                                                                            auto_upload,
                                                                        });
                                                                        this.notice = Some(format!(
                                                                            "Scheduled for premiere at {} (--live-from-start).",
                                                                            format_utc_timestamp(rel)
                                                                        ));
                                                                        this.ensure_schedule_timer(cx);
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                    },
                                                )
                                                .when(!is_playlist, |b| {
                                                    b.child(
                                                        Button::new("dl-inspected-single")
                                                            .primary()
                                                            .xsmall()
                                                            .label("Download Now")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let opts = match this.current_download_options(cx) {
                                                                        Ok(o) => o,
                                                                        Err(msg) => {
                                                                            this.notice = Some(msg);
                                                                            cx.notify();
                                                                            return;
                                                                        }
                                                                    };
                                                                    let q = this.quality;
                                                                    this.start_download_url_with_options(
                                                                        info_url.clone(),
                                                                        q,
                                                                        opts,
                                                                        cx,
                                                                    );
                                                                    this.inspect_result = None;
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    Button::new("dl-inspect-dismiss")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Dismiss")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.inspect_result = None;
                                                            cx.notify();
                                                        })),
                                                ),
                                        ),
                                )
                                .when(!meta_line.is_empty(), |b| {
                                    b.child(div().text_xs().text_color(muted).child(meta_line))
                                })
                                .when(is_playlist && !entries_preview.is_empty(), |b| {
                                    b.child(
                                        div()
                                            .id("dl-playlist-entries")
                                            .max_h(px(170.0))
                                            .overflow_y_scroll()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .children(entries_preview.into_iter().enumerate().map(
                                                |(idx, entry)| {
                                                    let entry_url = entry.url.clone();
                                                    let entry_url_chk = entry.url.clone();
                                                    let unavail = entry.unavailability;
                                                    let checked = unavail.is_none()
                                                        && self
                                                            .selected_playlist_urls
                                                            .contains(&entry.url);
                                                    let dur = entry
                                                        .duration_secs
                                                        .map(format_duration)
                                                        .unwrap_or_else(|| "—".into());
                                                    div()
                                                        .px_2()
                                                        .py_1()
                                                        .rounded(px(4.0))
                                                        .bg(if checked {
                                                            design::surface::CARD_SELECTED
                                                        } else {
                                                            design::surface::SUBSURFACE
                                                        })
                                                        .opacity(if unavail.is_some() { 0.55 } else { 1.0 })
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .min_w_0()
                                                                .flex_1()
                                                                .child(
                                                                    Button::new(SharedString::from(
                                                                        format!("dl-pl-chk-{idx}"),
                                                                    ))
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .disabled(unavail.is_some())
                                                                    .label(if checked { "✓" } else { "○" })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            if !this
                                                                                .selected_playlist_urls
                                                                                .remove(&entry_url_chk)
                                                                            {
                                                                                this.selected_playlist_urls
                                                                                    .insert(
                                                                                        entry_url_chk
                                                                                            .clone(),
                                                                                    );
                                                                            }
                                                                            cx.notify();
                                                                        },
                                                                    )),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(fg)
                                                                        .truncate()
                                                                        .child(format!(
                                                                            "{}. {} ({dur})",
                                                                            idx + 1,
                                                                            entry.title
                                                                        )),
                                                                )
                                                                .when_some(unavail, |row, reason| {
                                                                    row.child(
                                                                        div()
                                                                            .px_1p5()
                                                                            .py(px(1.0))
                                                                            .rounded(design::radius::PILL)
                                                                            .bg(design::banner::DANGER.bg)
                                                                            .text_xs()
                                                                            .text_color(design::banner::DANGER.fg)
                                                                            .child(reason.label()),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            Button::new(SharedString::from(format!(
                                                                "dl-pl-entry-{idx}"
                                                            )))
                                                            .outline()
                                                            .xsmall()
                                                            .disabled(unavail.is_some())
                                                            .label("Download")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let opts = match this.current_download_options(cx) {
                                                                        Ok(o) => o,
                                                                        Err(msg) => {
                                                                            this.notice = Some(msg);
                                                                            cx.notify();
                                                                            return;
                                                                        }
                                                                    };
                                                                    let q = this.quality;
                                                                    this.start_download_url_with_options(
                                                                        entry_url.clone(),
                                                                        q,
                                                                        opts,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                        )
                                                },
                                            )),
                                    )
                                }),
                        )
                    }),
            )
            // Pending playlist queue banner (if items are waiting behind the active download)
            .when(!self.pending_playlist_queue.is_empty(), |el| {
                let pending_count = self.pending_playlist_queue.len();
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(design::radius::SM)
                        .bg(design::banner::INFO.bg)
                        .border(design::HAIRLINE)
                        .border_color(design::banner::INFO.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0xbae6fd))
                                .child(format!(
                                    "{pending_count} playlist item(s) queued for sequential download"
                                )),
                        )
                        .child(
                            Button::new("dl-clear-pending-playlist")
                                .ghost()
                                .xsmall()
                                .label("Clear Pending")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    for entry in this.pending_playlist_queue.drain(..) {
                                        cx.emit(DownloadEvent::Cancelled {
                                            job_id: entry.placeholder_id,
                                        });
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            // Downloads, Scheduled & Persistent History List
            .child({
                let now = now_utc_secs();
                let scheduled_cards: Vec<AnyElement> = self
                    .scheduled
                    .items
                    .iter()
                    .map(|item| {
                        let id = item.id;
                        let countdown = item.countdown_label(now);
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::MD)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::ACCENT_SUBTLE)
                            .shadow(design::shadow::card())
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
                                            .text_xs()
                                            .text_color(fg)
                                            .truncate()
                                            .child(item.url.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x38bdf8))
                                            .child(format!("{} · Starts {countdown}", item.quality.label())),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(format!("dl-cancel-sched-{id}")))
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cancel_scheduled(id, cx);
                                    })),
                            )
                            .into_any_element()
                    })
                    .collect();

                let history_rows: Vec<AnyElement> = self
                    .history
                    .entries
                    .iter()
                    .take(25)
                    .map(|entry| {
                        let id = entry.id;
                        let url = entry.url.clone();
                        let q = entry.quality;
                        let out_path = entry.output_path.clone();
                        let exists = out_path
                            .as_ref()
                            .is_some_and(|p| crate::cached_file_size(p).is_some());
                        let ts = format_utc_timestamp(entry.downloaded_at_utc);
                        div()
                            .w_full()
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
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .truncate()
                                            .child(entry.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(format!("{ts} · {} · {}", q.label(), entry.url)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(exists, |el| {
                                        let p = out_path.clone().unwrap();
                                        el.child(
                                            Button::new(SharedString::from(format!("dl-hist-enq-{id}")))
                                                .outline()
                                                .xsmall()
                                                .label("Enqueue")
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(DownloadEvent::EnqueueFile(p.clone()));
                                                })),
                                        )
                                    })
                                    .child({
                                        let url_force = url.clone();
                                        Button::new(SharedString::from(format!("dl-hist-redl-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .disabled(!ytdlp_ok)
                                            .label(if exists {
                                                "Force Re-download"
                                            } else {
                                                "Re-download"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let opts = DownloadRequestOptions {
                                                    force_overwrite: exists,
                                                    filename_restriction: this.filename_restriction,
                                                    cookie_profile: (!this
                                                        .cookie_profile
                                                        .trim()
                                                        .is_empty())
                                                    .then(|| this.cookie_profile.clone()),
                                                    auto_encode: this.auto_encode,
                                                    auto_upload: this.auto_upload,
                                                    deno_path: this.binaries.deno.clone(),
                                                    growing_file_recording: this.growing_file_recording,
                                                    ..Default::default()
                                                };
                                                this.start_download_url_with_options(
                                                    url_force.clone(),
                                                    q,
                                                    opts,
                                                    cx,
                                                );
                                            }))
                                    })
                                    .child(
                                        Button::new(SharedString::from(format!("dl-hist-del-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .label("×")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.history.remove(id);
                                                let _ = this.history.save_default();
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .into_any_element()
                    })
                    .collect();

                let has_any =
                    !job_cards.is_empty() || !scheduled_cards.is_empty() || !history_rows.is_empty();

                div()
                    .id("downloads-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p_4()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!has_any, |el| {
                        el.items_center().justify_center().child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child("Paste any supported URL above and press Enter, Download, or Schedule (+15m / +1h)."),
                        )
                    })
                    .when(!scheduled_cards.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0x38bdf8))
                                        .child(format!("Scheduled Downloads ({})", scheduled_cards.len())),
                                )
                                .children(scheduled_cards),
                        )
                    })
                    .children(job_cards)
                    .when(!history_rows.is_empty(), |el| {
                        el.child(
                            div()
                                .pt_2()
                                .border_t(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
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
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(muted)
                                                .child(format!(
                                                    "Download History ({})",
                                                    self.history.entries.len()
                                                )),
                                        )
                                        .child(
                                            Button::new("dl-hist-clear")
                                                .ghost()
                                                .xsmall()
                                                .label("Clear History")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.history.clear();
                                                    let _ = this.history.save_default();
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .children(history_rows),
                        )
                    })
            })
    }
}

use crate::design;
use amc_core::{
    AWS_S3_REGIONS, FileZillaImportStatus, FileZillaSite, FollowUpStatus, RcloneConfig,
    UploadBackendType, UploadProfile, UploadSidecarKind, parse_filezilla_sites,
};
use amc_media::{
    CancelFlag, MediaBinaries, UploadError, list_rclone_remotes, run_rclone_upload_with_sidecars,
    test_rclone_connection,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use uuid::Uuid;

/// Aggregated upload status summary for a set of file paths (e.g. an Encoding Group).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupUploadSummary {
    pub total: usize,
    pub uploaded: usize,
    pub uploading: usize,
    pub failed: usize,
    pub pending: usize,
    pub avg_progress: f64,
    pub speed: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadStatus {
    Uploading,
    Done,
    Failed,
    Cancelled,
}

impl UploadStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Uploading => "Uploading",
            Self::Done => "Uploaded",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

pub struct UploadJob {
    pub id: Uuid,
    pub local_path: PathBuf,
    pub destination: String,
    pub status: UploadStatus,
    pub progress: f64,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub stage: String,
    pub error: Option<String>,
    pub cancel_flag: CancelFlag,
}

#[derive(Debug, Clone)]
pub enum UploadEvent {
    ConfigChanged(RcloneConfig),
    RequestUploadCompletedQueue,
    Close,
    /// Live upload state of one file, for the queue rows that upload it (Swift
    /// `uploadStatus`): `Pending` while waiting for a slot, `Running` with the progress
    /// text, `Done`, `Failed` with the error, `Idle` after a cancel.
    PathStatus {
        local_path: PathBuf,
        status: FollowUpStatus,
    },
}

/// Row text for a running upload: "Uploading 45% · 12.3 MiB/s".
fn upload_progress_text(fraction: f64, speed: Option<&str>) -> String {
    let pct = (fraction * 100.0).clamp(0.0, 100.0);
    match speed.filter(|s| !s.trim().is_empty()) {
        Some(speed) => format!("Uploading {pct:.0}% · {speed}"),
        None => format!("Uploading {pct:.0}%"),
    }
}

pub struct UploadView {
    binaries: MediaBinaries,
    config: RcloneConfig,
    detected_remotes: Vec<String>,
    remote_input: Entity<InputState>,
    path_input: Entity<InputState>,
    profile_name_input: Entity<InputState>,
    profile_server_input: Entity<InputState>,
    profile_port_input: Entity<InputState>,
    profile_user_input: Entity<InputState>,
    profile_pass_input: Entity<InputState>,
    profile_path_input: Entity<InputState>,
    profile_extra1_input: Entity<InputState>,
    profile_extra2_input: Entity<InputState>,
    profile_extra3_input: Entity<InputState>,
    syncing_inputs: bool,
    pending_input_sync: bool,
    jobs: Vec<UploadJob>,
    pending_paths: Vec<PathBuf>,
    /// Interactive FileZilla import review sheet state (`FileZillaImportSheet` parity).
    filezilla_review_sites: Option<Vec<FileZillaSite>>,
    filezilla_selected_ids: HashSet<Uuid>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for UploadView {
    fn drop(&mut self) {
        for job in &self.jobs {
            if job.status == UploadStatus::Uploading {
                job.cancel_flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl EventEmitter<UploadEvent> for UploadView {}

impl UploadView {
    pub fn new(
        binaries: MediaBinaries,
        config: RcloneConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_remote = config.remote_name.clone();
        let initial_path = config.remote_path.clone();

        let remote_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Remote name (e.g. s3, gdrive)");
            st.set_value(initial_remote, window, cx);
            st
        });
        let path_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Remote folder (e.g. deliveries)");
            st.set_value(initial_path, window, cx);
            st
        });
        let profile_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Profile name"));
        let profile_server_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Host / Server or Bucket"));
        let profile_port_input = cx.new(|cx| InputState::new(window, cx).placeholder("22"));
        let profile_user_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Username or Access Key ID"));
        let profile_pass_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Password or S3 Secret Key")
                .masked(true)
        });
        let profile_path_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("/remote/path"));
        let profile_extra1_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("SSH key / SMB share / S3 endpoint"));
        let profile_extra2_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("SMB domain / S3 region"));
        let profile_extra3_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("rclone.conf remote name"));

        let r_sub = cx.subscribe_in(&remote_input, window, |this, state, ev, _, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(ev, InputEvent::Change) {
                this.config.remote_name = state.read(cx).value().trim().to_string();
                cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                cx.notify();
            }
        });
        let p_sub = cx.subscribe_in(&path_input, window, |this, state, ev, _, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(ev, InputEvent::Change) {
                this.config.remote_path = state.read(cx).value().trim().to_string();
                cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                cx.notify();
            }
        });
        let pn_sub = cx.subscribe_in(&profile_name_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs
                && matches!(ev, InputEvent::Change)
                && let Some(p) = this.config.active_profile_mut()
            {
                p.name = state.read(cx).value().to_string();
                cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                cx.notify();
            }
        });
        let ps_sub = cx.subscribe_in(&profile_server_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs && matches!(ev, InputEvent::Change) {
                let val = state.read(cx).value().trim().to_string();
                if let Some(p) = this.config.active_profile_mut() {
                    if p.backend == UploadBackendType::S3 {
                        p.s3_bucket = if val.is_empty() { None } else { Some(val) };
                    } else {
                        p.server = val;
                    }
                    cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                    cx.notify();
                }
            }
        });
        let pport_sub = cx.subscribe_in(&profile_port_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs && matches!(ev, InputEvent::Change) {
                let raw = state.read(cx).value().trim().to_string();
                if let Some(p) = this.config.active_profile_mut() {
                    p.port = raw.parse::<u16>().unwrap_or(0);
                    cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                    cx.notify();
                }
            }
        });
        let puser_sub = cx.subscribe_in(&profile_user_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs && matches!(ev, InputEvent::Change) {
                let val = state.read(cx).value().trim().to_string();
                if let Some(p) = this.config.active_profile_mut() {
                    if p.backend == UploadBackendType::S3 {
                        p.s3_access_key_id = if val.is_empty() { None } else { Some(val) };
                    } else {
                        p.username = val;
                    }
                    cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                    cx.notify();
                }
            }
        });
        let ppass_sub = cx.subscribe_in(&profile_pass_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs && matches!(ev, InputEvent::Change) {
                let val = state.read(cx).value().to_string();
                if let Some(p) = this.config.active_profile_mut() {
                    let opt = if val.is_empty() { None } else { Some(val) };
                    if p.backend == UploadBackendType::S3 {
                        p.s3_secret_access_key = opt;
                    } else {
                        p.password = opt;
                    }
                    cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                    cx.notify();
                }
            }
        });
        let ppath_sub = cx.subscribe_in(&profile_path_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs
                && matches!(ev, InputEvent::Change)
                && let Some(p) = this.config.active_profile_mut()
            {
                p.remote_path = state.read(cx).value().trim().to_string();
                cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                cx.notify();
            }
        });
        let pe1_sub = cx.subscribe_in(&profile_extra1_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs && matches!(ev, InputEvent::Change) {
                let val = state.read(cx).value().trim().to_string();
                let opt = if val.is_empty() { None } else { Some(val) };
                if let Some(p) = this.config.active_profile_mut() {
                    match p.backend {
                        UploadBackendType::Sftp => p.sftp_key_file = opt,
                        UploadBackendType::Smb => p.smb_share = opt,
                        UploadBackendType::S3 => p.s3_endpoint = opt,
                        _ => {}
                    }
                    cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                    cx.notify();
                }
            }
        });
        let pe2_sub = cx.subscribe_in(&profile_extra2_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs && matches!(ev, InputEvent::Change) {
                let val = state.read(cx).value().trim().to_string();
                let opt = if val.is_empty() { None } else { Some(val) };
                if let Some(p) = this.config.active_profile_mut() {
                    match p.backend {
                        UploadBackendType::Smb => p.smb_domain = opt,
                        UploadBackendType::S3 => p.s3_region = opt,
                        _ => {}
                    }
                    cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                    cx.notify();
                }
            }
        });
        let pe3_sub = cx.subscribe_in(&profile_extra3_input, window, |this, state, ev, _, cx| {
            if !this.syncing_inputs
                && matches!(ev, InputEvent::Change)
                && let Some(p) = this.config.active_profile_mut()
            {
                p.remote_name = state.read(cx).value().trim().to_string();
                cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                cx.notify();
            }
        });

        let mut view = Self {
            binaries,
            config,
            detected_remotes: Vec::new(),
            remote_input,
            path_input,
            profile_name_input,
            profile_server_input,
            profile_port_input,
            profile_user_input,
            profile_pass_input,
            profile_path_input,
            profile_extra1_input,
            profile_extra2_input,
            profile_extra3_input,
            syncing_inputs: false,
            pending_input_sync: true,
            jobs: Vec::new(),
            pending_paths: Vec::new(),
            filezilla_review_sites: None,
            filezilla_selected_ids: HashSet::new(),
            notice: None,
            _subscriptions: vec![
                r_sub, p_sub, pn_sub, ps_sub, pport_sub, puser_sub, ppass_sub, ppath_sub, pe1_sub,
                pe2_sub, pe3_sub,
            ],
        };
        view.refresh_remotes(cx);
        view
    }

    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.status == UploadStatus::Uploading)
            .count()
    }

    /// Cancels any active or pending upload for `path` (called before re-encoding overwrites `path`,
    /// mirroring Swift `UploadManager.cancelUploadBeforeConversion`).
    pub fn cancel_upload_for_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let was_pending = self.pending_paths.iter().any(|p| p == path);
        self.pending_paths.retain(|p| p != path);
        if was_pending {
            cx.emit(UploadEvent::PathStatus {
                local_path: path.to_path_buf(),
                status: FollowUpStatus::Idle,
            });
        }
        let mut cancelled_any = false;
        for job in &mut self.jobs {
            if job.local_path == path && job.status == UploadStatus::Uploading {
                job.cancel_flag.store(true, Ordering::Relaxed);
                job.stage = "Cancelling before re-encode…".into();
                cancelled_any = true;
            }
        }
        if cancelled_any {
            cx.notify();
        }
    }

    /// Cancels all active/pending uploads matching any path in `paths`.
    pub fn cancel_uploads_for_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for p in paths {
            self.cancel_upload_for_path(p, cx);
        }
    }

    /// Aggregates upload progress and outcome counts across `paths` (used by Encoding Group cards).
    pub fn upload_summary_for_paths(&self, paths: &[PathBuf]) -> GroupUploadSummary {
        let mut summary = GroupUploadSummary {
            total: paths.len(),
            ..Default::default()
        };
        let mut prog_sum = 0.0;
        for path in paths {
            if self.pending_paths.contains(path) {
                summary.pending += 1;
                continue;
            }
            if let Some(job) = self.jobs.iter().find(|j| &j.local_path == path) {
                match job.status {
                    UploadStatus::Done => {
                        summary.uploaded += 1;
                        prog_sum += 1.0;
                    }
                    UploadStatus::Uploading => {
                        summary.uploading += 1;
                        prog_sum += job.progress;
                        if summary.speed.is_none() {
                            summary.speed = job.speed.clone();
                        }
                    }
                    UploadStatus::Failed => {
                        summary.failed += 1;
                    }
                    UploadStatus::Cancelled => {}
                }
            }
        }
        if summary.total > 0 {
            summary.avg_progress = prog_sum / summary.total as f64;
        }
        summary
    }

    /// Paths in `paths` whose most recent upload failed (for "retry failed uploads").
    pub fn failed_upload_paths(&self, paths: &[PathBuf]) -> Vec<PathBuf> {
        paths
            .iter()
            .filter(|path| !self.pending_paths.contains(path))
            .filter(|path| {
                self.jobs
                    .iter()
                    .find(|j| &j.local_path == *path)
                    .is_some_and(|j| j.status == UploadStatus::Failed)
            })
            .cloned()
            .collect()
    }

    pub fn sync_binaries(&mut self, binaries: MediaBinaries, cx: &mut Context<Self>) {
        self.binaries = binaries;
        self.refresh_remotes(cx);
    }

    pub fn sync_config(
        &mut self,
        binaries: MediaBinaries,
        config: RcloneConfig,
        cx: &mut Context<Self>,
    ) {
        self.binaries = binaries;
        if self.config != config {
            self.pending_input_sync = true;
        }
        self.config = config;
        self.refresh_remotes(cx);
    }

    /// Takes where upload secrets live, and secrets loaded from the keyring.
    pub fn merge_keyring_state(&mut self, config: &RcloneConfig, cx: &mut Context<Self>) {
        let before = self.config.secret_fingerprint();
        self.config.merge_keyring_state_from(config);
        if self.config.secret_fingerprint() != before {
            self.pending_input_sync = true;
            cx.notify();
        }
    }

    pub fn refresh_remotes(&mut self, cx: &mut Context<Self>) {
        let Some(rclone) = self.binaries.rclone.clone() else {
            self.detected_remotes.clear();
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let remotes = cx
                .background_executor()
                .spawn(async move { list_rclone_remotes(&rclone).unwrap_or_default() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.detected_remotes = remotes;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn enqueue_upload(&mut self, local_path: PathBuf, cx: &mut Context<Self>) {
        if self.binaries.rclone.is_none() {
            self.notice = Some("rclone binary not found on PATH.".into());
            cx.emit(UploadEvent::PathStatus {
                local_path,
                status: FollowUpStatus::Failed("rclone not found".into()),
            });
            cx.notify();
            return;
        }
        if self.config.destination_spec().is_none() {
            self.notice = Some("Configure an rclone remote name before uploading.".into());
            cx.emit(UploadEvent::PathStatus {
                local_path,
                status: FollowUpStatus::Failed("Upload not configured".into()),
            });
            cx.notify();
            return;
        }
        // Deduplicate paths already uploading or waiting
        let already_active = self
            .jobs
            .iter()
            .any(|j| j.status == UploadStatus::Uploading && j.local_path == local_path)
            || self.pending_paths.contains(&local_path);
        if already_active {
            return;
        }
        const MAX_CONCURRENT_UPLOADS: usize = 2;
        if self.active_count() >= MAX_CONCURRENT_UPLOADS {
            cx.emit(UploadEvent::PathStatus {
                local_path: local_path.clone(),
                status: FollowUpStatus::Pending,
            });
            self.pending_paths.push(local_path);
            self.notice = Some(format!(
                "Queued upload ({} waiting; max {MAX_CONCURRENT_UPLOADS} concurrent).",
                self.pending_paths.len()
            ));
            cx.notify();
            return;
        }
        self.start_upload_now(local_path, cx);
    }

    fn pump_upload_queue(&mut self, cx: &mut Context<Self>) {
        const MAX_CONCURRENT_UPLOADS: usize = 2;
        while self.active_count() < MAX_CONCURRENT_UPLOADS && !self.pending_paths.is_empty() {
            let next = self.pending_paths.remove(0);
            self.start_upload_now(next, cx);
        }
    }

    fn clear_completed_jobs(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.status == UploadStatus::Uploading);
        cx.notify();
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        let Some(rclone) = self.binaries.rclone.clone() else {
            self.notice = Some("rclone binary not found on PATH.".into());
            cx.notify();
            return;
        };
        if !self.config.is_ready() {
            self.notice = Some(
                self.config
                    .configuration_hint()
                    .unwrap_or_else(|| "Configure an upload profile or rclone remote first.".into()),
            );
            cx.notify();
            return;
        }
        let preview = self
            .config
            .effective_destination_preview()
            .unwrap_or_else(|| "destination".into());
        let cfg = self.config.clone();
        self.notice = Some(format!("Testing connection to {preview}…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { test_rclone_connection(&rclone, &cfg) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.notice = Some(match res {
                    Ok(ok) => ok,
                    Err(err) => format!("Connection failed: {err}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn start_upload_now(&mut self, local_path: PathBuf, cx: &mut Context<Self>) {
        let Some(rclone) = self.binaries.rclone.clone() else {
            return;
        };
        let Some(dest) = self.config.destination_spec() else {
            return;
        };

        let job_id = Uuid::new_v4();
        let cancel = Arc::new(AtomicBool::new(false));
        let cfg = self.config.clone();

        self.jobs.insert(
            0,
            UploadJob {
                id: job_id,
                local_path: local_path.clone(),
                destination: dest,
                status: UploadStatus::Uploading,
                progress: 0.0,
                speed: None,
                eta: None,
                stage: "Starting rclone…".to_string(),
                error: None,
                cancel_flag: cancel.clone(),
            },
        );
        self.notice = None;
        cx.emit(UploadEvent::PathStatus {
            local_path: local_path.clone(),
            status: FollowUpStatus::Running(upload_progress_text(0.0, None)),
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();

            let worker = cx.background_executor().spawn(async move {
                run_rclone_upload_with_sidecars(&rclone, &local_path, &cfg, worker_cancel, |p| {
                    let _ = tx.send(p);
                })
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let mut latest = None;
                    while let Ok(p) = rx.try_recv() {
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            if let Some(job) = view.jobs.iter_mut().find(|j| j.id == job_id) {
                                let before =
                                    upload_progress_text(job.progress, job.speed.as_deref());
                                job.progress = p.fraction;
                                job.speed = p.speed;
                                job.eta = p.eta;
                                job.stage = p.stage;
                                let text =
                                    upload_progress_text(job.progress, job.speed.as_deref());
                                if text != before {
                                    cx.emit(UploadEvent::PathStatus {
                                        local_path: job.local_path.clone(),
                                        status: FollowUpStatus::Running(text),
                                    });
                                }
                                cx.notify();
                            }
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                if let Some(job) = view.jobs.iter_mut().find(|j| j.id == job_id) {
                    match result {
                        Ok((final_dest, sidecars)) => {
                            job.status = UploadStatus::Done;
                            job.progress = 1.0;
                            job.destination = final_dest;
                            job.stage = if sidecars > 0 {
                                format!("Upload complete (+{sidecars} sidecar(s))")
                            } else {
                                "Upload complete".to_string()
                            };
                            job.eta = None;
                        }
                        Err(UploadError::Cancelled) => {
                            job.status = UploadStatus::Cancelled;
                            job.stage = "Cancelled".to_string();
                            job.eta = None;
                        }
                        Err(err) => {
                            job.status = UploadStatus::Failed;
                            job.stage = "Failed".to_string();
                            job.error = Some(err.to_string());
                            job.eta = None;
                        }
                    }
                    let status = match job.status {
                        UploadStatus::Done => FollowUpStatus::Done("Uploaded".into()),
                        UploadStatus::Failed => FollowUpStatus::Failed(
                            job.error.clone().unwrap_or_else(|| "Upload failed".into()),
                        ),
                        UploadStatus::Cancelled => FollowUpStatus::Idle,
                        UploadStatus::Uploading => {
                            FollowUpStatus::Running(upload_progress_text(job.progress, None))
                        }
                    };
                    cx.emit(UploadEvent::PathStatus {
                        local_path: job.local_path.clone(),
                        status,
                    });
                }
                view.pump_upload_queue(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn import_filezilla_xml(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select FileZilla sitemanager.xml")
                        .add_filter("XML", &["xml"])
                        .pick_file()
                })
                .await;
            let Some(xml_path) = picked else { return };
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let raw = std::fs::read_to_string(&xml_path)
                        .map_err(|e| format!("Failed to read XML: {e}"))?;
                    let sites = parse_filezilla_sites(&raw)?;
                    if sites.is_empty() {
                        return Err("No <Server> entries found in FileZilla XML.".to_string());
                    }
                    Ok(sites)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match outcome {
                    Ok(sites) => {
                        let selected: HashSet<Uuid> = sites
                            .iter()
                            .filter(|s| s.status.can_import())
                            .map(|s| s.id)
                            .collect();
                        view.filezilla_selected_ids = selected;
                        view.filezilla_review_sites = Some(sites);
                        view.notice = None;
                    }
                    Err(err) => {
                        view.notice = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn commit_filezilla_import(&mut self, cx: &mut Context<Self>) {
        let Some(sites) = self.filezilla_review_sites.take() else {
            return;
        };
        let mut imported_count = 0usize;
        let mut needs_password_count = 0usize;
        let mut first_id: Option<Uuid> = None;
        for site in sites {
            if !site.status.can_import() || !self.filezilla_selected_ids.contains(&site.id) {
                continue;
            }
            if matches!(
                site.status,
                FileZillaImportStatus::PasswordEncrypted | FileZillaImportStatus::PasswordRequired
            ) {
                needs_password_count += 1;
            }
            let profile = UploadProfile::from_filezilla_site(&site);
            if first_id.is_none() {
                first_id = Some(profile.id);
            }
            self.config.profiles.push(profile);
            imported_count += 1;
        }
        self.filezilla_selected_ids.clear();
        if let Some(id) = first_id {
            self.config.active_profile_id = Some(id);
            self.pending_input_sync = true;
            cx.emit(UploadEvent::ConfigChanged(self.config.clone()));
        }
        self.notice = Some(if needs_password_count > 0 {
            format!(
                "Imported {imported_count} FileZilla profile(s) ({needs_password_count} require re-entering password)."
            )
        } else {
            format!("Imported {imported_count} FileZilla profile(s).")
        });
        cx.notify();
    }

    fn add_profile(&mut self, backend: UploadBackendType, cx: &mut Context<Self>) {
        let profile = UploadProfile::new_for_backend(backend);
        let id = profile.id;
        self.config.profiles.push(profile);
        self.config.active_profile_id = Some(id);
        self.pending_input_sync = true;
        cx.emit(UploadEvent::ConfigChanged(self.config.clone()));
        cx.notify();
    }

    fn delete_active_profile(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.config.active_profile_id else {
            return;
        };
        self.config.profiles.retain(|p| p.id != id);
        self.config.active_profile_id = self.config.profiles.first().map(|p| p.id);
        self.pending_input_sync = true;
        cx.emit(UploadEvent::ConfigChanged(self.config.clone()));
        cx.notify();
    }

    fn pick_sftp_key_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select SSH Private Key File")
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(p) = view.config.active_profile_mut() {
                        p.sftp_key_file = Some(path.to_string_lossy().into_owned());
                        view.pending_input_sync = true;
                        cx.emit(UploadEvent::ConfigChanged(view.config.clone()));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn pick_and_upload_files(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Files to Upload with rclone")
                        .pick_files()
                })
                .await;
            if let Some(paths) = picked {
                let _ = this.update(cx, |view, cx| {
                    for p in paths {
                        view.enqueue_upload(p, cx);
                    }
                });
            }
        })
        .detach();
    }
    fn sync_profile_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_inputs = true;
        let remote = self.config.remote_name.clone();
        let path = self.config.remote_path.clone();
        self.remote_input
            .update(cx, |i, cx| i.set_value(remote, window, cx));
        self.path_input
            .update(cx, |i, cx| i.set_value(path, window, cx));
        if let Some(p) = self.config.active_profile().cloned() {
            self.profile_name_input
                .update(cx, |i, cx| i.set_value(p.name.clone(), window, cx));
            let server_or_bucket = if p.backend == UploadBackendType::S3 {
                p.s3_bucket.clone().unwrap_or_default()
            } else {
                p.server.clone()
            };
            self.profile_server_input
                .update(cx, |i, cx| i.set_value(server_or_bucket, window, cx));
            let port_str = if p.port > 0 {
                p.port.to_string()
            } else {
                p.backend.default_port().to_string()
            };
            self.profile_port_input
                .update(cx, |i, cx| i.set_value(port_str, window, cx));
            let user_or_ak = if p.backend == UploadBackendType::S3 {
                p.s3_access_key_id.clone().unwrap_or_default()
            } else {
                p.username.clone()
            };
            self.profile_user_input
                .update(cx, |i, cx| i.set_value(user_or_ak, window, cx));
            let secret = if p.backend == UploadBackendType::S3 {
                p.s3_secret_access_key.clone().unwrap_or_default()
            } else {
                p.password.clone().unwrap_or_default()
            };
            self.profile_pass_input
                .update(cx, |i, cx| i.set_value(secret, window, cx));
            self.profile_path_input
                .update(cx, |i, cx| i.set_value(p.remote_path.clone(), window, cx));
            let extra1 = match p.backend {
                UploadBackendType::Sftp => p.sftp_key_file.clone().unwrap_or_default(),
                UploadBackendType::Smb => p.smb_share.clone().unwrap_or_default(),
                UploadBackendType::S3 => p.s3_endpoint.clone().unwrap_or_default(),
                _ => String::new(),
            };
            self.profile_extra1_input
                .update(cx, |i, cx| i.set_value(extra1, window, cx));
            let extra2 = match p.backend {
                UploadBackendType::Smb => p.smb_domain.clone().unwrap_or_default(),
                UploadBackendType::S3 => p.s3_region.clone().unwrap_or_default(),
                _ => String::new(),
            };
            self.profile_extra2_input
                .update(cx, |i, cx| i.set_value(extra2, window, cx));
            self.profile_extra3_input
                .update(cx, |i, cx| i.set_value(p.remote_name.clone(), window, cx));
        }
        self.syncing_inputs = false;
    }

    fn render_filezilla_import_modal(
        &self,
        sites: &[FileZillaSite],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let importable_count = sites.iter().filter(|s| s.status.can_import()).count();
        let selected_count = sites
            .iter()
            .filter(|s| s.status.can_import() && self.filezilla_selected_ids.contains(&s.id))
            .count();

        div()
            .id("filezilla-import-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .w(px(640.0))
                    .max_h(px(540.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .px_5()
                            .py_3()
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_fg)
                                            .child("Import FileZilla Sites"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child(format!(
                                                "Found {} site(s), {} importable into Upload Profiles.",
                                                sites.len(),
                                                importable_count
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("fz-sel-all")
                                            .ghost()
                                            .xsmall()
                                            .label("Select Importable")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(sites) = &this.filezilla_review_sites {
                                                    this.filezilla_selected_ids = sites
                                                        .iter()
                                                        .filter(|s| s.status.can_import())
                                                        .map(|s| s.id)
                                                        .collect();
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("fz-sel-none")
                                            .ghost()
                                            .xsmall()
                                            .label("Deselect All")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.filezilla_selected_ids.clear();
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("fz-review-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(sites.iter().map(|site| {
                                let sid = site.id;
                                let can = site.status.can_import();
                                let checked = can && self.filezilla_selected_ids.contains(&sid);
                                let (badge_bg, badge_fg) = match &site.status {
                                    FileZillaImportStatus::Importable => {
                                        (design::banner::SUCCESS.bg, design::banner::SUCCESS.fg)
                                    }
                                    FileZillaImportStatus::PasswordEncrypted
                                    | FileZillaImportStatus::PasswordRequired => {
                                        (design::banner::WARNING.bg, design::banner::WARNING.fg)
                                    }
                                    FileZillaImportStatus::UnsupportedProtocol(_)
                                    | FileZillaImportStatus::Invalid(_) => {
                                        (design::banner::DANGER.bg, design::banner::DANGER.fg)
                                    }
                                };
                                let proto = if site.suggested_backend == UploadBackendType::Ftp
                                    && site.use_ftps
                                {
                                    "FTPS"
                                } else {
                                    site.suggested_backend.short_label()
                                };
                                div()
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .rounded(design::radius::MD)
                                    .bg(if checked {
                                        design::surface::CARD_SELECTED
                                    } else {
                                        design::surface::SUBSURFACE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if checked {
                                        design::ring::SELECTED
                                    } else {
                                        design::ring::SUBTLE
                                    })
                                    .opacity(if can { 1.0 } else { 0.55 })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "fz-chk-{sid}"
                                                )))
                                                .xsmall()
                                                .disabled(!can)
                                                .label(if checked { "✓" } else { "○" })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.filezilla_selected_ids.remove(&sid) {
                                                        this.filezilla_selected_ids.insert(sid);
                                                    }
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme_fg)
                                                            .truncate()
                                                            .child(format!(
                                                                "{} ({proto})",
                                                                site.name
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .truncate()
                                                            .child(format!(
                                                                "{}@{}  ·  {}",
                                                                if site.username.is_empty() {
                                                                    "anonymous"
                                                                } else {
                                                                    site.username.as_str()
                                                                },
                                                                if site.host.is_empty() {
                                                                    "(no host)"
                                                                } else {
                                                                    site.host.as_str()
                                                                },
                                                                site.remote_path
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::PILL)
                                            .bg(badge_bg)
                                            .text_xs()
                                            .text_color(badge_fg)
                                            .child(site.status.badge_label()),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .px_5()
                            .py_3()
                            .border_t(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("fz-cancel")
                                    .ghost()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.filezilla_review_sites = None;
                                        this.filezilla_selected_ids.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("fz-commit")
                                    .primary()
                                    .small()
                                    .disabled(selected_count == 0)
                                    .label(format!("Import {selected_count} Profile(s)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_filezilla_import(cx);
                                    })),
                            ),
                    ),
            )
    }
}

impl Render for UploadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_input_sync {
            self.pending_input_sync = false;
            self.sync_profile_inputs(window, cx);
        }
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;

        let rclone_ok = self.binaries.rclone.is_some();
        let dest_preview = self
            .config
            .effective_destination_preview()
            .unwrap_or_else(|| "Not configured".to_string());
        let active_profile = self.config.active_profile().cloned();
        let config_hint = self.config.configuration_hint();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            // Top bar
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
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
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Cloud & Remote Delivery (rclone)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(format!(
                                        "Target: {dest_preview}  ·  rclone: {}",
                                        if rclone_ok { "detected" } else { "missing" }
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("up-refresh")
                                    .outline()
                                    .small()
                                    .label("Refresh Remotes")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_remotes(cx);
                                    })),
                            )
                            .child(
                                Button::new("up-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(UploadEvent::Close);
                                    })),
                            ),
                    ),
            )
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .text_xs()
                        .text_color(design::banner::WARNING.fg)
                        .child(msg),
                )
            })
            // Scrollable workspace
            .child(
                div()
                    .id("upload-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Configuration Card
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            // Upload Profiles switcher & quick add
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
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w(px(100.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Upload Profile:"),
                                            )
                                            .child({
                                                let legacy_active =
                                                    self.config.active_profile_id.is_none();
                                                let b = Button::new("up-prof-legacy")
                                                    .xsmall()
                                                    .label("rclone.conf");
                                                let b = if legacy_active {
                                                    b.primary()
                                                } else {
                                                    b.ghost()
                                                };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.config.active_profile_id = None;
                                                    this.pending_input_sync = true;
                                                    cx.emit(UploadEvent::ConfigChanged(
                                                        this.config.clone(),
                                                    ));
                                                    cx.notify();
                                                }))
                                            })
                                            .children(self.config.profiles.iter().map(|prof| {
                                                let pid = prof.id;
                                                let active =
                                                    self.config.active_profile_id == Some(pid);
                                                let b = Button::new(SharedString::from(format!(
                                                    "up-prof-{pid}"
                                                )))
                                                .xsmall()
                                                .label(prof.display_label());
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.config.active_profile_id = Some(pid);
                                                    this.pending_input_sync = true;
                                                    cx.emit(UploadEvent::ConfigChanged(
                                                        this.config.clone(),
                                                    ));
                                                    cx.notify();
                                                }))
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .children(UploadBackendType::ALL.iter().copied().map(
                                                |backend| {
                                                    Button::new(SharedString::from(format!(
                                                        "up-add-{backend:?}"
                                                    )))
                                                    .outline()
                                                    .xsmall()
                                                    .label(format!("+ {}", backend.short_label()))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.add_profile(backend, cx);
                                                    }))
                                                },
                                            ))
                                            .when(active_profile.is_some(), |el| {
                                                el.child(
                                                    Button::new("up-del-prof")
                                                        .danger()
                                                        .xsmall()
                                                        .label("Delete")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.delete_active_profile(cx);
                                                        })),
                                                )
                                            }),
                                    ),
                            )
                            // Active Profile Editor (FTP / SFTP / SMB / S3 / rclone)
                            .when_some(active_profile.clone(), |el, prof| {
                                let backend = prof.backend;
                                el.child(
                                    div()
                                        .w_full()
                                        .p_3()
                                        .rounded(design::radius::MD)
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .w(px(92.0))
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child("Name & Type:"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(190.0))
                                                        .child(Input::new(&self.profile_name_input).small()),
                                                )
                                                .children(UploadBackendType::ALL.iter().copied().map(
                                                    |btype| {
                                                        let active = backend == btype;
                                                        let b = Button::new(SharedString::from(
                                                            format!("up-btype-{btype:?}"),
                                                        ))
                                                        .xsmall()
                                                        .label(btype.short_label());
                                                        let b = if active {
                                                            b.primary()
                                                        } else {
                                                            b.ghost()
                                                        };
                                                        b.on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(p) =
                                                                    this.config.active_profile_mut()
                                                                {
                                                                    p.backend = btype;
                                                                    p.port = btype.default_port();
                                                                    this.pending_input_sync = true;
                                                                    cx.emit(
                                                                        UploadEvent::ConfigChanged(
                                                                            this.config.clone(),
                                                                        ),
                                                                    );
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                    },
                                                )),
                                        )
                                        .when(backend == UploadBackendType::RcloneRemote, |el| {
                                            let detected = self.detected_remotes.clone();
                                            let cur_remote = prof.remote_name.clone();
                                            el.child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .w(px(92.0))
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .child("Remote & Path:"),
                                                            )
                                                            .child(
                                                                div().w(px(190.0)).child(
                                                                    Input::new(&self.profile_extra3_input)
                                                                        .small(),
                                                                ),
                                                            )
                                                            .child(div().text_xs().text_color(theme_muted).child(":"))
                                                            .child(
                                                                div().flex_1().child(
                                                                    Input::new(&self.profile_path_input)
                                                                        .small(),
                                                                ),
                                                            ),
                                                    )
                                                    .when(!detected.is_empty(), |wrap| {
                                                        wrap.child(
                                                            div()
                                                                .flex()
                                                                .flex_wrap()
                                                                .items_center()
                                                                .gap_1()
                                                                .pl(px(98.0))
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme_muted)
                                                                        .child("Detected:"),
                                                                )
                                                                .children(detected.into_iter().enumerate().map(|(ri, rem)| {
                                                                    let active = cur_remote.trim_end_matches(':') == rem;
                                                                    let rem_click = rem.clone();
                                                                    let b = Button::new(SharedString::from(format!("up-prof-rem-{ri}")))
                                                                        .xsmall()
                                                                        .label(rem);
                                                                    let b = if active { b.primary() } else { b.ghost() };
                                                                    b.on_click(cx.listener(move |this, _, window, cx| {
                                                                        if let Some(p) = this.config.active_profile_mut() {
                                                                            p.remote_name = rem_click.clone();
                                                                        }
                                                                        this.sync_profile_inputs(window, cx);
                                                                        cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                                                                        cx.notify();
                                                                    }))
                                                                })),
                                                        )
                                                    }),
                                            )
                                        })
                                        .when(
                                            matches!(
                                                backend,
                                                UploadBackendType::Ftp
                                                    | UploadBackendType::Sftp
                                                    | UploadBackendType::Smb
                                                    | UploadBackendType::WebDav
                                            ),
                                            |el| {
                                                let srv_label = if backend == UploadBackendType::WebDav {
                                                    "WebDAV URL:"
                                                } else {
                                                    "Server & Port:"
                                                };
                                                el.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .w(px(92.0))
                                                                .text_xs()
                                                                .text_color(theme_muted)
                                                                .child(srv_label),
                                                        )
                                                        .child(
                                                            div().flex_1().child(
                                                                Input::new(&self.profile_server_input)
                                                                    .small(),
                                                            ),
                                                        )
                                                        .child(
                                                            div().w(px(74.0)).child(
                                                                Input::new(&self.profile_port_input)
                                                                    .small(),
                                                            ),
                                                        )
                                                        .when(
                                                            matches!(
                                                                backend,
                                                                UploadBackendType::Ftp
                                                                    | UploadBackendType::WebDav
                                                            ),
                                                            |el| {
                                                                let ftps = prof.use_ftps;
                                                                let b = Button::new("up-prof-ftps")
                                                                    .xsmall()
                                                                    .label(if backend == UploadBackendType::WebDav {
                                                                        if ftps { "HTTPS: On" } else { "HTTPS: Off" }
                                                                    } else if ftps {
                                                                        "FTPS (TLS): On"
                                                                    } else {
                                                                        "FTPS (TLS): Off"
                                                                    });
                                                                let b = if ftps {
                                                                b.primary()
                                                            } else {
                                                                b.ghost()
                                                            };
                                                            el.child(b.on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    if let Some(p) = this
                                                                        .config
                                                                        .active_profile_mut()
                                                                    {
                                                                        p.use_ftps = !p.use_ftps;
                                                                        cx.emit(
                                                                            UploadEvent::ConfigChanged(
                                                                                this.config.clone(),
                                                                            ),
                                                                        );
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            )))
                                                        }),
                                                )
                                                .when(backend == UploadBackendType::Sftp, |el| {
                                                    let key_path_str = active_profile
                                                        .as_ref()
                                                        .and_then(|p| p.sftp_key_file.as_deref())
                                                        .map(str::trim)
                                                        .unwrap_or("")
                                                        .to_string();
                                                    let using_key = !key_path_str.is_empty();
                                                    let key_status: Option<(bool, String)> =
                                                        if key_path_str.is_empty() {
                                                            None
                                                        } else {
                                                            let p = std::path::Path::new(&key_path_str);
                                                            if p.is_file() {
                                                                Some((true, "Key file found".into()))
                                                            } else if p.is_dir() {
                                                                Some((false, "Path is a directory, not a key file".into()))
                                                            } else {
                                                                Some((false, "Key file not found on disk".into()))
                                                            }
                                                        };
                                                    el.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .w(px(92.0))
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .child("SFTP Auth:"),
                                                            )
                                                            .child({
                                                                let b = Button::new("up-sftp-auth-pass")
                                                                    .xsmall()
                                                                    .label("Password");
                                                                let b = if !using_key { b.primary() } else { b.ghost() };
                                                                b.on_click(cx.listener(|this, _, window, cx| {
                                                                    if let Some(p) = this.config.active_profile_mut() {
                                                                        p.sftp_key_file = None;
                                                                        this.syncing_inputs = true;
                                                                        this.profile_extra1_input.update(cx, |i, cx| {
                                                                            i.set_value(String::new(), window, cx);
                                                                        });
                                                                        this.syncing_inputs = false;
                                                                        cx.emit(UploadEvent::ConfigChanged(this.config.clone()));
                                                                        cx.notify();
                                                                    }
                                                                }))
                                                            })
                                                            .child({
                                                                let b = Button::new("up-sftp-auth-key")
                                                                    .xsmall()
                                                                    .label("SSH Key File");
                                                                let b = if using_key { b.primary() } else { b.ghost() };
                                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                                    this.pick_sftp_key_file(cx);
                                                                }))
                                                            })
                                                            .when_some(key_status, |el, (ok, msg)| {
                                                                el.child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(if ok {
                                                                            rgb(0x86efac)
                                                                        } else {
                                                                            rgb(0xfcd34d)
                                                                        })
                                                                        .child(msg),
                                                                )
                                                            }),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .w(px(92.0))
                                                                .text_xs()
                                                                .text_color(theme_muted)
                                                                .child("Credentials:"),
                                                        )
                                                        .child(
                                                            div().flex_1().child(
                                                                Input::new(&self.profile_user_input)
                                                                    .small(),
                                                            ),
                                                        )
                                                        .child(
                                                            div().flex_1().child(
                                                                Input::new(&self.profile_pass_input)
                                                                    .small(),
                                                            ),
                                                        ),
                                                )
                                                .when(backend == UploadBackendType::Sftp, |el| {
                                                    el.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .w(px(92.0))
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .child("SSH Key File:"),
                                                            )
                                                            .child(
                                                                div().flex_1().child(
                                                                    Input::new(
                                                                        &self.profile_extra1_input,
                                                                    )
                                                                    .small(),
                                                                ),
                                                            )
                                                            .child(
                                                                Button::new("up-pick-ssh-key")
                                                                    .outline()
                                                                    .xsmall()
                                                                    .label("Browse…")
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.pick_sftp_key_file(
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            ),
                                                    )
                                                })
                                                .when(backend == UploadBackendType::Smb, |el| {
                                                    el.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .w(px(92.0))
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .child("Share & Domain:"),
                                                            )
                                                            .child(
                                                                div().flex_1().child(
                                                                    Input::new(
                                                                        &self.profile_extra1_input,
                                                                    )
                                                                    .small(),
                                                                ),
                                                            )
                                                            .child(
                                                                div().w(px(160.0)).child(
                                                                    Input::new(
                                                                        &self.profile_extra2_input,
                                                                    )
                                                                    .small(),
                                                                ),
                                                            ),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .w(px(92.0))
                                                                .text_xs()
                                                                .text_color(theme_muted)
                                                                .child("Remote Path:"),
                                                        )
                                                        .child(
                                                            div().flex_1().child(
                                                                Input::new(&self.profile_path_input)
                                                                    .small(),
                                                            ),
                                                        ),
                                                )
                                            },
                                        )
                                        .when(backend == UploadBackendType::S3, |el| {
                                            el.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .w(px(92.0))
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Bucket & Path:"),
                                                    )
                                                    .child(
                                                        div().flex_1().child(
                                                            Input::new(&self.profile_server_input)
                                                                .small(),
                                                        ),
                                                    )
                                                    .child(
                                                        div().flex_1().child(
                                                            Input::new(&self.profile_path_input)
                                                                .small(),
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .w(px(92.0))
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Access & Secret:"),
                                                    )
                                                    .child(
                                                        div().flex_1().child(
                                                            Input::new(&self.profile_user_input)
                                                                .small(),
                                                        ),
                                                    )
                                                    .child(
                                                        div().flex_1().child(
                                                            Input::new(&self.profile_pass_input)
                                                                .small(),
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .w(px(92.0))
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Endpoint/Region:"),
                                                    )
                                                    .child(
                                                        div().flex_1().child(
                                                            Input::new(&self.profile_extra1_input)
                                                                .small(),
                                                        ),
                                                    )
                                                    .child(
                                                        div().w(px(140.0)).child(
                                                            Input::new(&self.profile_extra2_input)
                                                                .small(),
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .w(px(92.0))
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("AWS Regions:"),
                                                    )
                                                    .children(AWS_S3_REGIONS.iter().map(|reg| {
                                                        let reg_s = (*reg).to_string();
                                                        let active = prof.s3_region.as_deref()
                                                            == Some(*reg);
                                                        let b = Button::new(SharedString::from(
                                                            format!("up-s3-reg-{reg}"),
                                                        ))
                                                        .xsmall()
                                                        .label(*reg);
                                                        let b = if active {
                                                            b.primary()
                                                        } else {
                                                            b.ghost()
                                                        };
                                                        b.on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(p) =
                                                                    this.config.active_profile_mut()
                                                                {
                                                                    p.s3_region =
                                                                        Some(reg_s.clone());
                                                                    this.pending_input_sync = true;
                                                                    cx.emit(
                                                                        UploadEvent::ConfigChanged(
                                                                            this.config.clone(),
                                                                        ),
                                                                    );
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                    })),
                                            )
                                        })
                                        .when_some(config_hint.clone(), |el, hint| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(design::banner::WARNING.fg)
                                                    .child(hint),
                                            )
                                        }),
                                )
                            })
                            .when(
                                active_profile.is_none() && !self.detected_remotes.is_empty(),
                                |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w(px(100.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Detected Remotes:"),
                                            )
                                            .children(self.detected_remotes.iter().map(|r| {
                                                let r_name = r.clone();
                                                let active = self.config.remote_name == r_name;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "rc-rem-{r_name}"
                                                )))
                                                .xsmall()
                                                .label(r_name.clone());
                                                let btn = if active {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.config.remote_name = r_name.clone();
                                                        this.syncing_inputs = true;
                                                        this.remote_input.update(cx, |inp, cx| {
                                                            inp.set_value(
                                                                r_name.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                        this.syncing_inputs = false;
                                                        cx.emit(UploadEvent::ConfigChanged(
                                                            this.config.clone(),
                                                        ));
                                                        cx.notify();
                                                    },
                                                ))
                                            })),
                                    )
                                },
                            )
                            .when(active_profile.is_none(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div()
                                                .w(px(100.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Remote & Path:"),
                                        )
                                        .child(
                                            div()
                                                .w(px(200.0))
                                                .child(Input::new(&self.remote_input).small()),
                                        )
                                        .child(div().text_sm().text_color(theme_muted).child(":"))
                                        .child(
                                            div()
                                                .flex_1()
                                                .child(Input::new(&self.path_input).small()),
                                        ),
                                )
                            })
                            // Bandwidth & flags
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w(px(100.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Bandwidth Cap:"),
                                            )
                                            .children(
                                                [
                                                    (None, "Unlimited"),
                                                    (Some("5M"), "5 MB/s"),
                                                    (Some("20M"), "20 MB/s"),
                                                    (Some("50M"), "50 MB/s"),
                                                ]
                                                .into_iter()
                                                .map(|(val, lbl)| {
                                                    let active = self
                                                        .config
                                                        .bandwidth_limit
                                                        .as_deref()
                                                        == val;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("rc-bw-{lbl}"),
                                                    ))
                                                    .xsmall()
                                                    .label(lbl);
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.config.bandwidth_limit =
                                                                val.map(str::to_string);
                                                            cx.emit(UploadEvent::ConfigChanged(
                                                                this.config.clone(),
                                                            ));
                                                            cx.notify();
                                                        },
                                                    ))
                                                }),
                                            ),
                                    )
                                    .child({
                                        let auto = self.config.auto_upload_converted;
                                        let btn = Button::new("rc-auto-up")
                                            .xsmall()
                                            .label(if auto {
                                                "Auto-Upload Converted: On"
                                            } else {
                                                "Auto-Upload Converted: Off"
                                            });
                                        let btn = if auto { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.auto_upload_converted =
                                                !this.config.auto_upload_converted;
                                            cx.emit(UploadEvent::ConfigChanged(
                                                this.config.clone(),
                                            ));
                                            cx.notify();
                                        }))
                                    })
                                    .child({
                                        let cs = self.config.verify_checksum;
                                        let btn = Button::new("rc-checksum")
                                            .xsmall()
                                            .label("Checksum Verify");
                                        let btn = if cs { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.verify_checksum =
                                                !this.config.verify_checksum;
                                            cx.emit(UploadEvent::ConfigChanged(
                                                this.config.clone(),
                                            ));
                                            cx.notify();
                                        }))
                                    })
                                    .child({
                                        let retries = self.config.retry_count.min(5);
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child(format!("Retries: {retries}")),
                                            )
                                            .child(
                                                Button::new("rc-retry-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(retries == 0)
                                                    .label("−")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.config.retry_count =
                                                            this.config.retry_count.saturating_sub(1);
                                                        cx.emit(UploadEvent::ConfigChanged(
                                                            this.config.clone(),
                                                        ));
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("rc-retry-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(retries >= 5)
                                                    .label("+")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.config.retry_count =
                                                            (this.config.retry_count + 1).min(5);
                                                        cx.emit(UploadEvent::ConfigChanged(
                                                            this.config.clone(),
                                                        ));
                                                        cx.notify();
                                                    })),
                                            )
                                    })
                                    .child({
                                        let sc = self.config.upload_sidecars;
                                        let btn = Button::new("rc-sidecars")
                                            .xsmall()
                                            .label("Upload Sidecars");
                                        let btn = if sc { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.upload_sidecars =
                                                !this.config.upload_sidecars;
                                            cx.emit(UploadEvent::ConfigChanged(
                                                this.config.clone(),
                                            ));
                                            cx.notify();
                                        }))
                                    }),
                            )
                            .when(self.config.upload_sidecars, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child("Sidecar types:"),
                                        )
                                        .children(UploadSidecarKind::ALL.iter().copied().map(
                                            |kind| {
                                                let enabled =
                                                    self.config.sidecar_filter.includes(kind);
                                                let b = Button::new(SharedString::from(format!(
                                                    "rc-sc-kind-{kind:?}"
                                                )))
                                                .xsmall()
                                                .label(kind.label());
                                                let b = if enabled {
                                                    b.primary()
                                                } else {
                                                    b.outline()
                                                };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.config.sidecar_filter.toggle(kind);
                                                    cx.emit(UploadEvent::ConfigChanged(
                                                        this.config.clone(),
                                                    ));
                                                    cx.notify();
                                                }))
                                            },
                                        )),
                                )
                            })
                            // Action buttons
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .pt_2()
                                    .border_t(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .child(
                                        Button::new("rc-upload-queue")
                                            .primary()
                                            .small()
                                            .disabled(!rclone_ok || self.config.destination_spec().is_none())
                                            .label("Upload Completed Queue Outputs")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(UploadEvent::RequestUploadCompletedQueue);
                                            })),
                                    )
                                    .child(
                                        Button::new("rc-test-conn")
                                            .outline()
                                            .small()
                                            .disabled(!rclone_ok || self.config.destination_spec().is_none())
                                            .label("Test Connection")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.test_connection(cx);
                                            })),
                                    )
                                    .when(
                                        self.jobs.iter().any(|j| j.status != UploadStatus::Uploading),
                                        |el| {
                                            el.child(
                                                Button::new("rc-clear-done")
                                                    .ghost()
                                                    .small()
                                                    .label("Clear Completed")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.clear_completed_jobs(cx);
                                                    })),
                                            )
                                        },
                                    )
                                    .child(
                                        Button::new("rc-import-fz")
                                            .outline()
                                            .small()
                                            .label("Import FileZilla XML…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.import_filezilla_xml(cx);
                                            })),
                                    )
                                    .when(!self.pending_paths.is_empty(), |el| {
                                        let pending_count = self.pending_paths.len();
                                        el.child(
                                            Button::new("rc-clear-pending")
                                                .ghost()
                                                .small()
                                                .label(format!("Clear Pending ({pending_count})"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    for local_path in this.pending_paths.drain(..) {
                                                        cx.emit(UploadEvent::PathStatus {
                                                            local_path,
                                                            status: FollowUpStatus::Idle,
                                                        });
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("rc-upload-pick")
                                            .outline()
                                            .small()
                                            .disabled(!rclone_ok || self.config.destination_spec().is_none())
                                            .label("Upload Files from Disk…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_and_upload_files(cx);
                                            })),
                                    ),
                            ),
                    )
                    // Transfer jobs list
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme_muted)
                                    .child(format!("UPLOAD TRANSFERS ({})", self.jobs.len())),
                            )
                            .when(self.jobs.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p_4()
                                        .rounded(design::radius::LG)
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("No uploads started yet. Configure a remote above and upload files or enable Auto-Upload Converted."),
                                )
                            })
                            .children(self.jobs.iter().map(|job| {
                                let id = job.id;
                                let fname = job
                                    .local_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("File")
                                    .to_string();
                                let (bg, fg) = match job.status {
                                    UploadStatus::Uploading => (rgba(0x2563eb44), rgb(0x93c5fd)),
                                    UploadStatus::Done => (rgba(0x16a34a44), rgb(0x86efac)),
                                    UploadStatus::Failed => (rgba(0xdc262644), rgb(0xfca5a5)),
                                    UploadStatus::Cancelled => (rgba(0xca8a0444), rgb(0xfde047)),
                                };
                                let mut meta = vec![job.stage.clone()];
                                if let Some(sp) = &job.speed {
                                    meta.push(sp.clone());
                                }
                                if let Some(et) = &job.eta {
                                    meta.push(et.clone());
                                }
                                let caption = job
                                    .error
                                    .clone()
                                    .unwrap_or_else(|| meta.join("  ·  "));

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
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .truncate()
                                                            .child(fname),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("→"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0x93c5fd))
                                                            .truncate()
                                                            .child(job.destination.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .when(job.status == UploadStatus::Uploading, |el| {
                                                        el.child(
                                                            Button::new(SharedString::from(
                                                                format!("rc-can-{id}"),
                                                            ))
                                                            .danger()
                                                            .xsmall()
                                                            .label("Cancel")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if let Some(j) = this
                                                                        .jobs
                                                                        .iter_mut()
                                                                        .find(|j| j.id == id)
                                                                    {
                                                                        j.cancel_flag.store(
                                                                            true,
                                                                            Ordering::Relaxed,
                                                                        );
                                                                        j.stage = "Cancelling…".into();
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                    })
                                                    .when(
                                                        matches!(
                                                            job.status,
                                                            UploadStatus::Failed
                                                                | UploadStatus::Cancelled
                                                        ),
                                                        |el| {
                                                            let retry_path = job.local_path.clone();
                                                            el.child(
                                                                Button::new(SharedString::from(
                                                                    format!("rc-retry-{id}"),
                                                                ))
                                                                .outline()
                                                                .xsmall()
                                                                .label("Retry")
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.jobs.retain(|j| {
                                                                            j.id != id
                                                                        });
                                                                        this.enqueue_upload(
                                                                            retry_path.clone(),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                        },
                                                    )
                                                    .when(job.status != UploadStatus::Uploading, |el| {
                                                        el.child(
                                                            Button::new(SharedString::from(
                                                                format!("rc-rm-{id}"),
                                                            ))
                                                            .ghost()
                                                            .xsmall()
                                                            .label("×")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.jobs
                                                                        .retain(|j| j.id != id);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded(px(999.0))
                                                            .bg(bg)
                                                            .text_xs()
                                                            .text_color(fg)
                                                            .child(job.status.label()),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .child(
                                                div().flex_1().child(
                                                    Progress::new(SharedString::from(format!(
                                                        "rc-prog-{id}"
                                                    )))
                                                    .value(
                                                        (job.progress * 100.0).clamp(0.0, 100.0)
                                                            as f32,
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(if job.error.is_some() {
                                                        Hsla::from(rgb(0xfca5a5))
                                                    } else {
                                                        theme_muted
                                                    })
                                                    .truncate()
                                                    .child(caption),
                                            ),
                                    )
                            })),
                    ),
            )
            .when_some(self.filezilla_review_sites.clone(), |el, sites| {
                el.child(self.render_filezilla_import_modal(&sites, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::upload_progress_text;

    #[::core::prelude::v1::test]
    fn upload_progress_text_shows_percent_and_speed() {
        assert_eq!(upload_progress_text(0.0, None), "Uploading 0%");
        assert_eq!(
            upload_progress_text(0.456, Some("12.3 MiB/s")),
            "Uploading 46% · 12.3 MiB/s"
        );
        assert_eq!(upload_progress_text(1.5, Some("  ")), "Uploading 100%");
    }
}

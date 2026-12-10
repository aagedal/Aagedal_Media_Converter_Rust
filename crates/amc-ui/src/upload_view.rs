use crate::design;
use amc_core::{RcloneConfig, UploadSidecarKind, parse_filezilla_sitemanager_xml};
use amc_media::{
    CancelFlag, MediaBinaries, UploadError, import_filezilla_server_to_rclone, list_rclone_remotes,
    run_rclone_upload_with_sidecars,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use uuid::Uuid;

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
}

pub struct UploadView {
    binaries: MediaBinaries,
    config: RcloneConfig,
    detected_remotes: Vec<String>,
    remote_input: Entity<InputState>,
    path_input: Entity<InputState>,
    syncing_inputs: bool,
    pending_input_sync: bool,
    jobs: Vec<UploadJob>,
    pending_paths: Vec<PathBuf>,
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

        let mut view = Self {
            binaries,
            config,
            detected_remotes: Vec::new(),
            remote_input,
            path_input,
            syncing_inputs: false,
            pending_input_sync: false,
            jobs: Vec::new(),
            pending_paths: Vec::new(),
            notice: None,
            _subscriptions: vec![r_sub, p_sub],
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
        if self.config.remote_name != config.remote_name
            || self.config.remote_path != config.remote_path
        {
            self.pending_input_sync = true;
        }
        self.config = config;
        self.refresh_remotes(cx);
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
            cx.notify();
            return;
        }
        if self.config.destination_spec().is_none() {
            self.notice = Some("Configure an rclone remote name before uploading.".into());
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
        let Some(dest) = self.config.destination_spec() else {
            self.notice = Some("Configure an rclone remote name first.".into());
            cx.notify();
            return;
        };
        self.notice = Some(format!("Testing connection to {dest}…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let out = std::process::Command::new(&rclone)
                        .args(["lsd", "--max-depth", "1", &dest])
                        .stdin(std::process::Stdio::null())
                        .output();
                    match out {
                        Ok(o) if o.status.success() => Ok(format!("Connection to {dest} succeeded.")),
                        Ok(o) => {
                            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            Err(if err.is_empty() {
                                format!("rclone lsd exited with {}", o.status)
                            } else {
                                err
                            })
                        }
                        Err(e) => Err(format!("Failed to run rclone: {e}")),
                    }
                })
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
                                job.progress = p.fraction;
                                job.speed = p.speed;
                                job.eta = p.eta;
                                job.stage = p.stage;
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
                }
                view.pump_upload_queue(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn import_filezilla_xml(&mut self, cx: &mut Context<Self>) {
        let Some(rclone) = self.binaries.rclone.clone() else {
            self.notice = Some("rclone binary not found — install rclone first.".into());
            cx.notify();
            return;
        };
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
                    let servers = parse_filezilla_sitemanager_xml(&raw);
                    if servers.is_empty() {
                        return Err("No FTP/SFTP <Server> entries found in XML.".to_string());
                    }
                    let mut imported = Vec::new();
                    for srv in &servers {
                        if let Ok(name) = import_filezilla_server_to_rclone(&rclone, srv) {
                            imported.push((name, srv.remote_dir.clone()));
                        }
                    }
                    if imported.is_empty() {
                        return Err("rclone failed to create remotes from FileZilla XML.".into());
                    }
                    Ok(imported)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match outcome {
                    Ok(imported) => {
                        let count = imported.len();
                        if let Some((first_name, first_dir)) = imported.first() {
                            view.config.remote_name = first_name.clone();
                            if let Some(dir) = first_dir {
                                view.config.remote_path = dir.clone();
                            }
                            view.pending_input_sync = true;
                            cx.emit(UploadEvent::ConfigChanged(view.config.clone()));
                        }
                        view.refresh_remotes(cx);
                        view.notice = Some(format!(
                            "Imported {count} FileZilla server(s) into rclone."
                        ));
                    }
                    Err(err) => {
                        view.notice = Some(err);
                    }
                }
                view.pump_upload_queue(cx);
                cx.notify();
            });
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
}

impl Render for UploadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_input_sync {
            self.pending_input_sync = false;
            self.syncing_inputs = true;
            let remote = self.config.remote_name.clone();
            let path = self.config.remote_path.clone();
            self.remote_input
                .update(cx, |i, cx| i.set_value(remote, window, cx));
            self.path_input
                .update(cx, |i, cx| i.set_value(path, window, cx));
            self.syncing_inputs = false;
        }
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;

        let rclone_ok = self.binaries.rclone.is_some();
        let dest_preview = self
            .config
            .destination_spec()
            .unwrap_or_else(|| "Not configured".to_string());

        div()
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
                            .when(!self.detected_remotes.is_empty(), |el| {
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
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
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
                            })
                            .child(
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
                                            .disabled(!rclone_ok)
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
                                                    this.pending_paths.clear();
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
    }
}

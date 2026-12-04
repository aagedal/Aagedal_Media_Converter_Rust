use amc_core::{
    ExportPreset, MergeClip, MergeMode, MergePlan, MergeResolution, MergeTransition,
    PresetOptions, TrimPlan, format_duration,
};
use amc_media::{CancelFlag, MediaBinaries, MergeError, probe_file, run_merge};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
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

#[derive(Debug, Clone)]
pub enum MergeEvent {
    RequestSyncFromQueue,
    Completed(PathBuf),
    EnqueueOutput(PathBuf),
    Close,
}

const MERGE_PRESETS: &[ExportPreset] = &[
    ExportPreset::H264,
    ExportPreset::H265,
    ExportPreset::ProRes,
    ExportPreset::DnxHr,
    ExportPreset::Av1,
];

const MERGE_FPS_OPTIONS: &[u32] = &[24, 25, 30, 50, 60];

const SEGMENT_COLORS: &[u32] = &[
    0x3b82f6aa, 0x8b5cf6aa, 0x10b981aa, 0xf59e0baa, 0xec4899aa, 0x06b6d4aa,
];

pub struct MergeView {
    binaries: MediaBinaries,
    output_dir: PathBuf,
    preset_options: PresetOptions,

    clips: Vec<MergeClip>,
    mode: MergeMode,
    resolution: MergeResolution,
    transition: MergeTransition,
    fps: u32,
    preset: ExportPreset,
    output_stem_input: Entity<InputState>,

    is_merging: bool,
    progress: f64,
    speed_label: Option<String>,
    eta_label: Option<String>,
    cancel_flag: Option<CancelFlag>,
    last_output: Option<PathBuf>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for MergeView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<MergeEvent> for MergeView {}

impl MergeView {
    pub fn new(
        binaries: MediaBinaries,
        output_dir: PathBuf,
        preset_options: PresetOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let output_stem_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("merged_timeline");
            st.set_value("merged_timeline", window, cx);
            st
        });
        let stem_sub = cx.subscribe_in(&output_stem_input, window, |_, _, ev, _, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                cx.notify();
            }
        });

        Self {
            binaries,
            output_dir,
            preset_options,
            clips: Vec::new(),
            mode: MergeMode::Reencode,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 30,
            preset: ExportPreset::H264,
            output_stem_input,
            is_merging: false,
            progress: 0.0,
            speed_label: None,
            eta_label: None,
            cancel_flag: None,
            last_output: None,
            notice: None,
            _subscriptions: vec![stem_sub],
        }
    }

    pub fn sync_config(
        &mut self,
        binaries: MediaBinaries,
        output_dir: PathBuf,
        preset_options: PresetOptions,
        cx: &mut Context<Self>,
    ) {
        self.binaries = binaries;
        self.output_dir = output_dir;
        self.preset_options = preset_options;
        cx.notify();
    }

    pub fn set_clips(&mut self, clips: Vec<MergeClip>, cx: &mut Context<Self>) {
        self.clips = clips;
        self.notice = None;
        cx.notify();
    }

    pub fn has_clips(&self) -> bool {
        !self.clips.is_empty()
    }

    fn move_clip(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        let new_idx = idx as isize + delta;
        if new_idx < 0 || new_idx as usize >= self.clips.len() {
            return;
        }
        self.clips.swap(idx, new_idx as usize);
        cx.notify();
    }

    fn remove_clip(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.clips.len() {
            self.clips.remove(idx);
            cx.notify();
        }
    }

    fn add_clips_from_disk(&mut self, cx: &mut Context<Self>) {
        let ffprobe = self.binaries.ffprobe.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Clips to Merge Timeline")
                        .pick_files()
                })
                .await;

            let Some(paths) = picked else { return };
            let probed: Vec<MergeClip> = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|path| {
                            let meta = ffprobe
                                .as_deref()
                                .and_then(|p| probe_file(p, &path).ok());
                            let dims = meta
                                .as_ref()
                                .and_then(|m| m.primary_video())
                                .and_then(|v| v.oriented_dimensions());
                            MergeClip {
                                id: Uuid::new_v4(),
                                path,
                                trim: TrimPlan::default(),
                                source_duration: meta.as_ref().and_then(|m| m.duration),
                                has_video: meta.as_ref().map(|m| m.has_video()).unwrap_or(true),
                                has_audio: meta.as_ref().map(|m| m.has_audio()).unwrap_or(true),
                                dimensions: dims,
                            }
                        })
                        .collect()
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.clips.extend(probed);
                cx.notify();
            });
        })
        .detach();
    }

    fn resolved_output_path(&self, cx: &App) -> PathBuf {
        let raw_stem = self.output_stem_input.read(cx).value().trim().to_string();
        let stem = if raw_stem.is_empty() {
            "merged_timeline".to_string()
        } else {
            raw_stem.replace(['/', '\\'], "_")
        };

        let ext = match self.mode {
            MergeMode::StreamCopy => self
                .clips
                .first()
                .and_then(|c| c.path.extension())
                .and_then(|e| e.to_str())
                .unwrap_or("mp4")
                .to_string(),
            MergeMode::Reencode => self.preset.output_extension(&self.preset_options, None),
        };

        self.output_dir.join(format!("{stem}.{ext}"))
    }

    fn total_duration(&self) -> f64 {
        let plan = MergePlan {
            clips: self.clips.clone(),
            mode: self.mode,
            resolution: self.resolution,
            transition: self.transition,
            fps: self.fps,
            output_path: PathBuf::new(),
            preset: self.preset,
        };
        plan.total_duration()
    }

    fn start_merge(&mut self, cx: &mut Context<Self>) {
        if self.is_merging {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found. Configure it in Settings → Binaries.".into());
            cx.notify();
            return;
        };
        if self.clips.len() < 2 {
            self.notice = Some("Add at least 2 clips to merge.".into());
            cx.notify();
            return;
        }

        let output_path = self.resolved_output_path(cx);
        let plan = MergePlan {
            clips: self.clips.clone(),
            mode: self.mode,
            resolution: self.resolution,
            transition: self.transition,
            fps: self.fps,
            output_path: output_path.clone(),
            preset: self.preset,
        };
        let options = self.preset_options.clone();
        let cancel = Arc::new(AtomicBool::new(false));

        self.is_merging = true;
        self.progress = 0.0;
        self.speed_label = None;
        self.eta_label = None;
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        self.last_output = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();

            let worker = cx.background_executor().spawn(async move {
                run_merge(&ffmpeg, &plan, &options, worker_cancel, |prog| {
                    let _ = tx.send(prog);
                })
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
                        let ok = poll_this.update(cx, |view, cx| {
                            view.progress = p.fraction;
                            view.speed_label = p.speed_label();
                            view.eta_label = p.eta_label();
                            cx.notify();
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
                view.is_merging = false;
                view.cancel_flag = None;
                match result {
                    Ok(()) => {
                        view.progress = 1.0;
                        view.eta_label = None;
                        view.last_output = Some(output_path.clone());
                        view.notice = None;
                        cx.emit(MergeEvent::Completed(output_path));
                    }
                    Err(MergeError::Conversion(amc_media::ConversionError::Cancelled)) => {
                        view.notice = Some("Merge cancelled.".into());
                    }
                    Err(err) => {
                        view.notice = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_merge(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }
}

impl Render for MergeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let theme_border = cx.theme().border;

        let total_dur = self.total_duration();
        let raw_sum: f64 = self
            .clips
            .iter()
            .map(|c| c.effective_duration())
            .sum::<f64>()
            .max(0.01);
        let output_preview = self.resolved_output_path(cx).display().to_string();
        let can_merge = self.clips.len() >= 2 && !self.is_merging;
        let clip_count = self.clips.len();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x111216))
            .text_color(theme_fg)
            // Top bar
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .bg(rgb(0x181a20))
                    .border_b_1()
                    .border_color(theme_border)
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
                                    .child("Merge & Stitching Timeline"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(format!(
                                        "{clip_count} clip(s)  ·  Total stitched duration: {}",
                                        format_duration(total_dur)
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("merge-load-queue")
                                    .outline()
                                    .small()
                                    .disabled(self.is_merging)
                                    .label("Sync from Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(MergeEvent::RequestSyncFromQueue);
                                    })),
                            )
                            .child(
                                Button::new("merge-add-disk")
                                    .outline()
                                    .small()
                                    .disabled(self.is_merging)
                                    .label("+ Add Clips…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_clips_from_disk(cx);
                                    })),
                            )
                            .when(!self.clips.is_empty() && !self.is_merging, |el| {
                                el.child(
                                    Button::new("merge-clear")
                                        .ghost()
                                        .small()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clips.clear();
                                            this.last_output = None;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("merge-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(MergeEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Notice banner
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(rgba(0xca8a0428))
                        .border_b_1()
                        .border_color(rgba(0xca8a0455))
                        .text_xs()
                        .text_color(rgb(0xfde047))
                        .child(msg),
                )
            })
            // Completed banner
            .when_some(self.last_output.clone(), |el, out_path| {
                let path_for_btn = out_path.clone();
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(rgba(0x16a34a28))
                        .border_b_1()
                        .border_color(rgba(0x16a34a55))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x86efac))
                                .truncate()
                                .child(format!("Merged successfully → {}", out_path.display())),
                        )
                        .child(
                            Button::new("merge-enqueue-result")
                                .outline()
                                .xsmall()
                                .label("Add to Queue")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(MergeEvent::EnqueueOutput(path_for_btn.clone()));
                                })),
                        ),
                )
            })
            // Scrollable workspace
            .child(
                div()
                    .id("merge-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // ── VISUAL TIMELINE BAR ──────────────────────────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(px(12.0))
                            .bg(rgb(0x1a1c23))
                            .border_1()
                            .border_color(rgba(0xffffff16))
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
                                            .text_color(theme_muted)
                                            .child("STITCHING TIMELINE PREVIEW"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x93c5fd))
                                            .child(format!(
                                                "{}  ·  {}",
                                                self.mode.label(),
                                                if self.mode == MergeMode::Reencode {
                                                    self.transition.label()
                                                } else {
                                                    "Lossless Cut"
                                                }
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(44.0))
                                    .rounded(px(8.0))
                                    .bg(rgb(0x111216))
                                    .border_1()
                                    .border_color(rgba(0xffffff14))
                                    .overflow_hidden()
                                    .p_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .when(self.clips.is_empty(), |el| {
                                        el.justify_center().child(
                                            div()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Add at least 2 clips (or click \"Sync from Queue\") to build a timeline"),
                                        )
                                    })
                                    .children(self.clips.iter().enumerate().map(|(idx, clip)| {
                                        let frac = (clip.effective_duration() / raw_sum)
                                            .clamp(0.05, 1.0)
                                            as f32;
                                        let color =
                                            SEGMENT_COLORS[idx % SEGMENT_COLORS.len()];
                                        div()
                                            .h_full()
                                            .flex_1()
                                            .min_w_0()
                                            .w(relative(frac))
                                            .px_2()
                                            .rounded(px(5.0))
                                            .bg(rgba(color))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(0xffffff))
                                                    .truncate()
                                                    .child(format!(
                                                        "#{} {}",
                                                        idx + 1,
                                                        clip.file_name()
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgba(0xffffffcc))
                                                    .ml_1()
                                                    .child(format_duration(
                                                        clip.effective_duration(),
                                                    )),
                                            )
                                    })),
                            ),
                    )
                    // ── MERGE SETTINGS PANEL ─────────────────────────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(px(12.0))
                            .bg(rgb(0x1a1c23))
                            .border_1()
                            .border_color(rgba(0xffffff16))
                            .flex()
                            .flex_col()
                            .gap_3()
                            // Mode
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Stitch Mode:"),
                                    )
                                    .children(MergeMode::ALL.iter().copied().map(|m| {
                                        let active = self.mode == m;
                                        let btn = Button::new(SharedString::from(format!(
                                            "mmode-{m:?}"
                                        )))
                                        .xsmall()
                                        .label(m.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.mode = m;
                                            cx.notify();
                                        }))
                                    })),
                            )
                            // Re-encode options
                            .when(self.mode == MergeMode::Reencode, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Codec Preset:"),
                                        )
                                        .children(MERGE_PRESETS.iter().copied().map(|p| {
                                            let active = self.preset == p;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mpreset-{p:?}"
                                            )))
                                            .xsmall()
                                            .label(p.display_name());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.preset = p;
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
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Resolution:"),
                                        )
                                        .children(MergeResolution::ALL.iter().copied().map(|r| {
                                            let active = self.resolution == r;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mres-{r:?}"
                                            )))
                                            .xsmall()
                                            .label(r.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.resolution = r;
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
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Transition:"),
                                        )
                                        .children(MergeTransition::ALL.iter().copied().map(|t| {
                                            let active = self.transition == t;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mtrans-{t:?}"
                                            )))
                                            .xsmall()
                                            .label(t.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.transition = t;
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
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Frame Rate:"),
                                        )
                                        .children(MERGE_FPS_OPTIONS.iter().copied().map(|f| {
                                            let active = self.fps == f;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mfps-{f}"
                                            )))
                                            .xsmall()
                                            .label(format!("{f} fps"));
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.fps = f;
                                                cx.notify();
                                            }))
                                        })),
                                )
                            })
                            // Output name & Export button
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .pt_2()
                                    .border_t_1()
                                    .border_color(rgba(0xffffff12))
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Output Name:"),
                                    )
                                    .child(
                                        div()
                                            .w(px(260.0))
                                            .child(Input::new(&self.output_stem_input).small()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .truncate()
                                            .child(format!("→ {output_preview}")),
                                    )
                                    .child(if self.is_merging {
                                        Button::new("merge-cancel-btn")
                                            .danger()
                                            .small()
                                            .label("Stop Merge")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_merge(cx);
                                            }))
                                    } else {
                                        Button::new("merge-start-btn")
                                            .primary()
                                            .small()
                                            .disabled(!can_merge)
                                            .label("Merge & Export")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_merge(cx);
                                            }))
                                    }),
                            )
                            // Progress bar while merging
                            .when(self.is_merging, |el| {
                                let mut meta = Vec::new();
                                if let Some(s) = &self.speed_label {
                                    meta.push(s.clone());
                                }
                                if let Some(e) = &self.eta_label {
                                    meta.push(e.clone());
                                }
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div().flex_1().child(
                                                Progress::new("merge-progress").value(
                                                    (self.progress * 100.0).clamp(0.0, 100.0) as f32,
                                                ),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(format!(
                                                    "{:.0}%{}",
                                                    self.progress * 100.0,
                                                    if meta.is_empty() {
                                                        String::new()
                                                    } else {
                                                        format!("  ·  {}", meta.join(" · "))
                                                    }
                                                )),
                                        ),
                                )
                            }),
                    )
                    // ── CLIP ORDER LIST ──────────────────────────────────────────────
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
                                    .child("CLIP SEQUENCE (REORDER TOP TO BOTTOM)"),
                            )
                            .children(self.clips.iter().enumerate().map(|(idx, clip)| {
                                let is_first = idx == 0;
                                let is_last = idx + 1 == clip_count;
                                let dims_label = clip
                                    .dimensions
                                    .map(|(w, h)| format!("{w}×{h}"))
                                    .unwrap_or_else(|| "Audio / Unknown".to_string());
                                let trim_label =
                                    if clip.trim.start.is_some() || clip.trim.end.is_some() {
                                        Some(format!(
                                            "Trim {}–{}",
                                            format_duration(clip.trim.start.unwrap_or(0.0)),
                                            clip.trim
                                                .end
                                                .or(clip.source_duration)
                                                .map(format_duration)
                                                .unwrap_or_else(|| "End".into())
                                        ))
                                    } else {
                                        None
                                    };
                                let color = SEGMENT_COLORS[idx % SEGMENT_COLORS.len()];

                                div()
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(8.0))
                                    .bg(rgb(0x1a1c23))
                                    .border_1()
                                    .border_color(rgba(0xffffff14))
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
                                            .gap_3()
                                            .child(
                                                div()
                                                    .w(px(26.0))
                                                    .h(px(26.0))
                                                    .rounded(px(6.0))
                                                    .bg(rgba(color))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(0xffffff))
                                                    .child(format!("{}", idx + 1)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .truncate()
                                                            .child(clip.file_name()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child(format!(
                                                                "{}  ·  {}{}",
                                                                format_duration(
                                                                    clip.effective_duration()
                                                                ),
                                                                dims_label,
                                                                if !clip.has_audio {
                                                                    "  ·  No Audio (silence filled)"
                                                                } else {
                                                                    ""
                                                                }
                                                            )),
                                                    ),
                                            )
                                            .when_some(trim_label, |el, lbl| {
                                                el.child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded(px(999.0))
                                                        .bg(rgba(0x8b5cf633))
                                                        .text_xs()
                                                        .text_color(rgb(0xd8b4fe))
                                                        .child(lbl),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "mup-{idx}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .disabled(is_first || self.is_merging)
                                                .label("↑")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.move_clip(idx, -1, cx);
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "mdn-{idx}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .disabled(is_last || self.is_merging)
                                                .label("↓")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.move_clip(idx, 1, cx);
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "mrm-{idx}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .disabled(self.is_merging)
                                                .label("×")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.remove_clip(idx, cx);
                                                })),
                                            ),
                                    )
                            })),
                    ),
            )
    }
}

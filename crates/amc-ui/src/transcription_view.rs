use amc_core::{
    QueueItemId, TranscriptFormat, TranscriptSegment, WhisperConfig, WhisperModel, format_duration,
    format_txt, format_vtt,
};
use amc_media::{
    CancelFlag, MediaBinaries, TranscriptionError, find_local_whisper_model, run_transcription,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct TranscribeItemOption {
    pub id: QueueItemId,
    pub label: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub enum TranscriptionEvent {
    AttachSubtitle {
        item_id: QueueItemId,
        srt_path: PathBuf,
    },
    ModelPathChanged(Option<PathBuf>),
    Close,
}

const LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Auto"),
    ("en", "English"),
    ("nb", "Norwegian"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("ja", "Japanese"),
];

pub struct TranscriptionView {
    binaries: MediaBinaries,
    output_dir: PathBuf,
    items: Vec<TranscribeItemOption>,
    selected_item_id: Option<QueueItemId>,
    custom_file_path: Option<PathBuf>,
    config: WhisperConfig,

    is_running: bool,
    progress: f64,
    stage: String,
    cancel_flag: Option<CancelFlag>,
    segments: Vec<TranscriptSegment>,
    last_srt_path: Option<PathBuf>,
    last_output_path: Option<PathBuf>,
    notice: Option<String>,
}

impl EventEmitter<TranscriptionEvent> for TranscriptionView {}

impl TranscriptionView {
    pub fn new(
        binaries: MediaBinaries,
        output_dir: PathBuf,
        model_path: Option<PathBuf>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            binaries,
            output_dir,
            items: Vec::new(),
            selected_item_id: None,
            custom_file_path: None,
            config: WhisperConfig {
                model_path,
                ..Default::default()
            },
            is_running: false,
            progress: 0.0,
            stage: String::new(),
            cancel_flag: None,
            segments: Vec::new(),
            last_srt_path: None,
            last_output_path: None,
            notice: None,
        }
    }

    pub fn sync_from_app(
        &mut self,
        binaries: MediaBinaries,
        output_dir: PathBuf,
        items: Vec<TranscribeItemOption>,
        focus_id: Option<QueueItemId>,
        cx: &mut Context<Self>,
    ) {
        self.binaries = binaries;
        self.output_dir = output_dir;
        self.items = items;
        if let Some(id) = focus_id
            && self.items.iter().any(|i| i.id == id)
        {
            self.selected_item_id = Some(id);
            self.custom_file_path = None;
        } else if self
            .selected_item_id
            .is_none_or(|id| !self.items.iter().any(|i| i.id == id))
        {
            self.selected_item_id = self.items.first().map(|i| i.id);
        }
        cx.notify();
    }

    fn active_file(&self) -> Option<PathBuf> {
        if let Some(p) = &self.custom_file_path {
            return Some(p.clone());
        }
        let id = self.selected_item_id?;
        self.items.iter().find(|i| i.id == id).map(|i| i.path.clone())
    }

    fn pick_custom_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_file() })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.custom_file_path = Some(path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_model_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Whisper GGML Model (.bin)")
                        .add_filter("Whisper GGML Model", &["bin"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.config.model_path = Some(path.clone());
                    cx.emit(TranscriptionEvent::ModelPathChanged(Some(path)));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_transcription(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(whisper) = self.binaries.whisper.clone() else {
            self.notice = Some(
                "Whisper CLI not found (install `whisper-cli` / `whisper.cpp` or OpenAI `whisper` on PATH)."
                    .into(),
            );
            cx.notify();
            return;
        };
        let Some(input) = self.active_file() else {
            self.notice = Some("Select a clip from the queue or choose a file to transcribe.".into());
            cx.notify();
            return;
        };

        let out_dir = self.output_dir.clone();
        let config = self.config.clone();
        let cancel = Arc::new(AtomicBool::new(false));

        self.is_running = true;
        self.progress = 0.0;
        self.stage = "Starting Whisper…".to_string();
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();

            let worker = cx.background_executor().spawn(async move {
                run_transcription(
                    &ffmpeg,
                    &whisper,
                    &input,
                    &out_dir,
                    &config,
                    worker_cancel,
                    |p| {
                        let _ = tx.send(p);
                    },
                )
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
                            view.stage = p.stage;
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
                view.is_running = false;
                view.cancel_flag = None;
                match result {
                    Ok(res) => {
                        view.progress = 1.0;
                        view.segments = res.segments;
                        view.last_srt_path = Some(res.srt_path);
                        view.last_output_path = Some(res.output_path);
                        view.notice = None;
                    }
                    Err(TranscriptionError::Cancelled) => {
                        view.notice = Some("Transcription cancelled.".into());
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

    fn cancel_transcription(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        self.stage = "Cancelling…".into();
        cx.notify();
    }
}

impl Render for TranscriptionView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let theme_border = cx.theme().border;

        let active_path = self.active_file();
        let active_name = active_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("No clip selected")
            .to_string();
        let whisper_label = self
            .binaries
            .whisper
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not detected (install whisper-cli / whisper.cpp)".to_string());
        let resolved_model = find_local_whisper_model(&self.config);
        let model_label = resolved_model
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| {
                format!(
                    "Not found locally ({})",
                    self.config.model.ggml_filename()
                )
            });

        let selected_id = self.selected_item_id;
        let can_attach = selected_id.is_some() && self.last_srt_path.is_some();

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
                                    .child("Whisper Local Speech-to-Text Transcription"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(format!(
                                        "Active clip: {active_name}  ·  Binary: {whisper_label}"
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("tr-pick-file")
                                    .outline()
                                    .small()
                                    .disabled(self.is_running)
                                    .label("Choose File…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_custom_file(cx);
                                    })),
                            )
                            .child(
                                Button::new("tr-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(TranscriptionEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Queue clip selector strip
            .when(!self.items.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(rgb(0x15171d))
                        .border_b_1()
                        .border_color(theme_border)
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme_muted)
                                .mr_2()
                                .child("Queue Clip:"),
                        )
                        .children(self.items.iter().map(|item| {
                            let id = item.id;
                            let active =
                                self.custom_file_path.is_none() && selected_id == Some(id);
                            let btn = Button::new(SharedString::from(format!("tr-clip-{id}")))
                                .xsmall()
                                .label(item.label.clone());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_item_id = Some(id);
                                this.custom_file_path = None;
                                cx.notify();
                            }))
                        })),
                )
            })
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
            // Main workspace
            .child(
                div()
                    .id("transcription-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Settings card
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
                            // Model pills
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Model:"),
                                    )
                                    .children(WhisperModel::ALL.iter().copied().map(|m| {
                                        let active = self.config.model == m;
                                        let btn = Button::new(SharedString::from(format!(
                                            "wm-{m:?}"
                                        )))
                                        .xsmall()
                                        .label(m.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.config.model = m;
                                            cx.notify();
                                        }))
                                    }))
                                    .child(
                                        Button::new("wm-pick-bin")
                                            .outline()
                                            .xsmall()
                                            .label("Pick .bin Model…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_model_file(cx);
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
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Model File:"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if resolved_model.is_some() {
                                                rgb(0x86efac)
                                            } else {
                                                rgb(0xfcd34d)
                                            })
                                            .truncate()
                                            .child(model_label),
                                    ),
                            )
                            // Language pills
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Language:"),
                                    )
                                    .children(LANGUAGES.iter().copied().map(|(code, lbl)| {
                                        let active = self.config.language == code;
                                        let btn = Button::new(SharedString::from(format!(
                                            "wl-{code}"
                                        )))
                                        .xsmall()
                                        .label(lbl);
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.config.language = code.to_string();
                                            cx.notify();
                                        }))
                                    }))
                                    .child({
                                        let tr = self.config.translate_to_english;
                                        let btn = Button::new("wl-translate")
                                            .xsmall()
                                            .label("Translate → EN");
                                        let btn = if tr { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.translate_to_english =
                                                !this.config.translate_to_english;
                                            cx.notify();
                                        }))
                                    }),
                            )
                            // Format & Run row
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .pt_2()
                                    .border_t_1()
                                    .border_color(rgba(0xffffff12))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w(px(90.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Output Format:"),
                                            )
                                            .children(TranscriptFormat::ALL.iter().copied().map(
                                                |fmt| {
                                                    let active = self.config.format == fmt;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("wf-{fmt:?}"),
                                                    ))
                                                    .xsmall()
                                                    .label(fmt.label());
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.config.format = fmt;
                                                            cx.notify();
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                    .child(if self.is_running {
                                        Button::new("tr-cancel")
                                            .danger()
                                            .small()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_transcription(cx);
                                            }))
                                    } else {
                                        Button::new("tr-start")
                                            .primary()
                                            .small()
                                            .disabled(active_path.is_none())
                                            .label("Transcribe Clip")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_transcription(cx);
                                            }))
                                    }),
                            )
                            .when(self.is_running, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div().flex_1().child(
                                                Progress::new("tr-progress")
                                                    .value((self.progress * 100.0) as f32),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(self.stage.clone()),
                                        ),
                                )
                            }),
                    )
                    // Results card
                    .when(!self.segments.is_empty() || self.last_output_path.is_some(), |el| {
                        let out_lbl = self
                            .last_output_path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        el.child(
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
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(format!(
                                                            "Transcript ({} segments)",
                                                            self.segments.len()
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0x86efac))
                                                        .truncate()
                                                        .child(format!("Saved → {out_lbl}")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    Button::new("tr-copy-txt")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Copy Text")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let text = format_txt(&this.segments);
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(text),
                                                            );
                                                            this.notice = Some(
                                                                "Copied transcript to clipboard."
                                                                    .into(),
                                                            );
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tr-copy-vtt")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Copy WebVTT")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let vtt = format_vtt(&this.segments);
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(vtt),
                                                            );
                                                            this.notice = Some(
                                                                "Copied WebVTT to clipboard.".into(),
                                                            );
                                                            cx.notify();
                                                        })),
                                                )
                                                .when(can_attach, |el| {
                                                    let id = selected_id.unwrap();
                                                    let srt =
                                                        self.last_srt_path.clone().unwrap();
                                                    el.child(
                                                        Button::new("tr-attach-sub")
                                                            .primary()
                                                            .xsmall()
                                                            .label("Attach Subtitles to Clip")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    cx.emit(
                                                                        TranscriptionEvent::AttachSubtitle {
                                                                            item_id: id,
                                                                            srt_path: srt.clone(),
                                                                        },
                                                                    );
                                                                    this.notice = Some(
                                                                        "Attached SRT subtitles to queue clip."
                                                                            .into(),
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(self.segments.iter().take(60).map(|seg| {
                                            div()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded(px(6.0))
                                                .bg(rgb(0x14161b))
                                                .flex()
                                                .items_start()
                                                .gap_3()
                                                .child(
                                                    div()
                                                        .w(px(120.0))
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .text_color(rgb(0x93c5fd))
                                                        .child(format!(
                                                            "{} → {}",
                                                            format_duration(seg.start_secs),
                                                            format_duration(seg.end_secs)
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .text_xs()
                                                        .text_color(theme_fg)
                                                        .child(seg.text.clone()),
                                                )
                                        })),
                                ),
                        )
                    }),
            )
    }
}

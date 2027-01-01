//! The per-language word aligner catalog under "wav2vec2 Alignment" (Swift
//! `WhisperPipelineSettingsSection` aligner rows).

use super::*;
use amc_core::word_aligners::{WORD_ALIGNER_MODELS, WordAlignerModel};
use amc_media::{
    delete_word_aligner, download_word_aligner, install_word_aligner_from_folder,
    installed_word_aligners,
};
use std::collections::{HashMap, HashSet};

/// Aligner downloads in flight, keyed by model id.
#[derive(Default)]
pub(super) struct WordAlignerState {
    installed: HashSet<&'static str>,
    downloads: HashMap<&'static str, (f64, CancelFlag)>,
    message: Option<String>,
}

impl SettingsView {
    pub(super) fn refresh_word_aligners(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async move {
                    installed_word_aligners()
                        .into_iter()
                        .map(|m| m.id)
                        .collect::<HashSet<_>>()
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.word_aligners.installed = installed;
                cx.notify();
            });
        })
        .detach();
    }

    fn start_word_aligner_download(
        &mut self,
        model: &'static WordAlignerModel,
        cx: &mut Context<Self>,
    ) {
        if self.word_aligners.downloads.contains_key(model.id) {
            return;
        }
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        self.word_aligners.message = None;
        self.word_aligners
            .downloads
            .insert(model.id, (0.0, cancel.clone()));
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel::<f64>();
        let bg = cx.background_executor().spawn(async move {
            download_word_aligner(model, cancel, move |fraction| {
                let _ = tx.send(fraction);
            })
        });
        cx.spawn(async move |this, cx| {
            let poll_this = this.clone();
            let poll = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let latest = rx.try_iter().last();
                    let alive = poll_this
                        .update(cx, |view, cx| {
                            let entry = view.word_aligners.downloads.get_mut(model.id);
                            if let (Some(entry), Some(fraction)) = (entry, latest) {
                                entry.0 = fraction;
                                cx.notify();
                            }
                            view.word_aligners.downloads.contains_key(model.id)
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            });
            let result = bg.await;
            drop(poll);
            let _ = this.update(cx, |view, cx| {
                view.word_aligners.downloads.remove(model.id);
                view.word_aligners.message = match result {
                    Ok(()) => None,
                    Err(amc_media::ToolDownloadError::Cancelled) => {
                        Some("Download cancelled.".into())
                    }
                    Err(err) => Some(err.to_string()),
                };
                view.refresh_word_aligners(cx);
            });
        })
        .detach();
    }

    fn remove_word_aligner(&mut self, model: &'static WordAlignerModel, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { delete_word_aligner(model) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.word_aligners.message = result
                    .err()
                    .map(|err| format!("Couldn't delete {}: {err}", model.display_name));
                view.refresh_word_aligners(cx);
            });
        })
        .detach();
    }

    /// Swift "Install from File…": takes a folder with an aligner's HuggingFace files.
    fn install_word_aligner_from_picked_folder(&mut self, cx: &mut Context<Self>) {
        self.word_aligners.message = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let folder = rfd::FileDialog::new()
                        .set_title("Select a Word Aligner Folder")
                        .pick_folder()?;
                    Some(install_word_aligner_from_folder(&folder))
                })
                .await;
            let Some(result) = result else { return };
            let _ = this.update(cx, |view, cx| {
                view.word_aligners.message = Some(match result {
                    Ok(model) => format!("Installed {}.", model.display_name),
                    Err(err) => err,
                });
                view.refresh_word_aligners(cx);
            });
        })
        .detach();
    }

    fn render_word_aligner_row(
        &self,
        model: &'static WordAlignerModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let id = model.id;
        let status: AnyElement =
            if let Some((fraction, cancel)) = self.word_aligners.downloads.get(id) {
                let cancel = cancel.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(80.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(cx.theme().border)
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(cx.theme().primary)
                                    .w(px(80.0 * fraction.clamp(0.0, 1.0) as f32)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{:.0}%", fraction * 100.0)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("si-wa-cancel-{id}")))
                            .ghost()
                            .xsmall()
                            .label("Cancel")
                            .on_click(move |_, _, _| cancel.store(true, Ordering::Relaxed)),
                    )
                    .into_any_element()
            } else if self.word_aligners.installed.contains(id) {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(muted).child("Ready"))
                    .child(
                        Button::new(SharedString::from(format!("si-wa-del-{id}")))
                            .ghost()
                            .xsmall()
                            .label("Delete")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_word_aligner(model, cx);
                            })),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format_bytes(model.weights_bytes)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("si-wa-dl-{id}")))
                            .outline()
                            .xsmall()
                            .label("Download")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_word_aligner_download(model, cx);
                            })),
                    )
                    .into_any_element()
            };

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
                    .child(div().text_xs().child(model.display_name))
                    .child(
                        div()
                            .id(SharedString::from(format!("si-wa-src-{id}")))
                            .text_xs()
                            .text_color(cx.theme().primary)
                            .cursor_pointer()
                            .child(model.license)
                            .on_click(move |_, _, cx| cx.open_url(&model.source_url())),
                    ),
            )
            .child(status)
            .into_any_element()
    }

    /// The aligner catalog, shown while word-level alignment is on.
    pub(super) fn render_word_aligners(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(
                "Re-times each word with a wav2vec2 aligner for the transcript's language, so \
                 subtitles start and end with the speech. Languages without an installed aligner \
                 keep Whisper's timing.",
            ))
            .when(self.settings.wav2vec2_enabled, |el| {
                el.children(
                    WORD_ALIGNER_MODELS
                        .iter()
                        .map(|model| self.render_word_aligner_row(model, cx)),
                )
                .child(
                    div().flex().items_center().gap_2().child(
                        Button::new("si-wa-install")
                            .outline()
                            .xsmall()
                            .label("Install from Folder…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.install_word_aligner_from_picked_folder(cx);
                            })),
                    ),
                )
            })
            .when_some(self.word_aligners.message.clone(), |el, message| {
                el.child(div().text_xs().text_color(muted).child(message))
            })
            .into_any_element()
    }
}

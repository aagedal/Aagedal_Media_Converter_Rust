use super::*;

impl SettingsView {
    pub(super) fn refresh_whisper_models(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn start_whisper_model_download(&mut self, model: WhisperModel, cx: &mut Context<Self>) {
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

    pub(super) fn render_transcription_tab(&self, cx: &mut Context<Self>) -> AnyElement {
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
                .child(self.render_word_aligners(cx))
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

    pub(super) fn render_ocr_tab(&self, cx: &mut Context<Self>) -> AnyElement {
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

}

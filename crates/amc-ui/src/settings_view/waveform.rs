use super::*;

/// Puts every waveform appearance and size setting back to its default, custom hex
/// colours and the custom size included (Audio Waveform and Presets › Waveform Video).
pub(super) fn reset_waveform_options(opts: &mut amc_core::PresetOptions) {
    let d = amc_core::PresetOptions::default();
    opts.waveform_style = d.waveform_style;
    opts.waveform_color = d.waveform_color;
    opts.waveform_gradient_color = d.waveform_gradient_color;
    opts.waveform_custom_fg_hex = None;
    opts.waveform_custom_fg_gradient_hex = None;
    opts.waveform_custom_bg_hex = None;
    opts.waveform_custom_bg_gradient_hex = None;
    opts.waveform_resolution = d.waveform_resolution;
    opts.waveform_custom_size = d.waveform_custom_size;
    opts.waveform_aspect_ratio = d.waveform_aspect_ratio;
    opts.waveform_short_edge = d.waveform_short_edge;
    opts.waveform_transparent = d.waveform_transparent;
    opts.waveform_opacity = d.waveform_opacity;
    opts.waveform_fps = d.waveform_fps;
    opts.waveform_bands = d.waveform_bands;
    opts.waveform_frequency_distribution = d.waveform_frequency_distribution;
    opts.waveform_normalize = d.waveform_normalize;
}

impl SettingsView {
    /// "Reset Waveform Defaults" / "Reset Defaults": resets the waveform settings and
    /// clears the hex colour fields.
    pub(super) fn reset_waveform_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        reset_waveform_options(&mut self.settings.preset_options);
        self.syncing_inputs = true;
        for input in [
            &self.wf_fg_hex_input,
            &self.wf_bg_hex_input,
            &self.wf_grad_hex_input,
            &self.wf_fg_grad_hex_input,
        ] {
            input.update(cx, |i, cx| i.set_value(String::new(), window, cx));
        }
        self.syncing_inputs = false;
        self.render_waveform_preview_frame();
        self.commit(cx);
    }

    pub(super) fn start_waveform_preview_loop(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn render_waveform_preview_frame(&mut self) {
        let opts = &self.settings.preset_options;
        let (src_w, src_h) = opts.waveform_dimensions();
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
            frequency_distribution: opts.waveform_frequency_distribution,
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

    pub(super) fn render_audio_waveform_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;
        let (wf_w, wf_h) = opts.waveform_dimensions();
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
                    vec![self.waveform_hex_colors_editor("aw-wf", cx)],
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
                            let b = if !opts.waveform_custom_size && opts.waveform_resolution == r {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_resolution = r;
                                this.settings.preset_options.waveform_custom_size = false;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .chain(std::iter::once({
                            let b = Button::new("aw-wfr-custom")
                                .xsmall()
                                .label("Aspect Ratio × Short Edge…");
                            let b = if opts.waveform_custom_size { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.waveform_custom_size = true;
                                this.render_waveform_preview_frame();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }))
                        .collect(),
                    cx,
                ))
                .when(opts.waveform_custom_size, |el| {
                    let (cw, ch) = opts.waveform_dimensions();
                    el.child(self.pill_row(
                        "Aspect Ratio",
                        amc_core::WaveformAspectRatio::ALL
                            .iter()
                            .copied()
                            .map(|a| {
                                let b = Button::new(SharedString::from(format!("aw-wfar-{a:?}")))
                                    .xsmall()
                                    .label(a.label());
                                let b = if opts.waveform_aspect_ratio == a { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_aspect_ratio = a;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ))
                    .child(self.pill_row(
                        "Short Edge",
                        amc_core::WAVEFORM_SHORT_EDGES
                            .iter()
                            .copied()
                            .map(|edge| {
                                let label = if edge == 2160 {
                                    "2160p (4K)".to_string()
                                } else {
                                    format!("{edge}p")
                                };
                                let b = Button::new(SharedString::from(format!("aw-wfse-{edge}")))
                                    .xsmall()
                                    .label(label);
                                let b = if opts.waveform_short_edge == edge { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_short_edge = edge;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain(std::iter::once(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("= {cw}×{ch}"))
                                    .into_any_element(),
                            ))
                            .collect(),
                        cx,
                    ))
                })
                .child(self.pill_row(
                    "Frame Rate",
                    [15u32, 24, 25, 30, 50, 60]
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
                    [16usize, 24, 32, 48, 64]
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
                    "Distribution",
                    amc_core::FrequencyDistribution::ALL
                        .into_iter()
                        .map(|dist| {
                            let b = Button::new(SharedString::from(format!("aw-wfdist-{dist:?}")))
                                .xsmall()
                                .label(dist.label())
                                .tooltip(
                                    "How frequency ranges are mapped to bands. Mel Scale matches \
                                     human hearing perception.",
                                );
                            let b = if opts.waveform_frequency_distribution == dist {
                                b.primary()
                            } else {
                                b.outline()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.waveform_frequency_distribution = dist;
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
                                    this.reset_waveform_defaults(window, cx);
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

    /// FG / FG gradient / BG / BG gradient hex fields with Apply and Clear, shared by the
    /// Audio Waveform tab and the Waveform Video preset details.
    pub(super) fn waveform_hex_colors_editor(
        &self,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(label))
                .child(div().w(px(92.0)).child(Input::new(input).xsmall()))
        };
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .child(field("FG", &self.wf_fg_hex_input))
            .child(field("FG Grad", &self.wf_fg_grad_hex_input))
            .child(field("BG", &self.wf_bg_hex_input))
            .child(field("BG Grad", &self.wf_grad_hex_input))
            .child(
                Button::new(SharedString::from(format!("{id_prefix}-hex-apply")))
                    .outline()
                    .xsmall()
                    .label("Apply Hex")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let parse_opt = |input: &Entity<InputState>, cx: &App| {
                            let raw = input.read(cx).value().trim().to_string();
                            (!raw.is_empty() && amc_core::parse_hex_rgb(&raw).is_some()).then_some(raw)
                        };
                        let fg = parse_opt(&this.wf_fg_hex_input, cx);
                        let fg_grad = parse_opt(&this.wf_fg_grad_hex_input, cx);
                        let bg = parse_opt(&this.wf_bg_hex_input, cx);
                        let bg_grad = parse_opt(&this.wf_grad_hex_input, cx);
                        let opts = &mut this.settings.preset_options;
                        opts.waveform_custom_fg_hex = fg;
                        opts.waveform_custom_fg_gradient_hex = fg_grad;
                        opts.waveform_custom_bg_hex = bg;
                        opts.waveform_custom_bg_gradient_hex = bg_grad;
                        this.render_waveform_preview_frame();
                        this.commit(cx);
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("{id_prefix}-hex-clear")))
                    .ghost()
                    .xsmall()
                    .label("Clear")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let opts = &mut this.settings.preset_options;
                        opts.waveform_custom_fg_hex = None;
                        opts.waveform_custom_fg_gradient_hex = None;
                        opts.waveform_custom_bg_hex = None;
                        opts.waveform_custom_bg_gradient_hex = None;
                        for input in [
                            &this.wf_fg_hex_input,
                            &this.wf_fg_grad_hex_input,
                            &this.wf_bg_hex_input,
                            &this.wf_grad_hex_input,
                        ] {
                            input.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                        }
                        this.render_waveform_preview_frame();
                        this.commit(cx);
                    })),
            )
            .into_any_element()
    }
}

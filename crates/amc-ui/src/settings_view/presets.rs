use super::*;

impl SettingsView {
    /// SwiftUI-faithful 2-column Master/Detail Presets tab (`SCR-20261210-qxsg`)
    /// with Quiet.md surface tones, `0.5px` hairlines, and directional plane shadow.
    pub(super) fn render_presets_master_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let opts = &self.settings.preset_options;
        let selected = self.selected_preset;
        let default_preset = self.settings.default_preset;

        let builtin_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| p.custom_slot_index().is_none())
            .collect();
        let custom_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| p.custom_slot_index().is_some())
            .collect();

        // Helper for macOS-style sliding toggle row
        type SettingsToggleFn = Box<dyn Fn(&mut SettingsView, &mut Context<SettingsView>)>;
        let toggle_row = |id: &'static str,
                          title: &'static str,
                          subtitle: &'static str,
                          enabled: bool,
                          on_toggle: SettingsToggleFn,
                          cx: &mut Context<Self>| {
            div()
                .w_full()
                .py(px(6.0))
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
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(title),
                        )
                        .child(div().text_xs().text_color(muted).child(subtitle)),
                )
                .child(
                    div()
                        .id(id)
                        .w(px(40.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .px(px(2.0))
                        .rounded(design::radius::PILL)
                        .bg(if enabled {
                            rgb(0x2563eb)
                        } else {
                            design::surface::PILL_NEUTRAL
                        })
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .when(enabled, |el| el.justify_end())
                        .when(!enabled, |el| el.justify_start())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_toggle(this, cx);
                        }))
                        .child(
                            div()
                                .w(px(17.0))
                                .h(px(17.0))
                                .rounded(design::radius::PILL)
                                .bg(rgb(0xffffff)),
                        ),
                )
        };

        let mut detail_rows: Vec<AnyElement> = Vec::new();

        match selected {
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 | ExportPreset::Av2 | ExportPreset::Vp9 => {
                self.append_web_codec_preset_rows(selected, &mut detail_rows, cx);
            }
            ExportPreset::ProRes
            | ExportPreset::DnxHr
            | ExportPreset::CineForm
            | ExportPreset::TvHevc
            | ExportPreset::TvAvcIntra
            | ExportPreset::XdcamHd422
            | ExportPreset::Proxy => {
                self.append_editing_broadcast_preset_rows(selected, &mut detail_rows, cx);
            }
            _ => {
                self.append_specialized_preset_rows(selected, &mut detail_rows, cx);
            }
        }

        // Per-preset metadata preservation override (Swift `PresetSettingsView` parity).
        let meta_override = opts
            .preserve_metadata_overrides
            .get(selected.settings_key())
            .copied();
        let global_meta_lbl = if opts.preserve_metadata {
            "Default (Preserve)"
        } else {
            "Default (Strip)"
        };
        detail_rows.push(
            Self::preset_form_row(
                fg,
                "Original Metadata",
                [
                    (None, global_meta_lbl),
                    (Some(true), "Preserve"),
                    (Some(false), "Strip"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (val, lbl))| {
                    let active = meta_override == val;
                    let b = Button::new(SharedString::from(format!(
                        "pmd-meta-{}-{i}",
                        selected.settings_key()
                    )))
                    .xsmall()
                    .label(lbl);
                    let b = if active { b.primary() } else { b.outline() };
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        let key = selected.settings_key().to_string();
                        match val {
                            Some(v) => {
                                this.settings
                                    .preset_options
                                    .preserve_metadata_overrides
                                    .insert(key, v);
                            }
                            None => {
                                this.settings
                                    .preset_options
                                    .preserve_metadata_overrides
                                    .remove(&key);
                            }
                        }
                        this.commit(cx);
                    }))
                    .into_any_element()
                })
                .collect(),
            )
            .into_any_element(),
        );

        if selected.custom_slot_index().is_some() {
            detail_rows.push(self.render_custom_slots_tab(cx));
        }

        let suffix = selected.file_suffix(opts);
        let ext = selected.output_extension(opts, None);
        let badge_text = if suffix.is_empty() {
            format!(".{ext}")
        } else {
            format!("{suffix}  .{ext}")
        };
        let is_default = selected == default_preset;
        let loud_enabled = opts.loudness.is_enabled();
        let loud_target = opts.loudness.target;
        let loud_two_pass = opts.loudness.two_pass;
        let keep_subs = self.settings.keep_subtitles;

        div()
            .size_full()
            .flex()
            // Left Master Column: Built-in Presets List (matching SCR-20261210-qxsg)
            .child(
                div()
                    .id("presets-master-list")
                    .w(px(240.0))
                    .flex_shrink_0()
                    .h_full()
                    .p_2p5()
                    .bg(design::surface::PANEL)
                    .border_r(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::plane_right())
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("Built-in Presets"),
                    )
                    .children(builtin_presets.into_iter().map(|preset| {
                        let active = preset == selected;
                        let is_def = preset == default_preset;
                        let name = preset.resolved_display_name(opts);
                        let p_ext = format!(".{}", preset.output_extension(opts, None));
                        div()
                            .id(SharedString::from(format!("pm-row-{preset:?}")))
                            .w_full()
                            .px_2p5()
                            .py_1p5()
                            .rounded(design::radius::MD)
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
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_preset = preset;
                                cx.notify();
                            }))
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
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                Hsla::from(rgb(0xffffff))
                                            } else {
                                                fg
                                            })
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if active {
                                                Hsla::from(rgb(0xdbeafe))
                                            } else {
                                                muted
                                            })
                                            .child(p_ext),
                                    ),
                            )
                            .when(is_def, |el| {
                                el.child(
                                    div()
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .flex_shrink_0()
                                        .rounded(design::radius::PILL)
                                        .bg(rgb(0x22c55e))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(AmcIcon::Check, 10.0, rgb(0xffffff))),
                                )
                            })
                    }))
                    .child(div().my_1().child(design::divider_h()))
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("Custom Presets"),
                    )
                    .children(custom_presets.into_iter().map(|preset| {
                        let active = preset == selected;
                        let is_def = preset == default_preset;
                        let name = preset.resolved_display_name(opts);
                        let p_ext = format!(".{}", preset.output_extension(opts, None));
                        let slot_idx = preset.custom_slot_index().unwrap_or(0);
                        div()
                            .id(SharedString::from(format!("pm-crow-{preset:?}")))
                            .w_full()
                            .px_2p5()
                            .py_1p5()
                            .rounded(design::radius::MD)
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
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.selected_preset = preset;
                                this.load_slot_into_inputs(slot_idx, window, cx);
                                cx.notify();
                            }))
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
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                Hsla::from(rgb(0xffffff))
                                            } else {
                                                fg
                                            })
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if active {
                                                Hsla::from(rgb(0xdbeafe))
                                            } else {
                                                muted
                                            })
                                            .child(p_ext),
                                    ),
                            )
                            .when(is_def, |el| {
                                el.child(
                                    div()
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .flex_shrink_0()
                                        .rounded(design::radius::PILL)
                                        .bg(rgb(0x22c55e))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(AmcIcon::Check, 10.0, rgb(0xffffff))),
                                )
                            })
                    })),
            )
            // Right Detail Column: Selected Preset Configuration (matching SCR-20261210-qxsg)
            .child(
                div()
                    .id("presets-detail-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_6()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Detail Header: Title + Set as Default + Suffix/Ext Pill + Description
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child(selected.resolved_display_name(opts)),
                                    )
                                    .child(if is_default {
                                        div()
                                            .px_2p5()
                                            .py(px(3.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::chip::GREEN.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::chip::GREEN.border)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(design::chip::GREEN.fg)
                                            .child("✓ Default Preset")
                                            .into_any_element()
                                    } else {
                                        Button::new("pmd-set-default")
                                            .ghost()
                                            .xsmall()
                                            .label("Set as Default")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.default_preset = selected;
                                                this.commit(cx);
                                            }))
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::SM)
                                            .bg(design::chip::BLUE.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::chip::BLUE.border)
                                            .font_family(mono.clone())
                                            .text_xs()
                                            .text_color(design::chip::BLUE.fg)
                                            .child(badge_text),
                                    ),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(selected.description()),
                            ),
                    )
                    .child(design::divider_h())
                    // Preset-Specific Controls
                    .child(div().w_full().flex().flex_col().gap_2().children(detail_rows))
                    .child(design::divider_h())
                    // Shared Toggles: Preset Visibility + Keep Subtitles + Loudness Normalization
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(toggle_row(
                                "pmd-show-in-picker",
                                "Show in Preset Picker",
                                "Display this preset in the main toolbar preset dropdown menu",
                                self.settings.is_preset_visible(selected),
                                Box::new(move |this, cx| {
                                    this.settings.toggle_preset_visibility(selected);
                                    this.commit(cx);
                                }),
                                cx,
                            ))
                            .child(toggle_row(
                                "pmd-keep-subs",
                                "Keep Subtitles",
                                "Copy subtitle streams from the source file into the output",
                                keep_subs,
                                Box::new(|this, cx| {
                                    this.settings.keep_subtitles = !this.settings.keep_subtitles;
                                    this.commit(cx);
                                }),
                                cx,
                            ))
                            .child(toggle_row(
                                "pmd-loudness-toggle",
                                "Loudness Normalization",
                                "Measure each audio track, then normalize it to the target (two-pass loudnorm). Applies to all re-encoding presets.",
                                loud_enabled,
                                Box::new(|this, cx| {
                                    if this.settings.preset_options.loudness.is_enabled() {
                                        this.settings.preset_options.loudness.target =
                                            LoudnessTarget::Off;
                                    } else {
                                        let two_pass =
                                            this.settings.preset_options.loudness.two_pass;
                                        let mut cfg =
                                            LoudnessConfig::for_target(LoudnessTarget::EbuR128);
                                        cfg.two_pass = two_pass;
                                        this.settings.preset_options.loudness = cfg;
                                    }
                                    this.commit(cx);
                                }),
                                cx,
                            ))
                            .when(loud_enabled, |el| {
                                el.child(
                                    div()
                                        .mt_1()
                                        .p_3()
                                        .rounded(design::radius::MD)
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(Self::preset_form_row(
                                            fg,
                                            "Target Standard",
                                            LoudnessTarget::ALL
                                                .iter()
                                                .copied()
                                                .filter(|t| *t != LoudnessTarget::Off)
                                                .map(|t| {
                                                    let b = Button::new(SharedString::from(
                                                        format!("pmd-lt-{t:?}"),
                                                    ))
                                                    .xsmall()
                                                    .label(t.label());
                                                    let b = if loud_target == t {
                                                        b.primary()
                                                    } else {
                                                        b.outline()
                                                    };
                                                    b.on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            let two_pass = this
                                                                .settings
                                                                .preset_options
                                                                .loudness
                                                                .two_pass;
                                                            let mut cfg =
                                                                if t == LoudnessTarget::Custom {
                                                                    let mut c = this
                                                                        .settings
                                                                        .preset_options
                                                                        .loudness
                                                                        .clone();
                                                                    c.target =
                                                                        LoudnessTarget::Custom;
                                                                    c
                                                                } else {
                                                                    LoudnessConfig::for_target(t)
                                                                };
                                                            cfg.two_pass = two_pass;
                                                            this.settings.preset_options.loudness =
                                                                cfg;
                                                            this.sync_inputs_from_settings(
                                                                window, cx,
                                                            );
                                                            this.commit(cx);
                                                        },
                                                    ))
                                                    .into_any_element()
                                                })
                                                .collect(),
                                        ))
                                        .child(Self::preset_form_row(
                                            fg,
                                            "Pass Mode",
                                            vec![
                                                {
                                                    let b = Button::new("pmd-l2p-on")
                                                        .xsmall()
                                                        .label("2-Pass Linear");
                                                    let b = if loud_two_pass {
                                                        b.primary()
                                                    } else {
                                                        b.outline()
                                                    };
                                                    b.on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings
                                                            .preset_options
                                                            .loudness
                                                            .two_pass = true;
                                                        this.commit(cx);
                                                    }))
                                                    .into_any_element()
                                                },
                                                {
                                                    let b = Button::new("pmd-l2p-off")
                                                        .xsmall()
                                                        .label("Single-Pass");
                                                    let b = if !loud_two_pass {
                                                        b.primary()
                                                    } else {
                                                        b.outline()
                                                    };
                                                    b.on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings
                                                            .preset_options
                                                            .loudness
                                                            .two_pass = false;
                                                        this.commit(cx);
                                                    }))
                                                    .into_any_element()
                                                },
                                            ],
                                        ))
                                        .when(loud_target == LoudnessTarget::Custom, |el| {
                                            el.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_3()
                                                    .pt_1()
                                                    .child(
                                                        div()
                                                            .w(px(110.0))
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child("Integrated LUFS"),
                                                            )
                                                            .child(
                                                                Input::new(&self.loud_lufs_input)
                                                                    .xsmall(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(110.0))
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child("LRA (LU)"),
                                                            )
                                                            .child(
                                                                Input::new(&self.loud_lra_input)
                                                                    .xsmall(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(110.0))
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child("True Peak dBTP"),
                                                            )
                                                            .child(
                                                                Input::new(&self.loud_tp_input)
                                                                    .xsmall(),
                                                            ),
                                                    ),
                                            )
                                        }),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_custom_slots_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let slot_presets = [
            ExportPreset::Custom1,
            ExportPreset::Custom2,
            ExportPreset::Custom3,
            ExportPreset::Custom4,
            ExportPreset::Custom5,
            ExportPreset::Custom6,
            ExportPreset::Custom7,
            ExportPreset::Custom8,
            ExportPreset::Custom9,
            ExportPreset::Custom10,
        ];

        self.section_box(
            "Custom FFmpeg Preset Slots (1–10)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .children(slot_presets.iter().enumerate().map(|(idx, p)| {
                            let label = p.resolved_display_name(&self.settings.preset_options);
                            let btn = Button::new(SharedString::from(format!("slot-tab-{idx}")))
                                .xsmall()
                                .label(label);
                            let btn = if self.active_slot == idx {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(move |this, _, window, cx| {
                                this.load_slot_into_inputs(idx, window, cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Display Name"))
                                .child(Input::new(&self.custom_name_input).small()),
                        )
                        .child(
                            div()
                                .w(px(140.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("File Suffix"))
                                .child(Input::new(&self.custom_suffix_input).small()),
                        )
                        .child(
                            div()
                                .w(px(100.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Extension"))
                                .child(Input::new(&self.custom_ext_input).small()),
                        ),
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
                                .child("FFmpeg Output Arguments (inserted after `-i <input>`)"),
                        )
                        .child(Input::new(&self.custom_args_input).small()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child({
                            let active = self
                                .settings
                                .preset_options
                                .custom_slots
                                .get(self.active_slot)
                                .map(|s| s.active)
                                .unwrap_or(true);
                            let b = Button::new("cs-slot-active").xsmall().label(if active {
                                "Slot Enabled: Yes"
                            } else {
                                "Slot Enabled: Hidden"
                            });
                            let b = if active { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_slots();
                                let idx = this.active_slot;
                                if let Some(slot) = this.settings.preset_options.custom_slots.get_mut(idx) {
                                    slot.active = !slot.active;
                                }
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let apply_crop = self
                                .settings
                                .preset_options
                                .custom_slots
                                .get(self.active_slot)
                                .map(|s| s.apply_crop)
                                .unwrap_or(true);
                            let b = Button::new("cs-slot-crop").xsmall().label(if apply_crop {
                                "Apply Crop Filter: On"
                            } else {
                                "Apply Crop Filter: Off"
                            });
                            let b = if apply_crop { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_slots();
                                let idx = this.active_slot;
                                if let Some(slot) = this.settings.preset_options.custom_slots.get_mut(idx) {
                                    slot.apply_crop = !slot.apply_crop;
                                }
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let apply_audio = self
                                .settings
                                .preset_options
                                .custom_slots
                                .get(self.active_slot)
                                .map(|s| s.apply_audio_routing)
                                .unwrap_or(true);
                            let b = Button::new("cs-slot-audio").xsmall().label(if apply_audio {
                                "Apply Audio Routing: On"
                            } else {
                                "Apply Audio Routing: Off"
                            });
                            let b = if apply_audio { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_slots();
                                let idx = this.active_slot;
                                if let Some(slot) = this.settings.preset_options.custom_slots.get_mut(idx) {
                                    slot.apply_audio_routing = !slot.apply_audio_routing;
                                }
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Changes save automatically to settings.toml and appear under the Custom preset category."),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("export-custom-slot")
                                        .outline()
                                        .xsmall()
                                        .label("Export Slot…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ensure_slots();
                                            let idx = this.active_slot;
                                            let Some(slot) = this.settings.preset_options.custom_slots.get(idx).cloned() else {
                                                return;
                                            };
                                            let default_name = format!(
                                                "{}.amcslot.json",
                                                slot.name.trim().replace(' ', "_").to_ascii_lowercase()
                                            );
                                            cx.spawn(async move |this, cx| {
                                                let picked = cx
                                                    .background_executor()
                                                    .spawn(async move {
                                                        rfd::FileDialog::new()
                                                            .set_title("Export Custom Preset Slot")
                                                            .set_file_name(&default_name)
                                                            .add_filter("AMC Custom Slot", &["json"])
                                                            .save_file()
                                                    })
                                                    .await;
                                                if let Some(dest) = picked
                                                    && let Ok(json) = serde_json::to_string_pretty(&slot)
                                                {
                                                    let dest_bg = dest.clone();
                                                    let res = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            std::fs::write(&dest_bg, json)
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |v, cx| {
                                                        v.settings_notice = Some(match res {
                                                            Ok(()) => format!("Exported custom slot to {}", dest.display()),
                                                            Err(e) => format!("Export failed: {e}"),
                                                        });
                                                        cx.notify();
                                                    });
                                                }
                                            })
                                            .detach();
                                        })),
                                )
                                .child(
                                    Button::new("import-custom-slot")
                                        .outline()
                                        .xsmall()
                                        .label("Import Slot…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let idx = this.active_slot;
                                            cx.spawn_in(window, async move |this, cx| {
                                                let picked = cx
                                                    .background_executor()
                                                    .spawn(async move {
                                                        let src = rfd::FileDialog::new()
                                                            .set_title("Import Custom Preset Slot")
                                                            .add_filter("AMC Custom Slot", &["json"])
                                                            .pick_file()?;
                                                        let parsed = std::fs::read_to_string(&src)
                                                            .ok()
                                                            .and_then(|s| {
                                                                serde_json::from_str::<CustomPresetSlot>(&s).ok()
                                                            });
                                                        Some((src, parsed))
                                                    })
                                                    .await;
                                                if let Some((src, parsed)) = picked {
                                                    let _ = this.update_in(cx, |v, window, cx| {
                                                        match parsed {
                                                            Some(slot) => {
                                                                v.ensure_slots();
                                                                v.settings.preset_options.custom_slots[idx] = slot;
                                                                v.commit(cx);
                                                                v.load_slot_into_inputs(idx, window, cx);
                                                                v.settings_notice = Some(format!(
                                                                    "Imported custom slot {} from {}",
                                                                    idx + 1,
                                                                    src.display()
                                                                ));
                                                            }
                                                            None => {
                                                                v.settings_notice = Some(
                                                                    "Invalid custom slot JSON file.".into(),
                                                                );
                                                            }
                                                        }
                                                        cx.notify();
                                                    });
                                                }
                                            })
                                            .detach();
                                        })),
                                )
                                .child(
                                    Button::new("reset-custom-slot")
                                        .ghost()
                                        .xsmall()
                                        .label("Reset Slot to Default")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let idx = this.active_slot;
                                            let defaults = CustomPresetSlot::defaults();
                                            if let Some(def) = defaults.get(idx).cloned() {
                                                this.ensure_slots();
                                                this.settings.preset_options.custom_slots[idx] = def;
                                                this.commit(cx);
                                                this.load_slot_into_inputs(idx, window, cx);
                                            }
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
            cx,
        )
    }


    fn preset_form_row(fg: Hsla, label: &'static str, controls: Vec<AnyElement>) -> Div {
        div()
            .w_full()
            .py(px(4.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .w(px(164.0))
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .flex_wrap()
                    .gap_1()
                    .children(controls),
            )
    }

    /// "Encoder" row for the shared hardware encoder used by ProRes (VideoToolbox on macOS)
    /// and Proxy. H.264, H.265 and AV1 each pick their own encoder.
    fn shared_encoder_row(&self, id_prefix: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let current = self.settings.preset_options.hardware_accel;
        Self::preset_form_row(
            fg,
            "Encoder",
            HardwareAccel::all()
                .iter()
                .copied()
                .map(|hw| {
                    let b = Button::new(SharedString::from(format!("{id_prefix}-{hw:?}")))
                        .xsmall()
                        .label(hw.label());
                    let b = if current == hw { b.primary() } else { b.outline() };
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.preset_options.hardware_accel = hw;
                        this.commit(cx);
                    }))
                    .into_any_element()
                })
                .collect(),
        )
        .into_any_element()
    }

    fn append_web_codec_preset_rows(
        &self,
        selected: ExportPreset,
        detail_rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;
        match selected {
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 => {
                // Each of these codecs keeps its own settings (Swift parity).
                let codec = opts.web_codec(selected);
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Encoder",
                        HardwareAccel::all()
                            .iter()
                            .copied()
                            // AV1 has no VideoToolbox encoder; it would silently fall back to software.
                            .filter(|hw| {
                                selected != ExportPreset::Av1 || *hw != HardwareAccel::VideoToolbox
                            })
                            .map(|hw| {
                                let b = Button::new(SharedString::from(format!("pmd-hw-{hw:?}")))
                                    .xsmall()
                                    .label(hw.label());
                                let b = if codec.hardware_accel == hw {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        c.hardware_accel = hw;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Quality (CRF)",
                        CodecQualityLevel::ALL
                            .iter()
                            .copied()
                            .map(|q| {
                                let b = Button::new(SharedString::from(format!("pmd-q-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if codec.quality == q {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        c.quality = q;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Encoding Speed",
                        EncodingSpeed::ALL
                            .iter()
                            .copied()
                            .map(|sp| {
                                let b = Button::new(SharedString::from(format!("pmd-sp-{sp:?}")))
                                    .xsmall()
                                    .label(sp.label());
                                let b = if codec.speed == sp {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        c.speed = sp;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Container",
                        CodecContainer::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-c-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if codec.container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(codec) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        codec.container = c;
                                        // Opus is MKV-only; auto-reset to AAC when switching away from MKV (Swift parity)
                                        if c != CodecContainer::Mkv
                                            && codec.audio_format == CodecAudioFormat::Opus
                                        {
                                            codec.audio_format = CodecAudioFormat::Aac;
                                        }
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution Limit",
                        CodecResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-r-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if codec.resolution_limit == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        c.resolution_limit = r;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Codec",
                        CodecAudioFormat::ALL
                            .iter()
                            .copied()
                            .filter(|a| {
                                *a != CodecAudioFormat::Opus
                                    || codec.container == CodecContainer::Mkv
                            })
                            .map(|a| {
                                let b = Button::new(SharedString::from(format!("pmd-a-{a:?}")))
                                    .xsmall()
                                    .label(a.label());
                                let b = if codec.audio_format == a {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        c.audio_format = a;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Bitrate",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|br| {
                                let b = Button::new(SharedString::from(format!("pmd-br-{br:?}")))
                                    .xsmall()
                                    .label(br.label());
                                let b = if codec.audio_bitrate == br {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) =
                                        this.settings.preset_options.web_codec_mut(selected)
                                    {
                                        c.audio_bitrate = br;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if selected == ExportPreset::Av1 {
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "SVT-AV1 Tune",
                            Av1Tune::ALL
                                .iter()
                                .copied()
                                .map(|t| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1t-{t:?}")))
                                        .xsmall()
                                        .label(t.label());
                                    let b = if opts.av1_tune == t {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_tune = t;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Film Grain Synthesis",
                            [0u8, 4, 8, 16, 24, 32]
                                .into_iter()
                                .map(|g| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1g-{g}")))
                                        .xsmall()
                                        .label(if g == 0 { "Off".into() } else { format!("{g}") });
                                    let b = if opts.av1_film_grain == g {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_film_grain = g;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Film Grain Denoise",
                            [(false, "Off"), (true, "On (Denoise Before Synthesis)")]
                                .into_iter()
                                .map(|(fgd, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1fgd-{fgd}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.av1_film_grain_denoise == fgd {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_film_grain_denoise = fgd;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Sharpness",
                            [-3i8, -1, 0, 1, 2, 4]
                                .into_iter()
                                .map(|sh| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1sh-{sh}")))
                                        .xsmall()
                                        .label(if sh == 0 {
                                            "0 (Default)".into()
                                        } else {
                                            format!("{sh:+}")
                                        });
                                    let b = if opts.av1_sharpness == sh {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_sharpness = sh;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Variance Boost",
                            [(0u8, "Off"), (1, "Low (1)"), (2, "Med (2)"), (3, "High (3)"), (4, "Max (4)")]
                                .into_iter()
                                .map(|(vb, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1vb-{vb}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.av1_variance_boost == vb {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_variance_boost = vb;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                    if opts.av1_variance_boost > 0 {
                        detail_rows.push(
                            Self::preset_form_row(fg, 
                                "Variance Boost Curve",
                                [0u8, 1, 2, 3, 4]
                                    .into_iter()
                                    .map(|vc| {
                                        let b = Button::new(SharedString::from(format!(
                                            "pmd-av1vc-{vc}"
                                        )))
                                        .xsmall()
                                        .label(format!("Curve {vc}"));
                                        let b = if opts.av1_variance_boost_curve == vc {
                                            b.primary()
                                        } else {
                                            b.outline()
                                        };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.preset_options.av1_variance_boost_curve = vc;
                                            this.commit(cx);
                                        }))
                                        .into_any_element()
                                    })
                                    .collect(),
                            )
                            .into_any_element(),
                        );
                    }
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Fast Decode",
                            [(false, "Off"), (true, "On (Lower Decode CPU)")]
                                .into_iter()
                                .map(|(fd, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-av1fd-{fd}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.av1_fast_decode == fd {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av1_fast_decode = fd;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
            }
            ExportPreset::Av2 => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Container",
                        Av2Container::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-av2c-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.av2.container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Bit Depth",
                        Av2BitDepth::ALL
                            .iter()
                            .copied()
                            .map(|d| {
                                let b = Button::new(SharedString::from(format!("pmd-av2d-{d:?}")))
                                    .xsmall()
                                    .label(d.label());
                                let b = if opts.av2.bit_depth == d {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.bit_depth = d;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Rate Control",
                        Av2RateControl::ALL
                            .iter()
                            .copied()
                            .map(|rc| {
                                let b = Button::new(SharedString::from(format!("pmd-av2rc-{rc:?}")))
                                    .xsmall()
                                    .label(rc.label());
                                let b = if opts.av2.rate_control == rc {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.rate_control = rc;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Codec",
                        Av2AudioCodec::ALL
                            .iter()
                            .copied()
                            .map(|ac| {
                                let b = Button::new(SharedString::from(format!("pmd-av2a-{ac:?}")))
                                    .xsmall()
                                    .label(ac.label());
                                let b = if opts.av2.audio_codec == ac {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.audio_codec = ac;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                // Extended AV2 settings (QP/Bitrate, Speed, Resolution, Audio Bitrate, Parallel Chunks, Threads)
                if opts.av2.rate_control == Av2RateControl::ConstantQuality {
                    let qp = opts.av2.quality_qp;
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Quality (QP)",
                            vec![
                                Button::new("pmd-av2-qp-m10")
                                    .outline()
                                    .xsmall()
                                    .label("-10")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            this.settings.preset_options.av2.quality_qp.saturating_sub(10);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-m5")
                                    .outline()
                                    .xsmall()
                                    .label("-5")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            this.settings.preset_options.av2.quality_qp.saturating_sub(5);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-m1")
                                    .outline()
                                    .xsmall()
                                    .label("-1")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            this.settings.preset_options.av2.quality_qp.saturating_sub(1);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                div()
                                    .px_2()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("QP {qp}"))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-p1")
                                    .outline()
                                    .xsmall()
                                    .label("+1")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            (this.settings.preset_options.av2.quality_qp + 1).min(255);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-p5")
                                    .outline()
                                    .xsmall()
                                    .label("+5")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            (this.settings.preset_options.av2.quality_qp + 5).min(255);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                                Button::new("pmd-av2-qp-p10")
                                    .outline()
                                    .xsmall()
                                    .label("+10")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.av2.quality_qp =
                                            (this.settings.preset_options.av2.quality_qp + 10).min(255);
                                        this.commit(cx);
                                    }))
                                    .into_any_element(),
                            ],
                        )
                        .into_any_element(),
                    );
                } else {
                    let kbps = opts.av2.target_bitrate_kbps;
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "Target Bitrate",
                            [1500u32, 3000, 5000, 8000, 12000]
                                .into_iter()
                                .map(|br| {
                                    let b = Button::new(SharedString::from(format!(
                                        "pmd-av2-br-{br}"
                                    )))
                                    .xsmall()
                                    .label(format!("{}k", br));
                                    let b = if kbps == br { b.primary() } else { b.outline() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.av2.target_bitrate_kbps = br;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Encoding Speed",
                        (0u32..=9)
                            .map(|sp| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-sp-{sp}")))
                                    .xsmall()
                                    .label(format!("{sp}"));
                                let b = if opts.av2.speed == sp {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.speed = sp;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let av2_cache_bytes = amc_media::Av2RecoveryStore::cache_size_bytes(
                    &amc_media::Av2RecoveryStore::default_root(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Recovery Cache",
                        vec![
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(amc_core::format_bytes(av2_cache_bytes))
                                .into_any_element(),
                            Button::new("pmd-av2-purge-cache")
                                .outline()
                                .xsmall()
                                .disabled(av2_cache_bytes == 0)
                                .label("Purge Cache")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let root = amc_media::Av2RecoveryStore::default_root();
                                    match amc_media::Av2RecoveryStore::purge_cache(&root) {
                                        Ok(freed) => {
                                            this.settings_notice = Some(format!(
                                                "Purged AV2 recovery cache ({} freed).",
                                                amc_core::format_bytes(freed)
                                            ));
                                        }
                                        Err(e) => {
                                            this.settings_notice = Some(format!(
                                                "Failed to purge AV2 recovery cache: {e}"
                                            ));
                                        }
                                    }
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution Limit",
                        CodecResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|rl| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-rl-{rl:?}")))
                                    .xsmall()
                                    .label(rl.label());
                                let b = if opts.av2.resolution_limit == rl {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.resolution_limit = rl;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Bitrate",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|ab| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-ab-{ab:?}")))
                                    .xsmall()
                                    .label(ab.label());
                                let b = if opts.av2.audio_bitrate == ab {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.audio_bitrate = ab;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Parallel Chunks",
                        [(0u32, "Auto"), (1, "1 (Single)"), (2, "2"), (4, "4"), (8, "8")]
                            .into_iter()
                            .map(|(n, lbl)| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-pc-{n}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if opts.av2.parallel_chunks == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.parallel_chunks = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Threads / Worker",
                        [(0u32, "Auto"), (2, "2"), (4, "4"), (8, "8")]
                            .into_iter()
                            .map(|(n, lbl)| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-th-{n}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if opts.av2.threads == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.threads = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Tile Columns (log2)",
                        (0u32..=6)
                            .map(|n| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-tc-{n}")))
                                    .xsmall()
                                    .label(format!("{n}"));
                                let b = if opts.av2.tile_columns == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.tile_columns = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Tile Rows (log2)",
                        (0u32..=6)
                            .map(|n| {
                                let b = Button::new(SharedString::from(format!("pmd-av2-tr-{n}")))
                                    .xsmall()
                                    .label(format!("{n}"));
                                let b = if opts.av2.tile_rows == n {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.av2.tile_rows = n;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Vp9 => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Container",
                        Vp9Container::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9c-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.vp9_container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.vp9_container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Bit Depth",
                        Vp9BitDepth::ALL
                            .iter()
                            .copied()
                            .map(|d| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9d-{d:?}")))
                                    .xsmall()
                                    .label(d.label());
                                let b = if opts.vp9_bit_depth == d {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.vp9_bit_depth = d;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Encoding Speed",
                        Vp9Speed::ALL
                            .iter()
                            .copied()
                            .map(|s| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9s-{s:?}")))
                                    .xsmall()
                                    .label(s.label());
                                let b = if opts.vp9_speed == s {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.vp9_speed = s;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Quality (CRF)",
                        CodecQualityLevel::ALL
                            .iter()
                            .copied()
                            .map(|q| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9q-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if opts.quality == q {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.quality = q;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution Limit",
                        CodecResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9r-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.resolution_limit == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.resolution_limit = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Bitrate",
                        AudioBitrate::ALL
                            .iter()
                            .copied()
                            .map(|ab| {
                                let b = Button::new(SharedString::from(format!("pmd-vp9ab-{ab:?}")))
                                    .xsmall()
                                    .label(ab.label());
                                let b = if opts.audio_bitrate == ab {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.audio_bitrate = ab;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            _ => {}
        }
    }

    fn append_editing_broadcast_preset_rows(
        &self,
        selected: ExportPreset,
        detail_rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let fg = cx.theme().foreground;
        let opts = &self.settings.preset_options;
        match selected {
            ExportPreset::ProRes => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "ProRes Profile",
                        ProResProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-pr-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.prores_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.prores_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                // Only macOS has a hardware ProRes encoder (VideoToolbox).
                if cfg!(target_os = "macos") {
                    detail_rows.push(self.shared_encoder_row("pmd-pr-hw", cx));
                }
            }
            ExportPreset::DnxHr => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "DNxHR Profile",
                        DnxHrProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-dnx-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.dnxhr_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dnxhr_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Container",
                        DnxHrContainer::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-dnxc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.dnxhr_container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dnxhr_container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::CineForm => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "CineForm Profile",
                        CineFormProfile::ALL
                            .iter()
                            .copied()
                            .map(|p| {
                                let b = Button::new(SharedString::from(format!("pmd-cfp-{p:?}")))
                                    .xsmall()
                                    .label(p.label());
                                let b = if opts.cineform_profile == p {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.cineform_profile = p;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Quality",
                        CineFormQuality::ALL
                            .iter()
                            .copied()
                            .map(|q| {
                                let b = Button::new(SharedString::from(format!("pmd-cfq-{q:?}")))
                                    .xsmall()
                                    .label(q.label());
                                let b = if opts.cineform_quality == q {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.cineform_quality = q;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::TvHevc => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution Limit",
                        TvResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-tvr-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.tv_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Framerate Mode",
                        TvFramerateMode::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-tvf-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.tv_framerate == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_framerate = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::TvAvcIntra => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution",
                        TvResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-r-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.tv_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Frame Rate",
                        TvFramerateMode::ALL
                            .iter()
                            .copied()
                            .map(|fr| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-f-{fr:?}")))
                                    .xsmall()
                                    .label(fr.label());
                                let b = if opts.tv_framerate == fr {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.tv_framerate = fr;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "AVC-Intra Class",
                        AvcIntraClass::ALL
                            .iter()
                            .copied()
                            .map(|cls| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-c-{cls:?}")))
                                    .xsmall()
                                    .label(cls.label());
                                let b = if opts.avc_intra_class == cls {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.avc_intra_class = cls;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Channels",
                        AvcIntraAudioChannels::ALL
                            .iter()
                            .copied()
                            .map(|ch| {
                                let b = Button::new(SharedString::from(format!("pmd-avci-a-{ch:?}")))
                                    .xsmall()
                                    .label(ch.label());
                                let b = if opts.avc_intra_audio_channels == ch {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.avc_intra_audio_channels = ch;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let mca_def = &self.settings.avc_intra_mca_defaults;
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Default MCA Labels",
                        vec![
                            {
                                let cur = mca_def.ch1;
                                let b = Button::new("pmd-mca-1ch").xsmall().label(if cur.is_some() {
                                    "1ch: Mono"
                                } else {
                                    "1ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch1 =
                                        if this.settings.avc_intra_mca_defaults.ch1.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Mono)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch2;
                                let lbl = match cur {
                                    Some(amc_core::McaStandardSoundfield::Stereo) => "2ch: Stereo",
                                    Some(amc_core::McaStandardSoundfield::DualMono) => "2ch: Dual Mono",
                                    Some(amc_core::McaStandardSoundfield::LtRt) => "2ch: Lt-Rt",
                                    _ => "2ch: Auto",
                                };
                                let b = Button::new("pmd-mca-2ch").xsmall().label(lbl);
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    use amc_core::McaStandardSoundfield as Sf;
                                    this.settings.avc_intra_mca_defaults.ch2 = match this
                                        .settings
                                        .avc_intra_mca_defaults
                                        .ch2
                                    {
                                        None => Some(Sf::Stereo),
                                        Some(Sf::Stereo) => Some(Sf::DualMono),
                                        Some(Sf::DualMono) => Some(Sf::LtRt),
                                        _ => None,
                                    };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch6;
                                let b = Button::new("pmd-mca-6ch").xsmall().label(if cur.is_some() {
                                    "6ch: 5.1"
                                } else {
                                    "6ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch6 =
                                        if this.settings.avc_intra_mca_defaults.ch6.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround51)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch8;
                                let b = Button::new("pmd-mca-8ch").xsmall().label(if cur.is_some() {
                                    "8ch: 7.1"
                                } else {
                                    "8ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch8 =
                                        if this.settings.avc_intra_mca_defaults.ch8.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround71)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "MXF Wrapper",
                        MxfWrapperMode::ALL
                            .iter()
                            .copied()
                            .map(|w| {
                                let b = Button::new(SharedString::from(format!("pmd-mxf-{w:?}")))
                                    .xsmall()
                                    .label(w.label());
                                let b = if opts.mxf_wrapper == w {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.mxf_wrapper = w;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::XdcamHd422 => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Broadcast Format",
                        XdcamFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-xdf-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.xdcam_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.xdcam_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Channels",
                        XdcamAudioChannels::ALL
                            .iter()
                            .copied()
                            .map(|ch| {
                                let b = Button::new(SharedString::from(format!("pmd-xdc-{ch:?}")))
                                    .xsmall()
                                    .label(ch.label());
                                let b = if opts.xdcam_audio_channels == ch {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.xdcam_audio_channels = ch;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let mca_def = &self.settings.avc_intra_mca_defaults;
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Default MCA Labels",
                        vec![
                            {
                                let cur = mca_def.ch1;
                                let b = Button::new("pmd-mca-1ch").xsmall().label(if cur.is_some() {
                                    "1ch: Mono"
                                } else {
                                    "1ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch1 =
                                        if this.settings.avc_intra_mca_defaults.ch1.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Mono)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch2;
                                let lbl = match cur {
                                    Some(amc_core::McaStandardSoundfield::Stereo) => "2ch: Stereo",
                                    Some(amc_core::McaStandardSoundfield::DualMono) => "2ch: Dual Mono",
                                    Some(amc_core::McaStandardSoundfield::LtRt) => "2ch: Lt-Rt",
                                    _ => "2ch: Auto",
                                };
                                let b = Button::new("pmd-mca-2ch").xsmall().label(lbl);
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    use amc_core::McaStandardSoundfield as Sf;
                                    this.settings.avc_intra_mca_defaults.ch2 = match this
                                        .settings
                                        .avc_intra_mca_defaults
                                        .ch2
                                    {
                                        None => Some(Sf::Stereo),
                                        Some(Sf::Stereo) => Some(Sf::DualMono),
                                        Some(Sf::DualMono) => Some(Sf::LtRt),
                                        _ => None,
                                    };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch6;
                                let b = Button::new("pmd-mca-6ch").xsmall().label(if cur.is_some() {
                                    "6ch: 5.1"
                                } else {
                                    "6ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch6 =
                                        if this.settings.avc_intra_mca_defaults.ch6.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround51)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            {
                                let cur = mca_def.ch8;
                                let b = Button::new("pmd-mca-8ch").xsmall().label(if cur.is_some() {
                                    "8ch: 7.1"
                                } else {
                                    "8ch: Auto"
                                });
                                let b = if cur.is_some() { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.avc_intra_mca_defaults.ch8 =
                                        if this.settings.avc_intra_mca_defaults.ch8.is_some() {
                                            None
                                        } else {
                                            Some(amc_core::McaStandardSoundfield::Surround71)
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "MXF Wrapper",
                        MxfWrapperMode::ALL
                            .iter()
                            .copied()
                            .map(|w| {
                                let b = Button::new(SharedString::from(format!("pmd-xmxf-{w:?}")))
                                    .xsmall()
                                    .label(w.label());
                                let b = if opts.mxf_wrapper == w {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.mxf_wrapper = w;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Proxy => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Proxy Codec",
                        ProxyCodec::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-pxc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.proxy_codec == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.proxy_codec = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution Limit",
                        ProxyResolutionLimit::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-pxr-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.proxy_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.proxy_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if opts.proxy_codec == ProxyCodec::Hevc
                    || (opts.proxy_codec == ProxyCodec::ProRes && cfg!(target_os = "macos"))
                {
                    detail_rows.push(self.shared_encoder_row("pmd-px-hw", cx));
                }
            }
            _ => {}
        }
    }

    fn append_specialized_preset_rows(
        &self,
        selected: ExportPreset,
        detail_rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;
        match selected {
            ExportPreset::StreamCopy => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Target Container",
                        StreamCopyContainer::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-sc-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.stream_copy_container == c {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.stream_copy_container = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::AudioOnly => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Audio Format",
                        AudioOnlyFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-ao-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.audio_only_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.audio_only_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if opts.audio_only_format == AudioOnlyFormat::Wav {
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "WAV Bit Depth",
                            WavBitDepth::ALL
                                .iter()
                                .copied()
                                .map(|bd| {
                                    let b = Button::new(SharedString::from(format!("pmd-wbd-{bd:?}")))
                                        .xsmall()
                                        .label(bd.label());
                                    let b = if opts.audio_only_wav_bit_depth == bd {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.audio_only_wav_bit_depth = bd;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                if opts.audio_only_format == AudioOnlyFormat::Mp4Aac {
                    detail_rows.push(
                        Self::preset_form_row(
                            fg,
                            "Audio Codec",
                            amc_core::AudioOnlyMp4Codec::ALL
                                .iter()
                                .copied()
                                .map(|c| {
                                    let b = Button::new(SharedString::from(format!("pmd-aomc-{c:?}")))
                                        .xsmall()
                                        .label(c.label());
                                    let b = if opts.audio_only_mp4_codec == c {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.audio_only_mp4_codec = c;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                let uses_bitrate = match opts.audio_only_format {
                    AudioOnlyFormat::Wav | AudioOnlyFormat::Flac => false,
                    AudioOnlyFormat::Mp4Aac => opts.audio_only_mp4_codec.requires_bitrate(),
                    AudioOnlyFormat::Aac | AudioOnlyFormat::Mp3 | AudioOnlyFormat::Opus => true,
                };
                if uses_bitrate {
                    let current = opts.effective_audio_only_bitrate();
                    detail_rows.push(
                        Self::preset_form_row(
                            fg,
                            "Bitrate",
                            AudioBitrate::ALL
                                .iter()
                                .copied()
                                .map(|br| {
                                    let b = Button::new(SharedString::from(format!("pmd-aobr-{br:?}")))
                                        .xsmall()
                                        .label(br.label());
                                    let b = if current == br { b.primary() } else { b.outline() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.audio_only_bitrate = Some(br);
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
            }
            ExportPreset::AnimatedStill => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Animated Format",
                        AnimatedStillFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-as-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.animated_still_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.animated_still_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Frame Rate",
                        [8u32, 12, 15, 24, 30]
                            .into_iter()
                            .map(|fps| {
                                let b = Button::new(SharedString::from(format!("pmd-asfps-{fps}")))
                                    .xsmall()
                                    .label(format!("{fps} fps"));
                                let b = if opts.animated_still.fps == fps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.animated_still.fps = fps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Max Dimension",
                        [(0u32, "Source"), (480, "480px"), (720, "720px"), (1080, "1080px")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (dim, lbl))| {
                                let b = Button::new(("pmd-asdim", i)).xsmall().label(lbl);
                                let b = if opts.animated_still.max_dimension == dim {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.animated_still.max_dimension = dim;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                let as_lossless = opts.animated_still.lossless;
                let as_q = opts.animated_still.quality;
                let as_loop = opts.animated_still.loop_count == 0;
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Quality & Loop",
                        vec![
                            {
                                let b = Button::new("pmd-as-ll").xsmall().label(if as_lossless {
                                    "Lossless: On"
                                } else {
                                    "Lossless: Off"
                                });
                                let b = if as_lossless { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.animated_still.lossless =
                                        !this.settings.preset_options.animated_still.lossless;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                            Button::new("pmd-as-q")
                                .outline()
                                .xsmall()
                                .disabled(as_lossless)
                                .label(format!("Quality: {as_q}"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.animated_still.quality =
                                        match this.settings.preset_options.animated_still.quality {
                                            0..=59 => 60,
                                            60..=74 => 75,
                                            75..=89 => 90,
                                            _ => 50,
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element(),
                            {
                                let b = Button::new("pmd-as-loop").xsmall().label(if as_loop {
                                    "Loop: Forever"
                                } else {
                                    "Loop: Once"
                                });
                                let b = if as_loop { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.preset_options.animated_still.loop_count =
                                        if this.settings.preset_options.animated_still.loop_count
                                            == 0
                                        {
                                            1
                                        } else {
                                            0
                                        };
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            },
                        ],
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::WaveformVideo => {
                // Live animated WaveformStylePreview (Swift `WaveformSettingsView` parity)
                let (wf_w, wf_h) = opts.waveform_resolution.dimensions();
                let (box_w, box_h) = if wf_w > wf_h {
                    (288.0f32, 162.0f32)
                } else if wf_h > wf_w {
                    (96.0f32, 170.0f32)
                } else {
                    (162.0f32, 162.0f32)
                };
                detail_rows.push(
                    div()
                        .w_full()
                        .p_3()
                        .rounded(design::radius::MD)
                        .bg(design::surface::WELL)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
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
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child("Live Waveform Preview"),
                                        )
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
                                                .child(format!("{wf_w}×{wf_h} · {} fps", opts.waveform_fps)),
                                        ),
                                )
                                .child({
                                    let paused = self.waveform_preview_paused;
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Button::new("pmd-wf-open-tab")
                                                .ghost()
                                                .xsmall()
                                                .label("Audio Waveform Tab →")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.tab = SettingsTab::AudioWaveform;
                                                    this.render_waveform_preview_frame();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("pmd-wf-preview-toggle")
                                                .ghost()
                                                .xsmall()
                                                .label(if paused { "Resume" } else { "Pause" })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.waveform_preview_paused =
                                                        !this.waveform_preview_paused;
                                                    cx.notify();
                                                })),
                                        )
                                }),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .py_1()
                                .child(
                                    div()
                                        .w(px(box_w))
                                        .h(px(box_h))
                                        .rounded(design::radius::SM)
                                        .overflow_hidden()
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::DEFAULT)
                                        .bg(rgb(0x0b0f17))
                                        .when_some(
                                            self.waveform_preview_frame.clone(),
                                            |el, frame| {
                                                el.child(
                                                    img(frame)
                                                        .w_full()
                                                        .h_full()
                                                        .object_fit(ObjectFit::Contain),
                                                )
                                            },
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(if opts.waveform_transparent {
                                    "Animated with simulated audio over checkerboard. Exports with real audio and ProRes 4444 alpha transparency."
                                } else {
                                    "Animated with simulated audio. Exported videos follow the real audio frequency spectrum."
                                }),
                        )
                        .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Waveform Style",
                        WaveformStyle::ALL
                            .iter()
                            .copied()
                            .map(|st| {
                                let b = Button::new(SharedString::from(format!("pmd-wfs-{st:?}")))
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
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Color",
                        WaveformColor::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-wfc-{c:?}")))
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
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Resolution",
                        WaveformResolution::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-wfr-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.waveform_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.waveform_resolution = r;
                                    this.render_waveform_preview_frame();
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Gradient",
                        std::iter::once(None)
                            .chain(WaveformColor::ALL.iter().copied().map(Some))
                            .map(|gc| {
                                let lbl = gc.map(|c| c.label()).unwrap_or("Solid");
                                let b = Button::new(SharedString::from(format!("pmd-wfg-{gc:?}")))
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
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Alpha Output",
                        [(false, "Dark MP4"), (true, "Transparent ProRes 4444")]
                            .into_iter()
                            .map(|(alpha, lbl)| {
                                let b = Button::new(SharedString::from(format!("pmd-wfa-{alpha}")))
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
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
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
                            let b = Button::new(("pmd-wfbg-theme", i)).xsmall().label(lbl);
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
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Custom Hex Colors",
                        vec![
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .child(div().text_xs().text_color(muted).child("FG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_fg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("BG"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_bg_hex_input).xsmall()))
                                .child(div().text_xs().text_color(muted).child("Grad"))
                                .child(div().w(px(92.0)).child(Input::new(&self.wf_grad_hex_input).xsmall()))
                                .child(
                                    Button::new("pmd-wf-hex-apply")
                                        .outline()
                                        .xsmall()
                                        .label("Apply Hex")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let parse_opt = |s: &str| {
                                                let t = s.trim();
                                                if t.is_empty() {
                                                    None
                                                } else if amc_core::parse_hex_rgb(t).is_some() {
                                                    Some(t.to_string())
                                                } else {
                                                    None
                                                }
                                            };
                                            let fg_raw = this.wf_fg_hex_input.read(cx).value().to_string();
                                            let bg_raw = this.wf_bg_hex_input.read(cx).value().to_string();
                                            let gr_raw = this.wf_grad_hex_input.read(cx).value().to_string();
                                            this.settings.preset_options.waveform_custom_fg_hex =
                                                parse_opt(&fg_raw);
                                            this.settings.preset_options.waveform_custom_bg_hex =
                                                parse_opt(&bg_raw);
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex =
                                                parse_opt(&gr_raw);
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .child(
                                    Button::new("pmd-wf-hex-clear")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.settings.preset_options.waveform_custom_fg_hex = None;
                                            this.settings.preset_options.waveform_custom_bg_hex = None;
                                            this.settings
                                                .preset_options
                                                .waveform_custom_bg_gradient_hex = None;
                                            this.wf_fg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_bg_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.wf_grad_hex_input.update(cx, |i, cx| {
                                                i.set_value(String::new(), window, cx)
                                            });
                                            this.render_waveform_preview_frame();
                                            this.commit(cx);
                                        })),
                                )
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Frame Rate",
                        [15u32, 24, 30, 60]
                            .into_iter()
                            .map(|fps| {
                                let b = Button::new(SharedString::from(format!("pmd-wffps-{fps}")))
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
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Opacity & Bands",
                        [0.25f32, 0.5, 0.75, 1.0]
                            .into_iter()
                            .map(|op| {
                                let pct = (op * 100.0).round() as u32;
                                let b = Button::new(SharedString::from(format!("pmd-wfop-{pct}")))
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
                            .chain([16usize, 32, 64, 96, 128].into_iter().map(|bands| {
                                let b = Button::new(SharedString::from(format!("pmd-wfb-{bands}")))
                                    .xsmall()
                                    .label(format!("{bands}b"));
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
                            }))
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Waveform Behavior",
                        vec![
                            {
                                let norm = opts.waveform_normalize;
                                let b = Button::new("pmd-wfnorm").xsmall().label(if norm {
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
                                .into_any_element()
                            },
                            {
                                let def_on = self.settings.default_waveform_video_enabled;
                                let b = Button::new("pmd-wfdef").xsmall().label(if def_on {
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
                                .into_any_element()
                            },
                            Button::new("pmd-wfreset")
                                .ghost()
                                .xsmall()
                                .label("Reset Defaults")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let d = amc_core::PresetOptions::default();
                                    this.settings.preset_options.waveform_style = d.waveform_style;
                                    this.settings.preset_options.waveform_color = d.waveform_color;
                                    this.settings.preset_options.waveform_gradient_color =
                                        d.waveform_gradient_color;
                                    this.settings.preset_options.waveform_custom_fg_hex = None;
                                    this.settings.preset_options.waveform_custom_fg_gradient_hex =
                                        None;
                                    this.settings.preset_options.waveform_custom_bg_hex = None;
                                    this.settings.preset_options.waveform_custom_bg_gradient_hex =
                                        None;
                                    this.settings.preset_options.waveform_resolution =
                                        d.waveform_resolution;
                                    this.settings.preset_options.waveform_transparent =
                                        d.waveform_transparent;
                                    this.settings.preset_options.waveform_opacity =
                                        d.waveform_opacity;
                                    this.settings.preset_options.waveform_fps = d.waveform_fps;
                                    this.settings.preset_options.waveform_bands = d.waveform_bands;
                                    this.settings.preset_options.waveform_normalize =
                                        d.waveform_normalize;
                                    this.commit(cx);
                                }))
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::ImageSequence => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Image Format",
                        ImageSequenceFormat::ALL
                            .iter()
                            .copied()
                            .map(|f| {
                                let b = Button::new(SharedString::from(format!("pmd-is-{f:?}")))
                                    .xsmall()
                                    .label(f.label());
                                let b = if opts.image_sequence_format == f {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.image_sequence_format = f;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if opts.image_sequence_format == ImageSequenceFormat::Jpeg {
                    detail_rows.push(
                        Self::preset_form_row(fg, 
                            "JPEG Quality (q:v)",
                            [(2u8, "Best (2)"), (4, "High (4)"), (8, "Medium (8)"), (15, "Small (15)")]
                                .into_iter()
                                .map(|(q, lbl)| {
                                    let b = Button::new(SharedString::from(format!("pmd-isq-{q}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if opts.image_sequence_jpeg_quality == q {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.image_sequence_jpeg_quality = q;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Frame Number Padding",
                        [3u8, 4, 5, 6, 8]
                            .into_iter()
                            .map(|pad| {
                                let b = Button::new(SharedString::from(format!("pmd-isp-{pad}")))
                                    .xsmall()
                                    .label(format!("{pad} digits"));
                                let b = if opts.image_sequence_padding == pad {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.image_sequence_padding = pad;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
            }
            ExportPreset::Dcp => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "DCP Container",
                        DcpResolution::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-dcp-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.dcp_resolution == r {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Frame Rate",
                        [24u32, 25, 30, 48]
                            .into_iter()
                            .map(|fps| {
                                let b =
                                    Button::new(SharedString::from(format!("pmd-dcpfps-{fps}")))
                                        .xsmall()
                                        .label(format!("{fps} fps"));
                                let b = if opts.dcp_fps == fps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_fps = fps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Max Bitrate",
                        [100u32, 150, 200, 250]
                            .into_iter()
                            .map(|mbps| {
                                let b =
                                    Button::new(SharedString::from(format!("pmd-dcpbr-{mbps}")))
                                        .xsmall()
                                        .label(format!("{mbps} Mbps"));
                                let b = if opts.dcp_max_bitrate_mbps == mbps {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_max_bitrate_mbps = mbps;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Intermediate Files",
                        vec![{
                            let keep = opts.dcp_keep_intermediate_files;
                            let b = Button::new("pmd-dcp-keep-inter").xsmall().label(if keep {
                                "Keep Intermediate WAV/Essence: On"
                            } else {
                                "Keep Intermediate WAV/Essence: Off"
                            });
                            let b = if keep { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.dcp_keep_intermediate_files =
                                    !this.settings.preset_options.dcp_keep_intermediate_files;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
                // Swift parity: Scaling picker and "Keep JP2 image sequence" (PresetSettingsView.swift:512-527).
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "Scaling",
                        amc_core::DcpScalingMode::ALL
                            .iter()
                            .copied()
                            .map(|m| {
                                let b = Button::new(SharedString::from(format!("pmd-dcpsc-{m:?}")))
                                    .xsmall()
                                    .label(m.label());
                                let b = if opts.dcp_scaling_mode == m {
                                    b.primary()
                                } else {
                                    b.outline()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.dcp_scaling_mode = m;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "JPEG 2000 Frames",
                        vec![{
                            let keep = opts.dcp_keep_jp2_frames;
                            let b = Button::new("pmd-dcp-keep-jp2").xsmall().label(if keep {
                                "Keep as Image Sequence: On"
                            } else {
                                "Keep as Image Sequence: Off"
                            });
                            let b = if keep { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.dcp_keep_jp2_frames =
                                    !this.settings.preset_options.dcp_keep_jp2_frames;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(
                            "Fill crops the picture to fill the DCP frame; Fit adds black bars to keep the whole picture. \
                             Kept frames are written to the package's jp2 folder.",
                        )
                        .into_any_element(),
                );
            }
            ExportPreset::Imf => {
                let is_prores = opts.imf_profile.is_prores();
                detail_rows.push(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(
                            "Experimental IMF export. Validate the package in your target mastering or delivery tool before use. \
                             This version writes a single video track and one PCM audio track; packaged subtitles and \
                             multi-track audio are not yet supported.",
                        )
                        .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "Video Essence",
                        [(false, "JPEG 2000 (App 2E)"), (true, "ProRes (RDD 45)")]
                            .into_iter()
                            .map(|(prores, label)| {
                                let b = Button::new(SharedString::from(format!(
                                    "pmd-imf-essence-{prores}"
                                )))
                                .xsmall()
                                .label(label);
                                let b = if is_prores == prores { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    let current = this.settings.preset_options.imf_profile;
                                    if current.is_prores() != prores {
                                        this.settings.preset_options.imf_profile = if prores {
                                            ImfProfile::Rdd45ProResHq
                                        } else {
                                            ImfProfile::App2eJ2k
                                        };
                                        this.commit(cx);
                                    }
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if is_prores {
                    detail_rows.push(
                        Self::preset_form_row(
                            fg,
                            "ProRes Profile",
                            ImfProfile::ALL
                                .iter()
                                .copied()
                                .filter_map(|p| p.prores_label().map(|label| (p, label)))
                                .map(|(p, label)| {
                                    let b = Button::new(SharedString::from(format!("pmd-imf-{p:?}")))
                                        .xsmall()
                                        .label(label);
                                    let b = if opts.imf_profile == p { b.primary() } else { b.outline() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.imf_profile = p;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "Resolution",
                        amc_core::ImfResolution::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-imf-res-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.imf_resolution == r { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.imf_resolution = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "Frame Rate",
                        amc_core::ImfFrameRate::ALL
                            .iter()
                            .copied()
                            .map(|r| {
                                let b = Button::new(SharedString::from(format!("pmd-imf-fps-{r:?}")))
                                    .xsmall()
                                    .label(r.label());
                                let b = if opts.imf_frame_rate == r { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.imf_frame_rate = r;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "Color",
                        amc_core::ImfColorEncoding::ALL
                            .iter()
                            .copied()
                            .map(|c| {
                                let b = Button::new(SharedString::from(format!("pmd-imf-color-{c:?}")))
                                    .xsmall()
                                    .label(c.label());
                                let b = if opts.imf_color == c { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.imf_color = c;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                if !is_prores {
                    detail_rows.push(
                        Self::preset_form_row(
                            fg,
                            "Video Bitrate",
                            [100u32, 150, 200, 250]
                                .into_iter()
                                .map(|mbps| {
                                    let b = Button::new(SharedString::from(format!(
                                        "pmd-imf-br-{mbps}"
                                    )))
                                    .xsmall()
                                    .label(format!("{mbps} Mb/s"));
                                    let b = if opts.imf_j2k_bitrate_mbps == mbps {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preset_options.imf_j2k_bitrate_mbps = mbps;
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                })
                                .collect(),
                        )
                        .into_any_element(),
                    );
                }
                detail_rows.push(
                    Self::preset_form_row(
                        fg,
                        "Scaling",
                        amc_core::DcpScalingMode::ALL
                            .iter()
                            .copied()
                            .map(|m| {
                                let b = Button::new(SharedString::from(format!("pmd-imf-scale-{m:?}")))
                                    .xsmall()
                                    .label(m.label())
                                    .disabled(opts.imf_resolution == amc_core::ImfResolution::Source);
                                let b = if opts.imf_scaling_mode == m { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.preset_options.imf_scaling_mode = m;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Intermediate Files",
                        vec![{
                            let keep = opts.imf_keep_intermediate_files;
                            let b = Button::new("pmd-imf-keep-inter").xsmall().label(if keep {
                                "Keep Intermediate WAV/Essence: On"
                            } else {
                                "Keep Intermediate WAV/Essence: Off"
                            });
                            let b = if keep { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.imf_keep_intermediate_files =
                                    !this.settings.preset_options.imf_keep_intermediate_files;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
                detail_rows.push(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if is_prores {
                            "Apple ProRes video in MXF (RDD 45), PCM audio and CPL/PKL/ASSETMAP manifests. \
                             Scaling applies when Resolution changes the frame size."
                        } else {
                            "JPEG 2000 video in MXF (App 2E), one PCM audio track, and CPL/PKL/ASSETMAP manifests. \
                             Scaling applies when Resolution changes the frame size."
                        })
                        .into_any_element(),
                );
            }
            ExportPreset::VideoLoop | ExportPreset::VideoLoopWithSound => {
                detail_rows.push(
                    Self::preset_form_row(fg, 
                        "Default Loop Audio",
                        vec![{
                            let mute_def = self.settings.videoloop_mute_by_default;
                            let b = Button::new("pmd-vl-mute").xsmall().label(if mute_def {
                                "Mute Audio by Default: On"
                            } else {
                                "Mute Audio by Default: Off"
                            });
                            let b = if mute_def { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.videoloop_mute_by_default =
                                    !this.settings.videoloop_mute_by_default;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        }],
                    )
                    .into_any_element(),
                );
            }
            _ => {
                detail_rows.push(
                    div()
                        .p_3()
                        .rounded(design::radius::MD)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .text_xs()
                        .text_color(muted)
                        .child("This preset uses fixed broadcast/web-tuned encoding parameters. Shared subtitle and loudness options below still apply.")
                        .into_any_element(),
                );
            }
        }
    }
}

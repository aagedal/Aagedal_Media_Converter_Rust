use super::*;

impl ConverterAppView {
    /// Quiet AffectUI floating popover menu for Queue & Pro Tools (reachable from the Layers capsule).
    pub(super) fn render_tools_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let lang = self.settings.app_language;
        let has_items = !self.items.is_empty() || !self.groups.is_empty();
        let compact = self.settings.compact_queue_view;
        let active_uploads = self.upload_view.read(cx).active_count();

        let menu_row = |id: &'static str,
                        ic: AmcIcon,
                        ic_color: Rgba,
                        label: String,
                        subtitle: &str| {
            let subtitle_text = subtitle.to_string();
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
                .when(!subtitle_text.is_empty(), |el| {
                    el.child(div().text_xs().text_color(muted).child(subtitle_text))
                })
        };

        div()
            .id("tools-popover-backdrop")
            .absolute()
            .inset_0()
            .occlude()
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
                    .bottom(px(54.0))
                    .left(px(12.0))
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
                            tr(lang, UiKey::ActionNewGroup).into(),
                            &self
                                .settings
                                .shortcuts
                                .binding_for(ShortcutCommand::NewEncodingGroup)
                                .display_label(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_tools_menu = false;
                            this.create_empty_group(window, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-img-seq",
                            AmcIcon::FilmStack,
                            rgb(0xa5b4fc),
                            format!("{}…", tr(lang, UiKey::ActionImageSequence)),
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
                            AmcIcon::SdCard,
                            rgb(0x38bdf8),
                            tr(lang, UiKey::HeadingCameraCard).into(),
                            &self
                                .settings
                                .shortcuts
                                .binding_for(ShortcutCommand::ImportCameraCard)
                                .display_label(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_camera_card_import(cx);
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
                            tr(lang, UiKey::HeadingMergeTimeline).into(),
                            "",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_tools_menu = false;
                            let bins = this.binaries.clone();
                            let out_dir = this.settings.output_dir.clone();
                            let opts = this.settings.preset_options.clone();
                            let has_clips = this.merge_view.read(cx).has_clips();
                            this.merge_view.update(cx, |mv, cx| {
                                mv.sync_config(bins, out_dir, opts, cx);
                                mv.focus_view(window, cx);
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
                            "tm-scene-optimize",
                            AmcIcon::Sparkles,
                            rgb(0x34d399),
                            "Scene Optimizer".into(),
                            "VMAF / SSIM2",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tools_menu = false;
                            let bins = this.binaries.clone();
                            let out_dir = this.settings.output_dir.clone();
                            this.scene_encode_view.update(cx, |sv, cx| {
                                sv.sync_config(bins, Some(out_dir), cx);
                            });
                            this.active_page = ActivePage::SceneOptimize;
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_row(
                            "tm-analytics",
                            AmcIcon::BarChart,
                            rgb(0x38bdf8),
                            tr(lang, UiKey::HeadingAnalytics).into(),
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
                            tr(lang, UiKey::HeadingTranscription).into(),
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
                                format!("{} ({active_uploads})", tr(lang, UiKey::HeadingUploader))
                            } else {
                                format!("{} (rclone)", tr(lang, UiKey::HeadingUploader))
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
                            tr(lang, UiKey::HeadingMetadataCompare).into(),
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
                                tr(lang, UiKey::ActionClearQueue).into(),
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
                            format!("{} Aagedal Media Converter", tr(lang, UiKey::ActionAbout)),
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

    pub(super) fn render_preset_quick_select_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;

        div()
            .id("preset-quick-select-backdrop")
            .absolute()
            .inset_0()
            .occlude()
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
                                    .child(format!(
                                        "Quick-Select Export Preset  ({})",
                                        self.settings
                                            .shortcuts
                                            .binding_for(ShortcutCommand::TogglePresetQuickSelect)
                                            .display_label()
                                    )),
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
    pub(super) fn render_preset_override_popover(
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
            .id("preset-override-backdrop")
            .absolute()
            .inset_0()
            .occlude()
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

    /// SwiftUI `VideoFileCellView+Actions.swift` & `EncodingGroupHeaderCellView.swift`:
    /// Floating Quiet right-click context menu anchored at cursor position and kept within window bounds.
    pub(super) fn render_queue_context_menu(
        &self,
        menu: QueueContextMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let pos = match menu {
            QueueContextMenu::Item { position, .. } | QueueContextMenu::Group { position, .. } => {
                position
            }
        };

        type ContextMenuCallback =
            Box<dyn Fn(&mut ConverterAppView, &mut Window, &mut Context<ConverterAppView>)>;
        let action_count = std::cell::Cell::new(0usize);
        let menu_row = |id: &'static str,
                        label: String,
                        danger: bool,
                        on_click: ContextMenuCallback|
         -> AnyElement {
            action_count.set(action_count.get() + 1);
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
                .whitespace_nowrap()
                .truncate()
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
                        .filter(|p| crate::cached_path_exists(p))
                        .or_else(|| {
                            let s = src_path.with_extension("srt");
                            crate::cached_path_exists(&s).then_some(s)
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
                                this.start_conversion_interactive(ConversionTarget::SingleItem(id), cx);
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
                    let date_tag_on = item.include_date_tag;
                    rows.push(menu_row(
                        "ctx-date-tag",
                        if date_tag_on {
                            "Date Tag: On (Toggle Off)".into()
                        } else {
                            "Date Tag: Off (Toggle On)".into()
                        },
                        false,
                        Box::new(move |this, _, cx| {
                            if let Some(it) = this.find_item_mut(id) {
                                it.include_date_tag = !it.include_date_tag;
                                cx.notify();
                            }
                        }),
                    ));
                    rows.push(menu_row(
                        "ctx-copy-settings",
                        "Copy Clip Settings".into(),
                        false,
                        Box::new(move |this, window, cx| {
                            this.select_item(id, window, cx);
                            this.copy_selected_clip_settings(cx);
                        }),
                    ));
                    if self.copied_clip_settings.is_some() {
                        rows.push(menu_row(
                            "ctx-paste-settings",
                            "Paste Clip Settings".into(),
                            false,
                            Box::new(move |this, window, cx| {
                                if !this.selected_item_ids.contains(&id) {
                                    this.selected_item_ids.clear();
                                    this.selected_item_ids.insert(id);
                                    this.select_item(id, window, cx);
                                }
                                this.paste_clip_settings_to_selected(cx);
                            }),
                        ));
                    }
                    // Swift "Recursive Encoding" menu item: turns it on at 10
                    // generations or off; the row button sets an exact count.
                    let cur_gens = item.recursive_generations;
                    let merging = self.is_merging_ungrouped_items()
                        && self.items.iter().any(|i| i.id == id)
                        && super::merge_clips::is_merge_eligible(item);
                    if !is_converting
                        && !item.is_downloading()
                        && (cur_gens.is_some()
                            || (eff_preset.supports_recursive_encoding() && !merging))
                    {
                        let gen_lbl = match cur_gens {
                            Some(n) => format!("Recursive Encoding: On (×{n}) — Turn Off"),
                            None => "Recursive Encoding: Off — Turn On".to_string(),
                        };
                        rows.push(menu_row(
                            "ctx-recursive",
                            gen_lbl,
                            false,
                            Box::new(move |this, _, cx| {
                                if let Some(it) = this.find_item_mut(id) {
                                    it.recursive_generations = match it.recursive_generations {
                                        None => Some(10),
                                        Some(_) => None,
                                    };
                                    let msg = match it.recursive_generations {
                                        Some(n) => format!(
                                            "Recursive encoding on: {n} generations. Use the row’s recursive button to change the count."
                                        ),
                                        None => "Recursive encoding off.".to_string(),
                                    };
                                    this.status_notice = Some(msg);
                                }
                                this.persist_last_session();
                                cx.notify();
                            }),
                        ));
                        if cur_gens.is_some() {
                            rows.push(menu_row(
                                "ctx-recursive-count",
                                "Recursive Encoding Generations…".into(),
                                false,
                                Box::new(move |this, window, cx| {
                                    this.open_recursive_encoding_prompt(id, window, cx);
                                }),
                            ));
                        }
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
                        "ctx-sub-routing",
                        "Subtitle Track Routing…".into(),
                        false,
                        Box::new(move |this, window, cx| {
                            this.open_subtitle_routing_sheet(id, window, cx);
                        }),
                    ));
                    rows.push(menu_row(
                        "ctx-transcribe-editor",
                        "Transcribe & Edit Subtitles…".into(),
                        false,
                        Box::new(move |this, _, cx| {
                            this.open_transcription_for_item(Some(id), cx);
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
                                crate::reveal_path_on_disk(&srt_path);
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
                            crate::reveal_path_on_disk(&src_path);
                        }),
                    ));
                    if is_done && let Some(out) = out_path {
                        rows.push(menu_row(
                            "ctx-show-out",
                            "Reveal Output in File Manager".into(),
                            false,
                            Box::new(move |_, _, _| {
                                crate::reveal_path_on_disk(&out);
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
                    // Swift "Cancel Remaining Playlist Downloads": this row's playlist entries
                    // that are still downloading or queued.
                    if let Some(batch_id) =
                        item.download.as_ref().and_then(|d| d.playlist_batch_id)
                        && self.items.iter().any(|i| {
                            i.is_downloading()
                                && i.download
                                    .as_ref()
                                    .is_some_and(|d| d.playlist_batch_id == Some(batch_id))
                        })
                    {
                        rows.push(menu_row(
                            "ctx-cancel-playlist",
                            "Cancel Remaining Playlist Downloads".into(),
                            true,
                            Box::new(move |this, _, cx| this.cancel_playlist_batch(batch_id, cx)),
                        ));
                    }
                    if !is_converting {
                        rows.push(design::divider_h().into_any_element());
                        rows.push(menu_row(
                            "ctx-remove",
                            "Remove from Queue".into(),
                            true,
                            Box::new(move |this, window, cx| {
                                if let Some(dl_job_id) = this
                                .items
                                .iter()
                                .find(|i| i.id == id && i.is_downloading())
                                .and_then(|i| i.download.as_ref().map(|d| d.job_id))
                            {
                                this.download_view.update(cx, |dv, cx| {
                                    dv.cancel_job_or_scheduled(dl_job_id, cx);
                                });
                            }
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

        const MARGIN: f32 = 8.0;
        const MENU_W: f32 = 256.0;
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width).max(320.0);
        let vp_h = f32::from(vp.height).max(240.0);
        let max_menu_h = (vp_h - MARGIN * 2.0).max(160.0);

        let n_actions = action_count.get();
        let n_dividers = rows.len().saturating_sub(n_actions);
        let est_height = 14.0 + (n_actions as f32) * 28.0 + (n_dividers as f32) * 5.0;
        let effective_h = est_height.min(max_menu_h);

        let raw_x = f32::from(pos.x);
        let raw_y = f32::from(pos.y);
        let x = if raw_x + MENU_W <= vp_w - MARGIN {
            raw_x
        } else {
            raw_x - MENU_W
        }
        .clamp(MARGIN, (vp_w - MENU_W - MARGIN).max(MARGIN));
        let y = if raw_y + effective_h <= vp_h - MARGIN {
            raw_y
        } else if raw_y - effective_h >= MARGIN {
            raw_y - effective_h
        } else {
            (vp_h - effective_h - MARGIN).max(MARGIN)
        }
        .clamp(MARGIN, (vp_h - effective_h - MARGIN).max(MARGIN));

        div()
            .id("queue-ctx-backdrop")
            .absolute()
            .inset_0()
            .occlude()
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
                    .id("queue-ctx-panel")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(MENU_W))
                    .max_h(px(max_menu_h))
                    .overflow_y_scroll()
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

    /// SwiftUI `WatchFolderPendingView.swift`: popover listing watch-folder files currently copying or settling.
    pub(super) fn render_watch_pending_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let watch_root = self.settings.watch_folder_path.as_deref();
        let pending = self
            .watch_scanner
            .try_lock()
            .map(|g| g.pending_details())
            .unwrap_or_default();
        let now = now_utc_secs();

        div()
            .id("watch-pending-popover-backdrop")
            .absolute()
            .inset_0()
            .occlude()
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
                                    let settle_target = self.settings.watch_folder_settling_secs.max(1);
                                    let remaining = settle_target.saturating_sub(elapsed);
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

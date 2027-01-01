use super::*;

impl ConverterAppView {
    pub(super) fn any_inspector_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.output_name_input.focus_handle(cx).is_focused(window)
            || self.group_name_input.focus_handle(cx).is_focused(window)
            || self.meta_title_input.focus_handle(cx).is_focused(window)
            || self.meta_artist_input.focus_handle(cx).is_focused(window)
            || self.meta_album_input.focus_handle(cx).is_focused(window)
            || self.meta_copyright_input.focus_handle(cx).is_focused(window)
            || self.meta_comment_input.focus_handle(cx).is_focused(window)
            || self.meta_desc_input.focus_handle(cx).is_focused(window)
            || self.meta_timecode_input.focus_handle(cx).is_focused(window)
            || self.metadata_search_input.focus_handle(cx).is_focused(window)
            || self.queue_search_input.focus_handle(cx).is_focused(window)
            || self.inline_comment_input.focus_handle(cx).is_focused(window)
            || self.inline_rename_input.focus_handle(cx).is_focused(window)
            || self.tc_sheet_input.focus_handle(cx).is_focused(window)
            || self.url_overlay.input.focus_handle(cx).is_focused(window)
            || self.url_overlay.clip_start.focus_handle(cx).is_focused(window)
            || self.url_overlay.clip_end.focus_handle(cx).is_focused(window)
            || self.pkg_title_input.focus_handle(cx).is_focused(window)
            || self.pkg_annotation_input.focus_handle(cx).is_focused(window)
            || self.pkg_rating_input.focus_handle(cx).is_focused(window)
            || self.pkg_lang_input.focus_handle(cx).is_focused(window)
            || self.subtitle_title_input.focus_handle(cx).is_focused(window)
    }

    pub(super) fn update_selected_metadata_edits(
        &mut self,
        f: impl FnOnce(&mut MetadataEdits),
        cx: &mut Context<Self>,
    ) {
        let Some(sel_id) = self.selected_item_id else {
            return;
        };
        if let Some(item) = self.find_item_mut(sel_id) {
            let mut edits = item.metadata_edits.clone().unwrap_or_default();
            f(&mut edits);
            item.comment = edits.comment.clone();
            item.metadata_edits = if edits.is_empty() { None } else { Some(edits) };
            cx.notify();
        }
    }

    pub(super) fn update_selected_adjustments(
        &mut self,
        f: impl FnOnce(&mut MediaAdjustments),
        cx: &mut Context<Self>,
    ) {
        let Some(sel_id) = self.selected_item_id else {
            return;
        };
        if let Some(item) = self.find_item_mut(sel_id) {
            let mut adj = item.adjustments.clone().unwrap_or_default();
            f(&mut adj);
            let next_adj = if adj.should_keep() { Some(adj) } else { None };
            item.adjustments = next_adj.clone();
            self.mpv_preview.update(cx, |pv, _| {
                pv.sync_adjustments(next_adj.as_ref());
            });
            self.persist_last_session();
            cx.notify();
        }
    }

    /// Changes a clip's loudness normalization, saves the session and tells an open trim view,
    /// whose volume line and playback gain depend on it.
    pub(super) fn update_item_loudness(
        &mut self,
        item_id: QueueItemId,
        f: impl FnOnce(&mut QueueItem),
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item_mut(item_id) else {
            return;
        };
        f(item);
        self.sync_trim_view_loudness(cx);
        self.persist_last_session();
        cx.notify();
    }

    pub(super) fn clear_inspector_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_output_input = true;
        self.output_name_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_title_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_artist_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_album_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_copyright_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_comment_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.meta_timecode_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.syncing_output_input = false;
    }

    /// SwiftUI-faithful single-column floating preset dropdown menu (`SCR-20261210-qxjp`)
    /// with Quiet.md surface, 0.5px hairline ring, soft elevation shadow, and a quick
    /// sliders shortcut on each row to jump straight to that preset's settings.
    pub(super) fn render_preset_selector_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;

        let builtin_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| {
                p.custom_slot_index().is_none()
                    && (self.settings.is_preset_visible(*p) || *p == self.selected_preset)
            })
            .collect();
        let custom_presets: Vec<ExportPreset> = ExportPreset::ALL
            .iter()
            .copied()
            .filter(|p| {
                p.custom_slot_index().is_some_and(|idx| {
                    (self.settings.is_preset_visible(*p)
                        && opts
                            .custom_slots
                            .get(idx)
                            .is_some_and(|slot| slot.active && !slot.ffmpeg_args.trim().is_empty()))
                        || *p == self.selected_preset
                })
            })
            .collect();

        let render_row = |preset: ExportPreset, cx: &mut Context<Self>| {
            let active = preset == self.selected_preset;
            let label = preset.resolved_display_name(opts);
            div()
                .id(SharedString::from(format!("preset-menu-{preset:?}")))
                .w_full()
                .pl_2p5()
                .pr_1p5()
                .py(px(4.0))
                .rounded(design::radius::SM)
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
                .gap_2()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_preset(preset, cx);
                    this.show_preset_drawer = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(active, |el| el.child(icon(AmcIcon::Check, 13.0, rgb(0xffffff)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { Hsla::from(rgb(0xffffff)) } else { fg })
                        .truncate()
                        .child(label),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("preset-menu-cfg-{preset:?}")))
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .rounded(design::radius::XS)
                        .hover(|s| {
                            s.bg(if active {
                                design::c_rgba(0xffffff26)
                            } else {
                                design::surface::PILL_NEUTRAL
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_settings_for_preset(preset, window, cx);
                        }))
                        .child(icon(
                            AmcIcon::Sliders,
                            12.0,
                            if active {
                                Hsla::from(rgb(0xdbeafe))
                            } else {
                                muted
                            },
                        )),
                )
        };

        div()
            .id("preset-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_preset_drawer = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("preset-menu-scroll")
                    .absolute()
                    .top(px(50.0))
                    .right(px(52.0))
                    .w(px(274.0))
                    .max_h(px(580.0))
                    .overflow_y_scroll()
                    .p_1p5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::popover())
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(builtin_presets.into_iter().map(|p| render_row(p, cx)))
                    .when(!custom_presets.is_empty(), |el| {
                        el.child(div().my_1().child(design::divider_h()))
                            .children(custom_presets.into_iter().map(|p| render_row(p, cx)))
                    }),
            )
    }

    pub(super) fn render_watch_folder_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let active = self.settings.watch_folder_enabled;
        let auto_conv = self.settings.watch_folder_auto_convert;
        let folder_display = self
            .settings
            .watch_folder_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "No watch folder selected".to_string());

        div()
            .w_full()
            .px_4()
            .py_3()
            .bg(design::surface::DRAWER)
            .border_b(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
            .shadow(design::shadow::drawer())
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child({
                        let tint = if active {
                            design::chip::GREEN
                        } else {
                            design::chip::NEUTRAL
                        };
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded(design::radius::PILL)
                            .bg(tint.bg)
                            .border(design::HAIRLINE)
                            .border_color(tint.border)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tint.fg)
                            .child(if active { "WATCHING" } else { "PAUSED" })
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono)
                            .text_color(fg)
                            .max_w(px(420.0))
                            .truncate()
                            .child(folder_display),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child({
                                let pending_items = self
                                    .watch_scanner
                                    .lock()
                                    .map(|g| g.pending_details())
                                    .unwrap_or_default();
                                if pending_items.is_empty() {
                                    format!("({} ingested)", self.watch_ingested_count)
                                } else {
                                    let preview = pending_items
                                        .iter()
                                        .take(2)
                                        .map(|p| {
                                            let name = p
                                                .path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("file");
                                            let state = if p.is_growing {
                                                "copying"
                                            } else {
                                                "settling"
                                            };
                                            format!("{name} ({}, {state})", format_bytes(p.size_bytes))
                                        })
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    format!(
                                        "({} ingested · {} waiting: {preview})",
                                        self.watch_ingested_count,
                                        pending_items.len()
                                    )
                                }
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("wf-choose")
                            .outline()
                            .xsmall()
                            .label("Choose Folder…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_watch_folder_dialog(cx);
                            })),
                    )
                    .child({
                        let btn = Button::new("wf-auto").xsmall().label(if auto_conv {
                            "Auto-Convert: On"
                        } else {
                            "Auto-Convert: Off"
                        });
                        let btn = if auto_conv {
                            btn.primary()
                        } else {
                            btn.ghost()
                        };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.update_options(
                                |s| s.watch_folder_auto_convert = !s.watch_folder_auto_convert,
                                cx,
                            );
                        }))
                    })
                    .child({
                        let btn = Button::new("wf-toggle").xsmall().label(if active {
                            "Stop Watching"
                        } else {
                            "Start Watching"
                        });
                        let btn = if active { btn.danger() } else { btn.primary() };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_watch_folder(cx);
                        }))
                    })
                    .child(
                        Button::new("wf-close")
                            .ghost()
                            .xsmall()
                            .label("Hide")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_watch_drawer = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(super) fn render_audio_routing_section(
        &self,
        item: &QueueItem,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let meta = item.metadata.as_ref()?;
        if meta.audio_streams.is_empty() {
            return None;
        }
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item_id = item.id;
        let routing = item
            .audio_routing
            .clone()
            .unwrap_or_else(|| AudioRoutingConfig::from_streams(&meta.audio_streams));
        let track_count = routing.tracks.len();
        let is_custom = routing.is_custom();
        let mute_all = routing.mute_all;
        let mixdown = routing.mixdown_to_stereo;

        let track_rows: Vec<AnyElement> = routing
            .tracks
            .iter()
            .enumerate()
            .map(|(pos, route)| {
                let stream = meta.audio_streams.get(route.source_audio_index);
                let label = stream
                    .map(|s| s.display_label(route.source_audio_index + 1))
                    .unwrap_or_else(|| format!("Track {}", route.source_audio_index + 1));
                let details = stream.map(|s| s.technical_details()).unwrap_or_default();
                let enabled = route.enabled && !mute_all;
                let downmix_label = route.downmix.label();

                div()
                    .w_full()
                    .px_2()
                    .py(px(5.0))
                    .rounded(design::radius::SM)
                    .bg(if enabled {
                        design::surface::CARD
                    } else {
                        design::surface::SUBSURFACE
                    })
                    .border(design::HAIRLINE)
                    .border_color(if enabled {
                        design::ring::DEFAULT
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
                            .items_center()
                            .gap_2()
                            .child({
                                let btn = Button::new(SharedString::from(format!(
                                    "ar-en-{item_id}-{pos}"
                                )))
                                .xsmall()
                                .label(if enabled { "On" } else { "Off" });
                                let btn = if enabled { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.mutate_audio_routing(
                                        item_id,
                                        |r| r.toggle_track(pos),
                                        cx,
                                    );
                                }))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if enabled { fg } else { muted })
                                            .truncate()
                                            .child(label),
                                    )
                                    .when(!details.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .truncate()
                                                .child(details),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "ar-dm-{item_id}-{pos}"
                                )))
                                .outline()
                                .xsmall()
                                .label(downmix_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mutate_audio_routing(
                                        item_id,
                                        |r| r.cycle_downmix(pos),
                                        cx,
                                    );
                                })),
                            )
                            .when(track_count > 1, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "ar-up-{item_id}-{pos}"
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .disabled(pos == 0)
                                    .label("↑")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| r.move_up(pos),
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "ar-dn-{item_id}-{pos}"
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .disabled(pos + 1 >= track_count)
                                    .label("↓")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| r.move_down(pos),
                                            cx,
                                        );
                                    })),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(format!("AUDIO ROUTING ({track_count})")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let btn = Button::new("ar-mute")
                                        .xsmall()
                                        .label(if mute_all { "Muted" } else { "Mute All" });
                                    let btn = if mute_all { btn.danger() } else { btn.ghost() };
                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| r.mute_all = !r.mute_all,
                                            cx,
                                        );
                                    }))
                                })
                                .when(track_count >= 2, |el| {
                                    let btn = Button::new("ar-mix")
                                        .xsmall()
                                        .label("Mix → Stereo");
                                    let btn = if mixdown { btn.primary() } else { btn.ghost() };
                                    el.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_audio_routing(
                                            item_id,
                                            |r| {
                                                r.mixdown_to_stereo = !r.mixdown_to_stereo;
                                                if r.mixdown_to_stereo {
                                                    r.mute_all = false;
                                                }
                                            },
                                            cx,
                                        );
                                    })))
                                })
                                .when(is_custom, |el| {
                                    el.child(
                                        Button::new("ar-reset")
                                            .ghost()
                                            .xsmall()
                                            .label("Reset")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(item_id)
                                                    && let Some(m) = &it.metadata
                                                {
                                                    it.audio_routing = Some(
                                                        AudioRoutingConfig::from_streams(
                                                            &m.audio_streams,
                                                        ),
                                                    );
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                }),
                        ),
                )
                .children(track_rows)
                .into_any_element(),
        )
    }

    pub(super) fn render_inspector_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono_font = cx.theme().mono_font_family.clone();

        let selected = self
            .selected_item_id
            .and_then(|id| self.find_item(id));

        let cmd_preview = selected.and_then(|item| {
            let item_preset = item.effective_preset(self.selected_preset);
            let out_dir = self
                .settings
                .resolved_output_dir_for(&item.source_path, item_preset);
            let eff_proc = self.settings.effective_filename_processing();
            let out = item.expected_output_path_with_processing(
                &out_dir,
                self.selected_preset,
                &self.settings.preset_options,
                self.settings.effective_filename_template(),
                &eff_proc,
                None,
                self.settings.overwrite_existing,
            );
            let date_ymd = amc_core::format_utc_timestamp(now_utc_secs())
                .chars()
                .take(10)
                .collect::<String>();
            let formatted_comment = self.settings.comment_settings.format_comment(
                item.comment.as_deref(),
                item.include_date_tag,
                &date_ymd,
            );
            let mut preview_meta = item.metadata_edits.clone();
            if let Some(ref c) = formatted_comment {
                preview_meta
                    .get_or_insert_with(MetadataEdits::default)
                    .comment = Some(c.clone());
            }
            let dims = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            FfmpegCommandBuilder::build_with_extras(
                &item.source_path,
                &out,
                item.effective_preset(self.selected_preset),
                &self.settings.preset_options,
                &item.trim,
                &CommandExtras {
                    crop: item.crop.as_ref(),
                    adjustments: item.adjustments.as_ref(),
                    audio_routing: item.audio_routing.as_ref(),
                    subtitle_routing: item.subtitle_routing.as_ref(),
                    loudness: Some(item.effective_loudness(&self.settings.preset_options.loudness)),
                    loudness_measurement: None,
                    metadata_edits: preview_meta.as_ref(),
                    comment: formatted_comment.as_deref(),
                    subtitle: item.subtitle.as_ref(),
                    image_sequence: item.image_sequence.as_ref(),
                    keep_subtitles: self.settings.keep_subtitles,
                    source_attachment_count: item
                        .metadata
                        .as_ref()
                        .map(|m| m.ffmpeg_attachment_stream_count())
                        .filter(|&n| n > 0),
                    source_fps: item
                        .metadata
                        .as_ref()
                        .and_then(|m| m.primary_video())
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| f.as_f64()),
                    stream_copy_end_cut: None,
                    source_subtitle_codecs: item
                        .metadata
                        .as_ref()
                        .map(|m| {
                            m.subtitle_streams
                                .iter()
                                .filter_map(|s| s.codec.clone())
                                .collect()
                        })
                        .unwrap_or_default(),
                    source_metadata: item.metadata.as_ref(),
                    waveform_background_image: item.waveform_background_image.as_deref(),
                },
                dims,
                item.metadata.as_ref().and_then(|m| m.duration),
            )
            .ok()
            .map(|c| c.to_shell_string("ffmpeg"))
        });

        let audio_routing_ui = selected.and_then(|item| self.render_audio_routing_section(item, cx));

        let quick_overrides: &[ExportPreset] = &[
            ExportPreset::H264,
            ExportPreset::H265,
            ExportPreset::Av1,
            ExportPreset::ProRes,
            ExportPreset::DnxHr,
            ExportPreset::StreamCopy,
            ExportPreset::AudioOnly,
            ExportPreset::VideoLoop,
        ];
        let visible_overrides: &[ExportPreset] = if self.show_all_item_overrides {
            ExportPreset::ALL
        } else {
            quick_overrides
        };

        div()
            .id("inspector-scroll-pane")
            .w_full()
            .h_full()
            .bg(design::surface::POPOVER)
            .p_4()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child("CLIP OVERRIDES & INSPECTOR"),
            )
            .child(if let Some(item) = selected {
                let item_id = item.id;
                let current_override = item.preset_override;
                let mut rows: Vec<(&'static str, String)> = vec![("File", item.file_name())];
                if let Some(meta) = &item.metadata {
                    if let Some(fmt) = &meta.format_long_name {
                        rows.push(("Container", fmt.clone()));
                    }
                    if let Some(dur) = meta.duration {
                        rows.push(("Duration", format_duration(dur)));
                    }
                    if let Some(size) = meta.size_bytes {
                        rows.push(("Size", format_bytes(size)));
                    }
                    if let Some(v) = meta.primary_video() {
                        if let Some((w, h)) = v.oriented_dimensions() {
                            rows.push(("Resolution", format!("{w}×{h}")));
                        }
                        if let Some(codec) = &v.codec {
                            let prof = v
                                .profile
                                .as_deref()
                                .map(|p| format!(" ({p})"))
                                .unwrap_or_default();
                            rows.push(("Video", format!("{codec}{prof}")));
                        }
                        if let Some(pf) = &v.pixel_format {
                            rows.push(("Pixel Format", pf.clone()));
                        }
                        if let Some(fr) = &v.frame_rate {
                            rows.push(("Frame Rate", fr.display()));
                        }
                        if let Some(dr) = v.dynamic_range_label() {
                            rows.push(("Dynamic Range", dr.to_string()));
                        }
                    }
                    if let Some(a) = meta.audio_summary() {
                        rows.push(("Audio", a));
                    }
                    if let Some(tc) = &meta.timecode {
                        rows.push(("Timecode", tc.clone()));
                    }
                }

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    // Custom output filename input
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Output Filename (stem)"),
                            )
                            .child(Input::new(&self.output_name_input).xsmall()),
                    )
                    // Per-item preset override strip
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Per-Item Preset Override"),
                                    )
                                    .child(
                                        Button::new("ovr-toggle-all")
                                            .ghost()
                                            .xsmall()
                                            .label(if self.show_all_item_overrides {
                                                "Compact ▴"
                                            } else {
                                                "All Presets (26) ▾"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_all_item_overrides =
                                                    !this.show_all_item_overrides;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child({
                                        let active = current_override.is_none();
                                        let btn = Button::new("ovr-global")
                                            .xsmall()
                                            .label("Global");
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.preset_override = None;
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .children(visible_overrides.iter().copied().map(|p| {
                                        let active = current_override == Some(p);
                                        let label = p
                                            .resolved_display_name(&self.settings.preset_options);
                                        let btn =
                                            Button::new(SharedString::from(format!("ovr-{p:?}")))
                                                .xsmall()
                                                .label(label);
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.preset_override = Some(p);
                                                cx.notify();
                                            }
                                        }))
                                    })),
                            ),
                    )
                    // Image Sequence Frame Rate selector (when imported as numbered sequence)
                    .when_some(item.image_sequence.clone(), |el, seq| {
                        let cur_fps = seq.fps;
                        el.child(design::divider_h())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!(
                                                "Image Sequence FPS ({} frames, start #{})",
                                                seq.frame_count, seq.start_number
                                            )),
                                    )
                                    .child(
                                        div().flex().flex_wrap().gap_1().children(
                                            [12u32, 24, 25, 30, 50, 60].into_iter().map(|fps| {
                                                let active = cur_fps == fps;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "seqfps-{fps}"
                                                )))
                                                .xsmall()
                                                .label(format!("{fps} fps"));
                                                let btn =
                                                    if active { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(it) = this.find_item_mut(item_id)
                                                        && let Some(s) = it.image_sequence.as_mut()
                                                    {
                                                        s.fps = fps;
                                                        s.fps_exact = Some(f64::from(fps));
                                                        this.persist_last_session();
                                                        cx.notify();
                                                    }
                                                }))
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .pt_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(match &seq.associated_audio_path {
                                                        Some(ap) => format!(
                                                            "Linked Audio: {}",
                                                            ap.file_name()
                                                                .and_then(|n| n.to_str())
                                                                .unwrap_or("audio")
                                                        ),
                                                        None => "Linked Audio: None".to_string(),
                                                    }),
                                            )
                                            .child(
                                                Button::new("seq-pick-audio")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Pick Audio…")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.pick_image_sequence_audio(item_id, cx);
                                                    })),
                                            )
                                            .when(seq.associated_audio_path.is_some(), |row| {
                                                row.child(
                                                    Button::new("seq-clear-audio")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Clear")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(it) =
                                                                    this.find_item_mut(item_id)
                                                                    && let Some(s) =
                                                                        it.image_sequence.as_mut()
                                                                {
                                                                    s.associated_audio_path = None;
                                                                    this.persist_last_session();
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                    })
                    // Waveform background image clear control when set on audio-only item
                    .when_some(item.waveform_background_image.clone(), |el, bg| {
                        let bg_name = bg
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("image")
                            .to_string();
                        el.child(design::divider_h()).child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .truncate()
                                        .child(format!("Waveform BG: {bg_name}")),
                                )
                                .child(
                                    Button::new("wf-clear-bg-insp")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear BG")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.waveform_background_image = None;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .when_some(audio_routing_ui, |el, section| {
                        el.child(design::divider_h())
                            .child(section)
                    })
                    // Per-item Loudness Override + Analytics shortcut
                    .child(design::divider_h())
                    .child({
                        let current_loud = item.loudness_override.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Per-Item Loudness Normalization"),
                                    )
                                    .child(
                                        Button::new("insp-open-analytics")
                                            .ghost()
                                            .xsmall()
                                            .label("Analyze LUFS / Silence →")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_analytics_for_item(Some(item_id), cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child({
                                        let active = current_loud.is_none();
                                        let btn = Button::new("lovr-global")
                                            .xsmall()
                                            .label("Global");
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.update_item_loudness(item_id, |it| {
                                                it.loudness_override = None;
                                            }, cx);
                                        }))
                                    })
                                    .children(
                                        [
                                            LoudnessTarget::Off,
                                            LoudnessTarget::EbuR128,
                                            LoudnessTarget::AtscA85,
                                            LoudnessTarget::Streaming,
                                            LoudnessTarget::Podcast,
                                        ]
                                        .into_iter()
                                        .map(|t| {
                                            let active = current_loud
                                                .as_ref()
                                                .is_some_and(|c| c.target == t);
                                            let btn = Button::new(SharedString::from(format!(
                                                "lovr-{t:?}"
                                            )))
                                            .xsmall()
                                            .label(t.short_label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_item_loudness(item_id, |it| {
                                                    let two_pass = it
                                                        .loudness_override
                                                        .as_ref()
                                                        .map(|c| c.two_pass)
                                                        .unwrap_or(true);
                                                    let mut cfg = LoudnessConfig::for_target(t);
                                                    cfg.two_pass = two_pass;
                                                    it.loudness_override = Some(cfg);
                                                }, cx);
                                            }))
                                        }),
                                    )
                                    .when(
                                        current_loud.as_ref().is_some_and(|c| c.is_enabled()),
                                        |el| {
                                            let tp = current_loud
                                                .as_ref()
                                                .is_some_and(|c| c.two_pass);
                                            let btn = Button::new("lovr-2pass")
                                                .xsmall()
                                                .label("2-Pass");
                                            let btn =
                                                if tp { btn.primary() } else { btn.ghost() };
                                            el.child(btn.on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.update_item_loudness(item_id, |it| {
                                                        if let Some(c) = it.loudness_override.as_mut() {
                                                            c.two_pass = !c.two_pass;
                                                        }
                                                    }, cx);
                                                },
                                            )))
                                        },
                                    ),
                            )
                    })
                    // Subtitles attachment & mode
                    .child(design::divider_h())
                    .child({
                        let current_sub = item.subtitle.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Subtitles (.srt / .vtt / .ass)"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new("insp-sub-routing")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Subtitle Routing…")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.open_subtitle_routing_sheet(
                                                                item_id, window, cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("insp-attach-sub")
                                                    .outline()
                                                    .xsmall()
                                                    .label(if current_sub.is_some() {
                                                        "Change…"
                                                    } else {
                                                        "+ Attach…"
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.pick_subtitle_for_item(item_id, cx);
                                                    })),
                                            )
                                            .when(current_sub.is_some(), |el| {
                                                el.child(
                                                    Button::new("insp-clear-sub")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("×")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(it) = this.find_item_mut(item_id) {
                                                                    it.subtitle = None;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            // Embedded text subtitle tracks (when present in source container)
                            .when_some(
                                item.metadata
                                    .as_ref()
                                    .filter(|m| !m.subtitle_streams.is_empty()),
                                |el, meta| {
                                    let active_embedded =
                                        current_sub.as_ref().and_then(|s| s.embedded_stream_index);
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Embedded:"),
                                            )
                                            .children(meta.subtitle_streams.iter().enumerate().map(
                                                |(si, st)| {
                                                    let codec =
                                                        st.codec.as_deref().unwrap_or("sub");
                                                    let is_bmp = is_bitmap_subtitle_codec(codec);
                                                    let lang = st
                                                        .language
                                                        .clone()
                                                        .unwrap_or_else(|| "und".into());
                                                    let is_sel = active_embedded == Some(si);
                                                    let lbl = if is_bmp {
                                                        format!("#{} {} (OCR)", si + 1, lang)
                                                    } else {
                                                        format!("#{} {} ({})", si + 1, lang, codec)
                                                    };
                                                    let btn = Button::new(SharedString::from(
                                                        format!("emb-sub-{si}"),
                                                    ))
                                                    .xsmall()
                                                    .disabled(is_bmp)
                                                    .label(lbl);
                                                    let btn = if is_sel {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(it) =
                                                                this.find_item_mut(item_id)
                                                            {
                                                                it.subtitle = Some(
                                                                    SubtitleAttachment::from_embedded_stream(
                                                                        si,
                                                                        Some(lang.as_str()),
                                                                    ),
                                                                );
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                },
                            )
                            .when_some(current_sub, |el, sub| {
                                let sub_lang = sub.language.clone();
                                let sub_mode = sub.mode;
                                let sub_font_size = sub.burn_style.font_size;
                                let sub_margin_v = sub.burn_style.margin_v;
                                let sub_bg_box = sub.burn_style.background_box;
                                let sub_pos = sub.burn_style.position;
                                let sub_is_embedded = sub.is_embedded();
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .truncate()
                                                .child(sub.file_name()),
                                        )
                                        .when(!sub_is_embedded, |row| {
                                            row.child(
                                                div().flex().items_center().gap_1().children(
                                                    SubtitleMode::ALL.iter().copied().map(|m| {
                                                        let active = sub_mode == m;
                                                        let btn = Button::new(SharedString::from(
                                                            format!("subm-{m:?}"),
                                                        ))
                                                        .xsmall()
                                                        .label(m.short_label());
                                                        let btn = if active {
                                                            btn.primary()
                                                        } else {
                                                            btn.ghost()
                                                        };
                                                        btn.on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(it) =
                                                                    this.find_item_mut(item_id)
                                                                    && let Some(s) =
                                                                        it.subtitle.as_mut()
                                                                {
                                                                    s.mode = m;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                    }),
                                                ),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(div().text_xs().text_color(muted).child("Lang:"))
                                        .children(
                                            ["eng", "nor", "deu", "fra", "spa", "jpn"]
                                                .into_iter()
                                                .map(|code| {
                                                    let active = sub_lang == code;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("subl-{code}"),
                                                    ))
                                                    .xsmall()
                                                    .label(code);
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(it) = this.find_item_mut(item_id)
                                                                && let Some(s) =
                                                                    it.subtitle.as_mut()
                                                            {
                                                                s.language = code.to_string();
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                }),
                                        ),
                                )
                                .when(sub_mode == SubtitleMode::BurnIn, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Font Size:"),
                                            )
                                            .child(
                                                Button::new("subfs-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("−")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(it) =
                                                            this.find_item_mut(item_id)
                                                            && let Some(s) = it.subtitle.as_mut()
                                                        {
                                                            s.burn_style.font_size = s
                                                                .burn_style
                                                                .font_size
                                                                .saturating_sub(2)
                                                                .max(10);
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(fg)
                                                    .px_1()
                                                    .child(format!("{sub_font_size}px")),
                                            )
                                            .child(
                                                Button::new("subfs-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("+")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(it) =
                                                            this.find_item_mut(item_id)
                                                            && let Some(s) = it.subtitle.as_mut()
                                                        {
                                                            s.burn_style.font_size =
                                                                (s.burn_style.font_size + 2)
                                                                    .min(96);
                                                            cx.notify();
                                                        }
                                                    })),
                                            )
                                            .child({
                                                let btn = Button::new("sub-bgbox")
                                                    .xsmall()
                                                    .label("Bg Box");
                                                let btn = if sub_bg_box {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(it) = this.find_item_mut(item_id)
                                                        && let Some(s) = it.subtitle.as_mut()
                                                    {
                                                        s.burn_style.background_box =
                                                            !s.burn_style.background_box;
                                                        cx.notify();
                                                    }
                                                }))
                                            })
                                            .children(SubtitleBurnPosition::ALL.iter().copied().map(
                                                |pos| {
                                                    let active = sub_pos == pos;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("subpos-{pos:?}"),
                                                    ))
                                                    .xsmall()
                                                    .label(pos.label());
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(it) =
                                                                this.find_item_mut(item_id)
                                                                && let Some(s) =
                                                                    it.subtitle.as_mut()
                                                            {
                                                                s.burn_style.position = pos;
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("Margin:"),
                                            )
                                            .children([12u16, 28, 48, 72].into_iter().map(|mv| {
                                                let active = sub_margin_v == mv;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "submv-{mv}"
                                                )))
                                                .xsmall()
                                                .label(format!("{mv}px"));
                                                let btn = if active {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(it) = this.find_item_mut(item_id)
                                                            && let Some(s) = it.subtitle.as_mut()
                                                        {
                                                            s.burn_style.margin_v = mv;
                                                            cx.notify();
                                                        }
                                                    }))
                                                }))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .ml_1()
                                                        .child("Outline:"),
                                                )
                                                .children([0u8, 1, 2, 3, 4].into_iter().map(|ow| {
                                                    let cur_ow = item
                                                        .subtitle
                                                        .as_ref()
                                                        .map(|s| s.burn_style.outline_width)
                                                        .unwrap_or(2);
                                                    let btn = Button::new(SharedString::from(format!(
                                                        "subow-{ow}"
                                                    )))
                                                    .xsmall()
                                                    .label(format!("{ow}px"));
                                                    let btn = if cur_ow == ow {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(it) = this.find_item_mut(item_id)
                                                            && let Some(s) = it.subtitle.as_mut()
                                                        {
                                                            s.burn_style.outline_width = ow;
                                                            cx.notify();
                                                        }
                                                    }))
                                                })),
                                        )
                                })
                            })
                    })
                    // Media Adjustments (Rotate, Flip, Deinterlace, Speed, Fades, Audio Gain & Sync, Replacement Audio)
                    .child(design::divider_h())
                    .child({
                        let adj = item.adjustments.clone().unwrap_or_default();
                        let active = adj.is_active();
                        let eff_preset = item.effective_preset(self.selected_preset);
                        let in_concat_group = self
                            .groups
                            .iter()
                            .any(|g| g.concat_enabled && g.items.iter().any(|c| c.id == item_id));
                        let (vid_adj_ok, aud_adj_ok, capability_note) = if in_concat_group {
                            (
                                false,
                                false,
                                Some(
                                    "Adjustments are not applied to merged/concatenated Encoding Groups."
                                        .to_string(),
                                ),
                            )
                        } else {
                            MediaAdjustments::preset_support(eff_preset)
                        };
                        let preset_warning = adj
                            .validate_for_preset(eff_preset)
                            .err()
                            .or(capability_note);
                        let rep_audio_name = adj
                            .replacement_audio_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .map(str::to_string);
                        let rep_audio_mode = adj.replacement_audio_mode;
                        let _ = (vid_adj_ok, aud_adj_ok);
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when_some(preset_warning, |el, msg| {
                                el.child(
                                    div()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(design::radius::SM)
                                        .bg(design::banner::WARNING.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::banner::WARNING.border)
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!("⚠ {msg}")),
                                )
                            })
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
                                            .child("Picture & Sound Adjustments"),
                                    )
                                    .when(active, |el| {
                                        el.child(
                                            Button::new("adj-reset")
                                                .xsmall()
                                                .ghost()
                                                .label("Reset")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| *a = MediaAdjustments::default(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                            // Rotation & Flip & Deinterlace
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .children(VideoRotation::ALL.iter().copied().enumerate().map(
                                        |(i, rot)| {
                                            let is_sel = adj.rotation == rot;
                                            let b = Button::new(("adj-rot", i))
                                                .xsmall()
                                                .label(rot.label());
                                            let b = if is_sel { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.rotation = rot,
                                                    cx,
                                                );
                                            }))
                                        },
                                    ))
                                    .child({
                                        let b = Button::new("adj-fliph").xsmall().label("Flip H");
                                        let b = if adj.flip_horizontal { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.flip_horizontal = !a.flip_horizontal,
                                                cx,
                                            );
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("adj-flipv").xsmall().label("Flip V");
                                        let b = if adj.flip_vertical { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.flip_vertical = !a.flip_vertical,
                                                cx,
                                            );
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("adj-deint").xsmall().label("Deinterlace");
                                        let b = if adj.deinterlace { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.deinterlace = !a.deinterlace,
                                                cx,
                                            );
                                        }))
                                    }),
                            )
                            // Speed multiplier (0.25x..4.0x with fine ±0.05x steppers + presets)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Speed:"))
                                    .child(
                                        Button::new("adj-spd-dec")
                                            .outline()
                                            .xsmall()
                                            .label("−")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.speed = (a.speed - 0.05).clamp(0.25, 4.0),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(if (adj.speed - 1.0).abs() > 0.01 {
                                                Hsla::from(rgb(0x93c5fd))
                                            } else {
                                                muted
                                            })
                                            .child(format!("{:.2}x", adj.speed)),
                                    )
                                    .child(
                                        Button::new("adj-spd-inc")
                                            .outline()
                                            .xsmall()
                                            .label("+")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.speed = (a.speed + 0.05).clamp(0.25, 4.0),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .children(
                                        [0.25f64, 0.5, 1.0, 1.5, 2.0, 4.0]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, spd)| {
                                                let is_sel = (adj.speed - spd).abs() < 0.01;
                                                let b = Button::new(("adj-spd", i))
                                                    .xsmall()
                                                    .label(format!("{spd}x"));
                                                let b = if is_sel { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.speed = spd,
                                                        cx,
                                                    );
                                                }))
                                            }),
                                    ),
                            )
                            // Fades (Video & Audio, fine ±0.25s steppers up to 10s)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Fades:"))
                                    .child(
                                        Button::new("adj-vfi-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_in = (a.video_fade_in - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.video_fade_in > 0.01;
                                        let b = Button::new("adj-vfi").xsmall().label(if on {
                                            format!("V-In {:.2}s", adj.video_fade_in)
                                        } else {
                                            "V-In Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.video_fade_in = if a.video_fade_in < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-vfi-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_in = (a.video_fade_in + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-vfo-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_out = (a.video_fade_out - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.video_fade_out > 0.01;
                                        let b = Button::new("adj-vfo").xsmall().label(if on {
                                            format!("V-Out {:.2}s", adj.video_fade_out)
                                        } else {
                                            "V-Out Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.video_fade_out = if a.video_fade_out < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-vfo-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.video_fade_out = (a.video_fade_out + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-afi-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_in = (a.audio_fade_in - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.audio_fade_in > 0.01;
                                        let b = Button::new("adj-afi").xsmall().label(if on {
                                            format!("A-In {:.2}s", adj.audio_fade_in)
                                        } else {
                                            "A-In Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.audio_fade_in = if a.audio_fade_in < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-afi-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_in = (a.audio_fade_in + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-afo-dec").ghost().xsmall().label("−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_out = (a.audio_fade_out - 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child({
                                        let on = adj.audio_fade_out > 0.01;
                                        let b = Button::new("adj-afo").xsmall().label(if on {
                                            format!("A-Out {:.2}s", adj.audio_fade_out)
                                        } else {
                                            "A-Out Off".into()
                                        });
                                        let b = if on { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| {
                                                    a.audio_fade_out = if a.audio_fade_out < 0.01 { 0.5 } else { 0.0 };
                                                },
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(
                                        Button::new("adj-afo-inc").ghost().xsmall().label("+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_fade_out = (a.audio_fade_out + 0.25).clamp(0.0, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    ),
                            )
                            // Audio Gain (-30..+24 dB) & Sync Offset (-5000..+5000 ms)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Gain:"))
                                    .child(
                                        Button::new("adj-gain-dec").outline().xsmall().label("−1").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_gain_db = (a.audio_gain_db - 1.0).clamp(-30.0, 24.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(if adj.audio_gain_db.abs() > 0.05 {
                                                Hsla::from(rgb(0x93c5fd))
                                            } else {
                                                muted
                                            })
                                            .child(format!("{:+.1} dB", adj.audio_gain_db)),
                                    )
                                    .child(
                                        Button::new("adj-gain-inc").outline().xsmall().label("+1").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_gain_db = (a.audio_gain_db + 1.0).clamp(-30.0, 24.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .children([-12.0f64, -6.0, 0.0, 6.0, 12.0].into_iter().enumerate().map(
                                        |(i, db)| {
                                            let is_sel = (adj.audio_gain_db - db).abs() < 0.1;
                                            let b = Button::new(("adj-gain", i))
                                                .xsmall()
                                                .label(if db == 0.0 {
                                                    "0".into()
                                                } else {
                                                    format!("{db:+.0}")
                                                });
                                            let b = if is_sel { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_gain_db = db,
                                                    cx,
                                                );
                                            }))
                                        },
                                    ))
                                    .child(div().text_xs().text_color(muted).child("Sync:"))
                                    .child(
                                        Button::new("adj-sync-dec100").outline().xsmall().label("−100").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms - 100).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-sync-dec10").outline().xsmall().label("−10").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms - 10).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(if adj.audio_offset_ms != 0 {
                                                Hsla::from(rgb(0x93c5fd))
                                            } else {
                                                muted
                                            })
                                            .child(format!("{:+}ms", adj.audio_offset_ms)),
                                    )
                                    .child(
                                        Button::new("adj-sync-inc10").outline().xsmall().label("+10").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms + 10).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-sync-inc100").outline().xsmall().label("+100").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.audio_offset_ms = (a.audio_offset_ms + 100).clamp(-5000, 5000),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .when(adj.audio_offset_ms != 0, |row| {
                                        row.child(
                                            Button::new("adj-sync-zero").ghost().xsmall().label("0ms").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.audio_offset_ms = 0,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                    }),
                            )
                            // HDR-to-SDR Tonemapping, 3D LUT, Color EQ, & Output CFR FPS
                            .child({
                                let cur_tm = adj.hdr_tonemap;
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("HDR→SDR:"))
                                    .children(HdrTonemapAlgorithm::ALL.iter().copied().map(|tm| {
                                        let sel = cur_tm == tm;
                                        let b = Button::new(SharedString::from(format!("adj-tm-{tm:?}")))
                                            .xsmall()
                                            .label(tm.short_label());
                                        let b = if sel { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.hdr_tonemap = tm,
                                                cx,
                                            );
                                        }))
                                    }))
                            })
                            .child({
                                let lut_name = adj
                                    .lut_path
                                    .as_ref()
                                    .and_then(|p| p.file_name())
                                    .and_then(|s| s.to_str())
                                    .map(str::to_string);
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("3D LUT:"))
                                    .child(
                                        Button::new("adj-pick-lut")
                                            .outline()
                                            .xsmall()
                                            .label(if lut_name.is_some() {
                                                "Change .cube…"
                                            } else {
                                                "+ Load .cube…"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.pick_lut_for_item(item_id, cx);
                                            })),
                                    )
                                    .when_some(lut_name, |el, fname| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .max_w(px(140.0))
                                                .truncate()
                                                .child(fname),
                                        )
                                        .child(
                                            Button::new("adj-clear-lut")
                                                .ghost()
                                                .xsmall()
                                                .label("×")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.lut_path = None,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    })
                            })
                            .child({
                                let eq_active = adj.has_color_eq();
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Color EQ:"))
                                    .child(
                                        Button::new("adj-eq-b-dec").ghost().xsmall().label("B−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.brightness = (a.brightness - 0.05).clamp(-1.0, 1.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("{:+.2}", adj.brightness)),
                                    )
                                    .child(
                                        Button::new("adj-eq-b-inc").ghost().xsmall().label("B+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.brightness = (a.brightness + 0.05).clamp(-1.0, 1.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-eq-c-dec").ghost().xsmall().label("C−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.contrast = (a.contrast - 0.05).clamp(0.0, 2.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("{:.2}", adj.contrast)),
                                    )
                                    .child(
                                        Button::new("adj-eq-c-inc").ghost().xsmall().label("C+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.contrast = (a.contrast + 0.05).clamp(0.0, 2.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-eq-s-dec").ghost().xsmall().label("S−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.saturation = (a.saturation - 0.1).clamp(0.0, 3.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("{:.1}", adj.saturation)),
                                    )
                                    .child(
                                        Button::new("adj-eq-s-inc").ghost().xsmall().label("S+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.saturation = (a.saturation + 0.1).clamp(0.0, 3.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("adj-eq-g-dec").ghost().xsmall().label("G−").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.gamma = (a.gamma - 0.05).clamp(0.1, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("{:.2}", adj.gamma)),
                                    )
                                    .child(
                                        Button::new("adj-eq-g-inc").ghost().xsmall().label("G+").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.update_selected_adjustments(
                                                    |a| a.gamma = (a.gamma + 0.05).clamp(0.1, 10.0),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .when(eq_active, |row| {
                                        row.child(
                                            Button::new("adj-eq-reset").ghost().xsmall().label("Reset").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| {
                                                            a.brightness = 0.0;
                                                            a.contrast = 1.0;
                                                            a.saturation = 1.0;
                                                            a.gamma = 1.0;
                                                        },
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                    })
                            })
                            .child({
                                let cur_fps = adj.target_fps;
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("CFR FPS:"))
                                    .children(TargetFrameRate::ALL.iter().copied().map(|rate| {
                                        let sel = cur_fps == rate;
                                        let b = Button::new(SharedString::from(format!(
                                            "adj-fps-{rate:?}"
                                        )))
                                        .xsmall()
                                        .label(rate.label());
                                        let b = if sel { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.update_selected_adjustments(
                                                |a| a.target_fps = rate,
                                                cx,
                                            );
                                        }))
                                    }))
                            })
                            // External Replacement Audio (Replace or Mix with Original)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Ext Audio:"))
                                    .child(
                                        Button::new("adj-pick-ext-audio")
                                            .outline()
                                            .xsmall()
                                            .label(if rep_audio_name.is_some() {
                                                "Change…"
                                            } else {
                                                "+ Pick Audio…"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.pick_replacement_audio_for_item(item_id, cx);
                                            })),
                                    )
                                    .when_some(rep_audio_name, |el, fname| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .max_w(px(140.0))
                                                .truncate()
                                                .child(fname),
                                        )
                                        .children(ReplacementAudioMode::ALL.iter().copied().map(
                                            |mode| {
                                                let is_sel = rep_audio_mode == mode;
                                                let b = Button::new(SharedString::from(format!(
                                                    "adj-repmode-{mode:?}"
                                                )))
                                                .xsmall()
                                                .label(mode.short_label());
                                                let b = if is_sel { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.replacement_audio_mode = mode,
                                                        cx,
                                                    );
                                                }))
                                            },
                                        ))
                                        .child(
                                            Button::new("adj-clear-ext-audio")
                                                .ghost()
                                                .xsmall()
                                                .label("×")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_adjustments(
                                                        |a| a.replacement_audio_path = None,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                    })
                    // Metadata Editor & Timecode Override
                    .child(design::divider_h())
                    .child({
                        let tc_val = item
                            .metadata_edits
                            .as_ref()
                            .and_then(|e| e.timecode_override.as_deref())
                            .unwrap_or("");
                        let tc_invalid = !tc_val.is_empty() && !validate_timecode(tc_val);
                        let has_edits = item.metadata_edits.is_some();
                        let strip_existing = item
                            .metadata_edits
                            .as_ref()
                            .is_some_and(|e| e.strip_existing_metadata);
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Metadata Tags & Timecode"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child({
                                                let b = Button::new("insp-strip-meta")
                                                    .xsmall()
                                                    .label("Strip Existing");
                                                let b = if strip_existing {
                                                    b.danger()
                                                } else {
                                                    b.ghost()
                                                };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.update_selected_metadata_edits(
                                                        |e| {
                                                            e.strip_existing_metadata =
                                                                !e.strip_existing_metadata;
                                                        },
                                                        cx,
                                                    );
                                                }))
                                            })
                                            .when(has_edits, |el| {
                                                let is_isobmff = item
                                                    .source_path
                                                    .extension()
                                                    .and_then(|e| e.to_str())
                                                    .is_some_and(|e| {
                                                        matches!(
                                                            e.to_ascii_lowercase().as_str(),
                                                            "mp4" | "mov" | "m4v" | "m4a"
                                                        )
                                                    });
                                                el.when(is_isobmff, |b| {
                                                    b.child(
                                                        Button::new("insp-write-xmp")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Write XMP")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.apply_lossless_mp4_xmp_write(
                                                                        item_id, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    Button::new("insp-remux-meta")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Fast Remux")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.apply_fast_metadata_remux(
                                                                    item_id, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_title_input).xsmall()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_artist_input).xsmall()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_album_input).xsmall()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_copyright_input).xsmall()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.meta_comment_input).xsmall()),
                                    )
                                    .when(self.settings.show_date_tag_button, |el| {
                                        let date_on = item.include_date_tag;
                                        let dt_item_id = item.id;
                                        let btn = Button::new("inspector-date-tag-btn")
                                            .xsmall()
                                            .label(if date_on { "Date ✓" } else { "Date" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(dt_item_id) {
                                                    it.include_date_tag = !it.include_date_tag;
                                                    cx.notify();
                                                }
                                            }));
                                        el.child(if date_on { btn.primary() } else { btn.outline() })
                                    })
                                    .child(
                                        div()
                                            .w(px(116.0))
                                            .child(Input::new(&self.meta_timecode_input).xsmall()),
                                    ),
                            )
                            .when(tc_invalid, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0xfca5a5))
                                        .child("Timecode format: HH:MM:SS:FF (e.g. 01:00:00:00)"),
                                )
                            })
                    })
                    .child(design::divider_h())
                    // Per-item Post-Conversion Follow-Ups (Analytics / Whisper SRT / Embed / Upload)
                    .child({
                        let auto_an = item.auto_analytics;
                        let auto_tr = item.auto_transcribe;
                        let embed_sub = item.embed_subtitles;
                        let auto_up = item.auto_upload;
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(muted)
                                    .child("Post-Conversion Follow-Ups"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child({
                                        let b = Button::new("insp-fu-analytics")
                                            .xsmall()
                                            .label(if auto_an {
                                                "Quality Analytics ✓"
                                            } else {
                                                "Quality Analytics"
                                            });
                                        let b = if auto_an { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.auto_analytics = !it.auto_analytics;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("insp-fu-transcribe")
                                            .xsmall()
                                            .label(if auto_tr {
                                                "Auto SRT ✓"
                                            } else {
                                                "Auto SRT"
                                            });
                                        let b = if auto_tr { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.auto_transcribe = !it.auto_transcribe;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        }))
                                    })
                                    .when(auto_tr, |el| {
                                        let b = Button::new("insp-fu-embed")
                                            .xsmall()
                                            .label(if embed_sub {
                                                "Embed SRT ✓"
                                            } else {
                                                "Embed SRT"
                                            });
                                        let b = if embed_sub { b.primary() } else { b.ghost() };
                                        el.child(b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.embed_subtitles = !it.embed_subtitles;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        })))
                                    })
                                    .child({
                                        let b = Button::new("insp-fu-upload")
                                            .xsmall()
                                            .label(if auto_up {
                                                "Auto Upload ✓"
                                            } else {
                                                "Auto Upload"
                                            });
                                        let b = if auto_up { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) = this.selected_item_id
                                                && let Some(it) = this.find_item_mut(id)
                                            {
                                                it.auto_upload = !it.auto_upload;
                                                this.persist_last_session();
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                    })
                    .child(design::divider_h())
                    // Metadata rows
                    .child(div().flex().flex_col().gap_1().children(rows.into_iter().map(
                        |(k, v)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .child(div().text_color(muted).child(k))
                                .child(
                                    div()
                                        .text_color(fg)
                                        .max_w(px(250.0))
                                        .truncate()
                                        .child(v),
                                )
                        },
                    )))
                    // Generated FFmpeg command preview (copyable)
                    .when_some(cmd_preview, |el, cmd| {
                        let cmd_copy = cmd.clone();
                        el.child(
                            div()
                                .mt_1()
                                .p_2()
                                .rounded(design::radius::SM)
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
                                .shadow(design::shadow::well_inset())
                                .flex()
                                .flex_col()
                                .gap_1()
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
                                                .child("FFmpeg Command"),
                                        )
                                        .child(
                                            Button::new("copy-ffmpeg-cmd")
                                                .ghost()
                                                .xsmall()
                                                .label("Copy Command")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(cmd_copy.clone()),
                                                    );
                                                    this.status_notice = Some(
                                                        "Copied FFmpeg command to clipboard."
                                                            .into(),
                                                    );
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono_font)
                                        .text_color(muted)
                                        .child(cmd),
                                ),
                        )
                    })
                    .into_any_element()
            } else if let Some(grp) = self
                .selected_group_id
                .and_then(|gid| self.groups.iter().find(|g| g.id == gid))
                .cloned()
            {
                let gid = grp.id;
                let compat = grp.merge_compatibility();
                let group_presets: Vec<Option<ExportPreset>> = std::iter::once(None)
                    .chain(
                        ExportPreset::ALL
                            .iter()
                            .copied()
                            .filter(|p| p.custom_slot_index().is_none())
                            .map(Some),
                    )
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Encoding Group · {} clip(s)", grp.items.len())),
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
                                    .child("Group Master Name:"),
                            )
                            .child(Input::new(&self.group_name_input).small()),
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
                                    .child("Group Preset Override:"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(group_presets.iter().copied().map(|opt_p| {
                                        let active = grp.preset == opt_p;
                                        let lbl = match opt_p {
                                            None => "Follow Global".to_string(),
                                            Some(p) => p.display_name().to_string(),
                                        };
                                        let btn = Button::new(SharedString::from(format!(
                                            "ginsp-p-{opt_p:?}"
                                        )))
                                        .xsmall()
                                        .label(lbl);
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(g) =
                                                this.groups.iter_mut().find(|g| g.id == gid)
                                            {
                                                g.preset = opt_p;
                                                cx.notify();
                                            }
                                        }))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .child({
                                let on = grp.concat_enabled;
                                let btn = Button::new("ginsp-concat").xsmall().label(if on {
                                    "☑ Merge into Single File"
                                } else {
                                    "☐ Merge into Single File"
                                });
                                let btn = if on { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                        g.concat_enabled = !g.concat_enabled;
                                        cx.notify();
                                    }
                                }))
                            })
                            .child({
                                let on = grp.sequential_naming_enabled;
                                let btn = Button::new("ginsp-seq").xsmall().label(if on {
                                    "☑ Sequential Naming (#001)"
                                } else {
                                    "☐ Sequential Naming (#001)"
                                });
                                let btn = if on { btn.outline() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                        g.sequential_naming_enabled =
                                            !g.sequential_naming_enabled;
                                        g.normalize_sequential_naming();
                                        cx.notify();
                                    }
                                }))
                            })
                            .child({
                                let on = grp.upload_enabled;
                                let btn = Button::new("ginsp-upload").xsmall().label(if on {
                                    "☑ Auto-Upload (rclone)"
                                } else {
                                    "☐ Auto-Upload (rclone)"
                                });
                                let btn = if on { btn.outline() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                        g.upload_enabled = !g.upload_enabled;
                                        cx.notify();
                                    }
                                }))
                            }),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .text_xs()
                            .text_color(match &compat {
                                MergeCompatibility::Compatible => rgb(0x86efac),
                                MergeCompatibility::Incompatible { .. } => rgb(0xfcd34d),
                                MergeCompatibility::Unknown => rgb(0xd4d4d8),
                            })
                            .child(format!("Merge check: {}", compat.summary())),
                    )
                    .child(
                        Button::new("ginsp-open-timeline")
                            .primary()
                            .small()
                            .label("Open Group in Timeline Editor →")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_group_in_timeline(gid, window, cx);
                            })),
                    )
                    .into_any_element()
            } else {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Select any file or encoding group in the queue to customize its filename, preset override, trim/crop, or merge settings.")
                    .into_any_element()
            })
    }
    pub(super) fn open_inspector_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.show_tools_menu = false;
        self.active_sheet = Some(ActiveSheet::Inspector);
        cx.notify();
    }

    /// Floating Quiet modal sheet for Clip Overrides, Comment, Metadata Tags & FFmpeg Command.
    pub(super) fn render_inspector_sheet(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        div()
            .id("inspector-sheet-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(540.0))
                    .max_w_full()
                    .max_h_full()
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .bg(design::surface::CHROME)
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(tr(self.settings.app_language, UiKey::InspectorTitle)),
                            )
                            .child(
                                div()
                                    .id("inspector-sheet-close")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    }))
                                    .child(icon(AmcIcon::Close, 13.0, fg)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(self.render_inspector_panel(cx)),
                    ),
            )
    }

    pub(super) fn pick_image_sequence_audio(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Linked Audio for Image Sequence")
                        .add_filter(
                            "Audio Files",
                            &["wav", "aif", "aiff", "flac", "mp3", "m4a", "aac", "ogg", "opus"],
                        )
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(it) = view.find_item_mut(item_id)
                        && let Some(seq) = it.image_sequence.as_mut()
                    {
                        seq.associated_audio_path = Some(path.clone());
                        view.persist_last_session();
                        view.status_notice = Some(format!(
                            "Linked audio to image sequence: {}",
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("audio")
                        ));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn pick_waveform_bg_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Waveform Video Background Image")
                        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "tif", "tiff"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(it) = view.find_item_mut(item_id) {
                        it.waveform_background_image = Some(path.clone());
                        it.waveform_video_enabled = true;
                    }
                    view.status_notice = Some(format!(
                        "Set waveform background image: {}",
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("image")
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

}

use super::*;

impl SettingsView {
    pub(super) fn render_general_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        type SettingsToggleCb = Box<dyn Fn(&mut SettingsView, &mut Context<SettingsView>)>;
        let switch_row = |id: &'static str,
                          title: &'static str,
                          subtitle: Option<&'static str>,
                          enabled: bool,
                          on_toggle: SettingsToggleCb,
                          cx: &mut Context<Self>| {
            div()
                .w_full()
                .py(px(4.0))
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .child(title),
                        )
                        .when_some(subtitle, |el, sub| {
                            el.child(div().text_xs().text_color(muted).child(sub))
                        }),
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

        let dest = &self.settings.output_destination;
        let save_next = dest.save_next_to_original;
        let use_sub = dest.use_subfolder;
        let sub_mode = dest.subfolder_mode;
        let overwrite = self.settings.overwrite_existing;
        let cleanup_on = self.settings.output_cleanup_enabled;
        let cleanup_days = self.settings.output_cleanup_days;
        // Swift offers 1/3/7/14/31 days; keep an older stored value (e.g. 30 or 90) selectable.
        let mut cleanup_day_options = vec![1u32, 3, 7, 14, 31];
        if !cleanup_day_options.contains(&cleanup_days) {
            cleanup_day_options.push(cleanup_days);
            cleanup_day_options.sort_unstable();
        }
        let output_location_card = self.section_box(
            "Output Location",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(switch_row(
                    "set-save-next-orig",
                    "Save encoded files next to original",
                    Some(if save_next {
                        "Encoded files will be saved in the same folder as the source file (P2 clips resolve to card root)."
                    } else {
                        "Encoded files will be saved in the default output folder below."
                    }),
                    save_next,
                    Box::new(|this, cx| {
                        this.settings.output_destination.save_next_to_original =
                            !this.settings.output_destination.save_next_to_original;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .when(save_next, |el| {
                    el.child(design::divider_h())
                        .child(switch_row(
                            "set-save-next-sub",
                            "Place in subfolder",
                            None,
                            use_sub,
                            Box::new(|this, cx| {
                                this.settings.output_destination.use_subfolder =
                                    !this.settings.output_destination.use_subfolder;
                                this.commit(cx);
                            }),
                            cx,
                        ))
                        .when(use_sub, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(OutputSubfolderMode::ALL.iter().copied().map(|mode| {
                                        let active = sub_mode == mode;
                                        let b = Button::new(SharedString::from(format!(
                                            "set-submode-{mode:?}"
                                        )))
                                        .xsmall()
                                        .label(mode.label());
                                        let b = if active { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.output_destination.subfolder_mode = mode;
                                            this.commit(cx);
                                        }))
                                    }))
                                    .when(sub_mode == OutputSubfolderMode::CustomName, |el| {
                                        el.child(
                                            div()
                                                .w(px(180.0))
                                                .child(Input::new(&self.output_subfolder_input).xsmall()),
                                        )
                                    }),
                            )
                        })
                        .child({
                            let sample_dir = self.settings.resolved_output_dir_for(
                                std::path::Path::new("/media/Project/A001_C004.MOV"),
                                self.settings.default_preset,
                            );
                            div()
                                .text_xs()
                                .text_color(muted)
                                .font_family(mono.clone())
                                .child(format!("Example: {}", sample_dir.display()))
                        })
                })
                .child(design::divider_h())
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
                                .child(div().text_xs().text_color(muted).child("Default Output Folder"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(self.settings.output_dir.display().to_string()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("reveal-out-dir")
                                        .ghost()
                                        .xsmall()
                                        .label(REVEAL_FOLDER_LABEL)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let dir = this.settings.output_dir.clone();
                                            this.reveal_folder(&dir, cx);
                                        })),
                                )
                                .child(
                                    Button::new("set-out-dir")
                                        .outline()
                                        .xsmall()
                                        .label("Choose…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder(
                                                "Select Default Output Folder",
                                                FolderTarget::Output,
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
                .child(design::divider_h())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().text_color(fg).child("Existing Files"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let b = Button::new("s-ov-num")
                                        .xsmall()
                                        .label("Auto-Number (_1)");
                                    let b = if !overwrite { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.overwrite_existing = false;
                                        this.commit(cx);
                                    }))
                                })
                                .child({
                                    let b = Button::new("s-ov-yes").xsmall().label("Overwrite");
                                    let b = if overwrite { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.overwrite_existing = true;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(design::divider_h())
                .child(switch_row(
                    "s-auto-clean",
                    "Automatically delete old encodes",
                    Some(
                        "Only completed files created by this app are moved to Trash; older, unmarked files and anything in the queue are kept. Cleanup only applies to the default output folder.",
                    ),
                    cleanup_on,
                    Box::new(|this, cx| {
                        this.settings.output_cleanup_enabled = !this.settings.output_cleanup_enabled;
                        this.commit(cx);
                        if this.settings.output_cleanup_enabled {
                            this.request_output_cleanup(cx);
                        }
                    }),
                    cx,
                ))
                .when(cleanup_on, |el| {
                    el.child(self.pill_row(
                        "Delete files older than:",
                        cleanup_day_options
                            .into_iter()
                            .map(|days| {
                                let b = Button::new(SharedString::from(format!("s-cdays-{days}")))
                                    .xsmall()
                                    .label(if days == 1 {
                                        "1 day".to_string()
                                    } else {
                                        format!("{days} days")
                                    });
                                let b = if cleanup_days == days { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.output_cleanup_days = days;
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ))
                    .when_some(self.output_cleanup_error.clone(), |el, err| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_2()
                                .child(div().text_xs().text_color(rgb(0xf87171)).child(err))
                                .child(
                                    Button::new("s-clean-retry")
                                        .outline()
                                        .xsmall()
                                        .label("Retry Cleanup")
                                        .disabled(self.output_cleanup_running)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.request_output_cleanup(cx);
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("s-clean-now")
                                    .outline()
                                    .xsmall()
                                    .disabled(self.output_cleanup_running)
                                    .label(if self.output_cleanup_running {
                                        "Cleaning Up…"
                                    } else if self.confirm_cleanup_outputs {
                                        "Click Again to Delete Old Outputs"
                                    } else {
                                        "Clean Old Outputs Now"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.confirm_cleanup_outputs {
                                            this.confirm_cleanup_outputs = true;
                                            cx.notify();
                                            return;
                                        }
                                        this.confirm_cleanup_outputs = false;
                                        this.request_output_cleanup(cx);
                                    })),
                            )
                            .when(self.confirm_cleanup_outputs, |el| {
                                el.child(
                                    Button::new("s-clean-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_cleanup_outputs = false;
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                })
                .into_any_element(),
            cx,
        );

        let queue_display_card = self.section_box(
            "Queue Display",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-compact-queue",
                    "Use compact list view",
                    Some("Compact mode hides comment fields, file sizes, and duration to show more items at once. Action buttons appear in a row under each filename."),
                    self.settings.compact_queue_view,
                    Box::new(|this, cx| {
                        this.settings.compact_queue_view = !this.settings.compact_queue_view;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-show-comment-field",
                    "Show inline comment field on queue items",
                    Some("Display the quick metadata comment editor row beneath each queue card."),
                    self.settings.show_comment_field,
                    Box::new(|this, cx| {
                        this.settings.show_comment_field = !this.settings.show_comment_field;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-show-dt-btn",
                    "Show Date Tag toggle button",
                    Some("Display the quick date-tag toggle button on queue cards and inspector."),
                    self.settings.show_date_tag_button,
                    Box::new(|this, cx| {
                        this.settings.show_date_tag_button = !this.settings.show_date_tag_button;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let timecode_display_card = self.section_box(
            "Timecode Display",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Default timecode mode",
                    PlayerTimecodeDisplayMode::ALL
                        .iter()
                        .copied()
                        .map(|mode| {
                            let active = self.settings.preferred_timecode_display_mode == mode;
                            let b = Button::new(SharedString::from(format!("s-ptc-{mode:?}")))
                                .xsmall()
                                .label(mode.label());
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preferred_timecode_display_mode = mode;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Sets the initial timecode display mode when opening the trim view or fullscreen player. You can toggle modes during playback by pressing T."),
                )
                .into_any_element(),
            cx,
        );

        let post = &self.settings.post_conversion;
        let sounds_card = self.section_box(
            "Sounds & Notifications",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-post-sound-ok",
                    "Play sound when encoding completes",
                    None,
                    post.play_sound_on_success,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.play_sound_on_success =
                            !this.settings.post_conversion.play_sound_on_success;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-sound-err",
                    "Play sound when an error occurs",
                    None,
                    post.play_sound_on_error,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.play_sound_on_error =
                            !this.settings.post_conversion.play_sound_on_error;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-notify",
                    "Show desktop notification on completion",
                    None,
                    post.notify_on_complete,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.notify_on_complete =
                            !this.settings.post_conversion.notify_on_complete;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let reset_behavior_card = self.section_box(
            "Reset Behavior",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-reset-edits",
                    "Reset also clears trim, crop, and audio routing",
                    Some("Alt+Click Reset in the toolbar to invert this setting for a single reset."),
                    self.settings.reset_clears_edits,
                    Box::new(|this, cx| {
                        this.settings.reset_clears_edits = !this.settings.reset_clears_edits;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pt_1()
                        .child(
                            Button::new("s-reset-all")
                                .ghost()
                                .xsmall()
                                .label(if self.confirm_reset_all {
                                    "Click Again to Confirm Reset All Settings"
                                } else {
                                    "Reset All Settings to Defaults"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if !this.confirm_reset_all {
                                        this.confirm_reset_all = true;
                                        cx.notify();
                                        return;
                                    }
                                    this.confirm_reset_all = false;
                                    this.settings = AppSettings::default();
                                    this.watch_warning = None;
                                    this.sync_inputs_from_settings(window, cx);
                                    this.load_slot_into_inputs(0, window, cx);
                                    this.settings_notice =
                                        Some("All settings reset to defaults.".to_string());
                                    this.commit_and_redetect(cx);
                                })),
                        )
                        .when(self.confirm_reset_all, |el| {
                            el.child(
                                Button::new("s-reset-all-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_reset_all = false;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
            cx,
        );

        let system_card = self.section_box(
            "Conversion & System",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch_row(
                    "s-post-sleep",
                    "Prevent system sleep during conversion",
                    None,
                    post.prevent_sleep_during_conversion,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.prevent_sleep_during_conversion =
                            !this.settings.post_conversion.prevent_sleep_during_conversion;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-confirm-quit",
                    "Confirm before quitting while encoding",
                    None,
                    self.settings.confirm_quit_while_encoding,
                    Box::new(|this, cx| {
                        this.settings.confirm_quit_while_encoding =
                            !this.settings.confirm_quit_while_encoding;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-open",
                    "Open output folder when batch completes",
                    None,
                    post.open_output_folder_on_complete,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.open_output_folder_on_complete =
                            !this.settings.post_conversion.open_output_folder_on_complete;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-autoclear",
                    "Auto-clear completed items from queue",
                    None,
                    post.auto_clear_completed,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.auto_clear_completed =
                            !this.settings.post_conversion.auto_clear_completed;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .child(design::divider_h())
                .child(switch_row(
                    "s-post-sess",
                    "Auto-save queue for Last Session restore",
                    None,
                    post.auto_save_session,
                    Box::new(|this, cx| {
                        this.settings.post_conversion.auto_save_session =
                            !this.settings.post_conversion.auto_save_session;
                        this.commit(cx);
                    }),
                    cx,
                ))
                .into_any_element(),
            cx,
        );

        let cache_policy = self.settings.preview_cache_policy;
        let cache_bytes = self.cached_preview_cache_bytes;
        let preview_cache_card = self.section_box(
            "Preview Cache",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .w(px(110.0))
                                .text_xs()
                                .text_color(muted)
                                .child("Cache Cleanup:"),
                        )
                        .children(
                            amc_core::PreviewCacheCleanupPolicy::ALL
                                .iter()
                                .copied()
                                .enumerate()
                                .map(|(i, policy)| {
                                    let b = Button::new(("s-cache-pol", i))
                                        .xsmall()
                                        .label(policy.label());
                                    let b = if cache_policy == policy {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.preview_cache_policy = policy;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!(
                                    "{} · Current cache size: {}",
                                    cache_policy.description(),
                                    amc_core::format_bytes(cache_bytes)
                                )),
                        )
                        .child(
                            Button::new("s-reveal-preview-cache")
                                .ghost()
                                .xsmall()
                                .label(REVEAL_FOLDER_LABEL)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reveal_folder(&amc_media::preview_cache_dir(), cx);
                                })),
                        )
                        .child(
                            Button::new("s-clear-preview-cache")
                                .ghost()
                                .xsmall()
                                .label("Clear Preview Cache Now")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.spawn(async move |this, cx| {
                                        let (rep, remaining) = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let rep = amc_media::clear_preview_cache();
                                                let rem = amc_media::measure_preview_cache_bytes();
                                                (rep, rem)
                                            })
                                            .await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.cached_preview_cache_bytes = remaining;
                                            view.settings_notice = Some(format!(
                                                "Cleared {} cached file(s) ({} reclaimed).",
                                                rep.removed_files,
                                                amc_core::format_bytes(rep.reclaimed_bytes)
                                            ));
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let default_preset_card = self.section_box(
            "Default Startup Export Preset",
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(
                    ExportPreset::ALL
                        .iter()
                        .copied()
                        .filter(|preset| {
                            self.settings.is_preset_visible(*preset)
                                || *preset == self.settings.default_preset
                        })
                        .map(|preset| {
                            let active = self.settings.default_preset == preset;
                            let label = preset.resolved_display_name(&self.settings.preset_options);
                            let btn = Button::new(SharedString::from(format!("s-defp-{preset:?}")))
                                .xsmall()
                                .label(label);
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.default_preset = preset;
                                this.commit(cx);
                            }))
                        }),
                )
                .into_any_element(),
            cx,
        );

        let current_lang = self.settings.app_language;
        let resolved_lang = current_lang.resolve();
        let language_card = self.section_box(
            tr(current_lang, UiKey::SettingsLanguageTitle),
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if current_lang == UiLanguage::System {
                            format!(
                                "{} (Active OS locale: {} [{}])",
                                tr(current_lang, UiKey::SettingsLanguageSubtitle),
                                resolved_lang.native_name(),
                                resolved_lang.bcp47()
                            )
                        } else {
                            tr(current_lang, UiKey::SettingsLanguageSubtitle).to_string()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(UiLanguage::ALL.iter().copied().map(|lang| {
                            let active = current_lang == lang;
                            let label = if lang == UiLanguage::System {
                                format!("{} ({})", lang.native_name(), resolved_lang.bcp47())
                            } else {
                                format!("{} [{}]", lang.native_name(), lang.bcp47())
                            };
                            let btn = Button::new(SharedString::from(format!("s-lang-{lang:?}")))
                                .xsmall()
                                .label(label);
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.app_language = lang;
                                this.commit(cx);
                            }))
                        })),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.settings_notice.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(rgba(0x16a34a22))
                        .border_1()
                        .border_color(rgba(0x22c55e55))
                        .text_xs()
                        .text_color(rgb(0x86efac))
                        .child(note),
                )
            })
            .child(output_location_card)
            .child(queue_display_card)
            .child(timecode_display_card)
            .child(sounds_card)
            .child(reset_behavior_card)
            .child(system_card)
            .child(preview_cache_card)
            .child(default_preset_card)
            .child(language_card)
            .into_any_element()
    }

    pub(super) fn render_encoding_groups_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let def_merge = self.settings.default_group_merge;
        let def_seq = self.settings.default_group_sequential_naming;

        let groups_card = self.section_box(
            "Encoding Group Defaults",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let b = Button::new("eg-grp-merge").xsmall().label(if def_merge {
                                "Merge New Groups by Default: On"
                            } else {
                                "Merge New Groups by Default: Off"
                            });
                            let b = if def_merge { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.default_group_merge =
                                    !this.settings.default_group_merge;
                                if this.settings.default_group_merge {
                                    this.settings.default_group_sequential_naming = false;
                                }
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("eg-grp-seq").xsmall().label(if def_seq {
                                "Sequential Numbering (_001, _002): On"
                            } else {
                                "Sequential Numbering (_001, _002): Off"
                            });
                            let b = if def_seq { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.default_group_sequential_naming =
                                    !this.settings.default_group_sequential_naming;
                                if this.settings.default_group_sequential_naming {
                                    this.settings.default_group_merge = false;
                                }
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Merge into Single File and Sequential Numbering are mutually exclusive defaults applied when creating new encoding groups."),
                )
                .child(self.pill_row(
                    "Default Group Preset",
                    [
                        None,
                        Some(ExportPreset::H264),
                        Some(ExportPreset::H265),
                        Some(ExportPreset::Av1),
                        Some(ExportPreset::ProRes),
                        Some(ExportPreset::DnxHr),
                        Some(ExportPreset::Proxy),
                        Some(ExportPreset::StreamCopy),
                    ]
                    .into_iter()
                    .map(|opt_p| {
                        let active = self.settings.default_group_preset == opt_p;
                        let lbl = opt_p
                            .map(|p| p.display_name())
                            .unwrap_or("Global Default");
                        let b = Button::new(SharedString::from(format!("eg-defp-{opt_p:?}")))
                            .xsmall()
                            .label(lbl);
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.default_group_preset = opt_p;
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

        let stitch_card = self.section_box(
            "Timeline Stitch & MXF Merge",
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
                            let on = self.settings.export_stitch_markers;
                            let b = Button::new("s-stitch-markers").xsmall().label(if on {
                                "Export Stitch Chapter Markers: On"
                            } else {
                                "Export Stitch Chapter Markers: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.export_stitch_markers =
                                    !this.settings.export_stitch_markers;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = self.settings.ignore_stitch_timecode_trim_offset;
                            let b = Button::new("s-stitch-tc-ignore").xsmall().label(if on {
                                "Ignore Stitch Trim TC Offset: On"
                            } else {
                                "Ignore Stitch Trim TC Offset: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ignore_stitch_timecode_trim_offset =
                                    !this.settings.ignore_stitch_timecode_trim_offset;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = self.settings.native_mxf_trimmed_merge;
                            let b = Button::new("s-mxf-trim-merge").xsmall().label(if on {
                                "Native MXF Trimmed Merge: On"
                            } else {
                                "Native MXF Trimmed Merge: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.native_mxf_trimmed_merge =
                                    !this.settings.native_mxf_trimmed_merge;
                                this.commit(cx);
                            }))
                        }),
                )
                .when_some(self.cached_temp_free_bytes, |el, free_bytes| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(fg)
                            .child(format!(
                                "Available temporary disk space: {}",
                                format_bytes(free_bytes)
                            )),
                    )
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(groups_card)
            .child(stitch_card)
            .into_any_element()
    }

    pub(super) fn render_history_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let post = &self.settings.post_conversion;
        let hist_ret = self.settings.history_retention_days;

        let history_prefs = self.section_box(
            "History Preferences",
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
                            let on = post.record_encode_history;
                            let b = Button::new("s-post-hist")
                                .xsmall()
                                .label(if on {
                                    "Record Encode History: On"
                                } else {
                                    "Record Encode History: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.record_encode_history =
                                    !this.settings.post_conversion.record_encode_history;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = post.auto_save_session;
                            let b = Button::new("s-hist-autosave")
                                .xsmall()
                                .label(if on {
                                    "Auto-Save Last Session: On"
                                } else {
                                    "Auto-Save Last Session: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_save_session =
                                    !this.settings.post_conversion.auto_save_session;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Encode History Retention:"),
                        )
                        .children(
                            [
                                (7u32, "7d"),
                                (30, "30d"),
                                (90, "90d"),
                                (180, "180d"),
                                (365, "1y"),
                                (0, "Forever"),
                            ]
                            .into_iter()
                            .map(|(days, lbl)| {
                                let b = Button::new(SharedString::from(format!("s-hret-{days}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if hist_ret == days {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.history_retention_days = days;
                                    this.commit(cx);
                                }))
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
            .child(history_prefs)
            .when_some(self.history_view.clone(), |el, hv| el.child(hv))
            .into_any_element()
    }

    pub(super) fn render_statistics_tab(&self, _cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.history_view.clone(), |el, hv| el.child(hv))
            .into_any_element()
    }

    pub(super) fn render_file_names_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let suffix = self
            .settings
            .default_preset
            .file_suffix(&self.settings.preset_options);
        let ext = self
            .settings
            .default_preset
            .output_extension(&self.settings.preset_options, None);
        let eff_proc = self.settings.effective_filename_processing();
        let eff_tpl = self.settings.effective_filename_template();
        let sample_stem = if eff_proc.enabled
            && (eff_proc.replace_spaces_with_underscores
                || eff_proc.convert_scandinavian_chars
                || eff_proc.effective_special_char_mode() != SpecialCharRemovalMode::Off)
        {
            "Ålesund Båt (Øst)!"
        } else {
            "A001_C004"
        };
        let preview_name = format!(
            "{}.{ext}",
            render_filename_stem_full(
                eff_tpl,
                sample_stem,
                &suffix,
                suffix.trim_start_matches('_'),
                Some("1080p"),
                Some("25p"),
                Some("Note"),
                Some(eff_proc.next_counter),
                &eff_proc,
            )
        );

        let proc_enabled = self.settings.filename_processing_enabled;
        let custom_tpl_on = self.settings.filename_custom_template_enabled;
        let fn_date_fmt = self.settings.filename_date_format;
        let proc_spaces = self.settings.filename_processing.replace_spaces_with_underscores;
        let proc_scandi = self.settings.filename_processing.convert_scandinavian_chars;
        let proc_suffix = self.settings.filename_processing.include_preset_suffix;
        let proc_pad = self.settings.filename_processing.counter_padding;
        let custom_date_pattern = self
            .settings
            .filename_processing
            .date_pattern
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned);
        let date_preview = custom_date_pattern.as_deref().map(|pattern| {
            amc_core::format_date_pattern(pattern, &amc_core::DateTimeParts::now_local())
        });
        let token_help: &[(&str, &str)] = &[
            ("{name} / {sourceName}", "original file name (sanitized)"),
            ("{suffix} / {presetSuffix}", "preset's suffix (e.g. _h264, _tv); suppresses auto-append"),
            ("{preset}", "preset identifier"),
            ("{resolution}", "preset's target resolution (e.g. 1080p), empty if unlimited"),
            ("{framerate}", "target frame rate (e.g. 50p, 24), empty if source"),
            ("{counter}", "sequence number, allocated per imported file"),
            ("{date}", "current local date using the format below"),
            ("{comment}", "the clip's comment, if any"),
        ];
        let naming_card = self.section_box(
            "Filename Template & Sanitization",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child({
                            let b = Button::new("s-fn-master").xsmall().label(if proc_enabled {
                                "Filename Processing: On"
                            } else {
                                "Filename Processing: Off"
                            });
                            let b = if proc_enabled { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing_enabled =
                                    !this.settings.filename_processing_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-fn-custom-tpl").xsmall().label(if custom_tpl_on {
                                "Custom Template: On"
                            } else {
                                "Custom Template: Off"
                            });
                            let b = if custom_tpl_on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_custom_template_enabled =
                                    !this.settings.filename_custom_template_enabled;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(Input::new(&self.filename_template_input).small())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .text_xs()
                        .child(div().text_color(muted).child("Available variables:"))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!("Preview: {preview_name}")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .text_xs()
                        .children(token_help.iter().map(|(token, help)| {
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(170.0))
                                        .flex_shrink_0()
                                        .font_family(mono.clone())
                                        .child(*token),
                                )
                                .child(div().text_color(muted).child(*help))
                        }))
                        .child(div().pt_1().text_color(muted).child(
                            "Per-item overrides: double-click a clip's output filename in the queue to rename it. Manual names take precedence over this template.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child({
                            let b = Button::new("s-fn-spaces")
                                .xsmall()
                                .label(if proc_spaces {
                                    "Spaces → _: On"
                                } else {
                                    "Spaces → _: Off"
                                });
                            let b = if proc_spaces { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing.replace_spaces_with_underscores =
                                    !this.settings.filename_processing.replace_spaces_with_underscores;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-fn-scandi")
                                .xsmall()
                                .label(if proc_scandi {
                                    "Scandinavian (æøå → ae/o/aa): On"
                                } else {
                                    "Scandinavian (æøå → ae/o/aa): Off"
                                });
                            let b = if proc_scandi { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing.convert_scandinavian_chars =
                                    !this.settings.filename_processing.convert_scandinavian_chars;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let mode = self.settings.filename_processing.effective_special_char_mode();
                            let b = Button::new("s-fn-special")
                                .xsmall()
                                .label(format!("Special Chars: {}", mode.label()));
                            let b = if mode != SpecialCharRemovalMode::Off {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let next = this
                                    .settings
                                    .filename_processing
                                    .effective_special_char_mode()
                                    .next();
                                this.settings.filename_processing.special_char_mode = next;
                                this.settings.filename_processing.remove_special_chars =
                                    next != SpecialCharRemovalMode::Off;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-fn-suffix")
                                .xsmall()
                                .label(if proc_suffix {
                                    "Preset Suffix: On"
                                } else {
                                    "Preset Suffix: Off"
                                });
                            let b = if proc_suffix { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.filename_processing.include_preset_suffix =
                                    !this.settings.filename_processing.include_preset_suffix;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Counter Padding:"),
                        )
                        .children([1u8, 2, 3, 4, 5, 6].into_iter().map(|digits| {
                            let b = Button::new(SharedString::from(format!("s-fn-pad-{digits}")))
                                .xsmall()
                                .label(format!("{digits}d"));
                            let b = if proc_pad == digits {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.filename_processing.counter_padding = digits;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(div().text_xs().text_color(muted).child("Next Counter:"))
                        .child(div().w(px(100.0)).child(Input::new(&self.filename_counter_input).small()))
                        .child(
                            Button::new("s-fn-cnt-dec")
                                .outline()
                                .xsmall()
                                .label("−1")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let next = this.settings.filename_processing.next_counter.saturating_sub(1);
                                    this.set_next_filename_counter(next, window, cx);
                                })),
                        )
                        .child(
                            Button::new("s-fn-cnt-inc")
                                .outline()
                                .xsmall()
                                .label("+1")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let next = this.settings.filename_processing.next_counter.saturating_add(1);
                                    this.set_next_filename_counter(next, window, cx);
                                })),
                        )
                        .child(
                            Button::new("s-fn-cnt-inc10")
                                .outline()
                                .xsmall()
                                .label("+10")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let next = this.settings.filename_processing.next_counter.saturating_add(10);
                                    this.set_next_filename_counter(next, window, cx);
                                })),
                        )
                        .child(
                            Button::new("s-fn-reset-counter")
                                .ghost()
                                .xsmall()
                                .label("Reset to 1")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_next_filename_counter(1, window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child("{date} Token Format:"))
                        .children(CommentDateFormat::ALL.iter().copied().map(|df| {
                            let b = Button::new(SharedString::from(format!("s-fndf-{df:?}")))
                                .xsmall()
                                .label(df.label());
                            let b = if custom_date_pattern.is_none() && fn_date_fmt == df {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.set_filename_date_format(df, window, cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(muted).child("Custom Date Pattern:"))
                        .child(
                            div()
                                .w(px(240.0))
                                .child(Input::new(&self.filename_date_pattern_input).small()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(if date_preview.is_some() { rgb(0x93c5fd) } else { muted.into() })
                                .child(match &date_preview {
                                    Some(preview) if !preview.is_empty() => format!("Today: {preview}"),
                                    Some(_) => "Today: (empty)".to_string(),
                                    None => "Using the format above".to_string(),
                                }),
                        ),
                )
                .child(
                    div().text_xs().text_color(muted).child(
                        "Pattern letters: yyyy/yy year, MM/MMM/MMMM month, dd day, EEE/EEEE weekday, HH/hh hour, mm minute, ss second, a AM/PM. Quote literal text with ' '. A custom pattern overrides the format buttons.",
                    ),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(naming_card).into_any_element()
    }

    pub(super) fn render_metadata_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let preserve = self.settings.preset_options.preserve_metadata;
        let keep_subs = self.settings.keep_subtitles;
        let post = &self.settings.post_conversion;
        let default_date_tag = self.settings.comment_settings.include_date_tag_by_default;

        let metadata_policy_card = self.section_box(
            "Metadata Preservation & Sidecars",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(muted).child("Source Metadata:"))
                                .child({
                                    let b = Button::new("s-meta-keep").xsmall().label("Preserve");
                                    let b = if preserve { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.preserve_metadata = true;
                                        this.commit(cx);
                                    }))
                                })
                                .child({
                                    let b = Button::new("s-meta-strip").xsmall().label("Strip");
                                    let b = if !preserve { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.preset_options.preserve_metadata = false;
                                        this.commit(cx);
                                    }))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Source Subtitles & Fonts:"),
                                )
                                .child({
                                    let b = Button::new("s-keep-subs-on")
                                        .xsmall()
                                        .label("Preserve (MKV/MP4/MOV)");
                                    let b = if keep_subs { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.keep_subtitles = true;
                                        this.commit(cx);
                                    }))
                                })
                                .child({
                                    let b = Button::new("s-keep-subs-off").xsmall().label("Omit");
                                    let b = if !keep_subs { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.keep_subtitles = false;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = post.generate_metadata_sidecar;
                            let b = Button::new("s-post-sidecar")
                                .xsmall()
                                .label(if on {
                                    "Write Metadata Sidecar: On"
                                } else {
                                    "Write Metadata Sidecar: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.generate_metadata_sidecar =
                                    !this.settings.post_conversion.generate_metadata_sidecar;
                                this.commit(cx);
                            }))
                        })
                        .when(post.generate_metadata_sidecar, |el| {
                            let cur_fmt = post.sidecar_format;
                            el.children(
                                amc_core::MetadataSidecarFormat::ALL
                                    .iter()
                                    .copied()
                                    .enumerate()
                                    .map(|(i, fmt)| {
                                        let active = cur_fmt == fmt;
                                        let b = Button::new(("s-sidecar-fmt", i))
                                            .xsmall()
                                            .label(fmt.label());
                                        let b = if active { b.primary() } else { b.ghost() };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.post_conversion.sidecar_format = fmt;
                                            this.commit(cx);
                                        }))
                                    }),
                            )
                        }),
                )
                .into_any_element(),
            cx,
        );

        let package_meta_card = self.section_box(
            "Cinema Package Metadata (DCP / IMF)",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child({
                    let dcp_kind = self.settings.package_metadata.dcp_content_kind.clone();
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .child(div().text_xs().text_color(muted).child("DCP Kind:"))
                        .children(PackageMetadataSettings::CONTENT_KINDS.iter().map(|&kind| {
                            let active = dcp_kind == kind;
                            let b = Button::new(SharedString::from(format!("s-dcp-kind-{kind}")))
                                .xsmall()
                                .label(kind);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.package_metadata.dcp_content_kind = kind.to_string();
                                this.commit(cx);
                            }))
                        }))
                })
                .child({
                    let imf_kind = self.settings.package_metadata.imf_content_kind.clone();
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .child(div().text_xs().text_color(muted).child("IMF Kind:"))
                        .children(PackageMetadataSettings::CONTENT_KINDS.iter().map(|&kind| {
                            let active = imf_kind == kind;
                            let b = Button::new(SharedString::from(format!("s-imf-kind-{kind}")))
                                .xsmall()
                                .label(kind);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.package_metadata.imf_content_kind = kind.to_string();
                                this.commit(cx);
                            }))
                        }))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .w(px(190.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("DCP/IMF Issuer:"))
                                .child(Input::new(&self.pkg_issuer_input).small()),
                        )
                        .child(
                            div()
                                .w(px(220.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Package Annotation:"))
                                .child(Input::new(&self.pkg_annotation_input).small()),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let comments_and_tc_card = self.section_box(
            "Comment Date Tags & Default Start Timecode",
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
                            let b = Button::new("s-comment-datetag")
                                .xsmall()
                                .label(if default_date_tag {
                                    "Date Tag on New Clips (Ctrl+D): On"
                                } else {
                                    "Date Tag on New Clips (Ctrl+D): Off"
                                });
                            let b = if default_date_tag {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.comment_settings.include_date_tag_by_default =
                                    !this.settings.comment_settings.include_date_tag_by_default;
                                this.commit(cx);
                            }))
                        })
                        .child(
                            div()
                                .w(px(165.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Date Prefix:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_date_prefix_input).small()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(120.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Sep:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_separator_input).small()),
                                ),
                        )
                        .children(
                            [(" | ", "|"), (" - ", "-"), (": ", ":"), (", ", ","), (" ", "␣")]
                                .into_iter()
                                .map(|(sep, lbl)| {
                                    let active = self.settings.comment_settings.separator == sep;
                                    let b = Button::new(SharedString::from(format!("s-csep-{lbl}")))
                                        .xsmall()
                                        .label(lbl);
                                    let b = if active { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(move |this, _, window, cx| {
                                        this.settings.comment_settings.separator = sep.to_string();
                                        this.syncing_inputs = true;
                                        this.comment_separator_input.update(cx, |i, cx| {
                                            i.set_value(sep.to_string(), window, cx);
                                        });
                                        this.syncing_inputs = false;
                                        this.commit(cx);
                                    }))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(210.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Comment Prefix:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_prefix_input).small()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(210.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Comment Suffix:"))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.comment_suffix_input).small()),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!(
                                    "Preview: {}",
                                    self.settings
                                        .comment_settings
                                        .format_comment(Some("Take 2"), true, "2026-12-07")
                                        .unwrap_or_else(|| "Take 2".into())
                                )),
                        ),
                )
                .child({
                    let active_df = self.settings.comment_settings.date_format;
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child("Date Format:"))
                        .children(CommentDateFormat::ALL.iter().copied().map(|df| {
                            let b = Button::new(SharedString::from(format!("s-cdf-{df:?}")))
                                .xsmall()
                                .label(df.label());
                            let b = if active_df == df { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.comment_settings.date_format = df;
                                this.commit(cx);
                            }))
                        }))
                })
                .child(design::divider_h())
                .child({
                    let active_tc = self.settings.default_timecode_mode;
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Default Start Timecode (New Files):"),
                                )
                                .children(TimecodeMode::ALL.iter().copied().map(|tm| {
                                    let b = Button::new(SharedString::from(format!("s-dtc-{tm:?}")))
                                        .xsmall()
                                        .label(tm.label());
                                    let b = if active_tc == tm { b.primary() } else { b.ghost() };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.default_timecode_mode = tm;
                                        this.commit(cx);
                                    }))
                                })),
                        )
                        .when(active_tc == TimecodeMode::Manual, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Default Manual Timecode:"),
                                    )
                                    .child(
                                        div()
                                            .w(px(110.0))
                                            .child(Input::new(&self.default_tc_input).xsmall()),
                                    )
                                    .child(
                                        Button::new("s-mtc-apply")
                                            .xsmall()
                                            .outline()
                                            .label("Apply")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let val = this
                                                    .default_tc_input
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                if amc_core::validate_timecode(&val) {
                                                    this.settings.default_manual_timecode = val;
                                                    this.settings_notice = None;
                                                    this.commit(cx);
                                                } else {
                                                    this.settings_notice = Some(
                                                        "Invalid timecode format. Expected HH:MM:SS:FF or HH:MM:SS;FF."
                                                            .into(),
                                                    );
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .children(
                                        [(-250i64, "-10s"), (-25, "-1s"), (-1, "-1f"), (1, "+1f"), (25, "+1s"), (250, "+10s")]
                                            .into_iter()
                                            .map(|(delta, lbl)| {
                                                Button::new(SharedString::from(format!(
                                                    "s-mtc-{lbl}"
                                                )))
                                                .xsmall()
                                                .ghost()
                                                .label(lbl)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if let Some(next) = step_timecode(
                                                        &this.settings.default_manual_timecode,
                                                        delta,
                                                        25.0,
                                                    ) {
                                                        this.settings.default_manual_timecode =
                                                            next.clone();
                                                        this.default_tc_input.update(cx, |i, cx| {
                                                            i.set_value(next, window, cx)
                                                        });
                                                        this.commit(cx);
                                                    }
                                                }))
                                            }),
                                    )
                                    .child(
                                        Button::new("s-mtc-reset")
                                            .xsmall()
                                            .ghost()
                                            .label("01:00:00:00")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let tc = "01:00:00:00".to_string();
                                                this.settings.default_manual_timecode = tc.clone();
                                                this.default_tc_input.update(cx, |i, cx| {
                                                    i.set_value(tc, window, cx)
                                                });
                                                this.commit(cx);
                                            })),
                                    ),
                            )
                        })
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.settings_notice.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(rgba(0x16a34a22))
                        .border_1()
                        .border_color(rgba(0x22c55e55))
                        .text_xs()
                        .text_color(rgb(0x86efac))
                        .child(note),
                )
            })
            .child(metadata_policy_card)
            .child(comments_and_tc_card)
            .child(package_meta_card)
            .into_any_element()
    }

    pub(super) fn render_analytics_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let post = &self.settings.post_conversion;
        let use_src = self.settings.analytics_comparison_use_source_res;
        let ssim2_max = self.settings.analytics_ssimulacra2_max_frames;
        let vmaf_m = self.settings.analytics_vmaf_model.clone();

        let analytics_card = self.section_box(
            "Quality Analytics (PSNR / XPSNR / SSIM / VMAF / SSIMULACRA2)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child({
                            let on = post.auto_analytics_default;
                            let b = Button::new("s-post-auto-analytics")
                                .xsmall()
                                .label(if on {
                                    "Auto Quality Analytics (Default): On"
                                } else {
                                    "Auto Quality Analytics (Default): Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_analytics_default =
                                    !this.settings.post_conversion.auto_analytics_default;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = post.auto_analytics_export_report;
                            let b = Button::new("s-post-analytics-export")
                                .xsmall()
                                .label(if on {
                                    "Save Analytics Sidecar: On"
                                } else {
                                    "Save Analytics Sidecar: Off"
                                });
                            let b = if on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.post_conversion.auto_analytics_export_report =
                                    !this.settings.post_conversion.auto_analytics_export_report;
                                this.commit(cx);
                            }))
                        })
                        .when(post.auto_analytics_export_report, |row| {
                            let cur_fmt = post.auto_analytics_export_format;
                            row.children(
                                amc_core::AnalyticsAutoExportFormat::ALL
                                    .iter()
                                    .copied()
                                    .map(|fmt| {
                                        let b = Button::new(SharedString::from(format!(
                                            "s-post-anfmt-{fmt:?}"
                                        )))
                                        .xsmall()
                                        .label(fmt.label());
                                        let b = if cur_fmt == fmt {
                                            b.primary()
                                        } else {
                                            b.outline()
                                        };
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings
                                                .post_conversion
                                                .auto_analytics_export_format = fmt;
                                            this.commit(cx);
                                        }))
                                    }),
                            )
                        }),
                )
                .child(self.pill_row(
                    "Follow-Up Metrics",
                    PostConversionSettings::ANALYTICS_METRIC_KEYS
                        .iter()
                        .enumerate()
                        .map(|(i, &(key, label))| {
                            let active = post.metric_enabled(key);
                            let b = Button::new(("s-post-metric", i))
                                .xsmall()
                                .label(label);
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.post_conversion.toggle_metric(key);
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Comparison Resolution",
                    vec![
                        {
                            let b = Button::new("s-ana-res-enc").xsmall().label("Encoded");
                            let b = if !use_src { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.analytics_comparison_use_source_res = false;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let b = Button::new("s-ana-res-src").xsmall().label("Source");
                            let b = if use_src { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.analytics_comparison_use_source_res = true;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                .child(self.pill_row(
                    "SSIMULACRA2 Frames",
                    [15usize, 30, 60, 120, 240]
                        .into_iter()
                        .map(|n| {
                            let b = Button::new(SharedString::from(format!("s-ssim2-{n}")))
                                .xsmall()
                                .label(format!("{n}"));
                            let b = if ssim2_max == n { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.analytics_ssimulacra2_max_frames = n;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "VMAF Model",
                    amc_core::VmafModel::ALL
                        .into_iter()
                        .map(|model| {
                            let active = amc_core::VmafModel::from_key(&vmaf_m) == model;
                            let b = Button::new(SharedString::from(format!("s-vmaf-{}", model.version())))
                                .xsmall()
                                .label(model.short_label())
                                .tooltip(model.display_name());
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.analytics_vmaf_model = model.version().to_string();
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child({
                    let model = amc_core::VmafModel::from_key(&vmaf_m);
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{}: {}", model.display_name(), model.description()))
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!(
                            "FFmpeg libvmaf: {}  ·  ssimulacra2 CLI: {}",
                            if self.versions.ffmpeg_vmaf_ok { "available" } else { "not found" },
                            if self.binaries.ssimulacra2.is_some() { "available" } else { "not found" }
                        )),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(analytics_card).into_any_element()
    }

    pub(super) fn render_screenshots_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let shot = &self.settings.screenshot;
        let shot_8 = shot.eight_bit_format;
        let shot_10 = shot.ten_bit_format;
        let shot_hi = shot.high_bit_format;
        let shot_alpha = shot.alpha_handling;
        let screenshot_card = self.section_box(
            "Preview Still-Frame Screenshots",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("8-bit Source:"))
                        .children(ScreenshotFormat::ALL.iter().copied().enumerate().map(|(i, fmt)| {
                            let b = Button::new(("s-shot8", i)).xsmall().label(fmt.label());
                            let b = if shot_8 == fmt { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.eight_bit_format = fmt;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("10-bit Source:"))
                        .children(ScreenshotFormat::ALL.iter().copied().enumerate().map(|(i, fmt)| {
                            let b = Button::new(("s-shot10", i)).xsmall().label(fmt.label());
                            let b = if shot_10 == fmt { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.ten_bit_format = fmt;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("12-bit+ Source:"))
                        .children(ScreenshotFormat::ALL.iter().copied().enumerate().map(|(i, fmt)| {
                            let b = Button::new(("s-shothi", i)).xsmall().label(fmt.label());
                            let b = if shot_hi == fmt { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.high_bit_format = fmt;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(95.0)).text_xs().text_color(muted).child("Alpha Channel:"))
                        .children(ScreenshotAlphaHandling::ALL.iter().copied().enumerate().map(|(i, mode)| {
                            let b = Button::new(("s-shotalpha", i)).xsmall().label(mode.label());
                            let b = if shot_alpha == mode { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.screenshot.alpha_handling = mode;
                                this.commit(cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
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
                                        .child("Screenshot Output Folder"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(
                                            self.settings
                                                .screenshot
                                                .output_dir
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_else(|| {
                                                    format!(
                                                        "Default ({})",
                                                        self.settings.output_dir.display()
                                                    )
                                                }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("s-shot-dir-reveal")
                                        .ghost()
                                        .xsmall()
                                        .label(REVEAL_FOLDER_LABEL)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let dir = this
                                                .settings
                                                .screenshot
                                                .output_dir
                                                .clone()
                                                .unwrap_or_else(|| this.settings.output_dir.clone());
                                            this.reveal_folder(&dir, cx);
                                        })),
                                )
                                .child(
                                    Button::new("s-shot-dir-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder(
                                                "Select Screenshot Folder",
                                                FolderTarget::Screenshot,
                                                cx,
                                            );
                                        })),
                                )
                                .when(self.settings.screenshot.output_dir.is_some(), |el| {
                                    el.child(
                                        Button::new("s-shot-dir-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Use Output Folder")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.screenshot.output_dir = None;
                                                this.commit(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(screenshot_card).into_any_element()
    }

    pub(super) fn render_sync_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let sync_enabled = self.settings.settings_sync_enabled;
        let hist_sync_enabled = self.settings.encode_history_sync_enabled;
        let has_sync_folder = self.settings.settings_sync_folder.is_some();
        let sync_card = self.section_box(
            "Settings Folder Sync (Cloud / Shared Folder)",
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
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().text_xs().text_color(muted).child("Sync Folder"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(
                                            self.settings
                                                .settings_sync_folder
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_else(|| "Not configured".into()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("s-sync-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose Folder…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder(
                                                "Select Settings Sync Folder",
                                                FolderTarget::SettingsSync,
                                                cx,
                                            );
                                        })),
                                )
                                .when(has_sync_folder, |el| {
                                    el.child(
                                        Button::new("s-sync-now")
                                            .primary()
                                            .xsmall()
                                            .label("Sync Now")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let Some(folder) =
                                                    this.settings.settings_sync_folder.clone()
                                                else {
                                                    return;
                                                };
                                                match this.settings.sync_with_folder(&folder) {
                                                    Ok(SettingsSyncOutcome::PushedToSync {
                                                        remote_path,
                                                    }) => {
                                                        this.settings_notice = Some(format!(
                                                            "Exported settings to {}",
                                                            remote_path.display()
                                                        ));
                                                        this.commit(cx);
                                                    }
                                                    Ok(SettingsSyncOutcome::PulledFromSync {
                                                        remote_path,
                                                        backup_path,
                                                    }) => {
                                                        this.pending_sync_inputs = true;
                                                        let bak_note = backup_path
                                                            .map(|b| {
                                                                format!(
                                                                    " (backup: {})",
                                                                    b.display()
                                                                )
                                                            })
                                                            .unwrap_or_default();
                                                        this.settings_notice = Some(format!(
                                                            "Imported newer settings from {}{}",
                                                            remote_path.display(),
                                                            bak_note
                                                        ));
                                                        this.commit_and_redetect(cx);
                                                    }
                                                    Err(err) => {
                                                        this.settings_notice =
                                                            Some(format!("Settings sync failed: {err}"));
                                                        cx.notify();
                                                    }
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("s-sync-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.settings_sync_folder = None;
                                                this.settings.settings_sync_enabled = false;
                                                this.commit(cx);
                                            })),
                                    )
                                })
                        ),
                )
                .when_some(self.settings.settings_last_synced_utc, |el, ts| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Last synced: {}", format_utc_timestamp(ts))),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child({
                            let b = Button::new("s-sync-toggle").xsmall().label(if sync_enabled {
                                "Auto-Sync Enabled: On"
                            } else {
                                "Auto-Sync Enabled: Off"
                            });
                            let b = if sync_enabled { b.primary() } else { b.ghost() };
                            b.disabled(!has_sync_folder).on_click(cx.listener(|this, _, _, cx| {
                                this.settings.settings_sync_enabled =
                                    !this.settings.settings_sync_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("gen-hist-sync-toggle").xsmall().label(
                                if hist_sync_enabled {
                                    "Sync Encode History: On"
                                } else {
                                    "Sync Encode History: Off"
                                },
                            );
                            let b = if hist_sync_enabled {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.disabled(!has_sync_folder).on_click(cx.listener(|this, _, _, cx| {
                                this.settings.encode_history_sync_enabled =
                                    !this.settings.encode_history_sync_enabled;
                                this.refresh_synced_history_devices();
                                this.commit(cx);
                            }))
                        })
                        .when(has_sync_folder && hist_sync_enabled, |el| {
                            el.child(
                                Button::new("gen-hist-sync-now")
                                    .outline()
                                    .xsmall()
                                    .label("Sync History Now")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(folder) =
                                            this.settings.settings_sync_folder.clone()
                                        {
                                            let store = amc_core::EncodeHistoryStore::load();
                                            let (dev_id, host) =
                                                amc_core::local_history_device_identity();
                                            match store.sync_with_folder(&folder, &dev_id, &host) {
                                                Ok((_, devices)) => {
                                                    this.synced_history_devices = devices;
                                                    this.settings_notice = Some(format!(
                                                        "Synced encode history ({} device(s)).",
                                                        this.synced_history_devices.len()
                                                    ));
                                                }
                                                Err(err) => {
                                                    this.settings_notice = Some(format!(
                                                        "Encode history sync failed: {err}"
                                                    ));
                                                }
                                            }
                                            cx.notify();
                                        }
                                    })),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Syncs settings.json with a shared folder (iCloud/Dropbox/Syncthing) using newest modification time and automatic local backup."),
                        ),
                )
                // Synced Encode History Devices management (Swift `HistorySettingsView` parity)
                .when(hist_sync_enabled && !self.synced_history_devices.is_empty(), |el| {
                    let devices = self.synced_history_devices.clone();
                    el.child(
                        div()
                            .p_2()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(format!("Synced History Devices ({})", devices.len())),
                            )
                            .children(devices.into_iter().enumerate().map(|(didx, dev)| {
                                let dev_id = dev.device_id.clone();
                                let dev_name = dev.machine_name.clone();
                                let detail = format!(
                                    "{} encodes · updated {}",
                                    dev.entry_count,
                                    format_utc_timestamp(dev.updated_at_utc)
                                );
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(fg)
                                                    .child(if dev.is_local {
                                                        format!("{dev_name} (This Machine)")
                                                    } else {
                                                        dev_name.clone()
                                                    }),
                                            )
                                            .child(div().text_color(muted).child(detail)),
                                    )
                                    .when(!dev.is_local, |row| {
                                        row.child(
                                            Button::new(("s-hist-rm-dev", didx))
                                                .ghost()
                                                .xsmall()
                                                .label("Remove")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(folder) =
                                                        this.settings.settings_sync_folder.clone()
                                                        && let Ok(removed) =
                                                            amc_core::EncodeHistoryStore::remove_synced_device(
                                                                &folder, &dev_id,
                                                            )
                                                    {
                                                        this.settings_notice = Some(if removed {
                                                            format!(
                                                                "Removed synced device \"{dev_name}\" from sync folder."
                                                            )
                                                        } else {
                                                            format!(
                                                                "Device \"{dev_name}\" was already removed."
                                                            )
                                                        });
                                                        this.refresh_synced_history_devices();
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                    })
                            })),
                    )
                })
                .into_any_element(),
            cx,
        );

        // Swift parity: Manual Backup section of the Sync pane (SyncSettingsView.swift:122-145).
        let backup_card = self.section_box(
            "Manual Backup",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .child(
                            Button::new("export-settings-snap")
                                .outline()
                                .xsmall()
                                .label("Export Settings…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.export_settings_snapshot_dialog(cx);
                                })),
                        )
                        .child(
                            Button::new("import-settings-snap")
                                .outline()
                                .xsmall()
                                .label("Import Settings…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.import_settings_snapshot_dialog(cx);
                                })),
                        )
                        .child(
                            Button::new("s-sync-backups")
                                .ghost()
                                .xsmall()
                                .label(if cfg!(target_os = "macos") {
                                    "Reveal Backups in Finder"
                                } else {
                                    "Show Backups in File Manager"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(backup_dir) = AppSettings::backups_dir() {
                                        this.reveal_folder(&backup_dir, cx);
                                    }
                                })),
                        ),
                )
                .child(div().text_xs().text_color(muted).child(
                    "Export a settings file you can keep as a backup or import on another computer. \
                     The app also keeps automatic local backups before applying any incoming settings; \
                     open the backups folder and use Import Settings… to roll back.",
                ))
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.settings_notice.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(rgba(0x16a34a22))
                        .border_1()
                        .border_color(rgba(0x22c55e55))
                        .text_xs()
                        .text_color(rgb(0x86efac))
                        .child(note),
                )
            })
            .child(sync_card)
            .child(backup_card)
            .into_any_element()
    }

    pub(super) fn render_screen_capture_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        // Screen Capture Defaults Card (Swift ScreenCaptureSettingsView parity)
        let cap_preset = self.settings.capture.preset;
        let cap_fps = self.settings.capture.frame_rate;
        let cap_cs = self.settings.capture.color_space;
        let cap_ac = self.settings.capture.audio_codec;
        let cap_sys_audio = self.settings.capture.include_system_audio;
        let cap_mic = self.settings.capture.include_microphone;
        let cap_auto_stop = self.settings.capture.auto_stop_seconds;
        let cap_hide_cursor = self.settings.capture.hide_cursor;
        let cap_auto_enq = self.settings.capture.auto_enqueue;
        let capture_card = self.section_box(
            "Screen Capture Defaults",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Default Capture Preset",
                    CapturePreset::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let b = Button::new(SharedString::from(format!("s-cap-p-{p:?}")))
                                .xsmall()
                                .label(p.short_label());
                            let b = if cap_preset == p { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.preset = p;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Default Frame Rate",
                    CaptureFrameRate::ALL
                        .iter()
                        .copied()
                        .map(|fr| {
                            let b = Button::new(SharedString::from(format!("s-cap-fr-{fr:?}")))
                                .xsmall()
                                .label(fr.label());
                            let b = if cap_fps == fr { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.frame_rate = fr;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Color Space",
                    amc_core::CaptureColorSpace::ALL
                        .iter()
                        .copied()
                        .map(|cs| {
                            let b = Button::new(SharedString::from(format!("s-cap-cs-{cs:?}")))
                                .xsmall()
                                .label(cs.short_label());
                            let b = if cap_cs == cs { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.color_space = cs;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Audio Codec",
                    amc_core::CaptureAudioCodec::ALL
                        .iter()
                        .copied()
                        .map(|ac| {
                            let b = Button::new(SharedString::from(format!("s-cap-ac-{ac:?}")))
                                .xsmall()
                                .label(ac.label());
                            let b = if cap_ac == ac { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.capture.audio_codec = ac;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Default Auto-Stop",
                    [
                        (None, "Unlimited"),
                        (Some(300u64), "5m"),
                        (Some(900), "15m"),
                        (Some(1800), "30m"),
                        (Some(3600), "60m"),
                    ]
                    .into_iter()
                    .map(|(secs, lbl)| {
                        let b = Button::new(SharedString::from(format!("s-cap-as-{lbl}")))
                            .xsmall()
                            .label(lbl);
                        let b = if cap_auto_stop == secs {
                            b.primary()
                        } else {
                            b.ghost()
                        };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.capture.auto_stop_seconds = secs;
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
                        .child({
                            let b = Button::new("s-cap-sys-aud").xsmall().label(if cap_sys_audio {
                                "System Audio: On"
                            } else {
                                "System Audio: Off"
                            });
                            let b = if cap_sys_audio { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.include_system_audio =
                                    !this.settings.capture.include_system_audio;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-cap-mic").xsmall().label(if cap_mic {
                                "Microphone: On"
                            } else {
                                "Microphone: Off"
                            });
                            let b = if cap_mic { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.include_microphone =
                                    !this.settings.capture.include_microphone;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-cap-cursor").xsmall().label(if cap_hide_cursor {
                                "Hide Cursor: On"
                            } else {
                                "Hide Cursor: Off"
                            });
                            let b = if cap_hide_cursor { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.hide_cursor =
                                    !this.settings.capture.hide_cursor;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-cap-enq").xsmall().label(if cap_auto_enq {
                                "Auto-Enqueue Captures: On"
                            } else {
                                "Auto-Enqueue Captures: Off"
                            });
                            let b = if cap_auto_enq { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.capture.auto_enqueue =
                                    !this.settings.capture.auto_enqueue;
                                this.commit(cx);
                            }))
                        }),
                )
                .into_any_element(),
            cx,
        );

        // Swift parity: Output Folder section with Show / Change / Reset (ScreenCaptureSettingsView.swift:92-128).
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let capture_dir = self.capture_output_dir();
        let capture_dir_is_custom = self
            .settings
            .capture
            .output_dir
            .as_ref()
            .is_some_and(|p| !p.as_os_str().is_empty());
        let capture_folder_card = self.section_box(
            "Output Folder",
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
                        .child(div().text_xs().text_color(muted).child("Capture Output Folder"))
                        .child(
                            div()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(fg)
                                .child(if capture_dir_is_custom {
                                    capture_dir.display().to_string()
                                } else {
                                    format!("Default ({})", capture_dir.display())
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("s-cap-dir-reveal")
                                .ghost()
                                .xsmall()
                                .label(REVEAL_FOLDER_LABEL)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let dir = this.capture_output_dir();
                                    this.reveal_folder(&dir, cx);
                                })),
                        )
                        .child(
                            Button::new("s-cap-dir-pick")
                                .outline()
                                .xsmall()
                                .label("Choose…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_folder(
                                        "Choose Screen Capture Output Folder",
                                        FolderTarget::Capture,
                                        cx,
                                    );
                                })),
                        )
                        .when(capture_dir_is_custom, |el| {
                            el.child(
                                Button::new("s-cap-dir-reset")
                                    .ghost()
                                    .xsmall()
                                    .label("Reset to Default")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.capture.output_dir = None;
                                        this.commit(cx);
                                    })),
                            )
                        }),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(capture_card)
            .child(capture_folder_card)
            .into_any_element()
    }

    pub(crate) fn export_settings_snapshot_dialog(&mut self, cx: &mut Context<Self>) {
        let json = match self.settings.export_snapshot_json() {
            Ok(j) => j,
            Err(e) => {
                self.settings_notice = Some(format!("Export failed: {e}"));
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Export Settings Backup")
                        .set_file_name("aagedal-settings-backup.json")
                        .add_filter("Settings Backup", &["json", "toml"])
                        .save_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path_bg, json) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.settings_notice = Some(match res {
                        Ok(()) => format!("Exported settings backup to {}", path.display()),
                        Err(e) => format!("Failed to write settings backup: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn import_settings_snapshot_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Import Settings Backup")
                        .add_filter("Settings Backup", &["json", "toml"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        std::fs::read_to_string(&path_bg)
                            .map_err(|e| e.to_string())
                            .and_then(|raw| AppSettings::import_snapshot(&raw))
                    })
                    .await;
                let _ = this.update(cx, |view, cx| match res {
                    Ok(mut restored) => {
                        // Protect machine-local binary paths, AI model paths, local folders, and
                        // platform hardware acceleration so imported backups cannot hijack executed binaries.
                        restored.preserve_machine_local_overrides_from(&view.settings);
                        view.settings = restored;
                        view.pending_sync_inputs = true;
                        view.settings_notice = Some(format!(
                            "Imported settings backup from {} (local binary/folder overrides preserved).",
                            path.display()
                        ));
                        view.commit_and_redetect(cx);
                    }
                    Err(e) => {
                        view.settings_notice = Some(format!("Settings import failed: {e}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

}

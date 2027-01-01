use super::*;

impl SettingsView {
    pub(super) fn render_watch_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let active = self.settings.watch_folder_enabled;
        let auto = self.settings.watch_folder_auto_convert;
        let sub = self.settings.watch_folder_include_subfolders;
        let ret_days = self.settings.watch_folder_ledger_retention_days;
        let folder_str = self
            .settings
            .watch_folder_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not configured".to_string());

        let watch_card = self.section_box(
            "Automated Watch Folder",
            div()
                .flex()
                .flex_col()
                .gap_3()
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
                                .child(div().text_xs().text_color(muted).child("Watched Directory"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(folder_str),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("sw-pick")
                                        .outline()
                                        .xsmall()
                                        .label("Choose Folder…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_folder("Select Watch Folder", FolderTarget::Watch, cx);
                                        })),
                                )
                                .when_some(self.settings.watch_folder_path.clone(), |el, dir| {
                                    el.child(
                                        Button::new("sw-reveal")
                                            .ghost()
                                            .xsmall()
                                            .label("Reveal")
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                crate::reveal_path_on_disk(&dir);
                                            })),
                                    )
                                    .child(
                                        Button::new("sw-clear")
                                            .ghost()
                                            .xsmall()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.watch_folder_path = None;
                                                this.settings.watch_folder_enabled = false;
                                                this.watch_warning = None;
                                                this.commit(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .when_some(self.watch_warning.clone(), |el, warn| {
                    el.child(div().text_xs().text_color(rgb(0xfca5a5)).child(warn))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child({
                            let b = Button::new("sw-enable").xsmall().label(if active {
                                "Watch Mode: Enabled"
                            } else {
                                "Watch Mode: Disabled"
                            });
                            let b = if active { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let Some(dir) = this.settings.watch_folder_path.as_ref() else {
                                    this.watch_warning =
                                        Some("Choose a watch folder first.".into());
                                    cx.notify();
                                    return;
                                };
                                if *dir == this.settings.output_dir {
                                    this.watch_warning = Some(
                                        "Watch folder cannot be the same as the output folder."
                                            .into(),
                                    );
                                    this.settings.watch_folder_enabled = false;
                                    this.commit(cx);
                                    return;
                                }
                                this.watch_warning = None;
                                this.settings.watch_folder_enabled =
                                    !this.settings.watch_folder_enabled;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("sw-auto").xsmall().label(if auto {
                                "Auto-Convert: On"
                            } else {
                                "Auto-Convert: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_auto_convert =
                                    !this.settings.watch_folder_auto_convert;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("sw-subfolders").xsmall().label(if sub {
                                "Include Subfolders: On"
                            } else {
                                "Include Subfolders: Off"
                            });
                            let b = if sub { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_include_subfolders =
                                    !this.settings.watch_folder_include_subfolders;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let pres = self.settings.watch_folder_preserve_subfolders;
                            let b = Button::new("sw-preserve-sub").xsmall().label(if pres {
                                "Preserve Subfolders in Output: On"
                            } else {
                                "Preserve Subfolders in Output: Off"
                            });
                            let b = if pres { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_preserve_subfolders =
                                    !this.settings.watch_folder_preserve_subfolders;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(self.pill_row(
                    "File Settling Time",
                    [2u64, 3, 5, 10, 15]
                        .into_iter()
                        .map(|secs| {
                            let active = self.settings.watch_folder_settling_secs == secs;
                            let b = Button::new(SharedString::from(format!("sw-settle-{secs}")))
                                .xsmall()
                                .label(format!("{secs}s"));
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.watch_folder_settling_secs = secs;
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
                            let on = self.settings.watch_folder_activate_on_launch;
                            let b = Button::new("sw-on-launch").xsmall().label(if on {
                                "Activate on Launch: On"
                            } else {
                                "Activate on Launch: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_activate_on_launch =
                                    !this.settings.watch_folder_activate_on_launch;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let on = self.settings.watch_folder_keep_awake;
                            let b = Button::new("sw-keep-awake").xsmall().label(if on {
                                "Keep Awake While Watching: On"
                            } else {
                                "Keep Awake While Watching: Off"
                            });
                            let b = if on { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_keep_awake =
                                    !this.settings.watch_folder_keep_awake;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(self.pill_row(
                    "Ignore Files Older Than",
                    {
                        let legacy_ign = self.settings.watch_folder_ignore_older_value == 0
                            && self.settings.watch_folder_ignore_older_days > 0;
                        let ign_unit = if legacy_ign {
                            amc_core::WatchFolderDurationUnit::Days
                        } else {
                            self.settings.watch_folder_ignore_older_unit
                        };
                        let ign_val = if self.settings.watch_folder_ignore_older_value > 0 {
                            self.settings.watch_folder_ignore_older_value
                        } else if legacy_ign {
                            self.settings.watch_folder_ignore_older_days
                        } else {
                            0
                        };
                        let vals: &[u32] = match ign_unit {
                            amc_core::WatchFolderDurationUnit::Minutes => &[0, 15, 30, 60, 120],
                            amc_core::WatchFolderDurationUnit::Hours => &[0, 1, 6, 12, 24, 48],
                            amc_core::WatchFolderDurationUnit::Days => &[0, 1, 3, 7, 30],
                        };
                        vals.iter()
                            .copied()
                            .map(|v| {
                                let active = ign_val == v;
                                let lbl = if v == 0 {
                                    "Off".to_string()
                                } else {
                                    format!("{v}{}", ign_unit.short_label())
                                };
                                let b = Button::new(SharedString::from(format!("sw-ign-{v}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.watch_folder_ignore_older_value = v;
                                    if this.settings.watch_folder_ignore_older_unit
                                        == amc_core::WatchFolderDurationUnit::Days
                                    {
                                        this.settings.watch_folder_ignore_older_days = v;
                                    } else {
                                        this.settings.watch_folder_ignore_older_days = 0;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain(amc_core::WatchFolderDurationUnit::ALL.iter().copied().map(
                                |u| {
                                    let b = Button::new(SharedString::from(format!(
                                        "sw-ign-u-{u:?}"
                                    )))
                                    .xsmall()
                                    .label(u.label());
                                    let b = if ign_unit == u {
                                        b.outline()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.watch_folder_ignore_older_unit = u;
                                        if this.settings.watch_folder_ignore_older_value == 0
                                            && this.settings.watch_folder_ignore_older_days > 0
                                        {
                                            this.settings.watch_folder_ignore_older_value =
                                                this.settings.watch_folder_ignore_older_days;
                                            this.settings.watch_folder_ignore_older_days = 0;
                                        }
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                },
                            ))
                            .collect()
                    },
                    cx,
                ))
                .child(self.pill_row(
                    "Auto-Delete Source After",
                    {
                        let legacy_del = self.settings.watch_folder_delete_source_value == 0
                            && self.settings.watch_folder_delete_source_days > 0;
                        let del_unit = if legacy_del {
                            amc_core::WatchFolderDurationUnit::Days
                        } else {
                            self.settings.watch_folder_delete_source_unit
                        };
                        let del_val = if self.settings.watch_folder_delete_source_value > 0 {
                            self.settings.watch_folder_delete_source_value
                        } else if legacy_del {
                            self.settings.watch_folder_delete_source_days
                        } else {
                            0
                        };
                        let vals: &[u32] = match del_unit {
                            amc_core::WatchFolderDurationUnit::Minutes => &[0, 30, 60, 120],
                            amc_core::WatchFolderDurationUnit::Hours => &[0, 1, 6, 24, 48],
                            amc_core::WatchFolderDurationUnit::Days => &[0, 1, 7, 14, 30],
                        };
                        vals.iter()
                            .copied()
                            .map(|v| {
                                let active = del_val == v;
                                let lbl = if v == 0 {
                                    "Never".to_string()
                                } else {
                                    format!("{v}{}", del_unit.short_label())
                                };
                                let b = Button::new(SharedString::from(format!("sw-delsrc-{v}")))
                                    .xsmall()
                                    .label(lbl);
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.watch_folder_delete_source_value = v;
                                    if this.settings.watch_folder_delete_source_unit
                                        == amc_core::WatchFolderDurationUnit::Days
                                    {
                                        this.settings.watch_folder_delete_source_days = v;
                                    } else {
                                        this.settings.watch_folder_delete_source_days = 0;
                                    }
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .chain(amc_core::WatchFolderDurationUnit::ALL.iter().copied().map(
                                |u| {
                                    let b = Button::new(SharedString::from(format!(
                                        "sw-delsrc-u-{u:?}"
                                    )))
                                    .xsmall()
                                    .label(u.label());
                                    let b = if del_unit == u {
                                        b.outline()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.watch_folder_delete_source_unit = u;
                                        if this.settings.watch_folder_delete_source_value == 0
                                            && this.settings.watch_folder_delete_source_days > 0
                                        {
                                            this.settings.watch_folder_delete_source_value =
                                                this.settings.watch_folder_delete_source_days;
                                            this.settings.watch_folder_delete_source_days = 0;
                                        }
                                        this.commit(cx);
                                    }))
                                    .into_any_element()
                                },
                            ))
                            .collect()
                    },
                    cx,
                ))
                .child(self.pill_row(
                    "Import Ledger Retention",
                    [1u32, 7, 14, 30]
                        .into_iter()
                        .map(|days| {
                            let b = Button::new(SharedString::from(format!("sw-ret-{days}")))
                                .xsmall()
                                .label(format!("{days}d"));
                            let b = if ret_days == days {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.watch_folder_ledger_retention_days = days;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .chain(std::iter::once(
                            Button::new("sw-forget-ledger")
                                .outline()
                                .xsmall()
                                .label("Forget Imported Files")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::ForgetWatchLedger);
                                }))
                                .into_any_element(),
                        ))
                        .collect(),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Files are stability-checked across two scans and remembered in a persistent import ledger (keyed by size & mtime) across restarts. Replaced or rewritten files are re-imported automatically; nested output folders are skipped."),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(watch_card)
            .into_any_element()
    }

    pub(super) fn render_downloads_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let dl_folder_card = self.section_box(
            "Download Location",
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
                                .child("Web Downloads Folder (yt-dlp)"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(fg)
                                .child(self.settings.download_dir.display().to_string()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("reveal-dl-dir")
                                .ghost()
                                .xsmall()
                                .label(REVEAL_FOLDER_LABEL)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let dir = this.settings.download_dir.clone();
                                    this.reveal_folder(&dir, cx);
                                })),
                        )
                        .child(
                            Button::new("set-dl-dir")
                                .outline()
                                .xsmall()
                                .label("Choose…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_folder(
                                        "Select Web Download Folder",
                                        FolderTarget::Download,
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let ytdlp_card = self.section_box(
            "Web Downloader (yt-dlp)",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Default Quality",
                    YtDlpQuality::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let b = Button::new(SharedString::from(format!("si-ytq-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let b = if self.settings.ytdlp_quality == q {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.ytdlp_quality = q;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Browser Cookies",
                    YtDlpCookieSource::ALL
                        .iter()
                        .copied()
                        .map(|src| {
                            let b = Button::new(SharedString::from(format!("si-ytc-{src:?}")))
                                .xsmall()
                                .label(src.label());
                            let b = if self.settings.ytdlp_cookie_source == src {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.ytdlp_cookie_source = src;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .when(self.settings.ytdlp_cookie_source != YtDlpCookieSource::None, |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(150.0)).text_xs().text_color(muted).child("Browser Profile"))
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.ytdlp_cookie_profile_input).small()),
                            ),
                    )
                })
                .child(self.pill_row(
                    "Filename Safety",
                    YtDlpFilenameRestrictionMode::ALL
                        .iter()
                        .copied()
                        .map(|mode| {
                            let b = Button::new(SharedString::from(format!("si-ytfn-{mode:?}")))
                                .xsmall()
                                .label(mode.label());
                            let b = if self.settings.ytdlp_filename_restriction == mode {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.ytdlp_filename_restriction = mode;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Behavior & Safety",
                    vec![
                        {
                            let auto = self.settings.ytdlp_auto_enqueue;
                            let b = Button::new("si-yt-auto").xsmall().label(if auto {
                                "Auto-Add to Convert Queue: On"
                            } else {
                                "Auto-Add to Convert Queue: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_auto_enqueue = !this.settings.ytdlp_auto_enqueue;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let ae = self.settings.ytdlp_auto_encode;
                            let b = Button::new("si-yt-autoenc").xsmall().label(if ae {
                                "Auto-Encode: On"
                            } else {
                                "Auto-Encode: Off"
                            });
                            let b = if ae { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_auto_encode = !this.settings.ytdlp_auto_encode;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let au = self.settings.ytdlp_auto_upload;
                            let b = Button::new("si-yt-autoup").xsmall().label(if au {
                                "Auto-Upload: On"
                            } else {
                                "Auto-Upload: Off"
                            });
                            let b = if au { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_auto_upload = !this.settings.ytdlp_auto_upload;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let ka = self.settings.ytdlp_keep_awake_while_waiting;
                            let b = Button::new("si-yt-awake").xsmall().label(if ka {
                                "Keep Awake (Scheduled): On"
                            } else {
                                "Keep Awake (Scheduled): Off"
                            });
                            let b = if ka { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_keep_awake_while_waiting =
                                    !this.settings.ytdlp_keep_awake_while_waiting;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let gr = self.settings.ytdlp_growing_file_recording;
                            let b = Button::new("si-yt-grow").xsmall().label(if gr {
                                "Growing-File Recording: On"
                            } else {
                                "Growing-File Recording: Off"
                            });
                            let b = if gr { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_growing_file_recording =
                                    !this.settings.ytdlp_growing_file_recording;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let prefer_rs = self.settings.prefer_ytdlp_rs;
                            let b = Button::new("si-yt-rs").xsmall().label(if prefer_rs {
                                "Prefer yt-dlp-rs Router: On"
                            } else {
                                "Prefer yt-dlp-rs Router: Off"
                            });
                            let b = if prefer_rs { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.prefer_ytdlp_rs = !this.settings.prefer_ytdlp_rs;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let allow_lan = self.settings.ytdlp_allow_private_network;
                            let b = Button::new("si-yt-lan").xsmall().label(if allow_lan {
                                "Allow Private/LAN URLs: On"
                            } else {
                                "Allow Private/LAN URLs: Blocked"
                            });
                            let b = if allow_lan { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.ytdlp_allow_private_network =
                                    !this.settings.ytdlp_allow_private_network;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                // yt-dlp binary auto-download / update row
                .child(self.pill_row(
                    "yt-dlp Binary",
                    vec![
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded(design::radius::SM)
                            .bg(if self.binaries.yt_dlp.is_some() {
                                design::chip::GREEN.bg
                            } else {
                                design::chip::NEUTRAL.bg
                            })
                            .text_xs()
                            .text_color(if self.binaries.yt_dlp.is_some() {
                                Hsla::from(design::chip::GREEN.fg)
                            } else {
                                muted
                            })
                            .child(
                                self.binaries
                                    .yt_dlp
                                    .as_ref()
                                    .map(|p| format!("Detected: {}", p.display()))
                                    .unwrap_or_else(|| {
                                        "Not installed (auto-downloads on first use)".into()
                                    }),
                            )
                            .into_any_element(),
                        Button::new("si-ytdlp-dl")
                            .primary()
                            .xsmall()
                            .disabled(self.tool_dl_active.is_some())
                            .label(if self.tool_dl_active == Some(ManagedTool::YtDlp) {
                                "Downloading…"
                            } else if self.binaries.yt_dlp.is_some() {
                                "Update yt-dlp"
                            } else {
                                "Download yt-dlp"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_managed_tool_download(ManagedTool::YtDlp, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-ytdlp-pick")
                            .outline()
                            .xsmall()
                            .label("Override…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_binary_override("yt-dlp", BinaryOverrideTarget::YtDlp, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-ytdlp-reset")
                            .ghost()
                            .xsmall()
                            .disabled(self.settings.ytdlp_path_override.is_none())
                            .label("Reset")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_binary_override(BinaryOverrideTarget::YtDlp, None, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-ytdlp-remove-managed")
                            .ghost()
                            .xsmall()
                            .disabled(
                                self.tool_dl_active.is_some()
                                    || !crate::cached_path_exists(
                                        &amc_media::managed_tools_dir()
                                            .join(ManagedTool::YtDlp.binary_name()),
                                    ),
                            )
                            .label("Remove Managed")
                            .on_click(cx.listener(|this, _, _, cx| {
                                match remove_managed_tool(ManagedTool::YtDlp) {
                                    Ok(true) => {
                                        this.tool_dl_error = None;
                                        this.tool_dl_status =
                                            Some("Removed managed yt-dlp binary.".into());
                                        cx.emit(SettingsEvent::RedetectBinaries);
                                    }
                                    Ok(false) => {
                                        this.tool_dl_status =
                                            Some("No managed yt-dlp binary installed.".into());
                                    }
                                    Err(err) => {
                                        this.tool_dl_error =
                                            Some(format!("Failed to remove yt-dlp: {err}"));
                                    }
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ],
                    cx,
                ))
                .child(self.render_managed_tool_versions(ManagedTool::YtDlp, cx))
                // Deno JS Runtime management row (Swift YTDLPSettingsView parity)
                .child(self.pill_row(
                    "Deno JS Runtime",
                    vec![
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded(design::radius::SM)
                            .bg(if self.binaries.deno.is_some() {
                                design::chip::GREEN.bg
                            } else {
                                design::chip::NEUTRAL.bg
                            })
                            .text_xs()
                            .text_color(if self.binaries.deno.is_some() {
                                Hsla::from(design::chip::GREEN.fg)
                            } else {
                                muted
                            })
                            .child(
                                self.binaries
                                    .deno
                                    .as_ref()
                                    .map(|p| format!("Detected: {}", p.display()))
                                    .unwrap_or_else(|| {
                                        "Not installed (auto-downloads for YouTube JS challenges)"
                                            .into()
                                    }),
                            )
                            .into_any_element(),
                        Button::new("si-deno-dl")
                            .primary()
                            .xsmall()
                            .disabled(self.tool_dl_active.is_some())
                            .label(if self.tool_dl_active == Some(ManagedTool::Deno) {
                                "Downloading…"
                            } else if self.binaries.deno.is_some() {
                                "Update Deno"
                            } else {
                                "Download Deno"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_managed_tool_download(ManagedTool::Deno, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-deno-pick")
                            .outline()
                            .xsmall()
                            .label("Override…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_binary_override("deno", BinaryOverrideTarget::Deno, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-deno-reset")
                            .ghost()
                            .xsmall()
                            .disabled(self.settings.deno_path_override.is_none())
                            .label("Reset")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_binary_override(BinaryOverrideTarget::Deno, None, cx);
                            }))
                            .into_any_element(),
                        Button::new("si-deno-remove-managed")
                            .ghost()
                            .xsmall()
                            .disabled(
                                self.tool_dl_active.is_some()
                                    || !crate::cached_path_exists(
                                        &amc_media::managed_tools_dir()
                                            .join(ManagedTool::Deno.binary_name()),
                                    ),
                            )
                            .label("Remove Managed")
                            .on_click(cx.listener(|this, _, _, cx| {
                                match remove_managed_tool(ManagedTool::Deno) {
                                    Ok(true) => {
                                        this.tool_dl_error = None;
                                        this.tool_dl_status =
                                            Some("Removed managed Deno binary.".into());
                                        cx.emit(SettingsEvent::RedetectBinaries);
                                    }
                                    Ok(false) => {
                                        this.tool_dl_status =
                                            Some("No managed Deno binary installed.".into());
                                    }
                                    Err(err) => {
                                        this.tool_dl_error =
                                            Some(format!("Failed to remove Deno: {err}"));
                                    }
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ],
                    cx,
                ))
                .child(self.render_managed_tool_versions(ManagedTool::Deno, cx))
                .child(self.render_ytdlp_rs_row(cx))
                .child(self.render_managed_tool_versions(ManagedTool::YtDlpRs, cx))
                .when_some(self.tool_dl_status.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(rgb(0x93c5fd)).child(msg))
                })
                .when_some(self.tool_dl_error.clone(), |el, err| {
                    el.child(div().text_xs().text_color(rgb(0xfca5a5)).child(err))
                })
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(dl_folder_card)
            .child(ytdlp_card)
            .into_any_element()
    }

    pub(super) fn render_upload_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let rclone_card = self.section_box(
            "Cloud Delivery & Upload Profiles (rclone / FTP / SFTP / SMB / S3)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.pill_row(
                    "Active Profile",
                    std::iter::once({
                        let is_legacy = self.settings.rclone.active_profile_id.is_none();
                        let b = Button::new("si-rcprof-legacy")
                            .xsmall()
                            .label("Default rclone Remote");
                        let b = if is_legacy { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.rclone.active_profile_id = None;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .chain(self.settings.rclone.profiles.iter().map(|p| {
                        let pid = p.id;
                        let is_act = self.settings.rclone.active_profile_id == Some(pid);
                        let b = Button::new(SharedString::from(format!("si-rcprof-{pid}")))
                            .xsmall()
                            .label(p.display_label());
                        let b = if is_act { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.rclone.active_profile_id = Some(pid);
                            this.pending_sync_inputs = true;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }))
                    .chain(UploadBackendType::ALL.iter().copied().map(|bt| {
                        Button::new(SharedString::from(format!("si-rcadd-{bt:?}")))
                            .outline()
                            .xsmall()
                            .label(format!("+ {}", bt.label()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let prof = UploadProfile::new_for_backend(bt);
                                let pid = prof.id;
                                this.settings.rclone.profiles.push(prof);
                                this.settings.rclone.active_profile_id = Some(pid);
                                this.pending_sync_inputs = true;
                                this.commit(cx);
                            }))
                            .into_any_element()
                    }))
                    .chain(std::iter::once(
                        Button::new("si-rc-fz-import")
                            .outline()
                            .xsmall()
                            .label("Import FileZilla XML…")
                            .on_click(cx.listener(|_this, _, _, cx| {
                                cx.spawn(async move |this, cx| {
                                    let picked = cx
                                        .background_executor()
                                        .spawn(async move {
                                            rfd::FileDialog::new()
                                                .set_title("Import FileZilla XML (sitemanager.xml)")
                                                .add_filter("FileZilla XML", &["xml"])
                                                .pick_file()
                                        })
                                        .await;
                                    let Some(path) = picked else {
                                        return;
                                    };
                                    let parsed = cx
                                        .background_executor()
                                        .spawn(async move {
                                            let raw = std::fs::read_to_string(&path)
                                                .map_err(|e| e.to_string())?;
                                            parse_filezilla_sites(&raw)
                                        })
                                        .await;
                                    let _ = this.update(cx, |view, cx| match parsed {
                                        Ok(sites) => {
                                            // Let the user pick sites first (Swift FileZillaImportSheet).
                                            view.filezilla_selected_ids = sites
                                                .iter()
                                                .filter(|s| s.status.can_import())
                                                .map(|s| s.id)
                                                .collect();
                                            view.filezilla_review_sites = Some(sites);
                                            view.rclone_test_status = None;
                                            cx.notify();
                                        }
                                        Err(err) => {
                                            view.rclone_test_status = Some(Err(err));
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            }))
                            .into_any_element(),
                    ))
                    .collect(),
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
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!(
                                    "Destination: {}",
                                    self.settings
                                        .rclone
                                        .effective_destination_preview()
                                        .unwrap_or_else(|| self
                                            .settings
                                            .rclone
                                            .configuration_hint()
                                            .unwrap_or_else(|| "Not configured".to_string()))
                                )),
                        )
                        .child(
                            Button::new("si-rc-test")
                                .outline()
                                .xsmall()
                                .disabled(self.rclone_testing)
                                .label(if self.rclone_testing {
                                    "Testing…"
                                } else {
                                    "Test Connection"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let Some(rc_bin) = this.binaries.rclone.clone() else {
                                        this.rclone_test_status =
                                            Some(Err("rclone binary not found.".into()));
                                        cx.notify();
                                        return;
                                    };
                                    let cfg = this.settings.rclone.clone();
                                    this.rclone_testing = true;
                                    this.rclone_test_status = None;
                                    cx.notify();
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move {
                                                test_rclone_connection(&rc_bin, &cfg)
                                                    .map_err(|e| e.to_string())
                                            })
                                            .await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.rclone_testing = false;
                                            view.rclone_test_status = Some(res);
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                        ),
                )
                .when_some(self.rclone_test_status.clone(), |el, res| {
                    let (ok, msg) = match res {
                        Ok(m) => (true, m),
                        Err(e) => (false, e),
                    };
                    el.child(
                        div()
                            .text_xs()
                            .text_color(if ok { rgb(0x86efac) } else { rgb(0xfca5a5) })
                            .child(msg),
                    )
                })
                .when(self.settings.rclone.active_profile().is_none(), |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(150.0)).text_xs().text_color(muted).child("Remote & Folder"))
                            .child(div().w(px(180.0)).child(Input::new(&self.rclone_remote_input).small()))
                            .child(div().text_sm().text_color(muted).child(":"))
                            .child(div().flex_1().child(Input::new(&self.rclone_path_input).small())),
                    )
                })
                .when_some(self.settings.rclone.active_profile().cloned(), |el, prof| {
                    let bt = prof.backend;
                    let pid = prof.id;
                    let is_s3 = bt == UploadBackendType::S3;
                    let is_ftp = bt == UploadBackendType::Ftp;
                    let is_sftp = bt == UploadBackendType::Sftp;
                    let is_smb = bt == UploadBackendType::Smb;
                    let is_rc = bt == UploadBackendType::RcloneRemote;
                    let sftp_key = prof
                        .sftp_key_file
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    let sftp_using_key = !sftp_key.is_empty();
                    let sftp_key_valid = !sftp_key.is_empty()
                        && crate::cached_path_exists(std::path::Path::new(&sftp_key));
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().secondary)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().w(px(120.0)).text_xs().text_color(muted).child("Profile Name"))
                                    .child(div().flex_1().child(Input::new(&self.rc_prof_name_input).small()))
                                    .child(
                                        Button::new("si-rcprof-del")
                                            .danger()
                                            .xsmall()
                                            .label("Delete Profile")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.rclone.profiles.retain(|p| p.id != pid);
                                                this.settings.rclone.active_profile_id =
                                                    this.settings.rclone.profiles.first().map(|p| p.id);
                                                this.pending_sync_inputs = true;
                                                this.commit(cx);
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
                                            .w(px(120.0))
                                            .text_xs()
                                            .text_color(muted)
                                            .child(if is_s3 {
                                                "Bucket & Region"
                                            } else if is_rc {
                                                "rclone Remote"
                                            } else {
                                                "Server & Port"
                                            }),
                                    )
                                    .child(div().flex_1().child(Input::new(&self.rc_prof_server_input).small()))
                                    .when(!is_rc, |el| {
                                        el.child(div().w(px(110.0)).child(Input::new(&self.rc_prof_port_input).small()))
                                    })
                                    .when(is_ftp, |el| {
                                        let ftps = prof.use_ftps;
                                        let b = Button::new("si-rcprof-ftps")
                                            .xsmall()
                                            .label(if ftps { "FTPS: On" } else { "FTPS: Off" });
                                        let b = if ftps { b.primary() } else { b.outline() };
                                        el.child(b.on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(p) = this.settings.rclone.active_profile_mut() {
                                                p.use_ftps = !p.use_ftps;
                                                this.commit(cx);
                                            }
                                        })))
                                    }),
                            )
                            .when(is_sftp, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().w(px(120.0)).text_xs().text_color(muted).child("SFTP Auth"))
                                        .child({
                                            let b = Button::new("si-sftp-pass").xsmall().label("Password");
                                            let b = if !sftp_using_key { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(p) = this.settings.rclone.active_profile_mut() {
                                                    p.sftp_key_file = None;
                                                    this.pending_sync_inputs = true;
                                                    this.commit(cx);
                                                }
                                            }))
                                        })
                                        .child({
                                            let b = Button::new("si-sftp-key").xsmall().label("SSH Key File");
                                            let b = if sftp_using_key { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(|_this, _, _, cx| {
                                                cx.spawn(async move |this, cx| {
                                                    let picked = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            rfd::FileDialog::new()
                                                                .set_title("Select SSH Private Key")
                                                                .pick_file()
                                                        })
                                                        .await;
                                                    if let Some(path) = picked {
                                                        let _ = this.update(cx, |view, cx| {
                                                            if let Some(p) = view.settings.rclone.active_profile_mut() {
                                                                p.sftp_key_file = Some(path.to_string_lossy().into_owned());
                                                                view.pending_sync_inputs = true;
                                                                view.commit(cx);
                                                            }
                                                        });
                                                    }
                                                })
                                                .detach();
                                            }))
                                        })
                                        .when(sftp_using_key, |el| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(if sftp_key_valid {
                                                        rgb(0x86efac)
                                                    } else {
                                                        rgb(0xfcd34d)
                                                    })
                                                    .child(if sftp_key_valid {
                                                        "Key found"
                                                    } else {
                                                        "Key file not found"
                                                    }),
                                            )
                                        }),
                                )
                            })
                            .when(!is_rc, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(120.0))
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if is_s3 { "Access / Secret" } else { "User & Password" }),
                                        )
                                        .child(div().flex_1().child(Input::new(&self.rc_prof_user_input).small()))
                                        .child(div().flex_1().child(Input::new(&self.rc_prof_pass_input).small())),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().w(px(120.0)).text_xs().text_color(muted).child("Remote Path"))
                                    .child(div().flex_1().child(Input::new(&self.rc_prof_path_input).small())),
                            )
                            .when(is_sftp || is_smb || is_s3, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(120.0))
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if is_sftp {
                                                    "SSH Key Path"
                                                } else if is_smb {
                                                    "SMB Share"
                                                } else {
                                                    "S3 Endpoint"
                                                }),
                                        )
                                        .child(div().flex_1().child(Input::new(&self.rc_prof_extra_input).small())),
                                )
                            }),
                    )
                })
                .child(self.pill_row(
                    "Retry Attempts",
                    (0u8..=5)
                        .map(|n| {
                            let active = self.settings.rclone.retry_count == n;
                            let b = Button::new(SharedString::from(format!("si-rcret-{n}")))
                                .xsmall()
                                .label(if n == 0 { "None".into() } else { format!("{n}×") });
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.rclone.retry_count = n;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Bandwidth Cap",
                    [
                        (None, "Unlimited"),
                        (Some("5M"), "5 MB/s"),
                        (Some("20M"), "20 MB/s"),
                        (Some("50M"), "50 MB/s"),
                    ]
                    .into_iter()
                    .map(|(val, lbl)| {
                        let active = self.settings.rclone.bandwidth_limit.as_deref() == val;
                        let b = Button::new(SharedString::from(format!("si-rcbw-{lbl}")))
                            .xsmall()
                            .label(lbl);
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.rclone.bandwidth_limit = val.map(str::to_string);
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .collect(),
                    cx,
                ))
                .child(self.pill_row(
                    "Transfer Options",
                    vec![
                        {
                            let auto = self.settings.rclone.auto_upload_converted;
                            let b = Button::new("si-rc-auto").xsmall().label(if auto {
                                "Auto-Upload Converted: On"
                            } else {
                                "Auto-Upload Converted: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.auto_upload_converted =
                                    !this.settings.rclone.auto_upload_converted;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let def_up = self.settings.rclone.upload_default_enabled;
                            let b = Button::new("si-rc-defup").xsmall().label(if def_up {
                                "Default Upload on New Clips: On"
                            } else {
                                "Default Upload on New Clips: Off"
                            });
                            let b = if def_up { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.upload_default_enabled =
                                    !this.settings.rclone.upload_default_enabled;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let cs = self.settings.rclone.verify_checksum;
                            let b = Button::new("si-rc-cs").xsmall().label("Checksum Verify");
                            let b = if cs { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.verify_checksum =
                                    !this.settings.rclone.verify_checksum;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                        {
                            let sc = self.settings.rclone.upload_sidecars;
                            let b = Button::new("si-rc-sc").xsmall().label(if sc {
                                "Upload Sidecars: On"
                            } else {
                                "Upload Sidecars: Off"
                            });
                            let b = if sc { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.rclone.upload_sidecars =
                                    !this.settings.rclone.upload_sidecars;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        },
                    ],
                    cx,
                ))
                .when(self.settings.rclone.upload_sidecars, |el| {
                    el.child(self.pill_row(
                        "Sidecar Categories",
                        UploadSidecarKind::ALL
                            .iter()
                            .copied()
                            .map(|kind| {
                                let on = self.settings.rclone.sidecar_filter.includes(kind);
                                let b = Button::new(SharedString::from(format!(
                                    "si-rc-sck-{kind:?}"
                                )))
                                .xsmall()
                                .label(kind.label());
                                let b = if on { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.rclone.sidecar_filter.toggle(kind);
                                    this.commit(cx);
                                }))
                                .into_any_element()
                            })
                            .collect(),
                        cx,
                    ))
                })
                .into_any_element(),
            cx,
        );

        div().flex().flex_col().gap_3().child(rclone_card).into_any_element()
    }

    pub(super) fn cancel_filezilla_import(&mut self, cx: &mut Context<Self>) {
        self.filezilla_review_sites = None;
        self.filezilla_selected_ids.clear();
        cx.notify();
    }

    /// Adds the selected, importable FileZilla sites as upload profiles.
    fn commit_filezilla_import(&mut self, cx: &mut Context<Self>) {
        let Some(sites) = self.filezilla_review_sites.take() else {
            return;
        };
        let mut imported = 0usize;
        let mut needs_password = 0usize;
        let mut first_id = None;
        for site in sites
            .iter()
            .filter(|s| s.status.can_import() && self.filezilla_selected_ids.contains(&s.id))
        {
            if matches!(
                site.status,
                FileZillaImportStatus::PasswordEncrypted | FileZillaImportStatus::PasswordRequired
            ) {
                needs_password += 1;
            }
            let prof = UploadProfile::from_filezilla_site(site);
            first_id.get_or_insert(prof.id);
            self.settings.rclone.profiles.push(prof);
            imported += 1;
        }
        self.filezilla_selected_ids.clear();
        if let Some(pid) = first_id {
            self.settings.rclone.active_profile_id = Some(pid);
            self.pending_sync_inputs = true;
        }
        self.rclone_test_status = Some(Ok(if needs_password > 0 {
            format!(
                "Imported {imported} FileZilla profile(s); {needs_password} need their password entered again."
            )
        } else {
            format!("Imported {imported} FileZilla profile(s).")
        }));
        self.commit(cx);
    }

    /// Per-site selection sheet for a parsed FileZilla `sitemanager.xml`
    /// (Swift `FileZillaImportSheet`).
    pub(super) fn render_filezilla_import_sheet(
        &self,
        sites: &[FileZillaSite],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let any_importable = sites.iter().any(|s| s.status.can_import());
        let selected_count = sites
            .iter()
            .filter(|s| s.status.can_import() && self.filezilla_selected_ids.contains(&s.id))
            .count();

        let list = if sites.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .text_xs()
                .text_color(muted)
                .child("No sites found in this file.")
                .into_any_element()
        } else {
            div()
                .id("s-fz-review-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .children(sites.iter().map(|site| {
                    let sid = site.id;
                    let can = site.status.can_import();
                    let checked = can && self.filezilla_selected_ids.contains(&sid);
                    let backend = if site.use_ftps {
                        "FTPS"
                    } else {
                        site.suggested_backend.short_label()
                    };
                    let host = if site.host.is_empty() {
                        "(no host)"
                    } else {
                        site.host.as_str()
                    };
                    let port = site.port.map(|p| format!(":{p}")).unwrap_or_default();
                    let user = if site.username.is_empty() {
                        String::new()
                    } else {
                        format!("  •  {}", site.username)
                    };
                    let note = match &site.status {
                        FileZillaImportStatus::Importable => None,
                        FileZillaImportStatus::PasswordEncrypted => Some((
                            "Password encrypted — re-enter after import".to_string(),
                            design::banner::WARNING.fg,
                        )),
                        FileZillaImportStatus::PasswordRequired => Some((
                            "Password not stored — re-enter after import".to_string(),
                            design::banner::WARNING.fg,
                        )),
                        FileZillaImportStatus::UnsupportedProtocol(name) => Some((
                            format!("Unsupported protocol: {name}"),
                            design::banner::DANGER.fg,
                        )),
                        FileZillaImportStatus::Invalid(reason) => Some((
                            format!("Skipped — {reason}"),
                            design::banner::DANGER.fg,
                        )),
                    };
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(design::radius::MD)
                        .bg(if checked {
                            design::surface::CARD_SELECTED
                        } else {
                            design::surface::SUBSURFACE
                        })
                        .border(design::HAIRLINE)
                        .border_color(if checked {
                            design::ring::SELECTED
                        } else {
                            design::ring::SUBTLE
                        })
                        .opacity(if can { 1.0 } else { 0.6 })
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!("s-fz-chk-{sid}")))
                                .xsmall()
                                .disabled(!can)
                                .label(if checked { "✓" } else { "○" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.filezilla_selected_ids.remove(&sid) {
                                        this.filezilla_selected_ids.insert(sid);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(fg)
                                        .truncate()
                                        .child(site.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .truncate()
                                        .child(format!("{backend}  •  {host}{port}{user}")),
                                )
                                .when_some(note, |el, (text, color)| {
                                    el.child(div().text_xs().text_color(color).child(text))
                                }),
                        )
                }))
                .into_any_element()
        };

        div()
            .id("s-fz-import-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .w(px(560.0))
                    .h(px(480.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Import FileZilla Sites"),
                            )
                            .child(div().text_xs().text_color(muted).child(
                                "Select the sites to import as upload profiles. Encrypted passwords are not imported — you'll need to enter them again after import.",
                            )),
                    )
                    .child(list)
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_t(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("s-fz-sel-all")
                                    .ghost()
                                    .xsmall()
                                    .label("Select Importable")
                                    .disabled(!any_importable)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(sites) = &this.filezilla_review_sites {
                                            this.filezilla_selected_ids = sites
                                                .iter()
                                                .filter(|s| s.status.can_import())
                                                .map(|s| s.id)
                                                .collect();
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("s-fz-sel-none")
                                    .ghost()
                                    .xsmall()
                                    .label("Deselect All")
                                    .disabled(selected_count == 0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.filezilla_selected_ids.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("s-fz-cancel")
                                    .ghost()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_filezilla_import(cx);
                                    })),
                            )
                            .child(
                                Button::new("s-fz-import")
                                    .primary()
                                    .small()
                                    .disabled(selected_count == 0)
                                    .label(format!("Import {selected_count}"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_filezilla_import(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

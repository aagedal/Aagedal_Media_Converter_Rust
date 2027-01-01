use super::*;

impl UrlOverlayState {
    /// Whether the videos of the post at `url` are being listed. A load still running for a
    /// URL that has since been replaced in the input does not block this one.
    pub(super) fn is_loading_post(&self, url: &str) -> bool {
        self.post_loading_for.as_deref() == Some(url)
    }
}

impl ConverterAppView {
    pub(super) fn open_url_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tools_menu = false;
        self.show_preset_drawer = false;
        self.show_watch_pending_popover = false;
        self.preset_override_target = None;
        self.url_overlay.visible = true;
        self.url_overlay.error = None;
        self.url_overlay.history_idx = None;
        self.url_overlay.auto_enqueue = self.settings.ytdlp_auto_enqueue;
        self.url_overlay.auto_encode = self.settings.ytdlp_auto_encode;
        self.url_overlay.auto_upload = self.settings.ytdlp_auto_upload;
        self.url_overlay.pasted_from_clipboard = false;
        self.url_overlay.schedule_delay_secs = None;
        self.url_overlay
            .schedule_time
            .update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
        self.url_overlay.inspect = None;
        self.url_overlay.inspecting = false;
        self.url_overlay.thumbnail = None;
        self.url_overlay.preview_pos = 0.0;

        // Auto-prefill from clipboard if input is currently empty and clipboard holds an HTTP(S) URL.
        let mut auto_probe_url: Option<String> = None;
        let current_val = self.url_overlay.input.read(cx).value().trim().to_string();
        if current_val.is_empty()
            && let Some(clip) = cx.read_from_clipboard()
            && let Some(text) = clip.text()
        {
            let trimmed = text.trim();
            let lower = trimmed.to_ascii_lowercase();
            if (lower.starts_with("http://") || lower.starts_with("https://"))
                && !trimmed.contains('\n')
            {
                self.url_overlay.input.update(cx, |inp, cx| {
                    inp.set_value(trimmed.to_string(), window, cx);
                });
                self.url_overlay.pasted_from_clipboard = true;
                auto_probe_url = Some(trimmed.to_string());
            }
        } else if !current_val.is_empty() {
            let lower = current_val.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                auto_probe_url = Some(current_val);
            }
        }
        self.url_overlay.input.update(cx, |inp, cx| {
            inp.focus(window, cx);
        });
        if let Some(probe_url) = auto_probe_url {
            self.probe_url_overlay(probe_url, cx);
        }
        cx.notify();
    }

    /// Lists the videos of an Instagram carousel or X post for the picker (Swift
    /// `loadPostVideos`). A single video is preselected.
    fn load_post_videos(&mut self, url: String, cx: &mut Context<Self>) {
        if self
            .url_overlay
            .post_videos
            .as_ref()
            .is_some_and(|(u, res)| *u == url && res.is_ok())
        {
            return;
        }
        self.url_overlay.post_videos = None;
        self.url_overlay.post_selected.clear();
        self.url_overlay.post_loading_for = Some(url.clone());
        let yt_dlp = self.binaries.yt_dlp.clone();
        let yt_dlp_rs = self.binaries.yt_dlp_rs.clone();
        let cookies = self.settings.ytdlp_cookie_source;
        let profile = (!self.settings.ytdlp_cookie_profile.trim().is_empty())
            .then(|| self.settings.ytdlp_cookie_profile.clone());
        cx.spawn(async move |this, cx| {
            let url_bg = url.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    amc_media::fetch_post_videos(
                        yt_dlp.as_deref(),
                        yt_dlp_rs.as_deref(),
                        &url_bg,
                        cookies,
                        profile.as_deref(),
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                // A load for another URL has started since: that one owns the picker.
                if view.url_overlay.post_loading_for.as_deref() != Some(url.as_str()) {
                    return;
                }
                view.url_overlay.post_loading_for = None;
                if let Ok(videos) = &res
                    && videos.len() == 1
                {
                    view.url_overlay.post_selected = videos.iter().map(|v| v.index).collect();
                }
                view.url_overlay.post_videos = Some((url, res));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn probe_url_overlay(&mut self, url: String, cx: &mut Context<Self>) {
        let trimmed = url.trim().to_string();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty()
            || (!lower.starts_with("http://") && !lower.starts_with("https://"))
            || (self.binaries.yt_dlp.is_none() && self.binaries.yt_dlp_rs.is_none())
        {
            return;
        }
        if amc_core::post_needs_picker(&trimmed) {
            self.load_post_videos(trimmed.clone(), cx);
        }
        self.url_overlay.inspecting = true;
        self.url_overlay.inspect = None;
        self.url_overlay.thumbnail = None;
        self.url_overlay.preview_pos = 0.0;
        let yt_dlp = self.binaries.yt_dlp.clone();
        let yt_dlp_rs = self.binaries.yt_dlp_rs.clone();
        let prefer_rs = self.settings.prefer_ytdlp_rs;
        let cookies = self.settings.ytdlp_cookie_source;
        let allow_priv = self.settings.ytdlp_allow_private_network;
        let expected_url = trimmed.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    amc_media::inspect_ytdlp_url_routed_with_policy(
                        yt_dlp.as_deref(),
                        yt_dlp_rs.as_deref(),
                        prefer_rs,
                        &trimmed,
                        cookies,
                        allow_priv,
                    )
                })
                .await;
            let mut thumb_to_fetch: Option<String> = None;
            let _ = this.update(cx, |view, cx| {
                let current = view.url_overlay.input.read(cx).value().trim().to_string();
                if current != expected_url {
                    return;
                }
                view.url_overlay.inspecting = false;
                if let Ok((info, _engine)) = res {
                    thumb_to_fetch = info.thumbnail.clone();
                    view.url_overlay.inspect = Some(info);
                }
                cx.notify();
            });
            if let Some(thumb_url) = thumb_to_fetch {
                let img = cx
                    .background_executor()
                    .spawn(async move {
                        let bytes = amc_media::fetch_remote_thumbnail_bytes(&thumb_url)?;
                        png_bytes_to_render_image(&bytes)
                    })
                    .await;
                if let Some(render_img) = img {
                    let _ = this.update(cx, |view, cx| {
                        let current = view.url_overlay.input.read(cx).value().trim().to_string();
                        if current == expected_url {
                            view.url_overlay.thumbnail = Some(render_img);
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cycle_url_overlay_history(
        &mut self,
        older: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let urls: Vec<String> = self
            .download_view
            .read(cx)
            .recent_history_entries()
            .iter()
            .map(|e| e.url.clone())
            .collect();
        if urls.is_empty() {
            return;
        }
        let next_idx = match (self.url_overlay.history_idx, older) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(i), true) => Some((i + 1).min(urls.len() - 1)),
            (Some(0), false) => None,
            (Some(i), false) => Some(i - 1),
        };
        self.url_overlay.history_idx = next_idx;
        let next_val = next_idx.and_then(|i| urls.get(i).cloned()).unwrap_or_default();
        self.url_overlay.input.update(cx, |inp, cx| {
            inp.set_value(next_val, window, cx);
        });
        cx.notify();
    }

    pub(super) fn submit_url_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url_overlay.input.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.url_overlay.error = Some("Enter a video or stream URL first.".into());
            cx.notify();
            return;
        }
        // A carousel or multi-video post downloads the chosen videos, one row each.
        if amc_core::post_needs_picker(&url) {
            let videos = match &self.url_overlay.post_videos {
                Some((u, Ok(videos))) if *u == url => videos.clone(),
                Some((u, Err(err))) if *u == url => {
                    self.url_overlay.error = Some(err.clone());
                    cx.notify();
                    return;
                }
                _ => {
                    self.url_overlay.error =
                        Some("Finding the videos in this post… choose them, then download.".into());
                    if !self.url_overlay.is_loading_post(&url) {
                        self.load_post_videos(url, cx);
                    }
                    cx.notify();
                    return;
                }
            };
            let entries: Vec<amc_media::YtDlpPlaylistEntry> = videos
                .into_iter()
                .filter(|v| self.url_overlay.post_selected.contains(&v.index))
                .map(|v| amc_media::YtDlpPlaylistEntry {
                    title: v.title,
                    url: v.url,
                    duration_secs: None,
                    uploader: None,
                    unavailability: None,
                })
                .collect();
            if entries.is_empty() {
                self.url_overlay.error = Some("Choose at least one video from this post.".into());
                cx.notify();
                return;
            }
            let (audio, encode, upload) = (
                self.url_overlay.audio_only,
                self.url_overlay.auto_encode,
                self.url_overlay.auto_upload,
            );
            let queued = self.download_view.update(cx, |dv, cx| {
                dv.queue_playlist_entries(entries, audio, encode, upload, cx)
            });
            self.url_overlay.visible = false;
            self.status_notice = Some(format!("Downloading {queued} video(s) from the post."));
            self.focus_handle.focus(window, cx);
            cx.notify();
            return;
        }
        let section = if self.url_overlay.clip_enabled && !self.url_overlay.live_from_start {
            let start = self.url_overlay.clip_start.read(cx).value().to_string();
            let end = self.url_overlay.clip_end.read(cx).value().to_string();
            match DownloadSection::from_text_fields(&start, &end) {
                Ok(sec) => {
                    if let (Some(s), Some(dur)) = (
                        sec.as_ref(),
                        self.url_overlay.inspect.as_ref().and_then(|i| i.duration_secs),
                    ) && let Err(err) = s.validate(Some(dur))
                    {
                        self.url_overlay.error = Some(err);
                        cx.notify();
                        return;
                    }
                    sec
                }
                Err(err) => {
                    self.url_overlay.error = Some(err);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let audio_only = self.url_overlay.audio_only;
        let live_from_start = self.url_overlay.live_from_start;
        let auto_enqueue = true;
        let auto_encode = self.url_overlay.auto_encode;
        let auto_upload = self.url_overlay.auto_upload;
        // A typed HH:MM start wins over the relative presets (Swift schedules at a date).
        let sched_delay = match self.url_overlay_scheduled_start(cx) {
            Ok(Some((delay, _))) => Some(delay),
            Ok(None) => self.url_overlay.schedule_delay_secs,
            Err(err) => {
                self.url_overlay.error = Some(err);
                cx.notify();
                return;
            }
        };
        let hint_title = self
            .url_overlay.inspect
            .as_ref()
            .filter(|i| i.url == url)
            .map(|i| i.title.clone());
        let hint_thumb = self
            .url_overlay.inspect
            .as_ref()
            .filter(|i| i.url == url)
            .and_then(|i| i.thumbnail.clone());

        let res = self.download_view.update(cx, |dv, cx| {
            if let Some(delay_secs) = sched_delay {
                dv.schedule_quick_download(
                    url.clone(),
                    delay_secs,
                    audio_only,
                    live_from_start,
                    section,
                    auto_enqueue,
                    auto_encode,
                    auto_upload,
                    hint_title,
                    hint_thumb,
                    cx,
                )
            } else {
                dv.enqueue_quick_download(
                    url.clone(),
                    audio_only,
                    live_from_start,
                    section,
                    auto_enqueue,
                    auto_encode,
                    auto_upload,
                    hint_title,
                    hint_thumb,
                    cx,
                )
            }
        });
        match res {
            Ok(()) => {
                self.url_overlay.input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.url_overlay.clip_start.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.url_overlay.clip_end.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.url_overlay.error = None;
                self.url_overlay.inspect = None;
                self.url_overlay.thumbnail = None;
                self.url_overlay.preview_pos = 0.0;
                self.url_overlay.visible = false;
                self.active_page = ActivePage::Queue;
                self.status_notice = Some(if sched_delay.is_some() {
                    "Scheduled download added to queue.".to_string()
                } else {
                    format!(
                        "Downloading ({}) in queue…",
                        if audio_only { "Audio Only" } else { "Video" }
                    )
                });
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.url_overlay.error = Some(err);
                cx.notify();
            }
        }
    }

    /// SwiftUI `URLInputOverlay.swift`: fast keyboard-driven URL downloader modal (`Cmd/Ctrl+D`).
    pub(super) fn render_url_input_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let recent: Vec<(String, String)> = self
            .download_view
            .read(cx)
            .recent_history_entries()
            .iter()
            .take(6)
            .map(|e| {
                let title = if e.title.trim().is_empty() {
                    e.url.clone()
                } else {
                    e.title.clone()
                };
                (e.url.clone(), title)
            })
            .collect();
        let active_dl = self.download_view.read(cx).active_count();
        let has_tool = self.binaries.yt_dlp.is_some() || self.binaries.yt_dlp_rs.is_some();
        let overlay_url = self.url_overlay.input.read(cx).value().trim().to_string();
        let needs_post_picker = amc_core::post_needs_picker(&overlay_url);
        let post_state: Option<Result<Vec<amc_core::PostVideo>, String>> = self
            .url_overlay
            .post_videos
            .as_ref()
            .filter(|(u, _)| *u == overlay_url)
            .map(|(_, res)| res.clone());
        let post_selected_count = self.url_overlay.post_selected.len();
        let post_all_selected = matches!(&post_state, Some(Ok(v)) if !v.is_empty() && v.len() == post_selected_count);
        let typed_start = self.url_overlay_scheduled_start(cx);
        let has_typed_start = matches!(typed_start, Ok(Some(_)));
        let typed_start_label = match typed_start {
            Ok(Some((_, start))) => Some(format!(
                "Starts {}",
                amc_core::format_wall_clock_with_day(
                    start,
                    now_utc_secs(),
                    crate::capture_view::local_utc_offset_secs(),
                )
            )),
            Ok(None) => None,
            Err(_) => Some("Use HH:MM".to_string()),
        };

        div()
            .id("url-input-overlay-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.url_overlay.visible = false;
                    this.url_overlay.error = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(640.0))
                    .p_5()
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
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon(AmcIcon::DownloadCircle, 18.0, rgb(0xd4d4d8)))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Download from URL"),
                                    )
                                    .when(active_dl > 0, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::chip::PURPLE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::PURPLE.border)
                                                .text_xs()
                                                .text_color(design::chip::PURPLE.fg)
                                                .child(format!("{active_dl} downloading")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new("url-ov-open-full")
                                            .ghost()
                                            .xsmall()
                                            .label("Full Downloader →")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let draft = this
                                                    .url_overlay.input
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                if !draft.is_empty() {
                                                    this.download_view.update(cx, |dv, cx| {
                                                        dv.prefill_url(draft, window, cx);
                                                    });
                                                }
                                                this.url_overlay.visible = false;
                                                this.active_page = ActivePage::Downloads;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("url-ov-close")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::surface::CAPSULE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(design::tooltip("Close (Esc)"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.url_overlay.visible = false;
                                                this.url_overlay.error = None;
                                                this.focus_handle.focus(window, cx);
                                                cx.notify();
                                            }))
                                            .child(icon(AmcIcon::Close, 12.0, rgb(0xd4d4d8))),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.url_overlay.input).small()))
                            .child(
                                Button::new("url-ov-paste")
                                    .outline()
                                    .small()
                                    .label("Paste")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(clip) = cx.read_from_clipboard()
                                            && let Some(text) = clip.text()
                                        {
                                            let trimmed = text.trim().to_string();
                                            if !trimmed.is_empty() {
                                                this.url_overlay.input.update(cx, |inp, cx| {
                                                    inp.set_value(trimmed.clone(), window, cx);
                                                });
                                                this.url_overlay.error = None;
                                                this.probe_url_overlay(trimmed, cx);
                                                cx.notify();
                                            }
                                        }
                                    })),
                            )
                            .child(
                                Button::new("url-ov-inspect")
                                    .ghost()
                                    .small()
                                    .disabled(self.url_overlay.inspecting || !has_tool)
                                    .label(if self.url_overlay.inspecting {
                                        "Probing…"
                                    } else {
                                        "Inspect"
                                    })
                                    .tooltip("Probe title, duration, and playlist entries before downloading")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let u = this.url_overlay.input.read(cx).value().trim().to_string();
                                        this.probe_url_overlay(u, cx);
                                    })),
                            ),
                    )
                    // Probed URL metadata / playlist preview card (Swift URLInputOverlay parity)
                    .when_some(self.url_overlay.inspect.clone(), |el, info| {
                        let is_pl = info.is_playlist || info.entries.len() > 1;
                        let pl_count = info.entries.len();
                        let unavail_cnt = info
                            .entries
                            .iter()
                            .filter(|e| e.unavailability.is_some())
                            .count();
                        let mut meta_parts = Vec::new();
                        if let Some(up) = info.uploader.as_deref().filter(|s| !s.is_empty()) {
                            meta_parts.push(up.to_string());
                        }
                        if let Some(dur) = info.duration_secs {
                            meta_parts.push(format_duration(dur));
                        }
                        if let Some(res) = info.resolution.as_deref() {
                            meta_parts.push(res.to_string());
                        }
                        if is_pl {
                            meta_parts.push(format!("{pl_count} items"));
                        }
                        if unavail_cnt > 0 {
                            meta_parts.push(format!("{unavail_cnt} unavailable"));
                        }
                        let url_for_full = info.url.clone();
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::surface::SUBSURFACE)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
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
                                                        .truncate()
                                                        .child(info.title.clone()),
                                                )
                                                .when(info.is_upcoming_or_live(), |r| {
                                                    r.child(
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded(design::radius::PILL)
                                                            .bg(design::chip::RED.bg)
                                                            .text_xs()
                                                            .text_color(design::chip::RED.fg)
                                                            .child("LIVE"),
                                                    )
                                                })
                                                .when(is_pl, |r| {
                                                    r.child(
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded(design::radius::PILL)
                                                            .bg(design::chip::BLUE.bg)
                                                            .text_xs()
                                                            .text_color(design::chip::BLUE.fg)
                                                            .child(format!("Playlist ({pl_count})")),
                                                    )
                                                }),
                                        )
                                        .when(!meta_parts.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .truncate()
                                                    .child(meta_parts.join("  •  ")),
                                            )
                                        }),
                                )
                                .when(is_pl && pl_count > unavail_cnt, |row| {
                                    // Every available entry becomes a queue row right away
                                    // (Swift `startPlaylistDownload`).
                                    let entries = info.entries.clone();
                                    row.child(
                                        Button::new("url-ov-queue-pl")
                                            .primary()
                                            .xsmall()
                                            .label(format!("Download All ({})", pl_count - unavail_cnt))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let (audio, encode, upload) = (
                                                    this.url_overlay.audio_only,
                                                    this.url_overlay.auto_encode,
                                                    this.url_overlay.auto_upload,
                                                );
                                                let queued = this.download_view.update(cx, |dv, cx| {
                                                    dv.queue_playlist_entries(
                                                        entries.clone(),
                                                        audio,
                                                        encode,
                                                        upload,
                                                        cx,
                                                    )
                                                });
                                                this.url_overlay.visible = false;
                                                this.status_notice = Some(format!(
                                                    "Queued {queued} playlist entries (two download at a time)."
                                                ));
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(is_pl, |row| {
                                    row.child(
                                        Button::new("url-ov-open-pl")
                                            .outline()
                                            .xsmall()
                                            .label("Pick Items…")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.url_overlay.visible = false;
                                                this.download_view.update(cx, |dv, cx| {
                                                    dv.prefill_url(url_for_full.clone(), window, cx);
                                                });
                                                this.active_page = ActivePage::Downloads;
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                    })
                    // Instagram carousel / X multi-video post picker (Swift URLInputOverlay post picker)
                    .when(needs_post_picker, |el| {
                        let header = div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Choose videos from this post"),
                            )
                            .when_some(
                                post_state
                                    .as_ref()
                                    .and_then(|r| r.as_ref().ok())
                                    .filter(|v| !v.is_empty())
                                    .map(|v| v.iter().map(|x| x.index).collect::<Vec<_>>()),
                                |row, all_ids| {
                                    let b = Button::new("url-ov-post-all")
                                        .xsmall()
                                        .label(format!("Download all ({})", all_ids.len()));
                                    let b = if post_all_selected { b.primary() } else { b.ghost() };
                                    row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                        if this.url_overlay.post_selected.len() == all_ids.len() {
                                            this.url_overlay.post_selected.clear();
                                        } else {
                                            this.url_overlay.post_selected =
                                                all_ids.iter().copied().collect();
                                        }
                                        cx.notify();
                                    })))
                                },
                            );
                        let body: AnyElement = match (&post_state, self.url_overlay.is_loading_post(&overlay_url)) {
                            (_, true) => div()
                                .text_xs()
                                .text_color(muted)
                                .child("Finding videos…")
                                .into_any_element(),
                            (Some(Err(err)), _) => {
                                let retry_url = overlay_url.clone();
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_xs().text_color(rgb(0xfb923c)).child(err.clone()))
                                    .child(
                                        Button::new("url-ov-post-retry")
                                            .xsmall()
                                            .outline()
                                            .label("Retry")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.url_overlay.post_videos = None;
                                                this.load_post_videos(retry_url.clone(), cx);
                                                cx.notify();
                                            })),
                                    )
                                    .into_any_element()
                            }
                            (Some(Ok(videos)), _) if videos.is_empty() => div()
                                .text_xs()
                                .text_color(muted)
                                .child("This post contains no downloadable videos.")
                                .into_any_element(),
                            (Some(Ok(videos)), _) => div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(videos.iter().map(|video| {
                                    let idx = video.index;
                                    let on = self.url_overlay.post_selected.contains(&idx);
                                    div()
                                        .id(SharedString::from(format!("url-ov-post-{idx}")))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_2()
                                        .py(px(3.0))
                                        .rounded(design::radius::SM)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(design::surface::CAPSULE))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.url_overlay.post_selected.remove(&idx) {
                                                this.url_overlay.post_selected.insert(idx);
                                            }
                                            this.url_overlay.error = None;
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .rounded(px(3.0))
                                                .border_1()
                                                .border_color(if on { rgb(0x3b82f6) } else { rgb(0x71717a) })
                                                .when(on, |c| c.bg(rgb(0x3b82f6))),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(fg)
                                                .truncate()
                                                .child(format!("{idx}. {}", video.title)),
                                        )
                                })
                                .chain(std::iter::once(
                                    div()
                                        .id("url-ov-post-note")
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Photo slides are omitted. Each video downloads as its own queue item."),
                                )))
                                .into_any_element(),
                            (None, false) => {
                                let load_url = overlay_url.clone();
                                Button::new("url-ov-post-load")
                                    .xsmall()
                                    .outline()
                                    .label("Find Videos")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.load_post_videos(load_url.clone(), cx);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }
                        };
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::surface::SUBSURFACE)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(header)
                                .child(body),
                        )
                    })
                    // Clip toggle + inline Start/End inputs + preview scrubber (matching original Download from URL)
                    .child({
                        let clip_on = self.url_overlay.clip_enabled && !self.url_overlay.live_from_start;
                        let s_txt = self.url_overlay.clip_start.read(cx).value().to_string();
                        let e_txt = self.url_overlay.clip_end.read(cx).value().to_string();
                        let probed_dur = self
                            .url_overlay.inspect
                            .as_ref()
                            .and_then(|i| i.duration_secs)
                            .filter(|d| d.is_finite() && *d > 0.0);
                        let parsed_start = DownloadSection::parse_timestamp(&s_txt);
                        let parsed_end = DownloadSection::parse_timestamp(&e_txt);
                        let clip_dur_label = if clip_on {
                            let s = parsed_start.unwrap_or(0.0);
                            parsed_end.or(probed_dur).and_then(|e| {
                                (e > s).then(|| format!("({})", format_duration(e - s)))
                            })
                        } else {
                            None
                        };
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .id("url-ov-clip")
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded(design::radius::SM)
                                    .when(!self.url_overlay.live_from_start, |el| {
                                        el.cursor_pointer().hover(|s| s.bg(design::surface::CAPSULE))
                                    })
                                    .when(self.url_overlay.live_from_start, |el| el.opacity(0.45))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.url_overlay.live_from_start {
                                            this.url_overlay.clip_enabled =
                                                !this.url_overlay.clip_enabled;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        div()
                                            .w(px(15.0))
                                            .h(px(15.0))
                                            .rounded(px(4.0))
                                            .bg(if clip_on {
                                                rgb(0x2563eb)
                                            } else {
                                                design::surface::WELL
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if clip_on {
                                                rgb(0x60a5fa)
                                            } else {
                                                design::ring::STRONG
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(clip_on, |el| {
                                                el.child(icon(AmcIcon::Check, 10.0, rgb(0xffffff)))
                                            }),
                                    )
                                    .child(icon(AmcIcon::Scissors, 13.0, rgb(0xd4d4d8)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .child("Clip"),
                                    ),
                            )
                            .when(clip_on, |row| {
                                row.child(div().text_xs().text_color(muted).child("Start"))
                                    .child(
                                        div()
                                            .w(px(108.0))
                                            .child(Input::new(&self.url_overlay.clip_start).xsmall()),
                                    )
                                    .child(div().text_xs().text_color(muted).child("—"))
                                    .child(div().text_xs().text_color(muted).child("End"))
                                    .child(
                                        div()
                                            .w(px(108.0))
                                            .child(Input::new(&self.url_overlay.clip_end).xsmall()),
                                    )
                                    .when_some(clip_dur_label, |el, dur_lbl| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(dur_lbl),
                                        )
                                    })
                            })
                    })
                    // Clip preview frame + interactive scrubber + 5s padding caption
                    .when(
                        self.url_overlay.clip_enabled && !self.url_overlay.live_from_start,
                        |el| {
                            let url_txt = self.url_overlay.input.read(cx).value().trim().to_string();
                            let s_txt = self.url_overlay.clip_start.read(cx).value().to_string();
                            let e_txt = self.url_overlay.clip_end.read(cx).value().to_string();
                            let probed_dur = self
                                .url_overlay.inspect
                                .as_ref()
                                .and_then(|i| i.duration_secs)
                                .filter(|d| d.is_finite() && *d > 0.0);
                            let parsed_start = DownloadSection::parse_timestamp(&s_txt);
                            let parsed_end = DownloadSection::parse_timestamp(&e_txt);
                            let clip_hint: Option<(bool, String)> =
                                match DownloadSection::from_text_fields(&s_txt, &e_txt) {
                                    Err(err) => Some((true, err)),
                                    Ok(Some(sec)) => {
                                        if let Err(err) = sec.validate(probed_dur) {
                                            Some((true, err))
                                        } else if let Some(dur) = probed_dur
                                            && sec.is_whole_download_likely_faster(
                                                dur,
                                                None,
                                                &url_txt,
                                                self.url_overlay.audio_only,
                                            )
                                        {
                                            Some((
                                                false,
                                                "Tip: downloading the full video may be faster than streaming a large section."
                                                    .to_string(),
                                            ))
                                        } else {
                                            None
                                        }
                                    }
                                    Ok(None) => None,
                                };
                            let thumb_preview = self.url_overlay.thumbnail.clone();
                            let tl_bounds = self.url_overlay.timeline_bounds.clone();
                            let tl_bounds_click = tl_bounds.clone();
                            let playhead_secs = self.url_overlay.preview_pos;
                            let fmt_ts = |secs: f64| -> String {
                                let clamped = secs.max(0.0);
                                let total_cs = (clamped * 100.0).round() as u64;
                                let cs = total_cs % 100;
                                let total_s = total_cs / 100;
                                let s = total_s % 60;
                                let m = (total_s / 60) % 60;
                                let h = total_s / 3600;
                                if h > 0 {
                                    format!("{h}:{m:02}:{s:02}.{cs:02}")
                                } else {
                                    format!("{m}:{s:02}.{cs:02}")
                                }
                            };
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .when_some(thumb_preview, |col, thumb| {
                                        col.child(
                                            div()
                                                .w_full()
                                                .h(px(160.0))
                                                .rounded(design::radius::MD)
                                                .overflow_hidden()
                                                .bg(rgb(0x000000))
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::SUBTLE)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    img(thumb)
                                                        .h_full()
                                                        .object_fit(ObjectFit::Contain),
                                                ),
                                        )
                                    })
                                    .when_some(probed_dur, |col, dur| {
                                        let in_secs = parsed_start.unwrap_or(0.0).clamp(0.0, dur);
                                        let out_secs = parsed_end.unwrap_or(dur).clamp(in_secs, dur);
                                        let in_frac = (in_secs / dur).clamp(0.0, 1.0) as f32;
                                        let out_frac = (out_secs / dur).clamp(in_frac as f64, 1.0) as f32;
                                        let pos_frac = (playhead_secs / dur).clamp(0.0, 1.0) as f32;
                                        let cur_pos = playhead_secs.clamp(0.0, dur);
                                        col.child(
                                            div()
                                                .id("url-ov-timeline")
                                                .relative()
                                                .w_full()
                                                .h(px(18.0))
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                        let b = tl_bounds_click.get();
                                                        let w = f32::from(b.size.width).max(1.0);
                                                        let x = f32::from(ev.position.x - b.origin.x);
                                                        let frac = (x / w).clamp(0.0, 1.0) as f64;
                                                        this.url_overlay.preview_pos = frac * dur;
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
                                                            tl_bounds.set(bounds);
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                // Full track
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(px(4.0))
                                                        .rounded(design::radius::PILL)
                                                        .bg(design::surface::CAPSULE_HOVER),
                                                )
                                                // Selected clip range
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .left(relative(in_frac))
                                                        .w(relative((out_frac - in_frac).max(0.005)))
                                                        .h(px(5.0))
                                                        .rounded(design::radius::PILL)
                                                        .bg(rgb(0x3b82f6)),
                                                )
                                                // In marker (blue)
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .left(relative(in_frac))
                                                        .w(px(3.0))
                                                        .h(px(14.0))
                                                        .rounded(px(2.0))
                                                        .bg(rgb(0x60a5fa)),
                                                )
                                                // Out marker (pink/red)
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .left(relative(out_frac.min(0.992)))
                                                        .w(px(3.0))
                                                        .h(px(14.0))
                                                        .rounded(px(2.0))
                                                        .bg(rgb(0xf43f5e)),
                                                )
                                                // Current scrubber cursor
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .left(relative(pos_frac.min(0.995)))
                                                        .w(px(2.0))
                                                        .h(px(16.0))
                                                        .rounded(px(1.0))
                                                        .bg(rgb(0xf4f4f5)),
                                                ),
                                        )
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
                                                            "⇥ {}   ▸ {} / {}   {} ⇤",
                                                            fmt_ts(in_secs),
                                                            fmt_ts(cur_pos),
                                                            format_duration(dur),
                                                            fmt_ts(out_secs)
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            Button::new("url-ov-set-in")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Set In")
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        let pos = this
                                                                            .url_overlay.preview_pos
                                                                            .clamp(0.0, dur);
                                                                        let txt = fmt_ts(pos);
                                                                        this.url_overlay.clip_start
                                                                            .update(cx, |inp, cx| {
                                                                                inp.set_value(
                                                                                    txt, window, cx,
                                                                                );
                                                                            });
                                                                        this.url_overlay.error =
                                                                            None;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("url-ov-set-out")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Set Out")
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        let pos = this
                                                                            .url_overlay.preview_pos
                                                                            .clamp(0.0, dur);
                                                                        let txt = fmt_ts(pos);
                                                                        this.url_overlay.clip_end
                                                                            .update(cx, |inp, cx| {
                                                                                inp.set_value(
                                                                                    txt, window, cx,
                                                                                );
                                                                            });
                                                                        this.url_overlay.error =
                                                                            None;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        ),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Downloads 5 s extra on each side; the exact in and out points are set as trim points in the queue."),
                                    )
                                    .when_some(clip_hint, |col, (is_err, msg)| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_err {
                                                    design::banner::DANGER.fg
                                                } else {
                                                    design::banner::WARNING.fg
                                                })
                                                .child(msg),
                                        )
                                    }),
                            )
                        },
                    )
                    // Schedule selector row + primary Download action button
                    .child({
                        let raw_url = self.url_overlay.input.read(cx).value().trim().to_string();
                        let invalid_url = !raw_url.is_empty()
                            && !raw_url.to_ascii_lowercase().starts_with("http://")
                            && !raw_url.to_ascii_lowercase().starts_with("https://");
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon(AmcIcon::Clock, 13.0, rgb(0xa1a1aa)))
                                    .child(div().text_xs().text_color(muted).child("Schedule:"))
                                    .children(
                                        [
                                            (None, "Now"),
                                            (Some(15 * 60), "+15m"),
                                            (Some(3600), "+1h"),
                                            (Some(6 * 3600), "+6h"),
                                            (Some(24 * 3600), "+24h"),
                                        ]
                                        .into_iter()
                                        .map(|(delay, lbl)| {
                                            let active = !has_typed_start
                                                && self.url_overlay.schedule_delay_secs == delay;
                                            let b = Button::new(SharedString::from(format!(
                                                "url-ov-sched-{lbl}"
                                            )))
                                            .xsmall()
                                            .label(lbl);
                                            let b = if active { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                this.url_overlay.schedule_delay_secs = delay;
                                                this.url_overlay.schedule_time.update(cx, |inp, cx| {
                                                    inp.set_value(String::new(), window, cx)
                                                });
                                                cx.notify();
                                            }))
                                        }),
                                    )
                                    // Or an absolute start time (Swift schedule date picker).
                                    .child(div().text_xs().text_color(muted).child("at"))
                                    .child(
                                        div()
                                            .w(px(64.0))
                                            .child(Input::new(&self.url_overlay.schedule_time).xsmall()),
                                    )
                                    .when_some(typed_start_label.clone(), |el, label| {
                                        el.child(
                                            div().text_xs().text_color(rgb(0x93c5fd)).child(label),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .when(self.url_overlay.pasted_from_clipboard, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::banner::SUCCESS.bg)
                                                .text_xs()
                                                .text_color(design::banner::SUCCESS.fg)
                                                .child("Pasted"),
                                        )
                                    })
                                    .when(invalid_url, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::banner::DANGER.bg)
                                                .text_xs()
                                                .text_color(design::banner::DANGER.fg)
                                                .child("Invalid URL"),
                                        )
                                    })
                                    .child(
                                        Button::new("url-ov-submit")
                                            .primary()
                                            .small()
                                            .disabled(!has_tool)
                                            .label(if needs_post_picker {
                                                if post_all_selected {
                                                    format!("Download All ({post_selected_count})")
                                                } else {
                                                    format!("Download Selected ({post_selected_count})")
                                                }
                                            } else if self.url_overlay.schedule_delay_secs.is_some()
                                                || has_typed_start
                                            {
                                                "Schedule".to_string()
                                            } else {
                                                "Download".to_string()
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_url_overlay(window, cx);
                                            })),
                                    ),
                            )
                    })
                    // Bottom toggle pills: Record from start · Audio only · Encode · Upload
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .child({
                                let on = self.url_overlay.live_from_start;
                                let btn = Button::new("url-ov-live")
                                    .xsmall()
                                    .label("Record from start");
                                let btn = if on { btn.primary() } else { btn.outline() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay.live_from_start =
                                        !this.url_overlay.live_from_start;
                                    if this.url_overlay.live_from_start {
                                        this.url_overlay.clip_enabled = false;
                                    }
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay.audio_only;
                                let btn = Button::new("url-ov-audio")
                                    .xsmall()
                                    .label("Audio only");
                                let btn = if on { btn.primary() } else { btn.outline() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay.audio_only = !this.url_overlay.audio_only;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay.auto_encode;
                                let btn = Button::new("url-ov-autoenc")
                                    .xsmall()
                                    .label("Encode");
                                let btn = if on { btn.primary() } else { btn.outline() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay.auto_encode = !this.url_overlay.auto_encode;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let on = self.url_overlay.auto_upload;
                                let btn = Button::new("url-ov-autoup")
                                    .xsmall()
                                    .label("Upload");
                                let btn = if on { btn.primary() } else { btn.outline() };
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.url_overlay.auto_upload = !this.url_overlay.auto_upload;
                                    cx.notify();
                                }))
                            }),
                    )
                    .when(!has_tool, |el| {
                        el.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded(design::radius::SM)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .text_xs()
                                .text_color(design::banner::WARNING.fg)
                                .child("Neither yt-dlp nor yt-dlp-rs was detected on PATH. Configure binary paths in Settings → Tools."),
                        )
                    })
                    .when_some(self.url_overlay.error.clone(), |el, err| {
                        el.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded(design::radius::SM)
                                .bg(design::banner::DANGER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::DANGER.border)
                                .text_xs()
                                .text_color(design::banner::DANGER.fg)
                                .child(err),
                        )
                    })
                    // Recent download history quick-pick list
                    .when(!recent.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(muted)
                                        .child("Recent URLs (click or press ↑/↓)"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(recent.into_iter().enumerate().map(
                                            |(idx, (url, title))| {
                                                let url_click = url.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "url-ov-hist-{idx}"
                                                    )))
                                                    .px_2()
                                                    .py_1()
                                                    .rounded(design::radius::SM)
                                                    .bg(design::surface::SUBSURFACE)
                                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.url_overlay.input.update(
                                                                cx,
                                                                |inp, cx| {
                                                                    inp.set_value(
                                                                        url_click.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            );
                                                            this.url_overlay.error = None;
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(fg)
                                                            .truncate()
                                                            .child(title),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(muted)
                                                            .max_w(px(220.0))
                                                            .truncate()
                                                            .child(url),
                                                    )
                                            },
                                        )),
                                ),
                        )
                    })
                    // Footer keyboard hints
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Enter Download · ↑/↓ History · Esc Close"),
                            ),
                    ),
            )
    }

    /// Delay and absolute start for the overlay's typed "HH:MM" start (the next time that
    /// clock time comes round), `Ok(None)` when the field is empty.
    fn url_overlay_scheduled_start(&self, cx: &App) -> Result<Option<(u64, u64)>, String> {
        let raw = self.url_overlay.schedule_time.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return Ok(None);
        }
        let now = now_utc_secs();
        amc_core::parse_wall_clock_hhmm_to_delay_secs(
            &raw,
            now,
            crate::capture_view::local_utc_offset_secs(),
        )
        .map(|delay| Some((delay, now + delay)))
        .ok_or_else(|| "Enter the start as a 24-hour time, like 14:30.".to_string())
    }

    /// Cancels the entries of a playlist batch that are still downloading or queued
    /// (Swift `cancelPlaylistBatch`); finished rows stay as they are.
    pub(super) fn cancel_playlist_batch(&mut self, batch_id: uuid::Uuid, cx: &mut Context<Self>) {
        let job_ids: Vec<uuid::Uuid> = self
            .items
            .iter()
            .filter(|i| i.is_downloading())
            .filter_map(|i| i.download.as_ref())
            .filter(|d| d.playlist_batch_id == Some(batch_id))
            .map(|d| d.job_id)
            .collect();
        let count = job_ids.len();
        self.download_view.update(cx, |dv, cx| {
            for id in job_ids {
                dv.cancel_job_or_scheduled(id, cx);
            }
        });
        self.status_notice = Some(format!("Cancelling {count} playlist download(s)…"));
        cx.notify();
    }

    /// Stop / retry / redownload / auto-encode actions from a downloading queue row
    /// (Swift `QueueRowView` download controls).
    pub(super) fn handle_download_row_action(
        &mut self,
        id: QueueItemId,
        action: QueueDownloadAction,
        cx: &mut Context<Self>,
    ) {
        let Some(dl) = self.find_item(id).and_then(|i| i.download.clone()) else {
            return;
        };
        match action {
            QueueDownloadAction::Stop => {
                self.download_view.update(cx, |dv, cx| dv.stop_job(dl.job_id, cx));
            }
            QueueDownloadAction::Retry | QueueDownloadAction::Redownload => {
                let force = action == QueueDownloadAction::Redownload;
                let fallback = Some((dl.url.clone(), dl.audio_only, dl.requested_section.clone()));
                let started = self.download_view.update(cx, |dv, cx| {
                    dv.retry_download(dl.job_id, force, fallback, cx)
                });
                if !started {
                    self.status_notice = Some("Could not restart this download.".to_string());
                }
            }
            QueueDownloadAction::ToggleAutoEncode => {
                let enabled = !dl.auto_encode;
                if let Some(d) = self.find_item_mut(id).and_then(|i| i.download.as_mut()) {
                    d.auto_encode = enabled;
                }
                self.download_view
                    .update(cx, |dv, cx| dv.set_auto_encode_for(dl.job_id, enabled, cx));
                self.persist_last_session();
            }
        }
        cx.notify();
    }
}

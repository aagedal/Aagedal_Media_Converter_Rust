use super::*;

/// Raw positions of the enabled (visible) output tracks, top to bottom.
fn enabled_output_order(tracks: &[amc_core::AudioTrackRoute]) -> Vec<usize> {
    tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.enabled)
        .map(|(idx, _)| idx)
        .collect()
}

/// Output order after shifting each selected output one step up (`-1`) or down (`1`).
/// Selected outputs at the edge, or blocked by another selected output, stay put
/// (Swift `AudioRoutingConfig.shiftTracks`).
fn shifted_output_order(order: &[usize], selected: &HashSet<usize>, step: isize) -> Vec<usize> {
    let mut next = order.to_vec();
    if step != -1 && step != 1 {
        return next;
    }
    let len = next.len();
    let indices: Vec<usize> = if step < 0 {
        (0..len).collect()
    } else {
        (0..len).rev().collect()
    };
    for index in indices {
        if !selected.contains(&next[index]) {
            continue;
        }
        let Some(neighbour) = index.checked_add_signed(step).filter(|&n| n < len) else {
            continue;
        };
        if !selected.contains(&next[neighbour]) {
            next.swap(index, neighbour);
        }
    }
    next
}

/// Output order after moving `moving` as one block, in its current relative order, into
/// gap `insertion` (0 = before the first output, `order.len()` = after the last)
/// (Swift `AudioRoutingConfig.moveTracks`).
fn moved_output_order(order: &[usize], moving: &HashSet<usize>, insertion: usize) -> Vec<usize> {
    let clamped = insertion.min(order.len());
    let (block, mut rest): (Vec<usize>, Vec<usize>) =
        order.iter().copied().partition(|pos| moving.contains(pos));
    if block.is_empty() {
        return order.to_vec();
    }
    let target = order[..clamped]
        .iter()
        .filter(|pos| !moving.contains(pos))
        .count();
    rest.splice(target..target, block);
    rest
}

/// Writes `new_order` (a permutation of the enabled tracks' raw positions) back into those
/// same slots, so hidden (disabled) tracks keep their positions. Returns the old → new raw
/// position of every moved track, or `None` when the order did not change.
fn apply_output_order<T: Clone>(tracks: &mut [T], new_order: &[usize]) -> Option<HashMap<usize, usize>> {
    let mut slots = new_order.to_vec();
    slots.sort_unstable();
    if slots == new_order
        || slots.windows(2).any(|w| w[0] == w[1])
        || slots.last().is_some_and(|&last| last >= tracks.len())
    {
        return None;
    }
    let original: Vec<T> = slots.iter().map(|&pos| tracks[pos].clone()).collect();
    let mut remap = HashMap::new();
    for (&slot, &from) in slots.iter().zip(new_order) {
        let source = slots.binary_search(&from).expect("new_order is a permutation of slots");
        tracks[slot] = original[source].clone();
        remap.insert(from, slot);
    }
    Some(remap)
}

/// Drag payload for reordering Audio Routing output tracks (raw track positions).
#[derive(Clone)]
pub(super) struct DraggedAudioOutputs {
    item_id: QueueItemId,
    grabbed: usize,
    tracks: HashSet<usize>,
    label: String,
}

struct AudioOutputDragGhost {
    label: String,
}

impl Render for AudioOutputDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(design::radius::PILL)
            .bg(rgba(0x2563ebd9))
            .shadow(design::shadow::popover())
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0xffffff))
            .child(self.label.clone())
    }
}

fn audio_output_drop_line() -> Div {
    div()
        .absolute()
        .left(px(4.0))
        .right(px(4.0))
        .h(px(3.0))
        .rounded(design::radius::PILL)
        .bg(rgb(0x3b82f6))
}

impl ConverterAppView {
    /// Reorders the visible output tracks. Like Swift, a change clears the channel
    /// operation, and the selection follows the moved tracks.
    pub(super) fn reorder_audio_outputs(
        &mut self,
        item_id: QueueItemId,
        reorder: impl FnOnce(&[usize]) -> Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let mut remap = None;
        self.mutate_audio_routing(
            item_id,
            |r| {
                let order = enabled_output_order(&r.tracks);
                remap = apply_output_order(&mut r.tracks, &reorder(&order));
                if remap.is_some() {
                    r.channel_operation = None;
                }
            },
            cx,
        );
        if let Some(remap) = remap {
            let moved = |pos: usize| remap.get(&pos).copied().unwrap_or(pos);
            self.routing.audio_selected_tracks = self
                .routing
                .audio_selected_tracks
                .iter()
                .map(|&pos| moved(pos))
                .collect();
            self.routing.audio_last_clicked_track =
                self.routing.audio_last_clicked_track.map(moved);
        }
    }

    /// Shifts the selected output tracks one step up (`-1`) or down (`1`) (⌘↑ / ⌘↓).
    pub(super) fn shift_selected_audio_outputs(
        &mut self,
        item_id: QueueItemId,
        step: isize,
        cx: &mut Context<Self>,
    ) {
        let selected = self.routing.audio_selected_tracks.clone();
        self.reorder_audio_outputs(
            item_id,
            |order| shifted_output_order(order, &selected, step),
            cx,
        );
    }

    pub(super) fn mutate_audio_routing(
        &mut self,
        item_id: QueueItemId,
        f: impl FnOnce(&mut AudioRoutingConfig),
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.find_item_mut(item_id) {
            if item.audio_routing.is_none()
                && let Some(meta) = &item.metadata
            {
                item.audio_routing = Some(AudioRoutingConfig::from_streams(&meta.audio_streams));
            }
            if let Some(routing) = item.audio_routing.as_mut() {
                f(routing);
            }
            cx.notify();
        }
    }

    pub(super) fn ensure_subtitle_routing_mut(
        item: &mut QueueItem,
        keep_subtitles_default: bool,
    ) -> &mut SubtitleRoutingConfig {
        if item.subtitle_routing.is_none() {
            let mut cfg = item
                .metadata
                .as_ref()
                .map(|m| SubtitleRoutingConfig::from_streams(&m.subtitle_streams, keep_subtitles_default))
                .unwrap_or_default();
            if let Some(att) = &item.subtitle {
                let route = SubtitleTrackRoute::from_legacy_attachment(att);
                if let SubtitleTrackSource::Embedded { stream_index } = route.source {
                    if let Some(existing) = cfg.tracks.iter_mut().find(|t| {
                        matches!(t.source, SubtitleTrackSource::Embedded { stream_index: idx } if idx == stream_index)
                    }) {
                        existing.enabled = true;
                        existing.mode = route.mode;
                        existing.burn_style = route.burn_style;
                        existing.language = route.language;
                    } else {
                        cfg.tracks.push(route);
                    }
                } else {
                    cfg.tracks.push(route);
                }
            }
            item.subtitle_routing = Some(cfg);
        }
        item.subtitle_routing.as_mut().unwrap()
    }

    pub(super) fn mutate_subtitle_routing(
        &mut self,
        item_id: QueueItemId,
        f: impl FnOnce(&mut SubtitleRoutingConfig),
        cx: &mut Context<Self>,
    ) {
        let keep_subs = self.settings.keep_subtitles;
        if let Some(item) = self.find_item_mut(item_id) {
            let routing = Self::ensure_subtitle_routing_mut(item, keep_subs);
            f(routing);
            self.persist_last_session();
            cx.notify();
        }
    }

    pub(super) fn start_editing_subtitle_track_title(
        &mut self,
        item_id: QueueItemId,
        raw_pos: usize,
        current_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.routing.subtitle_editing_title = Some((item_id, raw_pos));
        self.subtitle_title_input.update(cx, |inp, cx| {
            inp.set_value(current_title, window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn commit_subtitle_track_title(&mut self, cx: &mut Context<Self>) {
        let Some((item_id, raw_pos)) = self.routing.subtitle_editing_title.take() else {
            return;
        };
        let raw = self.subtitle_title_input.read(cx).value().trim().to_string();
        let next_title = if raw.is_empty() { None } else { Some(raw) };
        self.mutate_subtitle_routing(
            item_id,
            move |r| {
                if let Some(track) = r.tracks.get_mut(raw_pos) {
                    track.title = next_title;
                }
            },
            cx,
        );
    }

    pub(super) fn pick_external_subtitles_for_routing(
        &mut self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Subtitle File(s)")
                        .add_filter("Subtitles", &["srt", "vtt", "ass", "ssa", "sub"])
                        .pick_files()
                })
                .await;
            if let Some(paths) = picked
                && !paths.is_empty()
            {
                let _ = this.update(cx, |view, cx| {
                    let count = paths.len();
                    view.mutate_subtitle_routing(
                        item_id,
                        |r| {
                            for path in paths {
                                r.add_external_file(path, None, None);
                            }
                        },
                        cx,
                    );
                    view.status_notice = Some(format!(
                        "Added {count} external subtitle file(s) to Subtitle Routing."
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn open_audio_routing_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.show_tools_menu = false;
        self.routing.audio_selected_tracks.clear();
        self.routing.audio_last_clicked_track = None;
        self.active_sheet = Some(ActiveSheet::AudioRouting(id));
        cx.notify();
    }

    pub(super) fn open_subtitle_routing_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.show_tools_menu = false;
        self.routing.subtitle_selected_tracks.clear();
        self.routing.subtitle_last_clicked_track = None;
        self.routing.subtitle_expanded_lang_track = None;
        self.routing.subtitle_show_all_langs = false;
        self.routing.subtitle_editing_title = None;
        self.active_sheet = Some(ActiveSheet::SubtitleRouting(id));
        cx.notify();
    }

    /// SwiftUI-style 2-column Audio Track Routing sheet (`SCR-20261210-qdrq`) with Quiet polish.
    pub(super) fn render_audio_routing_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let thumb = self.thumbnails.get(&item_id).cloned();
        let streams = item
            .and_then(|i| i.metadata.as_ref())
            .map(|m| m.audio_streams.clone())
            .unwrap_or_default();
        let routing = item
            .and_then(|i| i.audio_routing.clone())
            .unwrap_or_else(|| AudioRoutingConfig::from_streams(&streams));
        let eff_preset = item
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let mute_all = routing.mute_all;
        let mixdown = routing.mixdown_to_stereo;
        let active_op = routing.channel_operation.clone();
        let surround_unmixed = routing.surround_tracks_without_downmix(&streams);
        let validation_messages = routing.validate_for_preset(eff_preset, &streams);
        let mono_indices: Vec<usize> = streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.channels == Some(1))
            .map(|(i, _)| i)
            .collect();
        let first_stereo: Option<(usize, String)> = streams
            .iter()
            .enumerate()
            .find(|(_, s)| s.channels == Some(2))
            .map(|(i, s)| (i, s.channel_layout.clone().unwrap_or_else(|| "stereo".into())));
        let enabled_routes: Vec<(usize, amc_core::AudioTrackRoute)> = routing
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.enabled)
            .map(|(idx, t)| (idx, t.clone()))
            .collect();
        let enabled_count = enabled_routes.len();
        let output_order: Vec<usize> = enabled_routes.iter().map(|(pos, _)| *pos).collect();
        // Only visible outputs count as selected; a removed track can linger in the set.
        let selected_outputs: HashSet<usize> = output_order
            .iter()
            .copied()
            .filter(|pos| self.routing.audio_selected_tracks.contains(pos))
            .collect();
        let can_shift_up = shifted_output_order(&output_order, &selected_outputs, -1) != output_order;
        let can_shift_down = shifted_output_order(&output_order, &selected_outputs, 1) != output_order;
        let drop_insertion = cx
            .has_active_drag()
            .then_some(self.routing.audio_drop_insertion)
            .flatten();
        let view_handle = cx.entity().downgrade();

        div()
            .id("audio-routing-sheet-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            // A drag released anywhere but the output list drops nothing; forget its gap.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.routing.audio_drop_insertion = None;
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(860.0))
                    .max_h(px(620.0))
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    // Header: Title + Filename + Description on left, Thumbnail on right
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_4()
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
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Audio Track Routing"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .truncate()
                                            .child(file_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Configure which audio tracks to include in the output and their order"),
                                    ),
                            )
                            .when_some(thumb, |el, t| {
                                el.child(
                                    div()
                                        .w(px(108.0))
                                        .h(px(62.0))
                                        .flex_shrink_0()
                                        .rounded(design::radius::MD)
                                        .overflow_hidden()
                                        .bg(design::surface::WELL)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::DEFAULT)
                                        .child(img(t).size_full().object_fit(ObjectFit::Cover)),
                                )
                            }),
                    )
                    .child(design::divider_h())
                    // Mute Audio + Mixdown bar
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(icon(
                                        if mute_all {
                                            AmcIcon::VolumeOff
                                        } else {
                                            AmcIcon::VolumeOn
                                        },
                                        18.0,
                                        if mute_all {
                                            rgb(0xf87171)
                                        } else {
                                            rgb(0x3b82f6)
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Mute Audio"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(if mute_all {
                                                        "All audio tracks will be stripped from output"
                                                    } else {
                                                        "Audio tracks will be included in output"
                                                    }),
                                            ),
                                    )
                                    // macOS-style sliding toggle pill
                                    .child(
                                        div()
                                            .id("ar-sheet-mute-toggle")
                                            .w(px(40.0))
                                            .h(px(22.0))
                                            .px(px(2.0))
                                            .rounded(design::radius::PILL)
                                            .bg(if mute_all {
                                                rgb(0xef4444)
                                            } else {
                                                design::surface::PILL_NEUTRAL
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .when(mute_all, |el| el.justify_end())
                                            .when(!mute_all, |el| el.justify_start())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.mutate_audio_routing(
                                                    item_id,
                                                    |r| r.mute_all = !r.mute_all,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .w(px(17.0))
                                                    .h(px(17.0))
                                                    .rounded(design::radius::PILL)
                                                    .bg(rgb(0xffffff)),
                                            ),
                                    ),
                            )
                            .when(streams.len() >= 2, |el| {
                                let btn = Button::new("ar-sheet-mixdown")
                                    .xsmall()
                                    .label("Mix All → Stereo");
                                let btn = if mixdown { btn.primary() } else { btn.outline() };
                                el.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.mutate_audio_routing(
                                        item_id,
                                        |r| {
                                            r.mixdown_to_stereo = !r.mixdown_to_stereo;
                                            if r.mixdown_to_stereo {
                                                r.mute_all = false;
                                                r.channel_operation = None;
                                            }
                                        },
                                        cx,
                                    );
                                })))
                            }),
                    )
                    // Surround Audio Warning Banner + Channel Operations Bar (SwiftUI AudioRoutingView parity)
                    .when(surround_unmixed > 0, |el| {
                        let streams_for_btn = streams.clone();
                        el.child(
                            div()
                                .mx_5()
                                .mb_2()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!(
                                            "Surround Audio Detected ({surround_unmixed} track{} >2ch) — Downmix to Stereo for universal playback.",
                                            if surround_unmixed == 1 { "" } else { "s" }
                                        )),
                                )
                                .child(
                                    Button::new("ar-downmix-all-surround")
                                        .outline()
                                        .xsmall()
                                        .label("Downmix Surround → Stereo")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let st = streams_for_btn.clone();
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| r.toggle_all_surround_downmix(&st),
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    .when(
                        mono_indices.len() >= 2 || first_stereo.is_some() || active_op.is_some(),
                        |el| {
                            let merge_idxs = mono_indices.iter().copied().take(2).collect::<Vec<_>>();
                            let stereo_info = first_stereo.clone();
                            let stereo_swap_idx = first_stereo.as_ref().map(|(i, _)| *i);
                            let is_merge = matches!(
                                active_op,
                                Some(AudioChannelOperation::MergeToStereo(_))
                            );
                            let is_split = matches!(
                                active_op,
                                Some(AudioChannelOperation::SplitToMono { .. })
                            );
                            let is_swap = matches!(
                                active_op,
                                Some(AudioChannelOperation::SwapChannels(_))
                            );
                            el.child(
                                div()
                                    .w_full()
                                    .px_5()
                                    .pb_2()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Channel Ops:"),
                                    )
                                    .when(merge_idxs.len() >= 2, |row| {
                                        let idxs = merge_idxs.clone();
                                        let b = Button::new("ar-op-merge")
                                            .xsmall()
                                            .label("Merge 2 Mono → Stereo");
                                        let b = if is_merge { b.primary() } else { b.outline() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            let idxs = idxs.clone();
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| {
                                                    r.mute_all = false;
                                                    r.mixdown_to_stereo = false;
                                                    r.channel_operation = if is_merge {
                                                        None
                                                    } else {
                                                        Some(AudioChannelOperation::MergeToStereo(
                                                            idxs.clone(),
                                                        ))
                                                    };
                                                },
                                                cx,
                                            );
                                        })))
                                    })
                                    .when_some(stereo_info, |row, (s_idx, layout)| {
                                        let b = Button::new("ar-op-split")
                                            .xsmall()
                                            .label("Split Stereo → 2× Mono");
                                        let b = if is_split { b.primary() } else { b.outline() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            let layout = layout.clone();
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| {
                                                    r.mute_all = false;
                                                    r.mixdown_to_stereo = false;
                                                    r.channel_operation = if is_split {
                                                        None
                                                    } else {
                                                        Some(AudioChannelOperation::SplitToMono {
                                                            stream_index: s_idx,
                                                            layout: layout.clone(),
                                                        })
                                                    };
                                                },
                                                cx,
                                            );
                                        })))
                                    })
                                    .when_some(stereo_swap_idx, |row, s_idx| {
                                        let b = Button::new("ar-op-swap")
                                            .xsmall()
                                            .label("Swap L/R");
                                        let b = if is_swap { b.primary() } else { b.outline() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_audio_routing(
                                                item_id,
                                                move |r| {
                                                    r.mute_all = false;
                                                    r.mixdown_to_stereo = false;
                                                    r.channel_operation = if is_swap {
                                                        None
                                                    } else {
                                                        Some(AudioChannelOperation::SwapChannels(
                                                            s_idx,
                                                        ))
                                                    };
                                                },
                                                cx,
                                            );
                                        })))
                                    })
                                    .when_some(active_op.clone(), |row, op| {
                                        row.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .text_xs()
                                                .text_color(design::chip::BLUE.fg)
                                                .child(format!("Active: {}", op.label())),
                                        )
                                        .child(
                                            Button::new("ar-op-clear")
                                                .ghost()
                                                .xsmall()
                                                .label("Clear Op")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.mutate_audio_routing(
                                                        item_id,
                                                        |r| r.channel_operation = None,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                        },
                    )
                    .child(design::divider_h())
                    // 2-Column Split: Input Tracks (left) | Output Tracks (right)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            // Left Column: Input Tracks
                            .child(
                                div()
                                    .id("ar-sheet-inputs")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .mb_1()
                                            .child("Input Tracks"),
                                    )
                                    .when(streams.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child("No audio streams detected in this file."),
                                        )
                                    })
                                    .children(streams.iter().enumerate().map(|(s_idx, stream)| {
                                        let label = stream.display_label(s_idx + 1);
                                        let details = stream.technical_details();
                                        div()
                                            .w_full()
                                            .px_3()
                                            .py_2p5()
                                            .rounded(design::radius::LG)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .child(icon(AmcIcon::Waveform, 15.0, rgb(0x3b82f6)))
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
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .text_color(fg)
                                                                    .truncate()
                                                                    .child(label),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .truncate()
                                                                    .child(details),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "ar-add-in-{s_idx}"
                                                    )))
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded(design::radius::PILL)
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(design::chip::BLUE.bg))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.mutate_audio_routing(
                                                            item_id,
                                                            |r| {
                                                                r.mute_all = false;
                                                                if let Some(existing) = r
                                                                    .tracks
                                                                    .iter_mut()
                                                                    .find(|t| {
                                                                        t.source_audio_index
                                                                            == s_idx
                                                                            && !t.enabled
                                                                    })
                                                                {
                                                                    existing.enabled = true;
                                                                } else {
                                                                    r.tracks.push(
                                                                        amc_core::AudioTrackRoute {
                                                                            source_audio_index:
                                                                                s_idx,
                                                                            enabled: true,
                                                                            downmix:
                                                                                amc_core::ChannelDownmix::Original,
                                                                            custom_title: None,
                                                                            encoding: amc_core::AudioTrackEncoding::Preset,
                                                                            mca_override: amc_core::AudioTrackMcaOverride::Auto,
                                                                            mca_audio_element: None,
                                                                        },
                                                                    );
                                                                }
                                                            },
                                                            cx,
                                                        );
                                                    }))
                                                    .child(icon(
                                                        AmcIcon::PlusFilled,
                                                        17.0,
                                                        rgb(0x3b82f6),
                                                    )),
                                            )
                                    })),
                            )
                            // Vertical 0.5px divider
                            .child(div().w(design::HAIRLINE).h_full().bg(design::ring::SUBTLE))
                            // Right Column: Output Tracks
                            .child(
                                div()
                                    .id("ar-sheet-outputs")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    // Rows and the end zone track the insertion gap while
                                    // dragging; the drop lands here so gaps between rows work too.
                                    .on_drop(cx.listener(
                                        move |this, drag: &DraggedAudioOutputs, _, cx| {
                                            let insertion = this.routing.audio_drop_insertion.take();
                                            if drag.item_id == item_id
                                                && let Some(gap) = insertion
                                            {
                                                let moving = drag.tracks.clone();
                                                this.reorder_audio_outputs(
                                                    item_id,
                                                    |order| moved_output_order(order, &moving, gap),
                                                    cx,
                                                );
                                            }
                                            cx.notify();
                                        },
                                    ))
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .mb_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Output Tracks"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "{} track{}",
                                                        if mute_all { 0 } else { enabled_count },
                                                        if enabled_count == 1 { "" } else { "s" }
                                                    )),
                                            ),
                                    )
                                    // Multi-select bulk output track toolbar (Swift AudioRoutingView parity)
                                    .when(!mute_all && !selected_outputs.is_empty(), |el| {
                                        let sel_count = selected_outputs.len();
                                        let sel_vec: Vec<usize> = {
                                            let mut v: Vec<usize> =
                                                selected_outputs.iter().copied().collect();
                                            v.sort_unstable();
                                            v
                                        };
                                        let sel_copy = sel_vec.clone();
                                        let sel_aac = sel_vec.clone();
                                        let sel_preset = sel_vec.clone();
                                        let sel_aac128 = sel_vec.clone();
                                        let sel_aac256 = sel_vec.clone();
                                        let sel_aac320 = sel_vec.clone();
                                        let sel_rm = sel_vec;
                                        el.child(
                                            div()
                                                .w_full()
                                                .px_2p5()
                                                .py_1p5()
                                                .mb_1()
                                                .rounded(design::radius::MD)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(design::chip::BLUE.fg)
                                                        .child(format!("{sel_count} selected")),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            Button::new("ar-bulk-up")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("↑")
                                                                .disabled(!can_shift_up)
                                                                .tooltip(format!(
                                                                    "Move selected tracks up ({})",
                                                                    amc_core::KeyBinding::primary("up").display_label()
                                                                ))
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.shift_selected_audio_outputs(item_id, -1, cx);
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-dn")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("↓")
                                                                .disabled(!can_shift_down)
                                                                .tooltip(format!(
                                                                    "Move selected tracks down ({})",
                                                                    amc_core::KeyBinding::primary("down").display_label()
                                                                ))
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.shift_selected_audio_outputs(item_id, 1, cx);
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-preset")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Preset")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_preset {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Preset;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-copy")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Copy")
                                                                .tooltip("Copy audio stream (skipped for downmixed tracks)")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_copy {
                                                                                if let Some(t) = r.tracks.get_mut(pos)
                                                                                    && t.downmix == amc_core::ChannelDownmix::Original
                                                                                {
                                                                                    t.encoding = AudioTrackEncoding::Copy;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac128")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("128k")
                                                                .tooltip("Set selected tracks to AAC 128k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac128 {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac128;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("192k")
                                                                .tooltip("Set selected tracks to AAC 192k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac192;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac256")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("256k")
                                                                .tooltip("Set selected tracks to AAC 256k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac256 {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac256;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-aac320")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("320k")
                                                                .tooltip("Set selected tracks to AAC 320k")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_aac320 {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.encoding = AudioTrackEncoding::Aac320;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("ar-bulk-rm")
                                                                .danger()
                                                                .xsmall()
                                                                .label("Remove")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.routing.audio_selected_tracks.clear();
                                                                    this.mutate_audio_routing(
                                                                        item_id,
                                                                        |r| {
                                                                            for &pos in &sel_rm {
                                                                                if let Some(t) = r.tracks.get_mut(pos) {
                                                                                    t.enabled = false;
                                                                                }
                                                                            }
                                                                        },
                                                                        cx,
                                                                    );
                                                                })),
                                                        ),
                                                ),
                                        )
                                    })
                                    .when(mute_all || enabled_routes.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .p_4()
                                                .rounded(design::radius::MD)
                                                .bg(design::surface::SUBSURFACE)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::SUBTLE)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if mute_all {
                                                    "Audio is muted. Toggle Mute Audio off to include output tracks."
                                                } else {
                                                    "No output tracks active. Click + on an Input Track to add it."
                                                }),
                                        )
                                    })
                                    .when(!mute_all, |el| {
                                        el.children(enabled_routes.into_iter().enumerate().map(
                                            |(display_idx, (raw_pos, route))| {
                                                let stream = streams.get(route.source_audio_index);
                                                let label = stream
                                                    .map(|s| {
                                                        s.display_label(
                                                            route.source_audio_index + 1,
                                                        )
                                                    })
                                                    .unwrap_or_else(|| {
                                                        format!(
                                                            "Track {}",
                                                            route.source_audio_index + 1
                                                        )
                                                    });
                                                let details = stream
                                                    .map(|s| s.technical_details())
                                                    .unwrap_or_default();
                                                let downmix_lbl = route.downmix.label();
                                                let is_downmixed =
                                                    route.downmix != amc_core::ChannelDownmix::Original;
                                                let enc_lbl = route.encoding.label();
                                                let mca_lbl = route.mca_override.label();
                                                let mca_elem_lbl = route
                                                    .mca_audio_element
                                                    .map(|e| format!("El: {}", e.short_label()))
                                                    .unwrap_or_else(|| "El: Auto".to_string());
                                                let is_row_selected = selected_outputs.contains(&raw_pos);
                                                // Dragging a selected row carries the whole selection;
                                                // an unselected row is selected and moves alone (Swift).
                                                let drag_payload = DraggedAudioOutputs {
                                                    item_id,
                                                    grabbed: raw_pos,
                                                    tracks: if is_row_selected {
                                                        selected_outputs.clone()
                                                    } else {
                                                        HashSet::from([raw_pos])
                                                    },
                                                    label: if is_row_selected && selected_outputs.len() > 1 {
                                                        format!("{} tracks", selected_outputs.len())
                                                    } else {
                                                        label.clone()
                                                    },
                                                };
                                                let drag_view = view_handle.clone();
                                                let range_order = output_order.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "ar-out-row-{raw_pos}"
                                                    )))
                                                    .relative()
                                                    .w_full()
                                                    .px_3()
                                                    .py_2p5()
                                                    .rounded(design::radius::LG)
                                                    .bg(if is_row_selected {
                                                        design::surface::CARD_SELECTED
                                                    } else {
                                                        design::surface::CARD
                                                    })
                                                    .border(design::HAIRLINE)
                                                    .border_color(if is_row_selected {
                                                        design::ring::SELECTED
                                                    } else {
                                                        design::ring::DEFAULT
                                                    })
                                                    .shadow(design::shadow::card())
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                        let mods = ev.modifiers();
                                                        if mods.shift
                                                            && let Some(anchor) = this.routing.audio_last_clicked_track
                                                        {
                                                            let (lo, hi) = if anchor <= raw_pos {
                                                                (anchor, raw_pos)
                                                            } else {
                                                                (raw_pos, anchor)
                                                            };
                                                            // Only visible outputs; hidden tracks sit between them.
                                                            for &idx in range_order.iter().filter(|&&idx| (lo..=hi).contains(&idx)) {
                                                                this.routing.audio_selected_tracks.insert(idx);
                                                            }
                                                        } else if mods.platform || mods.control {
                                                            if !this.routing.audio_selected_tracks.remove(&raw_pos) {
                                                                this.routing.audio_selected_tracks.insert(raw_pos);
                                                            }
                                                            this.routing.audio_last_clicked_track = Some(raw_pos);
                                                        } else if this.routing.audio_selected_tracks.len() == 1
                                                            && this.routing.audio_selected_tracks.contains(&raw_pos)
                                                        {
                                                            this.routing.audio_selected_tracks.clear();
                                                            this.routing.audio_last_clicked_track = None;
                                                        } else {
                                                            this.routing.audio_selected_tracks.clear();
                                                            this.routing.audio_selected_tracks.insert(raw_pos);
                                                            this.routing.audio_last_clicked_track = Some(raw_pos);
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .on_drag(drag_payload, move |d, _, _, cx| {
                                                        let grabbed = d.grabbed;
                                                        drag_view
                                                            .update(cx, |this, cx| {
                                                                this.routing.audio_drop_insertion = None;
                                                                if !this.routing.audio_selected_tracks.contains(&grabbed) {
                                                                    this.routing.audio_selected_tracks =
                                                                        HashSet::from([grabbed]);
                                                                    this.routing.audio_last_clicked_track = Some(grabbed);
                                                                }
                                                                cx.notify();
                                                            })
                                                            .ok();
                                                        let label = d.label.clone();
                                                        cx.new(|_| AudioOutputDragGhost { label })
                                                    })
                                                    .on_drag_move(cx.listener(
                                                        move |this, ev: &DragMoveEvent<DraggedAudioOutputs>, _, cx| {
                                                            if !ev.bounds.contains(&ev.event.position) {
                                                                return;
                                                            }
                                                            let gap = if ev.event.position.y < ev.bounds.center().y {
                                                                display_idx
                                                            } else {
                                                                display_idx + 1
                                                            };
                                                            if this.routing.audio_drop_insertion != Some(gap) {
                                                                this.routing.audio_drop_insertion = Some(gap);
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                    .when(drop_insertion == Some(display_idx), |row| {
                                                        row.child(audio_output_drop_line().top(px(-5.5)))
                                                    })
                                                    .when(
                                                        drop_insertion == Some(enabled_count)
                                                            && display_idx + 1 == enabled_count,
                                                        |row| row.child(audio_output_drop_line().bottom(px(-5.5))),
                                                    )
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
                                                            .gap_2p5()
                                                            // Blue numbered output badge
                                                            .child(
                                                                div()
                                                                    .w(px(22.0))
                                                                    .h(px(22.0))
                                                                    .flex_shrink_0()
                                                                    .rounded(design::radius::PILL)
                                                                    .bg(rgb(0x2563eb))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .text_xs()
                                                                    .font_weight(FontWeight::BOLD)
                                                                    .text_color(rgb(0xffffff))
                                                                    .child(format!(
                                                                        "{}",
                                                                        display_idx + 1
                                                                    )),
                                                            )
                                                            .child(icon(
                                                                AmcIcon::Waveform,
                                                                14.0,
                                                                rgb(0xa1a1aa),
                                                            ))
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
                                                                            .font_weight(
                                                                                FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(fg)
                                                                            .truncate()
                                                                            .child(label),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(muted)
                                                                            .truncate()
                                                                            .child(details),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .flex_shrink_0()
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-dm-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(downmix_lbl)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                r.cycle_downmix(
                                                                                    raw_pos,
                                                                                );
                                                                                // Copy codec is invalid when downmixing channels in FFmpeg
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos)
                                                                                    && t.downmix != amc_core::ChannelDownmix::Original
                                                                                    && t.encoding == AudioTrackEncoding::Copy
                                                                                {
                                                                                    t.encoding = AudioTrackEncoding::Preset;
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-enc-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(enc_lbl)
                                                                .tooltip(if is_downmixed {
                                                                    "Audio codec (Copy disabled while downmixed)"
                                                                } else {
                                                                    "Cycle per-track audio codec"
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                r.cycle_encoding(
                                                                                    raw_pos,
                                                                                );
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos)
                                                                                    && t.downmix != amc_core::ChannelDownmix::Original
                                                                                    && t.encoding == AudioTrackEncoding::Copy
                                                                                {
                                                                                    t.encoding = t.encoding.next();
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-mca-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(mca_lbl)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                r.cycle_mca_override(
                                                                                    raw_pos,
                                                                                )
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new(SharedString::from(
                                                                    format!("ar-s-mca-el-{raw_pos}"),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(mca_elem_lbl)
                                                                .tooltip("Cycle broadcast MXF MCA Audio Element (MP / M&E / DX / AD / DVS)")
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_audio_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                    let all = amc_core::McaStandardAudioElement::ALL;
                                                                                    t.mca_audio_element = match t.mca_audio_element {
                                                                                        None => Some(all[0]),
                                                                                        Some(cur) => {
                                                                                            let idx = all.iter().position(|e| *e == cur).unwrap_or(0);
                                                                                            all.get(idx + 1).copied()
                                                                                        }
                                                                                    };
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                            .when(enabled_count > 1, |row| {
                                                                row.child(
                                                                    Button::new(
                                                                        SharedString::from(format!(
                                                                            "ar-s-up-{raw_pos}"
                                                                        )),
                                                                    )
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .disabled(display_idx == 0)
                                                                    .label("↑")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let only = HashSet::from([raw_pos]);
                                                                            this.reorder_audio_outputs(
                                                                                item_id,
                                                                                |order| shifted_output_order(order, &only, -1),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                                .child(
                                                                    Button::new(
                                                                        SharedString::from(format!(
                                                                            "ar-s-dn-{raw_pos}"
                                                                        )),
                                                                    )
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .disabled(display_idx + 1 >= enabled_count)
                                                                    .label("↓")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let only = HashSet::from([raw_pos]);
                                                                            this.reorder_audio_outputs(
                                                                                item_id,
                                                                                |order| shifted_output_order(order, &only, 1),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                            })
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!(
                                                                            "ar-s-rm-{raw_pos}"
                                                                        ),
                                                                    ))
                                                                    .w(px(24.0))
                                                                    .h(px(24.0))
                                                                    .rounded(design::radius::PILL)
                                                                    .cursor_pointer()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .hover(|s| {
                                                                        s.bg(design::chip::RED.bg)
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_audio_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    r.toggle_track(
                                                                                        raw_pos,
                                                                                    )
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child(icon(
                                                                        AmcIcon::MinusFilled,
                                                                        17.0,
                                                                        rgb(0xef4444),
                                                                    )),
                                                            ),
                                                    )
                                            },
                                        ))
                                    })
                                    // Drop zone below the last row, for moving tracks to the end.
                                    .when(!mute_all && enabled_count > 0, |el| {
                                        el.child(
                                            div()
                                                .id("ar-out-drop-end")
                                                .w_full()
                                                .h(px(32.0))
                                                .flex_shrink_0()
                                                .on_drag_move(cx.listener(
                                                    move |this, ev: &DragMoveEvent<DraggedAudioOutputs>, _, cx| {
                                                        if ev.bounds.contains(&ev.event.position)
                                                            && this.routing.audio_drop_insertion != Some(enabled_count)
                                                        {
                                                            this.routing.audio_drop_insertion = Some(enabled_count);
                                                            cx.notify();
                                                        }
                                                    },
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .when(!validation_messages.is_empty(), |el| {
                        el.child(design::divider_h()).child(
                            div()
                                .w_full()
                                .px_5()
                                .py_2()
                                .bg(design::surface::SUBSURFACE)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(validation_messages.into_iter().map(|msg| {
                                    let is_warn = msg.starts_with("Warning:");
                                    div()
                                        .text_xs()
                                        .text_color(if is_warn {
                                            design::banner::WARNING.fg
                                        } else {
                                            design::banner::INFO.fg
                                        })
                                        .child(msg)
                                })),
                        )
                    })
                    .child(design::divider_h())
                    // Bottom bar: Reset circle + Close circle (matching SCR-20261210-qdrq)
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("ar-sheet-reset")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(it) = this.find_item_mut(item_id)
                                            && let Some(m) = &it.metadata
                                        {
                                            it.audio_routing = Some(
                                                AudioRoutingConfig::from_streams(&m.audio_streams),
                                            );
                                            cx.notify();
                                        }
                                    }))
                                    .child(icon(AmcIcon::ResetCircle, 14.0, fg)),
                            )
                            .child(
                                div()
                                    .id("ar-sheet-close")
                                    .w(px(30.0))
                                    .h(px(30.0))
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
                                    .child(icon(AmcIcon::Close, 14.0, fg)),
                            ),
                    ),
            )
    }

    pub(super) fn render_subtitle_routing_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let thumb = self.thumbnails.get(&item_id).cloned();
        let sub_streams = item
            .and_then(|i| i.metadata.as_ref())
            .map(|m| m.subtitle_streams.clone())
            .unwrap_or_default();
        let audio_streams = item
            .and_then(|i| i.metadata.as_ref())
            .map(|m| m.audio_streams.clone())
            .unwrap_or_default();
        let decodable_audio: Vec<(usize, amc_core::AudioStream)> = audio_streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_decodable())
            .map(|(idx, s)| (idx, s.clone()))
            .collect();
        let keep_subs_default = self.settings.keep_subtitles;
        let routing = item
            .and_then(|i| i.subtitle_routing.clone())
            .unwrap_or_else(|| {
                let mut cfg = SubtitleRoutingConfig::from_streams(&sub_streams, keep_subs_default);
                if let Some(att) = item.and_then(|i| i.subtitle.as_ref()) {
                    cfg.tracks.push(SubtitleTrackRoute::from_legacy_attachment(att));
                }
                cfg
            });
        let eff_preset = item
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let out_ext = eff_preset.output_extension(
            &self.settings.preset_options,
            item.map(|i| i.source_path.as_path()),
        );
        let has_speed_change = item
            .and_then(|i| i.adjustments.as_ref())
            .is_some_and(|a| a.has_speed_change());
        let strip_all = routing.strip_all;
        let validation_messages =
            routing.validate_for_preset(eff_preset, &out_ext, &sub_streams, has_speed_change);
        let enabled_routes: Vec<(usize, SubtitleTrackRoute)> = routing
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.enabled)
            .map(|(idx, t)| (idx, t.clone()))
            .collect();
        let enabled_count = enabled_routes.len();
        let total_tracks = routing.tracks.len();
        let fallback_whisper_lang = self.settings.whisper_language.clone();
        let fallback_ocr_lang = self.settings.ocr_language.clone();

        div()
            .id("subtitle-routing-sheet-backdrop")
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
                    this.commit_subtitle_track_title(cx);
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(960.0))
                    .max_h(px(680.0))
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    // Header: Title + Filename + Description on left, Transcript Editor + Thumbnail on right
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_4()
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
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Subtitle Track Routing"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .truncate()
                                            .child(file_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Route embedded & external subtitles, transcribe multiple audio languages, and set language metadata"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("sr-open-transcript-editor")
                                            .outline()
                                            .small()
                                            .label("Transcript Editor…")
                                            .tooltip("Open interactive Whisper & OCR Transcript Editor for this clip")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.commit_subtitle_track_title(cx);
                                                this.active_sheet = None;
                                                this.open_transcription_for_item(Some(item_id), cx);
                                            })),
                                    )
                                    .when_some(thumb, |el, t| {
                                        el.child(
                                            div()
                                                .w(px(108.0))
                                                .h(px(62.0))
                                                .flex_shrink_0()
                                                .rounded(design::radius::MD)
                                                .overflow_hidden()
                                                .bg(design::surface::WELL)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::DEFAULT)
                                                .child(img(t).size_full().object_fit(ObjectFit::Cover)),
                                        )
                                    }),
                            ),
                    )
                    .child(design::divider_h())
                    // Strip Subtitles toggle + Quick Actions bar (mirrors Mute Audio + Mixdown bar)
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(icon(
                                        AmcIcon::Subtitles,
                                        18.0,
                                        if strip_all {
                                            rgb(0xf87171)
                                        } else {
                                            rgb(0xc084fc)
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Strip Subtitles"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(if strip_all {
                                                        "All subtitle tracks will be omitted from output"
                                                    } else {
                                                        "Configured subtitle tracks will be included in output"
                                                    }),
                                            ),
                                    )
                                    // macOS-style sliding toggle pill
                                    .child(
                                        div()
                                            .id("sr-sheet-strip-toggle")
                                            .w(px(40.0))
                                            .h(px(22.0))
                                            .px(px(2.0))
                                            .rounded(design::radius::PILL)
                                            .bg(if strip_all {
                                                rgb(0xef4444)
                                            } else {
                                                design::surface::PILL_NEUTRAL
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .when(strip_all, |el| el.justify_end())
                                            .when(!strip_all, |el| el.justify_start())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.mutate_subtitle_routing(
                                                    item_id,
                                                    |r| r.strip_all = !r.strip_all,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .w(px(17.0))
                                                    .h(px(17.0))
                                                    .rounded(design::radius::PILL)
                                                    .bg(rgb(0xffffff)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("sr-add-ext-file")
                                            .outline()
                                            .xsmall()
                                            .label("+ Add Subtitle File…")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.pick_external_subtitles_for_routing(item_id, cx);
                                            })),
                                    )
                                    .when(!decodable_audio.is_empty(), |el| {
                                        let streams_all = audio_streams.clone();
                                        let fallback_lang = fallback_whisper_lang.clone();
                                        let lbl = if decodable_audio.len() > 1 {
                                            format!(
                                                "+ Transcribe All {} Audio Tracks",
                                                decodable_audio.len()
                                            )
                                        } else {
                                            "+ Transcribe Audio (Whisper)".to_string()
                                        };
                                        el.child(
                                            Button::new("sr-transcribe-all-audio")
                                                .outline()
                                                .xsmall()
                                                .label(lbl)
                                                .tooltip("Add a Whisper subtitle track for every audio track, inheriting each track's language metadata")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let st = streams_all.clone();
                                                    let fl = fallback_lang.clone();
                                                    this.mutate_subtitle_routing(
                                                        item_id,
                                                        move |r| {
                                                            r.add_all_audio_transcriptions(&st, &fl);
                                                        },
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(design::divider_h())
                    // 2-Column Split: Sources (left) | Output Subtitle Tracks (right)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            // Left Column: Sources (Embedded Subtitles + Audio Tracks for Whisper + External File)
                            .child(
                                div()
                                    .id("sr-sheet-inputs")
                                    .w(px(360.0))
                                    .flex_shrink_0()
                                    .h_full()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    // Section 1: Embedded Subtitle Streams
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Embedded Subtitle Tracks"),
                                            )
                                            .when(sub_streams.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .child("No embedded subtitle streams detected."),
                                                )
                                            })
                                            .children(sub_streams.iter().enumerate().map(|(s_idx, stream)| {
                                                let label = stream.display_label(s_idx + 1);
                                                let details = stream.technical_details();
                                                let is_bmp = stream.is_bitmap();
                                                let stream_clone = stream.clone();
                                                let stream_for_ocr = stream.clone();
                                                let ocr_fallback = fallback_ocr_lang.clone();
                                                div()
                                                    .w_full()
                                                    .px_3()
                                                    .py_2()
                                                    .rounded(design::radius::LG)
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
                                                            .items_center()
                                                            .gap_2()
                                                            .child(icon(
                                                                AmcIcon::Subtitles,
                                                                14.0,
                                                                rgb(0xc084fc),
                                                            ))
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
                                                                            .font_weight(FontWeight::SEMIBOLD)
                                                                            .text_color(fg)
                                                                            .truncate()
                                                                            .child(label),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(muted)
                                                                            .truncate()
                                                                            .child(details),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .flex_shrink_0()
                                                            .when(is_bmp, |row| {
                                                                row.child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "sr-add-ocr-{s_idx}"
                                                                    )))
                                                                    .outline()
                                                                    .xsmall()
                                                                    .label("+ OCR")
                                                                    .tooltip("Convert bitmap subtitle to text SRT via Tesseract OCR")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let st = stream_for_ocr.clone();
                                                                            let fl = ocr_fallback.clone();
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                move |r| {
                                                                                    r.add_bitmap_ocr(
                                                                                        s_idx,
                                                                                        Some(&st),
                                                                                        &fl,
                                                                                    );
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                            })
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "sr-add-emb-{s_idx}"
                                                                    )))
                                                                    .w(px(24.0))
                                                                    .h(px(24.0))
                                                                    .rounded(design::radius::PILL)
                                                                    .cursor_pointer()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .hover(|s| s.bg(design::chip::BLUE.bg))
                                                                    .tooltip(design::tooltip("Add embedded subtitle track to output"))
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let st = stream_clone.clone();
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                move |r| {
                                                                                    r.add_embedded_stream(
                                                                                        s_idx,
                                                                                        &st,
                                                                                    );
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child(icon(
                                                                        AmcIcon::PlusFilled,
                                                                        17.0,
                                                                        rgb(0x3b82f6),
                                                                    )),
                                                            ),
                                                    )
                                            })),
                                    )
                                    // Section 2: Audio Tracks → Whisper Transcription
                                    .child(design::divider_h())
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Audio Tracks (Whisper Transcribe)"),
                                            )
                                            .when(decodable_audio.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .child("No audio streams available to transcribe."),
                                                )
                                            })
                                            .children(decodable_audio.iter().map(|(a_idx, stream)| {
                                                let idx = *a_idx;
                                                let label = stream.display_label(idx + 1);
                                                let details = stream.technical_details();
                                                let stream_clone = stream.clone();
                                                let fallback_lang = fallback_whisper_lang.clone();
                                                div()
                                                    .w_full()
                                                    .px_3()
                                                    .py_2()
                                                    .rounded(design::radius::LG)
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
                                                            .items_center()
                                                            .gap_2()
                                                            .child(icon(
                                                                AmcIcon::Waveform,
                                                                14.0,
                                                                rgb(0x3b82f6),
                                                            ))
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
                                                                            .font_weight(FontWeight::SEMIBOLD)
                                                                            .text_color(fg)
                                                                            .truncate()
                                                                            .child(label),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(muted)
                                                                            .truncate()
                                                                            .child(details),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "sr-add-whisper-{idx}"
                                                            )))
                                                            .w(px(24.0))
                                                            .h(px(24.0))
                                                            .rounded(design::radius::PILL)
                                                            .cursor_pointer()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .hover(|s| s.bg(design::chip::PURPLE.bg))
                                                            .tooltip(design::tooltip(
                                                                "Add Whisper transcription subtitle track from this audio stream",
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let st = stream_clone.clone();
                                                                    let fl = fallback_lang.clone();
                                                                    this.mutate_subtitle_routing(
                                                                        item_id,
                                                                        move |r| {
                                                                            r.add_audio_transcription(
                                                                                idx,
                                                                                Some(&st),
                                                                                &fl,
                                                                            );
                                                                        },
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(icon(
                                                                AmcIcon::PlusFilled,
                                                                17.0,
                                                                rgb(0xc084fc),
                                                            )),
                                                    )
                                            })),
                                    ),
                            )
                            // Vertical 0.5px divider
                            .child(div().w(design::HAIRLINE).h_full().bg(design::ring::SUBTLE))
                            // Right Column: Output Subtitle Tracks
                            .child(
                                div()
                                    .id("sr-sheet-outputs")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .p_4()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .mb_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Output Subtitle Tracks"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "{} track{}",
                                                        if strip_all { 0 } else { enabled_count },
                                                        if enabled_count == 1 { "" } else { "s" }
                                                    )),
                                            ),
                                    )
                                    // Multi-select bulk toolbar (mirrors Audio Routing)
                                    .when(
                                        !strip_all && !self.routing.subtitle_selected_tracks.is_empty(),
                                        |el| {
                                            let sel_count =
                                                self.routing.subtitle_selected_tracks.len();
                                            let sel_vec: Vec<usize> = {
                                                let mut v: Vec<usize> = self
                                                    .routing.subtitle_selected_tracks
                                                    .iter()
                                                    .copied()
                                                    .collect();
                                                v.sort_unstable();
                                                v
                                            };
                                            let sel_up = sel_vec.clone();
                                            let sel_dn = sel_vec.clone();
                                            let sel_rm = sel_vec.clone();
                                            el.child(
                                                div()
                                                    .w_full()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .mb_1()
                                                    .rounded(design::radius::MD)
                                                    .bg(design::chip::PURPLE.bg)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::chip::PURPLE.border)
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(design::chip::PURPLE.fg)
                                                            .child(format!("{sel_count} selected")),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .flex_wrap()
                                                            .gap_1()
                                                            .child(
                                                                Button::new("sr-bulk-up")
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label("↑")
                                                                    .tooltip("Move selected tracks up")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let mut next_sel =
                                                                                HashSet::new();
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    for &pos in &sel_up {
                                                                                        if pos > 0 {
                                                                                            r.move_up(pos);
                                                                                            next_sel.insert(pos - 1);
                                                                                        } else {
                                                                                            next_sel.insert(pos);
                                                                                        }
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                            this.routing.subtitle_selected_tracks =
                                                                                next_sel;
                                                                        },
                                                                    )),
                                                            )
                                                            .child(
                                                                Button::new("sr-bulk-dn")
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label("↓")
                                                                    .tooltip("Move selected tracks down")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let mut next_sel =
                                                                                HashSet::new();
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    let len = r.tracks.len();
                                                                                    for &pos in sel_dn.iter().rev() {
                                                                                        if pos + 1 < len {
                                                                                            r.move_down(pos);
                                                                                            next_sel.insert(pos + 1);
                                                                                        } else {
                                                                                            next_sel.insert(pos);
                                                                                        }
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                            this.routing.subtitle_selected_tracks =
                                                                                next_sel;
                                                                        },
                                                                    )),
                                                            )
                                                            .children(
                                                                ["eng", "nor", "swe", "deu", "fra", "spa"]
                                                                    .into_iter()
                                                                    .map(|code| {
                                                                        let sel_l = sel_vec.clone();
                                                                        Button::new(SharedString::from(
                                                                            format!("sr-bulk-lang-{code}"),
                                                                        ))
                                                                        .ghost()
                                                                        .xsmall()
                                                                        .label(code.to_uppercase())
                                                                        .on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                let sl = sel_l.clone();
                                                                                this.mutate_subtitle_routing(
                                                                                    item_id,
                                                                                    move |r| {
                                                                                        for pos in sl {
                                                                                            if let Some(t) = r.tracks.get_mut(pos) {
                                                                                                t.set_language_iso(code);
                                                                                            }
                                                                                        }
                                                                                    },
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        ))
                                                                    }),
                                                            )
                                                            .child(
                                                                Button::new("sr-bulk-rm")
                                                                    .danger()
                                                                    .xsmall()
                                                                    .label("Remove")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.routing.subtitle_selected_tracks
                                                                                .clear();
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    for &pos in sel_rm.iter().rev() {
                                                                                        r.remove_track(pos);
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            ),
                                                    ),
                                            )
                                        },
                                    )
                                    .when(strip_all || enabled_routes.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .p_4()
                                                .rounded(design::radius::MD)
                                                .bg(design::surface::SUBSURFACE)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::SUBTLE)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(if strip_all {
                                                    "Subtitles are stripped. Toggle Strip Subtitles off to include output tracks."
                                                } else {
                                                    "No output subtitle tracks active. Click + on an embedded track, an audio track (Whisper), or '+ Add Subtitle File…'."
                                                }),
                                        )
                                    })
                                    .when(!strip_all, |el| {
                                        el.children(enabled_routes.into_iter().enumerate().map(
                                            |(display_idx, (raw_pos, route))| {
                                                let display_title =
                                                    route.display_title(&sub_streams, &audio_streams);
                                                let current_title_for_edit = route
                                                    .title
                                                    .clone()
                                                    .unwrap_or_else(|| display_title.clone());
                                                let details = route.source_summary(&sub_streams);
                                                let iso = route.normalized_language();
                                                let lang_label = if iso == "und" {
                                                    "Lang: UND ▾".to_string()
                                                } else {
                                                    format!(
                                                        "Lang: {} ({}) ▾",
                                                        language_display_name(&iso),
                                                        iso.to_uppercase()
                                                    )
                                                };
                                                let is_generated = route.source.is_generated();
                                                let is_burn = route.mode == SubtitleMode::BurnIn;
                                                let is_default = route.is_default;
                                                let is_forced = route.is_forced;
                                                let is_row_selected = self
                                                    .routing.subtitle_selected_tracks
                                                    .contains(&raw_pos);
                                                let is_lang_open = self
                                                    .routing.subtitle_expanded_lang_track
                                                    == Some(raw_pos);
                                                let is_editing_title = self
                                                    .routing.subtitle_editing_title
                                                    == Some((item_id, raw_pos));
                                                let whisper_translate = match &route.source {
                                                    SubtitleTrackSource::TranscribeAudio {
                                                        translate_to_english,
                                                        ..
                                                    } => Some(*translate_to_english),
                                                    _ => None,
                                                };
                                                let delivery_label = match (
                                                    route.embed_in_output,
                                                    route.keep_sidecar,
                                                ) {
                                                    (true, true) => "Embed + SRT",
                                                    (true, false) => "Embed Only",
                                                    (false, _) => "SRT Sidecar",
                                                };
                                                let burn_style = route.burn_style.clone();

                                                div()
                                                    .id(SharedString::from(format!(
                                                        "sr-out-row-{raw_pos}"
                                                    )))
                                                    .w_full()
                                                    .px_3()
                                                    .py_2p5()
                                                    .rounded(design::radius::LG)
                                                    .bg(if is_row_selected {
                                                        design::surface::CARD_SELECTED
                                                    } else {
                                                        design::surface::CARD
                                                    })
                                                    .border(design::HAIRLINE)
                                                    .border_color(if is_row_selected {
                                                        design::ring::SELECTED
                                                    } else {
                                                        design::ring::DEFAULT
                                                    })
                                                    .shadow(design::shadow::card())
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                        let mods = ev.modifiers();
                                                        if mods.shift
                                                            && let Some(anchor) = this.routing.subtitle_last_clicked_track
                                                        {
                                                            let (lo, hi) = if anchor <= raw_pos {
                                                                (anchor, raw_pos)
                                                            } else {
                                                                (raw_pos, anchor)
                                                            };
                                                            for idx in lo..=hi {
                                                                this.routing.subtitle_selected_tracks.insert(idx);
                                                            }
                                                        } else if mods.platform || mods.control {
                                                            if !this.routing.subtitle_selected_tracks.remove(&raw_pos) {
                                                                this.routing.subtitle_selected_tracks.insert(raw_pos);
                                                            }
                                                            this.routing.subtitle_last_clicked_track = Some(raw_pos);
                                                        } else if this.routing.subtitle_selected_tracks.len() == 1
                                                            && this.routing.subtitle_selected_tracks.contains(&raw_pos)
                                                        {
                                                            this.routing.subtitle_selected_tracks.clear();
                                                            this.routing.subtitle_last_clicked_track = None;
                                                        } else {
                                                            this.routing.subtitle_selected_tracks.clear();
                                                            this.routing.subtitle_selected_tracks.insert(raw_pos);
                                                            this.routing.subtitle_last_clicked_track = Some(raw_pos);
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .flex()
                                                    .flex_col()
                                                    .gap_2()
                                                    // Row 1: Output badge, icon, title + source details, reorder & remove
                                                    .child(
                                                        div()
                                                            .w_full()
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
                                                                    .gap_2p5()
                                                                    .child(
                                                                        div()
                                                                            .w(px(22.0))
                                                                            .h(px(22.0))
                                                                            .flex_shrink_0()
                                                                            .rounded(design::radius::PILL)
                                                                            .bg(if is_burn {
                                                                                rgb(0xd97706)
                                                                            } else if is_generated {
                                                                                rgb(0x9333ea)
                                                                            } else {
                                                                                rgb(0x2563eb)
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_center()
                                                                            .text_xs()
                                                                            .font_weight(FontWeight::BOLD)
                                                                            .text_color(rgb(0xffffff))
                                                                            .child(if is_burn {
                                                                                "B".to_string()
                                                                            } else {
                                                                                format!("{}", display_idx + 1)
                                                                            }),
                                                                    )
                                                                    .child(icon(
                                                                        if is_generated {
                                                                            AmcIcon::Sparkles
                                                                        } else {
                                                                            AmcIcon::Subtitles
                                                                        },
                                                                        14.0,
                                                                        if is_generated {
                                                                            rgb(0xc084fc)
                                                                        } else {
                                                                            rgb(0xa1a1aa)
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .flex()
                                                                            .flex_col()
                                                                            .gap(px(1.0))
                                                                            .child(if is_editing_title {
                                                                                div()
                                                                                    .on_mouse_down(
                                                                                        MouseButton::Left,
                                                                                        |_, _, cx| cx.stop_propagation(),
                                                                                    )
                                                                                    .child(
                                                                                        Input::new(
                                                                                            &self.subtitle_title_input,
                                                                                        )
                                                                                        .xsmall(),
                                                                                    )
                                                                                    .into_any_element()
                                                                            } else {
                                                                                div()
                                                                                    .text_xs()
                                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                                    .text_color(fg)
                                                                                    .truncate()
                                                                                    .child(display_title)
                                                                                    .into_any_element()
                                                                            })
                                                                            .child(
                                                                                div()
                                                                                    .text_xs()
                                                                                    .text_color(muted)
                                                                                    .truncate()
                                                                                    .child(details),
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .flex_shrink_0()
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| cx.stop_propagation(),
                                                                    )
                                                                    .when(total_tracks > 1, |row| {
                                                                        row.child(
                                                                            Button::new(SharedString::from(format!(
                                                                                "sr-s-up-{raw_pos}"
                                                                            )))
                                                                            .ghost()
                                                                            .xsmall()
                                                                            .disabled(raw_pos == 0)
                                                                            .label("↑")
                                                                            .on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.mutate_subtitle_routing(
                                                                                        item_id,
                                                                                        |r| r.move_up(raw_pos),
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            )),
                                                                        )
                                                                        .child(
                                                                            Button::new(SharedString::from(format!(
                                                                                "sr-s-dn-{raw_pos}"
                                                                            )))
                                                                            .ghost()
                                                                            .xsmall()
                                                                            .disabled(
                                                                                raw_pos + 1 >= total_tracks,
                                                                            )
                                                                            .label("↓")
                                                                            .on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.mutate_subtitle_routing(
                                                                                        item_id,
                                                                                        |r| r.move_down(raw_pos),
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            )),
                                                                        )
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(format!(
                                                                                "sr-s-rm-{raw_pos}"
                                                                            )))
                                                                            .w(px(24.0))
                                                                            .h(px(24.0))
                                                                            .rounded(design::radius::PILL)
                                                                            .cursor_pointer()
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_center()
                                                                            .hover(|s| s.bg(design::chip::RED.bg))
                                                                            .on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.routing.subtitle_selected_tracks
                                                                                        .remove(&raw_pos);
                                                                                    if this.routing.subtitle_expanded_lang_track
                                                                                        == Some(raw_pos)
                                                                                    {
                                                                                        this.routing.subtitle_expanded_lang_track =
                                                                                            None;
                                                                                    }
                                                                                    this.mutate_subtitle_routing(
                                                                                        item_id,
                                                                                        |r| r.remove_track(raw_pos),
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            ))
                                                                            .child(icon(
                                                                                AmcIcon::MinusFilled,
                                                                                17.0,
                                                                                rgb(0xef4444),
                                                                            )),
                                                                    ),
                                                            ),
                                                    )
                                                    // Row 2: Per-track metadata & controls strip
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .flex()
                                                            .items_center()
                                                            .flex_wrap()
                                                            .gap_1()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            // Language tag selector button
                                                            .child({
                                                                let b = Button::new(SharedString::from(format!(
                                                                    "sr-lang-{raw_pos}"
                                                                )))
                                                                .xsmall()
                                                                .label(lang_label)
                                                                .tooltip("Set ISO 639-2 language metadata & Whisper/OCR language");
                                                                let b = if is_lang_open {
                                                                    b.primary()
                                                                } else {
                                                                    b.outline()
                                                                };
                                                                b.on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.routing.subtitle_expanded_lang_track =
                                                                            if this.routing.subtitle_expanded_lang_track
                                                                                == Some(raw_pos)
                                                                            {
                                                                                None
                                                                            } else {
                                                                                Some(raw_pos)
                                                                            };
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                            })
                                                            // Edit track title metadata button
                                                            .child(
                                                                Button::new(SharedString::from(format!(
                                                                    "sr-title-{raw_pos}"
                                                                )))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(if is_editing_title {
                                                                    "Save Title"
                                                                } else {
                                                                    "Title…"
                                                                })
                                                                .tooltip("Edit stream title metadata (-metadata:s:s:N title=...)")
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        if is_editing_title {
                                                                            this.commit_subtitle_track_title(cx);
                                                                        } else {
                                                                            this.start_editing_subtitle_track_title(
                                                                                item_id,
                                                                                raw_pos,
                                                                                current_title_for_edit.clone(),
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            // Translate → EN toggle for Whisper tracks
                                                            .when_some(whisper_translate, |row, tr_en| {
                                                                let b = Button::new(SharedString::from(format!(
                                                                    "sr-tr-en-{raw_pos}"
                                                                )))
                                                                .xsmall()
                                                                .label("→ EN")
                                                                .tooltip("Translate spoken audio into English subtitles");
                                                                let b = if tr_en { b.primary() } else { b.ghost() };
                                                                row.child(b.on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_subtitle_routing(
                                                                            item_id,
                                                                            |r| {
                                                                                if let Some(t) = r.tracks.get_mut(raw_pos)
                                                                                    && let SubtitleTrackSource::TranscribeAudio {
                                                                                        translate_to_english,
                                                                                        ..
                                                                                    } = &mut t.source
                                                                                {
                                                                                    *translate_to_english =
                                                                                        !*translate_to_english;
                                                                                    if *translate_to_english {
                                                                                        t.language = "eng".into();
                                                                                    }
                                                                                }
                                                                            },
                                                                            cx,
                                                                        );
                                                                    },
                                                                )))
                                                            })
                                                            // Delivery mode cycle for generated tracks (Embed+SRT / Embed / SRT)
                                                            .when(is_generated, |row| {
                                                                row.child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "sr-deliv-{raw_pos}"
                                                                    )))
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label(delivery_label)
                                                                    .tooltip("Cycle delivery: Embed + SRT Sidecar / Embed Only / SRT Sidecar Only")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                        let (next_emb, next_sc) = match (
                                                                                            t.embed_in_output,
                                                                                            t.keep_sidecar,
                                                                                        ) {
                                                                                            (true, true) => (true, false),
                                                                                            (true, false) => (false, true),
                                                                                            (false, _) => (true, true),
                                                                                        };
                                                                                        t.embed_in_output = next_emb;
                                                                                        t.keep_sidecar = next_sc;
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                            })
                                                            // Mux vs Burn-In toggle for direct tracks
                                                            .when(!is_generated, |row| {
                                                                let b = Button::new(SharedString::from(format!(
                                                                    "sr-mode-{raw_pos}"
                                                                )))
                                                                .xsmall()
                                                                .label(if is_burn { "Burn-In" } else { "Soft Mux" })
                                                                .tooltip("Switch between soft container subtitle track and hard video burn-in");
                                                                let b = if is_burn { b.primary() } else { b.ghost() };
                                                                row.child(b.on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_subtitle_routing(
                                                                            item_id,
                                                                            |r| r.toggle_burn_in(raw_pos),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )))
                                                            })
                                                            // Default & Forced disposition flags (when SoftMux)
                                                            .when(!is_burn, |row| {
                                                                let b_def = Button::new(SharedString::from(format!(
                                                                    "sr-def-{raw_pos}"
                                                                )))
                                                                .xsmall()
                                                                .label("Default")
                                                                .tooltip("Mark this subtitle stream as Default (-disposition:s:N default)");
                                                                let b_def = if is_default {
                                                                    b_def.primary()
                                                                } else {
                                                                    b_def.ghost()
                                                                };
                                                                let b_frc = Button::new(SharedString::from(format!(
                                                                    "sr-frc-{raw_pos}"
                                                                )))
                                                                .xsmall()
                                                                .label("Forced")
                                                                .tooltip("Mark this subtitle stream as Forced (-disposition:s:N forced)");
                                                                let b_frc = if is_forced {
                                                                    b_frc.primary()
                                                                } else {
                                                                    b_frc.ghost()
                                                                };
                                                                row.child(b_def.on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_subtitle_routing(
                                                                            item_id,
                                                                            |r| r.toggle_default(raw_pos),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )))
                                                                .child(b_frc.on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.mutate_subtitle_routing(
                                                                            item_id,
                                                                            |r| r.toggle_forced(raw_pos),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )))
                                                            }),
                                                    )
                                                    // Inline Language Metadata Picker (when expanded for this track)
                                                    .when(is_lang_open, |card| {
                                                        let show_all = self.routing.subtitle_show_all_langs;
                                                        card.child(
                                                            div()
                                                                .pt_1p5()
                                                                .border_t(design::HAIRLINE)
                                                                .border_color(design::ring::SUBTLE)
                                                                .flex()
                                                                .items_center()
                                                                .flex_wrap()
                                                                .gap_1()
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| cx.stop_propagation(),
                                                                )
                                                                .children(
                                                                    SUBTITLE_LANGUAGES
                                                                        .iter()
                                                                        .enumerate()
                                                                        .filter(|(idx, (code, _, _))| {
                                                                            show_all
                                                                                || *idx < 10
                                                                                || *code == "und"
                                                                                || *code == iso
                                                                        })
                                                                        .map(|(_, (code, _, name))| {
                                                                            let active = *code == iso;
                                                                            let c = *code;
                                                                            let b = Button::new(SharedString::from(
                                                                                format!("sr-lp-{raw_pos}-{c}"),
                                                                            ))
                                                                            .xsmall()
                                                                            .label(if c == "und" {
                                                                                "Auto / UND".to_string()
                                                                            } else {
                                                                                format!("{name} ({})", c.to_uppercase())
                                                                            });
                                                                            let b = if active {
                                                                                b.primary()
                                                                            } else {
                                                                                b.ghost()
                                                                            };
                                                                            b.on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.mutate_subtitle_routing(
                                                                                        item_id,
                                                                                        |r| {
                                                                                            if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                                t.set_language_iso(c);
                                                                                            }
                                                                                        },
                                                                                        cx,
                                                                                    );
                                                                                    this.routing.subtitle_expanded_lang_track =
                                                                                        None;
                                                                                },
                                                                            ))
                                                                        }),
                                                                )
                                                                .child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "sr-lp-more-{raw_pos}"
                                                                    )))
                                                                    .outline()
                                                                    .xsmall()
                                                                    .label(if show_all {
                                                                        "Fewer…"
                                                                    } else {
                                                                        "All 30…"
                                                                    })
                                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                                        this.routing.subtitle_show_all_langs =
                                                                            !this.routing.subtitle_show_all_langs;
                                                                        cx.notify();
                                                                    })),
                                                                ),
                                                        )
                                                    })
                                                    // Inline Burn-In Style bar (when this track is set to Burn-In)
                                                    .when(is_burn, |card| {
                                                        let fs = burn_style.font_size;
                                                        let bg_box = burn_style.background_box;
                                                        let pos_cur = burn_style.position;
                                                        card.child(
                                                            div()
                                                                .pt_1p5()
                                                                .border_t(design::HAIRLINE)
                                                                .border_color(design::ring::SUBTLE)
                                                                .flex()
                                                                .items_center()
                                                                .flex_wrap()
                                                                .gap_1()
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| cx.stop_propagation(),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(muted)
                                                                        .child("Burn Style:"),
                                                                )
                                                                .child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "sr-bf-dec-{raw_pos}"
                                                                    )))
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label("−")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                        t.burn_style.font_size = t
                                                                                            .burn_style
                                                                                            .font_size
                                                                                            .saturating_sub(2)
                                                                                            .max(10);
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(fg)
                                                                        .child(format!("{fs}px")),
                                                                )
                                                                .child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "sr-bf-inc-{raw_pos}"
                                                                    )))
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label("+")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                        t.burn_style.font_size =
                                                                                            (t.burn_style.font_size + 2)
                                                                                                .min(96);
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                )
                                                                .child({
                                                                    let b = Button::new(SharedString::from(
                                                                        format!("sr-bf-box-{raw_pos}"),
                                                                    ))
                                                                    .xsmall()
                                                                    .label("Bg Box");
                                                                    let b = if bg_box { b.primary() } else { b.ghost() };
                                                                    b.on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.mutate_subtitle_routing(
                                                                                item_id,
                                                                                |r| {
                                                                                    if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                        t.burn_style.background_box =
                                                                                            !t.burn_style.background_box;
                                                                                    }
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                })
                                                                .children(
                                                                    SubtitleBurnPosition::ALL.iter().copied().map(|p| {
                                                                        let b = Button::new(SharedString::from(
                                                                            format!("sr-bf-pos-{raw_pos}-{p:?}"),
                                                                        ))
                                                                        .xsmall()
                                                                        .label(p.label());
                                                                        let b = if pos_cur == p {
                                                                            b.primary()
                                                                        } else {
                                                                            b.ghost()
                                                                        };
                                                                        b.on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                this.mutate_subtitle_routing(
                                                                                    item_id,
                                                                                    |r| {
                                                                                        if let Some(t) = r.tracks.get_mut(raw_pos) {
                                                                                            t.burn_style.position = p;
                                                                                        }
                                                                                    },
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        ))
                                                                    }),
                                                                ),
                                                        )
                                                    })
                                            },
                                        ))
                                    }),
                            ),
                    )
                    .when(!validation_messages.is_empty(), |el| {
                        el.child(design::divider_h()).child(
                            div()
                                .w_full()
                                .px_5()
                                .py_2()
                                .bg(design::surface::SUBSURFACE)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(validation_messages.into_iter().map(|msg| {
                                    let is_warn = msg.starts_with("Warning:");
                                    div()
                                        .text_xs()
                                        .text_color(if is_warn {
                                            design::banner::WARNING.fg
                                        } else {
                                            design::banner::INFO.fg
                                        })
                                        .child(msg)
                                })),
                        )
                    })
                    .child(design::divider_h())
                    // Bottom bar: hint on left, Reset circle + Close circle on right (matching Audio Routing)
                    .child(
                        div()
                            .w_full()
                            .px_5()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("ISO 639-2 language tags, titles & dispositions are written as stream metadata."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("sr-sheet-reset")
                                            .w(px(30.0))
                                            .h(px(30.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::surface::CAPSULE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(design::tooltip("Reset subtitle routing"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.routing.subtitle_selected_tracks.clear();
                                                this.routing.subtitle_expanded_lang_track = None;
                                                this.routing.subtitle_editing_title = None;
                                                if let Some(it) = this.find_item_mut(item_id) {
                                                    it.subtitle_routing = None;
                                                    it.subtitle = None;
                                                }
                                                this.persist_last_session();
                                                cx.notify();
                                            }))
                                            .child(icon(AmcIcon::ResetCircle, 14.0, fg)),
                                    )
                                    .child(
                                        div()
                                            .id("sr-sheet-close")
                                            .w(px(30.0))
                                            .h(px(30.0))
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
                                                this.commit_subtitle_track_title(cx);
                                                this.active_sheet = None;
                                                cx.notify();
                                            }))
                                            .child(icon(AmcIcon::Close, 14.0, fg)),
                                    ),
                            ),
                    ),
            )
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[usize]) -> HashSet<usize> {
        items.iter().copied().collect()
    }

    #[::core::prelude::v1::test]
    fn shifting_moves_each_selected_output_past_an_unselected_neighbour() {
        let order = [0, 1, 2, 3];
        assert_eq!(shifted_output_order(&order, &set(&[1, 2]), -1), vec![1, 2, 0, 3]);
        assert_eq!(shifted_output_order(&order, &set(&[1, 2]), 1), vec![0, 3, 1, 2]);
        assert_eq!(shifted_output_order(&order, &set(&[0, 2]), -1), vec![0, 2, 1, 3]);
    }

    #[::core::prelude::v1::test]
    fn shifting_keeps_outputs_packed_against_the_edge_in_place() {
        let order = [0, 1, 2, 3];
        // Packed at the top: nothing moves, and the selected block keeps its order.
        assert_eq!(shifted_output_order(&order, &set(&[0, 1]), -1), order.to_vec());
        assert_eq!(shifted_output_order(&order, &set(&[2, 3]), 1), order.to_vec());
        // Only the unblocked output moves.
        assert_eq!(shifted_output_order(&order, &set(&[0, 2]), -1), vec![0, 2, 1, 3]);
        assert_eq!(shifted_output_order(&order, &set(&[9]), 1), order.to_vec());
        assert_eq!(shifted_output_order(&order, &set(&[1]), 2), order.to_vec());
    }

    #[::core::prelude::v1::test]
    fn moving_drops_the_selection_as_one_block_into_the_gap() {
        let order = [0, 1, 2, 3, 4];
        // Gaps count positions in the current list, moving tracks included.
        assert_eq!(moved_output_order(&order, &set(&[1, 3]), 0), vec![1, 3, 0, 2, 4]);
        assert_eq!(moved_output_order(&order, &set(&[1, 3]), 5), vec![0, 2, 4, 1, 3]);
        assert_eq!(moved_output_order(&order, &set(&[0]), 3), vec![1, 2, 0, 3, 4]);
        assert_eq!(moved_output_order(&order, &set(&[4]), 1), vec![0, 4, 1, 2, 3]);
        // Dropping next to itself is a no-op; out-of-range gaps clamp to the end.
        assert_eq!(moved_output_order(&order, &set(&[2]), 2), order.to_vec());
        assert_eq!(moved_output_order(&order, &set(&[2]), 3), order.to_vec());
        assert_eq!(moved_output_order(&order, &set(&[0]), 99), vec![1, 2, 3, 4, 0]);
        assert_eq!(moved_output_order(&order, &set(&[]), 0), order.to_vec());
    }

    #[::core::prelude::v1::test]
    fn applying_an_order_leaves_hidden_tracks_in_their_slots() {
        // Raw slots 1 and 3 are hidden (disabled); outputs are 0, 2 and 4.
        let mut tracks = vec!["a", "hidden1", "c", "hidden3", "e"];
        let remap = apply_output_order(&mut tracks, &[4, 0, 2]).expect("order changed");
        assert_eq!(tracks, vec!["e", "hidden1", "a", "hidden3", "c"]);
        assert_eq!(remap, HashMap::from([(4, 0), (0, 2), (2, 4)]));
        // Unchanged or malformed orders leave the tracks alone.
        assert_eq!(apply_output_order(&mut tracks, &[0, 2, 4]), None);
        assert_eq!(apply_output_order(&mut tracks, &[2, 2, 0]), None);
        assert_eq!(apply_output_order(&mut tracks, &[9, 0]), None);
        assert_eq!(tracks, vec!["e", "hidden1", "a", "hidden3", "c"]);
    }
}

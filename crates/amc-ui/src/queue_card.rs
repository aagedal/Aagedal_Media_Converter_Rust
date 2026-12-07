use amc_core::{
    ConversionStatus, ExportPreset, FileNameProcessingSettings, FollowUpStatus, PresetOptions,
    QueueItem, QueueItemId, format_bytes, format_duration,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub type QueueCardAction = Box<dyn Fn(QueueItemId, &mut Window, &mut App)>;
pub type QueueReorderAction = Box<dyn Fn(QueueItemId, QueueItemId, &mut Window, &mut App)>;

/// Drag payload for dragging an encoded output file out of the app into Finder,
/// Nautilus/Dolphin, NLEs (Premiere/Resolve), or browsers via native OS DND.
#[derive(Clone)]
pub struct DraggedOutputFile {
    pub path: PathBuf,
    pub label: String,
    pub thumbnail: Option<Arc<RenderImage>>,
}

/// Drag payload for internal drag-to-reorder of queue cards (and dragging completed
/// cards straight out of the window to share their encoded file).
#[derive(Clone)]
pub struct DraggedQueueCard {
    pub id: QueueItemId,
    pub label: String,
    pub output_path: Option<PathBuf>,
    pub thumbnail: Option<Arc<RenderImage>>,
}

struct DraggedFileGhost {
    label: String,
    subtitle: &'static str,
    thumbnail: Option<Arc<RenderImage>>,
}

impl Render for DraggedFileGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded(px(8.0))
            .bg(rgb(0x1f2430))
            .border_1()
            .border_color(rgb(0x60a5fa))
            .shadow_lg()
            .flex()
            .items_center()
            .gap_2()
            .when_some(self.thumbnail.clone(), |el, thumb| {
                el.child(
                    div()
                        .w(px(44.0))
                        .h(px(26.0))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .bg(rgb(0x0f1116))
                        .child(img(thumb).size_full().object_fit(ObjectFit::Cover)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xffffff))
                            .max_w(px(220.0))
                            .truncate()
                            .child(self.label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x93c5fd))
                            .child(self.subtitle),
                    ),
            )
    }
}

/// Reusable draggable file chip that initiates an OS-level outbound file drag
/// (Wayland `wl_data_device.start_drag` / macOS `NSDraggingSession`) when dragged
/// outside the window.
pub fn render_draggable_file_chip(
    id: impl Into<ElementId>,
    path: PathBuf,
    label: String,
    thumbnail: Option<Arc<RenderImage>>,
) -> impl IntoElement {
    let payload = DraggedOutputFile {
        path,
        label,
        thumbnail,
    };
    div()
        .id(id.into())
        .px_2()
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(rgba(0x2563eb33))
        .border_1()
        .border_color(rgba(0x60a5fa66))
        .hover(|s| s.bg(rgba(0x2563eb55)).border_color(rgb(0x60a5fa)))
        .cursor_grab()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xbfdbfe))
        .flex()
        .items_center()
        .gap_1()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_drag(payload, |drag, _, _, cx| {
            let label = drag.label.clone();
            let thumb = drag.thumbnail.clone();
            cx.new(|_| DraggedFileGhost {
                label,
                subtitle: "Drop into file manager or editor",
                thumbnail: thumb,
            })
        })
        .external_drag_payload(|drag: &DraggedOutputFile, _, _| {
            drag.path.exists().then(|| {
                ExternalDragPayload::Files(FileDragPaths::new([(
                    drag.path.clone(),
                    drag.path.is_dir(),
                )]))
            })
        })
        .child("⠿ Drag File")
}

pub struct QueueCardCallbacks {
    pub on_select: QueueCardAction,
    pub on_preview: QueueCardAction,
    pub on_metadata: QueueCardAction,
    pub on_reveal: QueueCardAction,
    pub on_copy_path: QueueCardAction,
    pub on_reorder: QueueReorderAction,
    pub on_toggle_date_tag: QueueCardAction,
    pub on_cancel_item: QueueCardAction,
    pub on_reencode_output: QueueCardAction,
    pub on_reset: QueueCardAction,
    pub on_remove: QueueCardAction,
}

#[allow(clippy::too_many_arguments)]
pub fn render_queue_card(
    item: &QueueItem,
    thumbnail: Option<Arc<RenderImage>>,
    is_selected: bool,
    output_dir: &Path,
    global_preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    filename_processing: &FileNameProcessingSettings,
    overwrite: bool,
    compact: bool,
    show_date_tag_button: bool,
    callbacks: QueueCardCallbacks,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let id = item.id;
    let source_name = item.file_name();
    let expected_out = item.output_path.clone().unwrap_or_else(|| {
        item.expected_output_path_with_processing(
            output_dir,
            global_preset,
            options,
            filename_template,
            filename_processing,
            None,
            overwrite,
        )
    });
    let out_name = expected_out
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output")
        .to_string();

    let (badge_bg, badge_fg) = match item.status {
        ConversionStatus::Waiting => (rgba(0x3f3f46aa), rgb(0xd4d4d8)),
        ConversionStatus::Converting => (rgba(0x2563eb44), rgb(0x93c5fd)),
        ConversionStatus::Done => (rgba(0x16a34a44), rgb(0x86efac)),
        ConversionStatus::Failed => (rgba(0xdc262644), rgb(0xfca5a5)),
        ConversionStatus::Cancelled => (rgba(0xca8a0444), rgb(0xfde047)),
    };

    let mut info_parts = Vec::new();
    if let Some(meta) = &item.metadata {
        if let Some(dur) = meta.duration {
            info_parts.push(format_duration(dur));
        }
        if let Some(size) = meta.size_bytes {
            info_parts.push(format_bytes(size));
        }
        if let Some(v) = meta.video_format_summary() {
            info_parts.push(v);
        }
        if let Some(a) = meta.audio_summary() {
            info_parts.push(a);
        }
    } else if !item.metadata_loaded {
        info_parts.push("Probing with ffprobe...".to_string());
    } else {
        info_parts.push("Metadata unavailable".to_string());
    }
    let info_line = info_parts.join("  •  ");

    let mut progress_meta = Vec::new();
    if let Some(speed) = &item.speed_label {
        progress_meta.push(speed.clone());
    }
    if let Some(eta) = &item.eta_label {
        progress_meta.push(eta.clone());
    }
    let progress_caption = if let Some(err) = &item.error_message {
        err.clone()
    } else if !progress_meta.is_empty() {
        format!(
            "{:.0}%  •  {}",
            item.progress * 100.0,
            progress_meta.join(" · ")
        )
    } else if item.status == ConversionStatus::Done {
        "Completed".to_string()
    } else {
        item.effective_preset(global_preset)
            .resolved_display_name(options)
    };

    let card_bg = if is_selected {
        rgb(0x262933)
    } else {
        rgb(0x1e2026)
    };
    let card_border: Hsla = if is_selected {
        theme.primary
    } else {
        rgba(0xffffff1a).into()
    };

    let trim_badge = if item.trim.start.is_some() || item.trim.end.is_some() {
        let s = item.trim.start.unwrap_or(0.0);
        let e_label = item
            .trim
            .end
            .or_else(|| item.metadata.as_ref().and_then(|m| m.duration))
            .map(format_duration)
            .unwrap_or_else(|| "End".to_string());
        Some(format!("Trim {}–{e_label}", format_duration(s)))
    } else {
        None
    };
    let crop_badge = item
        .crop
        .as_ref()
        .filter(|c| !c.is_full_frame())
        .map(|c| format!("Crop {}", c.short_label()));
    let adj_badge = item
        .adjustments
        .as_ref()
        .and_then(|a| a.short_badge());
    let comment_badge = item
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("Note: {}", s.chars().take(24).collect::<String>()));
    let date_tag_badge = item.include_date_tag.then(|| "Date Tag".to_string());
    let preset_override_badge = item
        .preset_override
        .map(|p| format!("Override: {}", p.resolved_display_name(options)));
    let audio_badge = item
        .audio_routing
        .as_ref()
        .and_then(|r| r.short_badge());
    let loudness_badge = item
        .effective_loudness(&options.loudness)
        .short_badge();
    let sub_badge = item.subtitle.as_ref().map(|s| s.short_badge());
    let meta_badge = item.metadata_edits.as_ref().and_then(|m| m.short_badge());
    let seq_badge = item.image_sequence.as_ref().map(|s| s.short_badge());

    let analytics_followup_badge: Option<(Rgba, Rgba, String)> = match &item.analytics_status {
        FollowUpStatus::Pending => Some((rgba(0x0ea5e933), rgb(0x7dd3fc), "Analytics queued".into())),
        FollowUpStatus::Running(s) => Some((rgba(0x2563eb44), rgb(0x93c5fd), s.clone())),
        FollowUpStatus::Done(s) => Some((rgba(0x16a34a44), rgb(0x86efac), format!("✓ {s}"))),
        FollowUpStatus::Failed(s) => Some((rgba(0xdc262644), rgb(0xfca5a5), format!("Analytics: {s}"))),
        FollowUpStatus::Idle if item.auto_analytics => {
            Some((rgba(0x0ea5e928), rgb(0x7dd3fc), "Auto Analytics".into()))
        }
        FollowUpStatus::Idle => None,
    };
    let subtitle_followup_badge: Option<(Rgba, Rgba, String)> = match &item.subtitle_status {
        FollowUpStatus::Pending => Some((rgba(0xa855f733), rgb(0xd8b4fe), "SRT queued".into())),
        FollowUpStatus::Running(s) => Some((rgba(0x9333ea44), rgb(0xe9d5ff), s.clone())),
        FollowUpStatus::Done(s) => Some((rgba(0x16a34a44), rgb(0x86efac), format!("✓ {s}"))),
        FollowUpStatus::Failed(s) => Some((rgba(0xdc262644), rgb(0xfca5a5), format!("SRT: {s}"))),
        FollowUpStatus::Idle if item.auto_transcribe => {
            let lbl = if item.embed_subtitles {
                "Auto SRT+Embed"
            } else {
                "Auto SRT"
            };
            Some((rgba(0xa855f728), rgb(0xd8b4fe), lbl.into()))
        }
        FollowUpStatus::Idle => None,
    };
    let upload_followup_badge: Option<(Rgba, Rgba, String)> = match &item.upload_status {
        FollowUpStatus::Pending => Some((rgba(0x06b6d433), rgb(0x67e8f9), "Upload queued".into())),
        FollowUpStatus::Running(s) => Some((rgba(0x0891b244), rgb(0x67e8f9), s.clone())),
        FollowUpStatus::Done(s) => Some((rgba(0x16a34a44), rgb(0x86efac), format!("✓ {s}"))),
        FollowUpStatus::Failed(s) => Some((rgba(0xdc262644), rgb(0xfca5a5), format!("Upload: {s}"))),
        FollowUpStatus::Idle if item.auto_upload => {
            Some((rgba(0x06b6d428), rgb(0x67e8f9), "Auto Upload".into()))
        }
        FollowUpStatus::Idle => None,
    };

    let progress_pct = match item.status {
        ConversionStatus::Done => 100.0,
        ConversionStatus::Converting => (item.progress * 100.0).clamp(0.0, 100.0) as f32,
        _ => 0.0,
    };

    let on_select = callbacks.on_select;
    let on_preview = callbacks.on_preview;
    let on_metadata = callbacks.on_metadata;
    let on_reveal = callbacks.on_reveal;
    let on_copy_path = callbacks.on_copy_path;
    let on_reorder = callbacks.on_reorder;
    let on_toggle_date_tag = callbacks.on_toggle_date_tag;
    let on_cancel_item = callbacks.on_cancel_item;
    let on_reencode_output = callbacks.on_reencode_output;
    let on_reset = callbacks.on_reset;
    let on_remove = callbacks.on_remove;

    let done_output = if item.status == ConversionStatus::Done {
        item.output_path.clone()
    } else {
        None
    };
    let card_drag_payload = DraggedQueueCard {
        id,
        label: if done_output.is_some() {
            out_name.clone()
        } else {
            source_name.clone()
        },
        output_path: done_output.clone(),
        thumbnail: thumbnail.clone(),
    };
    let chip_thumb = thumbnail.clone();
    let chip_out_name = out_name.clone();

    if compact {
        let status_dot = match item.status {
            ConversionStatus::Waiting => rgb(0xa1a1aa),
            ConversionStatus::Converting => rgb(0x60a5fa),
            ConversionStatus::Done => rgb(0x4ade80),
            ConversionStatus::Failed => rgb(0xf87171),
            ConversionStatus::Cancelled => rgb(0xfacc15),
        };
        let compact_status = if item.status == ConversionStatus::Converting {
            format!("{:.0}%", item.progress * 100.0)
        } else if item.status == ConversionStatus::Failed {
            "Failed".to_string()
        } else {
            item.status.label().to_string()
        };
        let duration_chip = item
            .metadata
            .as_ref()
            .and_then(|m| m.duration)
            .map(format_duration);

        return div()
            .id(SharedString::from(format!("queue-card-{id}")))
            .w_full()
            .px_3()
            .py(px(7.0))
            .rounded(px(8.0))
            .bg(card_bg)
            .border_1()
            .border_color(card_border)
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                on_select(id, window, cx);
            })
            .on_drag(card_drag_payload, |drag, _, _, cx| {
                let label = drag.label.clone();
                let subtitle = if drag.output_path.is_some() {
                    "Reorder queue or drag out to share file"
                } else {
                    "Drop on another card to reorder"
                };
                let thumb = drag.thumbnail.clone();
                cx.new(|_| DraggedFileGhost {
                    label,
                    subtitle,
                    thumbnail: thumb,
                })
            })
            .external_drag_payload(|drag: &DraggedQueueCard, _, _| {
                let path = drag.output_path.as_ref()?;
                path.exists().then(|| {
                    ExternalDragPayload::Files(FileDragPaths::new([(
                        path.clone(),
                        path.is_dir(),
                    )]))
                })
            })
            .drag_over::<DraggedQueueCard>(|style, _, _, _| {
                style
                    .border_color(rgb(0x60a5fa))
                    .bg(rgb(0x282d3a))
            })
            .on_drop(move |drag: &DraggedQueueCard, window, cx| {
                if drag.id != id {
                    on_reorder(drag.id, id, window, cx);
                }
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
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(8.0))
                            .h(px(8.0))
                            .flex_shrink_0()
                            .rounded(px(999.0))
                            .bg(status_dot),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .truncate()
                            .child(source_name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("→"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x93c5fd))
                            .truncate()
                            .child(out_name),
                    )
                    .when_some(duration_chip, |el, dur| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .flex_shrink_0()
                                .child(dur),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(item.status == ConversionStatus::Converting, |el| {
                        el.child(
                            div()
                                .w(px(72.0))
                                .child(
                                    Progress::new(SharedString::from(format!("prog-{id}")))
                                        .value(progress_pct),
                                ),
                        )
                    })
                    .child(
                        div()
                            .px_2()
                            .py(px(1.0))
                            .rounded(px(999.0))
                            .bg(badge_bg)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(badge_fg)
                            .child(compact_status),
                    )
                    .child(
                        Button::new(SharedString::from(format!("preview-{id}")))
                            .ghost()
                            .xsmall()
                            .label("Preview")
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                on_preview(id, window, cx);
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("info-{id}")))
                            .ghost()
                            .xsmall()
                            .label("Info")
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                on_metadata(id, window, cx);
                            }),
                    )
                    .when_some(done_output, |el, out_path| {
                        el.child(render_draggable_file_chip(
                            SharedString::from(format!("drag-out-{id}")),
                            out_path,
                            chip_out_name.clone(),
                            chip_thumb.clone(),
                        ))
                        .child(
                            Button::new(SharedString::from(format!("reveal-{id}")))
                                .outline()
                                .xsmall()
                                .label("Open")
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_reveal(id, window, cx);
                                }),
                        )
                    })
                    .when(item.status == ConversionStatus::Converting, |el| {
                        el.child(
                            Button::new(SharedString::from(format!("cancel-item-{id}")))
                                .ghost()
                                .xsmall()
                                .label("Stop")
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_cancel_item(id, window, cx);
                                }),
                        )
                    })
                    .when(item.status.is_terminal(), |el| {
                        el.child(
                            Button::new(SharedString::from(format!("reset-{id}")))
                                .ghost()
                                .xsmall()
                                .label("Reset")
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_reset(id, window, cx);
                                }),
                        )
                    })
                    .when(item.status != ConversionStatus::Converting, |el| {
                        el.child(
                            Button::new(SharedString::from(format!("remove-{id}")))
                                .ghost()
                                .xsmall()
                                .label("×")
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_remove(id, window, cx);
                                }),
                        )
                    }),
            );
    }

    div()
        .id(SharedString::from(format!("queue-card-{id}")))
        .w_full()
        .p_3()
        .rounded(px(10.0))
        .bg(card_bg)
        .border_1()
        .border_color(card_border)
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            on_select(id, window, cx);
        })
        .on_drag(card_drag_payload, |drag, _, _, cx| {
            let label = drag.label.clone();
            let subtitle = if drag.output_path.is_some() {
                "Reorder queue or drag out to share file"
            } else {
                "Drop on another card to reorder"
            };
            let thumb = drag.thumbnail.clone();
            cx.new(|_| DraggedFileGhost {
                label,
                subtitle,
                thumbnail: thumb,
            })
        })
        .external_drag_payload(|drag: &DraggedQueueCard, _, _| {
            let path = drag.output_path.as_ref()?;
            path.exists().then(|| {
                ExternalDragPayload::Files(FileDragPaths::new([(
                    path.clone(),
                    path.is_dir(),
                )]))
            })
        })
        .drag_over::<DraggedQueueCard>(|style, _, _, _| {
            style
                .border_color(rgb(0x60a5fa))
                .bg(rgb(0x282d3a))
        })
        .on_drop(move |drag: &DraggedQueueCard, window, cx| {
            if drag.id != id {
                on_reorder(drag.id, id, window, cx);
            }
        })
        .flex()
        .items_center()
        .gap_3()
        .child(
            // Thumbnail box (16:9 studio proportion)
            div()
                .w(px(120.0))
                .h(px(68.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .overflow_hidden()
                .bg(rgb(0x111216))
                .border_1()
                .border_color(rgba(0xffffff14))
                .flex()
                .items_center()
                .justify_center()
                .when_some(thumbnail, |el, thumb| {
                    el.child(img(thumb).size_full().object_fit(ObjectFit::Cover))
                })
                .when(!item.metadata_loaded, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("..."),
                    )
                }),
        )
        .child(
            // Right content stack (matches Swift VideoFileCellView 3-row layout)
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    // Row 1: source -> output + status pill
                    div()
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
                                .overflow_hidden()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(source_name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("→"),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(0x93c5fd))
                                        .truncate()
                                        .child(out_name),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .justify_end()
                                .gap_1()
                                .when_some(preset_override_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x06b6d433))
                                            .text_xs()
                                            .text_color(rgb(0x67e8f9))
                                            .child(label),
                                    )
                                })
                                .when_some(trim_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0xf59e0b33))
                                            .text_xs()
                                            .text_color(rgb(0xfcd34d))
                                            .child(label),
                                    )
                                })
                                .when_some(crop_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0xa855f733))
                                            .text_xs()
                                            .text_color(rgb(0xd8b4fe))
                                            .child(label),
                                    )
                                })
                                .when_some(adj_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x10b98133))
                                            .text_xs()
                                            .text_color(rgb(0x6ee7b7))
                                            .child(label),
                                    )
                                })
                                .when_some(comment_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x64748b33))
                                            .text_xs()
                                            .text_color(rgb(0xcbd5e1))
                                            .child(label),
                                    )
                                })
                                .when_some(date_tag_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x0284c733))
                                            .text_xs()
                                            .text_color(rgb(0x7dd3fc))
                                            .child(label),
                                    )
                                })
                                .when_some(audio_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x10b98133))
                                            .text_xs()
                                            .text_color(rgb(0x6ee7b7))
                                            .child(label),
                                    )
                                })
                                .when_some(loudness_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0xec489933))
                                            .text_xs()
                                            .text_color(rgb(0xf9a8d4))
                                            .child(label),
                                    )
                                })
                                .when_some(sub_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x3b82f633))
                                            .text_xs()
                                            .text_color(rgb(0x93c5fd))
                                            .child(label),
                                    )
                                })
                                .when_some(meta_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x14b8a633))
                                            .text_xs()
                                            .text_color(rgb(0x5eead4))
                                            .child(label),
                                    )
                                })
                                .when_some(seq_badge, |el, label| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(rgba(0x6366f133))
                                            .text_xs()
                                            .text_color(rgb(0xa5b4fc))
                                            .child(label),
                                    )
                                })
                                .when_some(analytics_followup_badge, |el, (bg, fg, label)| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(bg)
                                            .text_xs()
                                            .text_color(fg)
                                            .child(label),
                                    )
                                })
                                .when_some(subtitle_followup_badge, |el, (bg, fg, label)| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(bg)
                                            .text_xs()
                                            .text_color(fg)
                                            .child(label),
                                    )
                                })
                                .when_some(upload_followup_badge, |el, (bg, fg, label)| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(999.0))
                                            .bg(bg)
                                            .text_xs()
                                            .text_color(fg)
                                            .child(label),
                                    )
                                })
                                .child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(999.0))
                                        .bg(badge_bg)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(badge_fg)
                                        .child(item.status.label()),
                                ),
                        ),
                )
                .child(
                    // Row 2: progress bar + speed/ETA caption
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .child(
                                    Progress::new(SharedString::from(format!("prog-{id}")))
                                        .value(progress_pct),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(if item.status == ConversionStatus::Failed {
                                    Hsla::from(rgb(0xfca5a5))
                                } else {
                                    theme.muted_foreground
                                })
                                .max_w(px(240.0))
                                .truncate()
                                .child(progress_caption),
                        ),
                )
                .child(
                    // Row 3: media info + row actions
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(info_line),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("preview-{id}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Preview")
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            on_preview(id, window, cx);
                                        }),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("info-{id}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Info")
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            on_metadata(id, window, cx);
                                        }),
                                )
                                .when(show_date_tag_button, |el| {
                                    let date_on = item.include_date_tag;
                                    el.child(
                                        Button::new(SharedString::from(format!("date-tag-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .label(if date_on { "Date ✓" } else { "Date" })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_date_tag(id, window, cx);
                                            }),
                                    )
                                })
                                .when_some(done_output, |el, out_path| {
                                    el.child(render_draggable_file_chip(
                                        SharedString::from(format!("drag-out-{id}")),
                                        out_path,
                                        chip_out_name.clone(),
                                        chip_thumb.clone(),
                                    ))
                                    .child(
                                        Button::new(SharedString::from(format!("reencode-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .label("Re-encode")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_reencode_output(id, window, cx);
                                            }),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("copy-path-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .label("Copy Path")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_copy_path(id, window, cx);
                                            }),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("reveal-{id}")))
                                            .outline()
                                            .xsmall()
                                            .label("Open Folder")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_reveal(id, window, cx);
                                            }),
                                    )
                                })
                                .when(item.status == ConversionStatus::Converting, |el| {
                                    el.child(
                                        Button::new(SharedString::from(format!("cancel-item-{id}")))
                                            .outline()
                                            .xsmall()
                                            .label("Cancel Item")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_cancel_item(id, window, cx);
                                            }),
                                    )
                                })
                                .when(item.status.is_terminal(), |el| {
                                    el.child(
                                        Button::new(SharedString::from(format!("reset-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .label("Reset")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_reset(id, window, cx);
                                            }),
                                    )
                                })
                                .when(item.status != ConversionStatus::Converting, |el| {
                                    el.child(
                                        Button::new(SharedString::from(format!("remove-{id}")))
                                            .ghost()
                                            .xsmall()
                                            .label("Remove")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_remove(id, window, cx);
                                            }),
                                    )
                                }),
                        ),
                ),
        )
}

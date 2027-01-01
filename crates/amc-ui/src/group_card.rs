use crate::design;
use crate::queue_card::{DraggedQueueCard, render_draggable_file_chip};
use crate::upload_view::GroupUploadSummary;
use amc_core::{
    ConversionStatus, EncodingGroup, EncodingGroupId, ExportPreset, MergeCompatibility,
    PresetOptions, QueueItemId, format_bytes, format_duration,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

pub type GroupAction = Box<dyn Fn(EncodingGroupId, &mut Window, &mut App)>;
pub type GroupContextMenuAction =
    Box<dyn Fn(EncodingGroupId, Point<Pixels>, &mut Window, &mut App)>;
pub type GroupItemAction = Rc<dyn Fn(EncodingGroupId, QueueItemId, &mut Window, &mut App)>;
pub type GroupMoveItemAction = Rc<dyn Fn(EncodingGroupId, usize, isize, &mut Window, &mut App)>;
pub type GroupDropCardAction = Box<dyn Fn(EncodingGroupId, QueueItemId, &mut Window, &mut App)>;
pub type GroupDropPathsAction = Box<dyn Fn(EncodingGroupId, Vec<PathBuf>, &mut Window, &mut App)>;
pub type GroupChildContextMenuAction =
    Rc<dyn Fn(QueueItemId, Point<Pixels>, &mut Window, &mut App)>;
pub type GroupReorderAction = Box<dyn Fn(EncodingGroupId, EncodingGroupId, &mut Window, &mut App)>;

/// Drag payload for reordering Encoding Groups in the main queue.
#[derive(Clone)]
pub struct DraggedGroupCard {
    pub id: EncodingGroupId,
    pub label: String,
}

struct GroupDragPreview {
    label: String,
}

impl Render for GroupDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .rounded(design::radius::MD)
            .bg(rgb(0x1e293b))
            .border_1()
            .border_color(rgb(0x38bdf8))
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xf8fafc))
            .child(format!("Layers: {}", self.label))
    }
}

/// Drag ghost for a grouped clip dragged out of its group.
struct GroupClipDragPreview {
    label: String,
}

impl Render for GroupClipDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .rounded(design::radius::MD)
            .bg(design::surface::POPOVER)
            .border(design::HAIRLINE)
            .border_color(design::ring::SELECTED)
            .shadow(design::shadow::popover())
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xf8fafc))
            .child(self.label.clone())
    }
}

pub struct GroupCardCallbacks {
    pub on_select: GroupAction,
    pub on_context_menu: GroupContextMenuAction,
    pub on_encode_group: GroupAction,
    pub on_start_inline_rename: GroupAction,
    pub on_preset_override: GroupAction,
    pub on_toggle_expand: GroupAction,
    pub on_toggle_concat: GroupAction,
    pub on_toggle_sequential: GroupAction,
    pub on_toggle_upload: GroupAction,
    pub on_cancel_upload: GroupAction,
    pub on_toggle_transcription: GroupAction,
    pub on_toggle_analytics: GroupAction,
    pub on_open_timeline: GroupAction,
    pub on_add_files: GroupAction,
    pub on_sort: GroupAction,
    pub on_ungroup: GroupAction,
    pub on_reveal_output: GroupAction,
    pub on_copy_output: GroupAction,
    pub on_reset: GroupAction,
    pub on_remove: GroupAction,
    pub on_drop_queue_card: GroupDropCardAction,
    pub on_drop_external_paths: GroupDropPathsAction,
    pub on_reorder_group: GroupReorderAction,
    // Child item actions when expanded
    pub on_child_preview: GroupItemAction,
    pub on_child_reset: GroupItemAction,
    pub on_child_extract: GroupItemAction,
    pub on_child_remove: GroupItemAction,
    pub on_child_move: GroupMoveItemAction,
    pub on_child_reveal: GroupItemAction,
    pub on_child_context_menu: GroupChildContextMenuAction,
}

#[allow(clippy::too_many_arguments)]
pub fn render_group_card(
    group: &EncodingGroup,
    thumbnails: &HashMap<QueueItemId, Arc<RenderImage>>,
    is_selected: bool,
    is_queue_converting: bool,
    compact: bool,
    upload_summary: Option<GroupUploadSummary>,
    inline_rename_input: Option<&Entity<InputState>>,
    output_dir: &Path,
    global_preset: ExportPreset,
    options: &PresetOptions,
    overwrite: bool,
    callbacks: GroupCardCallbacks,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let gid = group.id;
    let status = group.effective_status();
    let progress_pct = (group.effective_progress() * 100.0).clamp(0.0, 100.0) as f32;
    let clip_count = group.items.len();

    let status_badge = design::status::badge(status);
    let (badge_bg, badge_border, badge_fg) = (status_badge.bg, status_badge.border, status_badge.fg);

    let expected_out = group.output_path.clone().unwrap_or_else(|| {
        group.resolved_concat_output_path(output_dir, global_preset, options, overwrite)
    });
    let out_label = if group.concat_enabled {
        expected_out
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("merged")
            .to_string()
    } else if group.sequential_naming_enabled {
        format!("{}_001..{:03}", group.sanitized_name(), clip_count.max(1))
    } else {
        format!("{clip_count} individual file(s)")
    };

    let mut info_parts = vec![format!("{clip_count} clip(s)")];
    let total_dur = group.total_duration();
    if total_dur > 0.0 {
        info_parts.push(format_duration(total_dur));
    }
    let total_size = group.total_size_bytes();
    if total_size > 0 {
        info_parts.push(format_bytes(total_size));
    }
    info_parts.push(
        group
            .effective_preset(global_preset)
            .resolved_display_name(options),
    );
    let info_line = info_parts.join("  •  ");

    let mut progress_meta = Vec::new();
    if let Some(s) = &group.speed_label {
        progress_meta.push(s.clone());
    }
    if let Some(e) = &group.eta_label {
        progress_meta.push(e.clone());
    }
    // A finished merge's message is a notice (e.g. camera metadata not kept), shown below.
    let merge_notice = group
        .error_message
        .clone()
        .filter(|_| status == ConversionStatus::Done);
    let progress_caption = if let Some(err) = group.error_message.as_ref().filter(|_| merge_notice.is_none()) {
        err.clone()
    } else if status == ConversionStatus::Converting && !progress_meta.is_empty() {
        format!("{progress_pct:.0}%  •  {}", progress_meta.join(" · "))
    } else if status == ConversionStatus::Converting {
        format!("{progress_pct:.0}%")
    } else if status == ConversionStatus::Done {
        if group.concat_enabled {
            "Merged".to_string()
        } else {
            "All clips done".to_string()
        }
    } else if group.concat_enabled {
        "Merge Group".to_string()
    } else {
        "Batch Group".to_string()
    };

    let compat = if group.concat_enabled && clip_count >= 2 {
        Some(group.merge_compatibility())
    } else {
        None
    };

    let stacked_thumbs: Vec<Arc<RenderImage>> = group
        .items
        .iter()
        .filter_map(|i| thumbnails.get(&i.id).cloned())
        .take(3)
        .collect();
    let front_thumb = stacked_thumbs.first().cloned();
    let done_output = if group.concat_enabled && status == ConversionStatus::Done {
        group.output_path.clone()
    } else {
        None
    };
    let done_out_name = done_output
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("merged")
        .to_string();

    let card_bg = if is_selected {
        design::surface::GROUP_CARD_SELECTED
    } else {
        design::surface::GROUP_CARD
    };
    let card_border: Hsla = if is_selected {
        design::ring::SELECTED_PRIMARY.into()
    } else {
        design::ring::ACCENT_SUBTLE.into()
    };
    let card_border_width = if is_selected {
        design::SELECTED_PRIMARY_BORDER
    } else {
        design::HAIRLINE
    };
    let card_shadow = if is_selected {
        design::shadow::card_selected()
    } else {
        design::shadow::card()
    };

    let will_overwrite_concat = group.concat_enabled
        && status == ConversionStatus::Waiting
        && crate::cached_path_exists(&expected_out);
    let eff_group_preset = group.effective_preset(global_preset);
    let group_preset_label = eff_group_preset.resolved_display_name(options);
    let has_group_preset_override = group.preset.is_some();
    let group_total_dur: f64 = group
        .items
        .iter()
        .map(|i| i.trimmed_duration())
        .sum();
    let group_videoloop_long =
        group.concat_enabled && eff_group_preset.exceeds_video_loop_warning(group_total_dur);
    let drag_group_label = group.name.clone();

    let on_select = callbacks.on_select;
    let on_context_menu = callbacks.on_context_menu;
    let on_encode_group = callbacks.on_encode_group;
    let on_start_inline_rename = callbacks.on_start_inline_rename;
    let on_preset_override = callbacks.on_preset_override;
    let on_toggle_expand = callbacks.on_toggle_expand;
    let on_toggle_concat = callbacks.on_toggle_concat;
    let on_toggle_sequential = callbacks.on_toggle_sequential;
    let on_toggle_upload = callbacks.on_toggle_upload;
    let on_cancel_upload = callbacks.on_cancel_upload;
    let on_toggle_transcription = callbacks.on_toggle_transcription;
    let on_toggle_analytics = callbacks.on_toggle_analytics;
    let on_open_timeline = callbacks.on_open_timeline;
    let on_add_files = callbacks.on_add_files;
    let on_sort = callbacks.on_sort;
    let on_ungroup = callbacks.on_ungroup;
    let on_reveal_output = callbacks.on_reveal_output;
    let on_copy_output = callbacks.on_copy_output;
    let on_reset = callbacks.on_reset;
    let on_remove = callbacks.on_remove;
    let on_drop_queue_card = callbacks.on_drop_queue_card;
    let on_drop_external_paths = callbacks.on_drop_external_paths;
    let on_reorder_group = callbacks.on_reorder_group;
    let on_child_preview = callbacks.on_child_preview;
    let on_child_reset = callbacks.on_child_reset;
    let on_child_extract = callbacks.on_child_extract;
    let on_child_remove = callbacks.on_child_remove;
    let on_child_move = callbacks.on_child_move;
    let on_child_reveal = callbacks.on_child_reveal;
    let on_child_context_menu = callbacks.on_child_context_menu;

    let is_busy = status == ConversionStatus::Converting;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        // ── GROUP HEADER CARD ─────────────────────────────────────────────────
        .child(
            div()
                .id(SharedString::from(format!("group-card-{gid}")))
                .w_full()
                .when(compact, |el| {
                    el.px(if is_selected { px(10.5) } else { px(12.0) })
                        .py(if is_selected { px(6.5) } else { px(8.0) })
                })
                .when(!compact, |el| {
                    el.p(if is_selected { px(10.5) } else { px(12.0) })
                })
                .rounded(design::radius::LG)
                .bg(card_bg)
                .border(card_border_width)
                .border_color(card_border)
                .shadow(card_shadow)
                .when(!is_selected, |el| {
                    el.hover(|s| {
                        s.bg(design::surface::CARD_HOVER)
                            .border_color(design::ring::STRONG)
                    })
                })
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    on_select(gid, window, cx);
                })
                .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    on_context_menu(gid, ev.position, window, cx);
                })
                .on_drag(
                    DraggedGroupCard {
                        id: gid,
                        label: drag_group_label,
                    },
                    |drag: &DraggedGroupCard, _, _, cx| {
                        cx.new(|_| GroupDragPreview {
                            label: drag.label.clone(),
                        })
                    },
                )
                .drag_over::<DraggedGroupCard>(|style, _, _, _| {
                    style.border_color(design::ring::DRAG_OVER)
                })
                .on_drop(move |drag: &DraggedGroupCard, window, cx| {
                    if drag.id != gid {
                        on_reorder_group(drag.id, gid, window, cx);
                    }
                })
                .drag_over::<DraggedQueueCard>(|style, _, _, _| {
                    style
                        .border_color(design::ring::DRAG_OVER)
                        .bg(design::surface::GROUP_DRAG_OVER)
                })
                .on_drop(move |drag: &DraggedQueueCard, window, cx| {
                    on_drop_queue_card(gid, drag.id, window, cx);
                })
                .on_drop(move |paths: &ExternalPaths, window, cx| {
                    on_drop_external_paths(gid, paths.paths().to_vec(), window, cx);
                })
                .flex()
                .items_center()
                .gap_3()
                // Left: Stacked thumbnail pile + clip count badge (shrinks cleanly in compact mode)
                .when(!compact, |el| {
                    el.child(
                        div()
                            .w(px(120.0))
                            .h(px(68.0))
                            .flex_shrink_0()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            // Back card shadow layer
                            .when(stacked_thumbs.len() >= 3, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(0.0))
                                        .left(px(8.0))
                                        .w(px(104.0))
                                        .h(px(58.0))
                                        .rounded(px(5.0))
                                        .overflow_hidden()
                                        .bg(design::surface::CHROME)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::DEFAULT)
                                        .child(
                                            img(stacked_thumbs[2].clone())
                                                .size_full()
                                                .object_fit(ObjectFit::Cover),
                                        ),
                                )
                            })
                            // Middle card layer
                            .when(stacked_thumbs.len() >= 2, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(4.0))
                                        .left(px(4.0))
                                        .w(px(108.0))
                                        .h(px(60.0))
                                        .rounded(px(5.0))
                                        .overflow_hidden()
                                        .bg(design::surface::PANEL)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::STRONG)
                                        .child(
                                            img(stacked_thumbs[1].clone())
                                                .size_full()
                                                .object_fit(ObjectFit::Cover),
                                        ),
                                )
                            })
                            // Front primary thumbnail
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(0.0))
                                    .left(px(0.0))
                                    .w(px(112.0))
                                    .h(px(60.0))
                                    .rounded(design::radius::SM)
                                    .overflow_hidden()
                                    .bg(design::surface::WELL)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::ACCENT_SUBTLE)
                                    .shadow(design::shadow::well_inset())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when_some(front_thumb.clone(), |el, thumb| {
                                        el.child(img(thumb).size_full().object_fit(ObjectFit::Cover))
                                    })
                                    .when(front_thumb.is_none(), |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child("GROUP"),
                                        )
                                    }),
                            )
                            // Clip count pill badge
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(3.0))
                                    .right(px(10.0))
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(design::radius::XS)
                                    .bg(design::surface::MEDIA_OVERLAY)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(format!("{clip_count}")),
                            ),
                    )
                })
                .when(compact, |el| {
                    el.child(
                        div()
                            .px_2()
                            .py(px(3.0))
                            .rounded(design::radius::SM)
                            .bg(design::chip::BLUE.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::chip::BLUE.border)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(design::chip::BLUE.fg)
                            .child(format!("GRP · {clip_count}")),
                    )
                })
                // Right: 3-row content stack
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        // Row 1: expand chevron + name -> output + pills
                        .child(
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
                                            Button::new(SharedString::from(format!(
                                                "grp-exp-{gid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label(if group.is_expanded { "▾" } else { "▸" })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_expand(gid, window, cx);
                                            }),
                                        )
                                        .child(if let Some(rename_input) = inline_rename_input {
                                            div()
                                                .id(SharedString::from(format!(
                                                    "grp-inline-rename-{gid}"
                                                )))
                                                .w(px(180.0))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(|_, _, cx| cx.stop_propagation())
                                                .child(Input::new(rename_input).xsmall())
                                                .into_any_element()
                                        } else {
                                            div()
                                                .id(SharedString::from(format!("grp-name-{gid}")))
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .cursor_text()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    move |ev: &MouseDownEvent, window, cx| {
                                                        if ev.click_count >= 2 && !is_busy {
                                                            cx.stop_propagation();
                                                            on_start_inline_rename(gid, window, cx);
                                                        }
                                                    },
                                                )
                                                .tooltip(design::tooltip(
                                                    "Double-click to rename group",
                                                ))
                                                .child(group.name.clone())
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("→"),
                                        )
                                        .child({
                                            let existing_concat =
                                                will_overwrite_concat.then(|| expected_out.clone());
                                            div()
                                                .id(SharedString::from(format!("grp-out-lbl-{gid}")))
                                                .text_sm()
                                                .text_color(if will_overwrite_concat {
                                                    rgb(0xfbbf24)
                                                } else {
                                                    rgb(0x93c5fd)
                                                })
                                                .when(will_overwrite_concat, |el| {
                                                    el.cursor_pointer()
                                                        .hover(|s| s.underline())
                                                        .tooltip(design::tooltip(
                                                            "Output already exists — click to reveal existing file",
                                                        ))
                                                })
                                                .when_some(existing_concat, |el, existing| {
                                                    el.on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        cx.stop_propagation();
                                                        crate::reveal_path_on_disk(&existing);
                                                    })
                                                })
                                                .truncate()
                                                .child(if will_overwrite_concat {
                                                    format!("⚠ {out_label}")
                                                } else {
                                                    out_label
                                                })
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child({
                                            let tint = if has_group_preset_override {
                                                design::chip::CYAN
                                            } else {
                                                design::chip::NEUTRAL
                                            };
                                            div()
                                                .id(SharedString::from(format!("grp-preset-{gid}")))
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(tint.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(tint.border)
                                                .hover(|s| s.border_color(design::ring::SELECTED))
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(tint.fg)
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_preset_override(gid, window, cx);
                                                })
                                                .tooltip(design::tooltip(
                                                    "Choose format preset for this encoding group",
                                                ))
                                                .child(format!("{group_preset_label} ▾"))
                                        })
                                        .when(group_videoloop_long, |el| {
                                            el.child(
                                                div()
                                                    .id(SharedString::from(format!("grp-vloop-warn-{gid}")))
                                                    .px_1p5()
                                                    .py(px(2.0))
                                                    .rounded(design::radius::PILL)
                                                    .bg(design::chip::AMBER.bg)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::chip::AMBER.border)
                                                    .text_xs()
                                                    .text_color(design::chip::AMBER.fg)
                                                    .tooltip(design::tooltip(
                                                        "Combined VideoLoop duration exceeds 15s",
                                                    ))
                                                    .child("⚠ >15s"),
                                            )
                                        })
                                        .child({
                                            let tint = if group.concat_enabled {
                                                design::chip::BLUE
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
                                                .text_color(tint.fg)
                                                .child(if group.concat_enabled {
                                                    "⇄ Merge"
                                                } else {
                                                    "☰ Per-Clip"
                                                })
                                        })
                                        .when_some(compat, |el, c| {
                                            let (tint, lbl) = match c {
                                                MergeCompatibility::Compatible => (
                                                    design::chip::GREEN,
                                                    "Stream Copy OK".to_string(),
                                                ),
                                                MergeCompatibility::Incompatible { reasons } => {
                                                    let summary = if reasons.is_empty() {
                                                        "Re-encode".to_string()
                                                    } else {
                                                        format!("Re-encode ({})", reasons.join(", "))
                                                    };
                                                    (design::chip::AMBER, summary)
                                                }
                                                MergeCompatibility::Unknown => (
                                                    design::chip::NEUTRAL,
                                                    "Checking…".to_string(),
                                                ),
                                            };
                                            el.child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded(design::radius::PILL)
                                                    .bg(tint.bg)
                                                    .border(design::HAIRLINE)
                                                    .border_color(tint.border)
                                                    .text_xs()
                                                    .text_color(tint.fg)
                                                    .max_w(px(260.0))
                                                    .truncate()
                                                    .child(lbl),
                                            )
                                        })
                                        .when(
                                            !group.concat_enabled
                                                && group.sequential_naming_enabled,
                                            |el| {
                                                el.child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded(design::radius::PILL)
                                                        .bg(design::chip::PURPLE.bg)
                                                        .border(design::HAIRLINE)
                                                        .border_color(design::chip::PURPLE.border)
                                                        .text_xs()
                                                        .text_color(design::chip::PURPLE.fg)
                                                        .child("#001"),
                                                )
                                            },
                                        )
                                        .child({
                                            let active = group.transcription_enabled;
                                            let btn = Button::new(SharedString::from(format!(
                                                "grp-srt-{gid}"
                                            )))
                                            .xsmall()
                                            .disabled(is_busy)
                                            .label(if active { "✓ SRT" } else { "SRT" });
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.tooltip(
                                                "Toggle automatic Whisper transcription for this group",
                                            )
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_transcription(gid, window, cx);
                                            })
                                        })
                                        .child({
                                            let active = group.analytics_enabled;
                                            let btn = Button::new(SharedString::from(format!(
                                                "grp-qc-{gid}"
                                            )))
                                            .xsmall()
                                            .disabled(is_busy)
                                            .label(if active { "✓ QC" } else { "QC" });
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.tooltip(
                                                "Toggle automatic quality analytics for this group",
                                            )
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_analytics(gid, window, cx);
                                            })
                                        })
                                        .child({
                                            let active = group.upload_enabled;
                                            let btn = Button::new(SharedString::from(format!(
                                                "grp-up-{gid}"
                                            )))
                                            .xsmall()
                                            .disabled(is_busy)
                                            .label(if active { "☁ Upload" } else { "Upload" });
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.tooltip(
                                                "Toggle automatic cloud upload after conversion (Alt+Click: retry failed uploads)",
                                            )
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_upload(gid, window, cx);
                                            })
                                        })
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(badge_bg)
                                                .border(design::HAIRLINE)
                                                .border_color(badge_border)
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(badge_fg)
                                                .child(status.label()),
                                        ),
                                ),
                        )
                        // Row 2: Progress bar + caption
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div().flex_1().child(
                                        Progress::new(SharedString::from(format!(
                                            "grp-prog-{gid}"
                                        )))
                                        .value(progress_pct),
                                    ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if status == ConversionStatus::Failed {
                                            Hsla::from(rgb(0xfca5a5))
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .max_w(px(240.0))
                                        .truncate()
                                        .child(progress_caption),
                                ),
                        )
                        .when_some(merge_notice, |el, notice| {
                            el.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(design::radius::SM)
                                    .bg(design::banner::WARNING.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(design::banner::WARNING.border)
                                    .text_xs()
                                    .text_color(design::banner::WARNING.fg)
                                    .child(notice),
                            )
                        })
                        // Row 3: Summary info + group controls
                        .child(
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
                                        .flex_wrap()
                                        .gap_1()
                                        .when(
                                            group.has_waiting_work() && !is_queue_converting,
                                            |el| {
                                                el.child(
                                                    Button::new(SharedString::from(format!(
                                                        "grp-encode-{gid}"
                                                    )))
                                                    .primary()
                                                    .xsmall()
                                                    .label("▶ Encode")
                                                    .on_click(move |_, window, cx| {
                                                        cx.stop_propagation();
                                                        on_encode_group(gid, window, cx);
                                                    }),
                                                )
                                            },
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "grp-concat-{gid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .disabled(is_busy)
                                            .label(if group.concat_enabled {
                                                "Mode: Merge"
                                            } else {
                                                "Mode: Per-Clip"
                                            })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_concat(gid, window, cx);
                                            }),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "grp-seq-{gid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .disabled(is_busy || group.concat_enabled)
                                            .label(
                                                if group.sequential_naming_enabled
                                                    && !group.concat_enabled
                                                {
                                                    "☑ #001"
                                                } else {
                                                    "☐ #001"
                                                },
                                            )
                                            .tooltip(if group.concat_enabled {
                                                "Sequential naming (#001) is disabled while Merge mode is active"
                                            } else {
                                                "Number exported clips sequentially (_001, _002, …)"
                                            })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_sequential(gid, window, cx);
                                            }),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "grp-tl-{gid}"
                                            )))
                                            .outline()
                                            .xsmall()
                                            .label("Timeline")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_open_timeline(gid, window, cx);
                                            }),
                                        )
                                        .when(!is_busy, |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-add-{gid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("+ Add")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_add_files(gid, window, cx);
                                                }),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-sort-{gid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label(
                                                    group
                                                        .last_sort_mode
                                                        .map(|m| format!("Sort: {}", m.label()))
                                                        .unwrap_or_else(|| "Sort".to_string()),
                                                )
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_sort(gid, window, cx);
                                                }),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-ungroup-{gid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Ungroup")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_ungroup(gid, window, cx);
                                                }),
                                            )
                                        })
                                        .when_some(done_output, |el, out_path| {
                                            el.child(render_draggable_file_chip(
                                                SharedString::from(format!("grp-drag-{gid}")),
                                                out_path,
                                                done_out_name.clone(),
                                                front_thumb.clone(),
                                            ))
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-cp-{gid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Copy Path")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_copy_output(gid, window, cx);
                                                }),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-rev-{gid}"
                                                )))
                                                .outline()
                                                .xsmall()
                                                .label("Open Folder")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_reveal_output(gid, window, cx);
                                                }),
                                            )
                                        })
                                        .when(status.is_terminal(), |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-reset-{gid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Reset")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_reset(gid, window, cx);
                                                }),
                                            )
                                        })
                                        .when(!is_busy, |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-rm-{gid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Remove")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_remove(gid, window, cx);
                                                }),
                                            )
                                        }),
                                ),
                        )
                        // Aggregated Group Upload status row (Swift EncodingGroupHeaderCellView.uploadRow)
                        .when_some(
                            upload_summary.filter(|s| {
                                s.uploading > 0 || s.uploaded > 0 || s.failed > 0 || s.pending > 0
                            }),
                            |el, s| {
                                let (tint, label) = if s.uploading > 0 {
                                    let sp = s
                                        .speed
                                        .as_deref()
                                        .map(|v| format!(" · {v}"))
                                        .unwrap_or_default();
                                    (
                                        design::chip::BLUE,
                                        format!("Uploading {}/{}{sp}", s.uploading, s.total),
                                    )
                                } else if s.failed > 0 {
                                    (
                                        design::chip::RED,
                                        format!(
                                            "Upload failed {}/{} ({} done)",
                                            s.failed, s.total, s.uploaded
                                        ),
                                    )
                                } else if s.pending > 0 {
                                    (
                                        design::chip::AMBER,
                                        format!("Upload pending {}/{}", s.pending, s.total),
                                    )
                                } else {
                                    (
                                        design::chip::GREEN,
                                        format!("Uploaded {}/{}", s.uploaded, s.total),
                                    )
                                };
                                el.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(tint.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(tint.border)
                                                .text_xs()
                                                .text_color(tint.fg)
                                                .child(label),
                                        )
                                        .when(s.uploading > 0, |row| {
                                            row.child(
                                                div().w(px(110.0)).child(
                                                    Progress::new(SharedString::from(format!(
                                                        "grp-up-prog-{gid}"
                                                    )))
                                                    .value(
                                                        (s.avg_progress * 100.0).clamp(0.0, 100.0)
                                                            as f32,
                                                    ),
                                                ),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "grp-up-cancel-{gid}"
                                                )))
                                                .danger()
                                                .xsmall()
                                                .label("Cancel Upload")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_cancel_upload(gid, window, cx);
                                                }),
                                            )
                                        }),
                                )
                            },
                        ),
                ),
        )
        // ── EXPANDED CHILD CLIPS ──────────────────────────────────────────────
        .when(group.is_expanded, |el| {
            let total = group.items.len();
            el.child(
                div()
                    .w_full()
                    .pl_6()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(group.items.iter().enumerate().map(|(idx, child)| {
                        let cid = child.id;
                        let thumb = thumbnails.get(&cid).cloned();
                        let on_prev = on_child_preview.clone();
                        let on_ext = on_child_extract.clone();
                        let on_rm = on_child_remove.clone();
                        let on_mv = on_child_move.clone();
                        let on_rev = on_child_reveal.clone();
                        let on_crst = on_child_reset.clone();
                        let child_can_reset = child.status.is_terminal() && !group.concat_enabled;

                        let mut parts = Vec::new();
                        if let Some(meta) = &child.metadata {
                            if let Some(d) = meta.duration {
                                parts.push(format_duration(d));
                            }
                            if let Some(v) = meta.video_format_summary() {
                                parts.push(v);
                            }
                        } else if !child.metadata_loaded {
                            parts.push("Probing…".to_string());
                        }
                        if let Some(stem) = &child.custom_output_stem {
                            parts.push(format!("→ {stem}"));
                        }
                        if child.trim.start.is_some() || child.trim.end.is_some() {
                            parts.push(format!(
                                "Trim {}–{}",
                                format_duration(child.trim.start.unwrap_or(0.0)),
                                child
                                    .trim
                                    .end
                                    .map(format_duration)
                                    .unwrap_or_else(|| "End".to_string())
                            ));
                        }
                        if child.status == ConversionStatus::Failed
                            && let Some(err) = &child.error_message
                        {
                            parts.push(format!("Error: {err}"));
                        }

                        let child_done_out = if !group.concat_enabled
                            && child.status == ConversionStatus::Done
                        {
                            child.output_path.clone()
                        } else {
                            None
                        };
                        let child_status_badge = if !group.concat_enabled
                            && child.status != ConversionStatus::Waiting
                        {
                            let (bg, fg, txt) = match child.status {
                                ConversionStatus::Downloading => (
                                    rgba(0xa855f733),
                                    rgb(0xd8b4fe),
                                    format!("DL {:.0}%", (child.progress * 100.0).clamp(0.0, 100.0)),
                                ),
                                ConversionStatus::Converting => (
                                    rgba(0x2563eb33),
                                    rgb(0x93c5fd),
                                    format!("{:.0}%", (child.progress * 100.0).clamp(0.0, 100.0)),
                                ),
                                ConversionStatus::Done => (
                                    rgba(0x16a34a33),
                                    rgb(0x86efac),
                                    "Done".to_string(),
                                ),
                                ConversionStatus::Failed => (
                                    rgba(0xdc262633),
                                    rgb(0xfca5a5),
                                    "Failed".to_string(),
                                ),
                                ConversionStatus::Cancelled => (
                                    rgba(0xd9770633),
                                    rgb(0xfcd34d),
                                    "Cancelled".to_string(),
                                ),
                                ConversionStatus::Waiting => (
                                    rgba(0x3f3f4655),
                                    rgb(0xd4d4d8),
                                    "Waiting".to_string(),
                                ),
                            };
                            Some((bg, fg, txt))
                        } else {
                            None
                        };
                        let child_out_name = child_done_out
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("output")
                            .to_string();

                        let on_child_ctx = on_child_context_menu.clone();
                        // Swift: a grouped clip can be dragged out of its group, onto
                        // another group or between queue rows.
                        let child_drag_payload = DraggedQueueCard {
                            id: cid,
                            label: child.file_name(),
                            output_path: child_done_out.clone(),
                            thumbnail: thumb.clone(),
                        };
                        div()
                            .id(SharedString::from(format!("grp-child-{gid}-{cid}")))
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::MD)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                on_child_ctx(cid, ev.position, window, cx);
                            })
                            .on_drag(child_drag_payload, |drag: &DraggedQueueCard, _, _, cx| {
                                cx.new(|_| GroupClipDragPreview {
                                    label: drag.label.clone(),
                                })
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
                                    .child(
                                        div()
                                            .w(px(56.0))
                                            .h(px(32.0))
                                            .flex_shrink_0()
                                            .rounded(design::radius::XS)
                                            .overflow_hidden()
                                            .bg(design::surface::WELL)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .when_some(thumb.clone(), |el, t| {
                                                el.child(
                                                    img(t)
                                                        .size_full()
                                                        .object_fit(ObjectFit::Cover),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(format!(
                                                        "#{:<2} {}",
                                                        idx + 1,
                                                        child.file_name()
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(parts.join("  ·  ")),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when_some(child_status_badge, |el, (bg, fg, txt)| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded(px(999.0))
                                                .bg(bg)
                                                .text_xs()
                                                .text_color(fg)
                                                .child(txt),
                                        )
                                    })
                                    .when_some(child_done_out, |el, out_path| {
                                        let on_rev_c = on_rev.clone();
                                        el.child(render_draggable_file_chip(
                                            SharedString::from(format!("gchild-drag-{cid}")),
                                            out_path,
                                            child_out_name.clone(),
                                            thumb.clone(),
                                        ))
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "gchild-rev-{cid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label("Folder")
                                            .on_click(move |_, window, cx| {
                                                on_rev_c(gid, cid, window, cx);
                                            }),
                                        )
                                    })
                                    .when(child_can_reset, |el| {
                                        el.child(
                                            Button::new(SharedString::from(format!(
                                                "gchild-rst-{cid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label("Reset")
                                            .on_click(move |_, window, cx| {
                                                on_crst(gid, cid, window, cx);
                                            }),
                                        )
                                    })
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "gchild-prev-{cid}"
                                        )))
                                        .ghost()
                                        .xsmall()
                                        .label("Preview")
                                        .on_click(move |_, window, cx| {
                                            on_prev(gid, cid, window, cx);
                                        }),
                                    )
                                    .when(!is_busy, |el| {
                                        let on_mv_up = on_mv.clone();
                                        let on_mv_dn = on_mv.clone();
                                        el.when(idx > 0, |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "gchild-up-{cid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("↑")
                                                .on_click(move |_, window, cx| {
                                                    on_mv_up(gid, idx, -1, window, cx);
                                                }),
                                            )
                                        })
                                        .when(idx + 1 < total, |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "gchild-dn-{cid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("↓")
                                                .on_click(move |_, window, cx| {
                                                    on_mv_dn(gid, idx, 1, window, cx);
                                                }),
                                            )
                                        })
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "gchild-ext-{cid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label("Extract")
                                            .on_click(move |_, window, cx| {
                                                on_ext(gid, cid, window, cx);
                                            }),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "gchild-rm-{cid}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label("✕")
                                            .on_click(move |_, window, cx| {
                                                on_rm(gid, cid, window, cx);
                                            }),
                                        )
                                    }),
                            )
                    })),
            )
        })
}

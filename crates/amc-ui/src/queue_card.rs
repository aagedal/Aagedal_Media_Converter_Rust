use crate::design;
use crate::icons::{AmcIcon, icon};
use crate::mpv_preview::alpha_checkerboard_image;
use amc_core::{
    ChannelDownmix, ConversionStatus, ExportPreset, FileNameProcessingSettings, FollowUpStatus,
    PresetOptions, QueueItem, QueueItemId, QueueQuickFileKind, SubtitleConversionMethod,
    TimecodeMode, format_bytes, format_duration, is_bitmap_subtitle_codec,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

pub type QueueCardAction = Box<dyn Fn(QueueItemId, &mut Window, &mut App)>;
pub type QueueCardSelectAction = Box<dyn Fn(QueueItemId, Modifiers, &mut Window, &mut App)>;
pub type QueueCardContextMenuAction =
    Box<dyn Fn(QueueItemId, Point<Pixels>, &mut Window, &mut App)>;
pub type QueueCardAltAction = Box<dyn Fn(QueueItemId, bool, &mut Window, &mut App)>;
pub type QueueReorderAction = Box<dyn Fn(QueueItemId, QueueItemId, &mut Window, &mut App)>;
/// An encoding group dropped on a clip's row: moves the group next to that clip.
pub type QueueDropGroupAction =
    Box<dyn Fn(amc_core::EncodingGroupId, QueueItemId, &mut Window, &mut App)>;
/// Download-row buttons (Swift `VideoFileCellView` stop / retry / redownload / auto-encode).
/// Cancel keeps using `on_cancel_item` (it discards the download).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueDownloadAction {
    /// Stop and keep the file; a second press forces it.
    Stop,
    Retry,
    /// Download again, overwriting the file that already exists.
    Redownload,
    ToggleAutoEncode,
}
pub type QueueCardDownloadAction =
    Box<dyn Fn(QueueItemId, QueueDownloadAction, &mut Window, &mut App)>;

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
            .rounded(design::radius::MD)
            .bg(design::surface::POPOVER)
            .border(design::HAIRLINE)
            .border_color(design::ring::SELECTED)
            .shadow(design::shadow::popover())
            .flex()
            .items_center()
            .gap_2()
            .when_some(self.thumbnail.clone(), |el, thumb| {
                el.child(
                    div()
                        .w(px(44.0))
                        .h(px(26.0))
                        .rounded(design::radius::XS)
                        .overflow_hidden()
                        .bg(design::surface::WELL)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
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
    render_draggable_file_chip_with_warning(id, path, label, thumbnail, false)
}

fn render_draggable_file_chip_with_warning(
    id: impl Into<ElementId>,
    path: PathBuf,
    label: String,
    thumbnail: Option<Arc<RenderImage>>,
    is_partial: bool,
) -> impl IntoElement {
    let tip_label = if is_partial {
        format!("Partial file — download did not finish cleanly. Drag {label} to inspect or drop into editor.")
    } else {
        format!("Drag {label} into Finder, NLE, or browser")
    };
    let chip_tint = if is_partial {
        design::chip::AMBER
    } else {
        design::chip::BLUE
    };
    let hover_bg = if is_partial {
        design::c_rgba(0xf59e0b36)
    } else {
        design::c_rgba(0x3b82f636)
    };
    let hover_border = if is_partial {
        rgb(0xfbbf24)
    } else {
        design::ring::SELECTED
    };
    let icon_color = if is_partial {
        rgb(0xfcd34d)
    } else {
        rgb(0x93c5fd)
    };
    let text_color = if is_partial {
        rgb(0xfde68a)
    } else {
        rgb(0xbfdbfe)
    };
    let chip_text = if is_partial {
        "Drag Partial"
    } else {
        "Drag File"
    };
    let payload = DraggedOutputFile {
        path,
        label,
        thumbnail,
    };
    div()
        .id(id.into())
        .px_2()
        .h(px(24.0))
        .rounded(design::radius::SM)
        .bg(chip_tint.bg)
        .border(design::HAIRLINE)
        .border_color(chip_tint.border)
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .cursor_grab()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(text_color)
        .flex()
        .items_center()
        .gap(px(4.0))
        .tooltip(design::tooltip(tip_label))
        .on_drag(payload, move |drag, _, _, cx| {
            let label = drag.label.clone();
            let thumb = drag.thumbnail.clone();
            cx.new(|_| DraggedFileGhost {
                label,
                subtitle: if is_partial {
                    "Partial file (download incomplete)"
                } else {
                    "Drop into file manager or editor"
                },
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
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .child(icon(AmcIcon::GripVertical, 12.0, icon_color))
        .child(chip_text)
}

pub struct QueueCardCallbacks {
    pub on_select: QueueCardSelectAction,
    pub on_context_menu: QueueCardContextMenuAction,
    pub on_encode_item: QueueCardAction,
    pub on_preset_override: QueueCardAction,
    pub on_package_metadata: QueueCardAction,
    pub on_preview: QueueCardAction,
    pub on_fullscreen_play: QueueCardAction,
    pub on_timecode: QueueCardAction,
    pub on_audio_routing: QueueCardAction,
    pub on_inspector: QueueCardAction,
    pub on_open_metadata_popover: QueueCardAction,
    pub on_open_ocr_picker: QueueCardSelectAction,
    pub on_toggle_waveform_video: QueueCardAction,
    pub on_pick_waveform_bg: QueueCardAction,
    pub on_start_inline_comment: QueueCardAction,
    pub on_start_inline_rename: QueueCardAction,
    pub on_error_details: QueueCardAction,
    pub on_toggle_mute: QueueCardAction,
    pub on_transcribe: QueueCardSelectAction,
    pub on_analytics: QueueCardSelectAction,
    pub on_upload: QueueCardSelectAction,
    pub on_metadata: QueueCardAction,
    pub on_reveal: QueueCardAction,
    pub on_copy_path: QueueCardAction,
    pub on_reorder: QueueReorderAction,
    pub on_drop_group: QueueDropGroupAction,
    pub on_toggle_date_tag: QueueCardAction,
    pub on_cancel_item: QueueCardAction,
    pub on_cancel_subtitle: QueueCardAction,
    pub on_reencode_output: QueueCardAction,
    pub on_reset: QueueCardAltAction,
    pub on_remove: QueueCardAction,
    pub on_download_action: QueueCardDownloadAction,
    /// Cancels running post-conversion analytics (Swift `cancelAnalyticsButton`).
    pub on_cancel_analytics: QueueCardAction,
    /// Swift `recursiveEncodingButton`: opens the 2–100 generations prompt.
    pub on_recursive_encoding: QueueCardAction,
}

/// Swift `VideoFileCellView.mergeIndicator`: shown on clips the toolbar
/// "Merge Clips" toggle can merge, green while it is on.
fn render_merge_indicator(id: QueueItemId, enabled: bool, layout: &str) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("q-merge-ind-{layout}-{id}")))
        .flex_shrink_0()
        .tooltip(design::tooltip(if enabled {
            "Will be merged with the other waiting clips into one export"
        } else {
            "Can be merged. Turn on Merge Clips in the toolbar to merge the waiting clips."
        }))
        .child(icon(
            AmcIcon::PlaySquareStack,
            12.0,
            if enabled {
                rgb(0x4ade80)
            } else {
                design::c_rgba(0x8e8e968c)
            },
        ))
}

/// Date tag button tooltip with the current Toggle Date Tag binding. macOS also has
/// Swift's fixed ⌃D.
fn date_tag_tooltip(enabled: bool, shortcut: &str) -> String {
    let keys = if cfg!(target_os = "macos") {
        format!("⌃D / {shortcut}")
    } else {
        shortcut.to_string()
    };
    if enabled {
        format!("Date tag enabled ({keys})")
    } else {
        format!("Include date tag in comment ({keys})")
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_queue_card(
    item: &QueueItem,
    thumbnail: Option<Arc<RenderImage>>,
    is_selected: bool,
    is_multi_selected: bool,
    is_queue_converting: bool,
    inline_comment_input: Option<&Entity<InputState>>,
    inline_rename_input: Option<&Entity<InputState>>,
    output_dir: &Path,
    global_preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    filename_processing: &FileNameProcessingSettings,
    overwrite: bool,
    compact: bool,
    show_date_tag_button: bool,
    // Current Toggle Date Tag binding, for the button's tooltip.
    date_tag_shortcut: &str,
    show_comment_field: bool,
    // Swift `mergeIndicator`: `None` hides it, `Some(enabled)` shows it
    // green when Merge Clips is on, grey when merging is only available.
    merge_indicator: Option<bool>,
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
    let will_overwrite_existing =
        item.status == ConversionStatus::Waiting && crate::cached_path_exists(&expected_out);
    let exported_size_label = if item.status == ConversionStatus::Done {
        item.output_metadata
            .as_ref()
            .and_then(|m| m.size_bytes)
            .or_else(|| {
                item.output_path
                    .as_deref()
                    .and_then(crate::cached_file_size)
            })
            .map(|sz| format!("Export: {}", format_bytes(sz)))
    } else {
        None
    };
    let is_interlaced = item
        .metadata
        .as_ref()
        .and_then(|m| m.primary_video())
        .is_some_and(|v| v.is_interlaced == Some(true));
    let tc_mode = item
        .metadata_edits
        .as_ref()
        .map(|e| e.effective_timecode_mode())
        .unwrap_or(TimecodeMode::PreserveSource);
    let source_tc = item.metadata.as_ref().and_then(|m| m.timecode.as_deref());
    let has_video = item
        .metadata
        .as_ref()
        .is_none_or(|m| !m.video_streams.is_empty());
    let has_alpha = item
        .metadata
        .as_ref()
        .and_then(|m| m.primary_video())
        .and_then(|v| v.pixel_format.as_deref())
        .is_some_and(amc_core::pixel_format_has_alpha);
    let eff_preset = item.effective_preset(global_preset);
    let preset_supports_comments = !matches!(
        eff_preset,
        ExportPreset::Dcp
            | ExportPreset::Imf
            | ExportPreset::ImageSequence
            | ExportPreset::AnimatedStill
            | ExportPreset::TvAvcIntra
            | ExportPreset::XdcamHd422
    );
    let effective_dur_secs = item.trimmed_duration();
    let videoloop_long_warning = eff_preset.exceeds_video_loop_warning(effective_dur_secs);
    let trimmed_dur_label = if item.trim.start.is_some()
        || item.trim.end.is_some()
        || item
            .adjustments
            .as_ref()
            .is_some_and(|a| (a.speed - 1.0).abs() > 0.001)
    {
        (effective_dur_secs > 0.0).then(|| format_duration(effective_dur_secs))
    } else {
        None
    };

    // Upload state takes over the status pill once the row isn't downloading or encoding
    // (Swift UPLOADING / UPLOADED / UPLOAD ERR capsule).
    // (tint, pill text, compact text, icon)
    let upload_pill: Option<(design::TintStyle, &'static str, &'static str, AmcIcon)> = if matches!(
        item.status,
        ConversionStatus::Downloading | ConversionStatus::Converting
    ) {
        None
    } else {
        match &item.upload_status {
            FollowUpStatus::Pending | FollowUpStatus::Running(_) => {
                Some((design::chip::BLUE, "UPLOADING", "Uploading", AmcIcon::CloudUpload))
            }
            FollowUpStatus::Done(_) => {
                Some((design::chip::GREEN, "UPLOADED", "Uploaded", AmcIcon::Check))
            }
            FollowUpStatus::Failed(_) => Some((
                design::chip::RED,
                "UPLOAD ERR",
                "Upload error",
                AmcIcon::AlertTriangle,
            )),
            FollowUpStatus::Idle => None,
        }
    };
    let status_badge = upload_pill
        .map(|(tint, _, _, _)| tint)
        .unwrap_or_else(|| design::status::badge(item.status));
    let (badge_bg, badge_border, badge_fg) = (status_badge.bg, status_badge.border, status_badge.fg);

    let is_partial_download = item.is_partial_download();
    let is_incomplete_download =
        !item.is_downloading() && item.download.as_ref().is_some_and(|d| !d.is_completed);

    let mut info_parts = Vec::new();
    if item.status == ConversionStatus::Downloading {
        if let Some(meta) = &item.metadata {
            if let Some(dur) = meta.duration {
                info_parts.push(format_duration(dur));
            } else {
                info_parts.push("--:--".to_string());
            }
            if let Some(size) = meta.size_bytes {
                info_parts.push(format_bytes(size));
            } else {
                info_parts.push("0 KB".to_string());
            }
        } else {
            info_parts.push("--:--".to_string());
            info_parts.push("0 KB".to_string());
        }
    } else if is_partial_download {
        info_parts.push("Partial file on disk".to_string());
        if let Some(sz) = crate::cached_file_size(&item.source_path) {
            info_parts.push(format_bytes(sz));
        }
    } else if is_incomplete_download {
        info_parts.push(if item.status == ConversionStatus::Cancelled {
            "Download cancelled".to_string()
        } else {
            "Download did not complete".to_string()
        });
    } else if let Some(meta) = &item.metadata {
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
    } else if item.status == ConversionStatus::Converting
        && let (Some(cur), Some(total)) =
            (item.recursive_current_generation, item.recursive_generations)
    {
        if !progress_meta.is_empty() {
            format!(
                "Gen {cur}/{total} ({:.0}%)  •  {}",
                item.progress * 100.0,
                progress_meta.join(" · ")
            )
        } else {
            format!("Gen {cur}/{total} ({:.0}%)", item.progress * 100.0)
        }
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

    let is_highlighted = is_selected || is_multi_selected;
    let card_bg = if is_highlighted {
        design::surface::CARD_SELECTED
    } else {
        design::surface::CARD
    };
    let card_border: Hsla = if is_selected {
        design::ring::SELECTED_PRIMARY.into()
    } else if is_multi_selected {
        design::ring::SELECTED.into()
    } else {
        design::ring::DEFAULT.into()
    };
    let card_border_width = if is_selected {
        design::SELECTED_PRIMARY_BORDER
    } else {
        design::HAIRLINE
    };
    let card_shadow = if is_highlighted {
        design::shadow::card_selected()
    } else {
        design::shadow::card()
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
    let sub_badge = item
        .subtitle_routing
        .as_ref()
        .and_then(|r| r.short_badge())
        .or_else(|| item.subtitle.as_ref().map(|s| s.short_badge()));
    let routed_gen_sub_count = item
        .subtitle_routing
        .as_ref()
        .map(|r| r.generated_tracks().len())
        .unwrap_or(0);
    let meta_badge = item.metadata_edits.as_ref().and_then(|m| m.short_badge());
    let effective_preset = item.effective_preset(global_preset);
    let effective_preset_name = effective_preset.resolved_display_name(options);
    let package_meta_badge = match effective_preset {
        ExportPreset::Dcp => item.dcp_metadata.as_ref().map(|m| m.short_badge()),
        ExportPreset::Imf => item.imf_metadata.as_ref().map(|m| m.short_badge()),
        _ => None,
    };
    let seq_badge = item.image_sequence.as_ref().map(|s| s.short_badge());

    let analytics_followup_badge: Option<(design::TintStyle, String)> = match &item.analytics_status {
        FollowUpStatus::Pending => Some((design::chip::SKY, "Analytics queued".into())),
        FollowUpStatus::Running(s) => Some((design::chip::BLUE, s.clone())),
        FollowUpStatus::Done(s) => Some((design::chip::GREEN, format!("✓ {s}"))),
        FollowUpStatus::Failed(s) => Some((design::chip::RED, format!("Analytics: {s}"))),
        FollowUpStatus::Idle if item.auto_analytics => {
            Some((design::chip::SKY, "Auto Analytics".into()))
        }
        FollowUpStatus::Idle => None,
    };
    let subtitle_followup_badge: Option<(design::TintStyle, String)> = match &item.subtitle_status {
        FollowUpStatus::Pending => Some((design::chip::PURPLE, "SRT queued".into())),
        FollowUpStatus::Running(s) => Some((design::chip::PURPLE, s.clone())),
        FollowUpStatus::Done(s) => Some((design::chip::GREEN, format!("✓ {s}"))),
        FollowUpStatus::Failed(s) => Some((design::chip::RED, format!("SRT: {s}"))),
        FollowUpStatus::Idle if routed_gen_sub_count > 0 => {
            let lbl = if routed_gen_sub_count == 1 {
                "Auto: 1 Sub Track".to_string()
            } else {
                format!("Auto: {routed_gen_sub_count} Sub Tracks")
            };
            Some((design::chip::PURPLE, lbl))
        }
        FollowUpStatus::Idle if item.auto_transcribe => {
            let lbl = if item.embed_subtitles {
                "Auto SRT+Embed"
            } else {
                "Auto SRT"
            };
            Some((design::chip::PURPLE, lbl.into()))
        }
        FollowUpStatus::Idle => None,
    };
    let upload_followup_badge: Option<(design::TintStyle, String)> = match &item.upload_status {
        FollowUpStatus::Pending => Some((design::chip::CYAN, "Upload queued".into())),
        FollowUpStatus::Running(s) => Some((design::chip::CYAN, s.clone())),
        // The status pill already says UPLOADED.
        FollowUpStatus::Done(_) if upload_pill.is_some() => None,
        FollowUpStatus::Done(s) => Some((design::chip::GREEN, format!("✓ {s}"))),
        FollowUpStatus::Failed(s) => Some((design::chip::RED, format!("Upload: {s}"))),
        FollowUpStatus::Idle if item.auto_upload => {
            Some((design::chip::CYAN, "Auto Upload".into()))
        }
        FollowUpStatus::Idle => None,
    };

    let progress_pct = match item.status {
        ConversionStatus::Done => 100.0,
        ConversionStatus::Converting | ConversionStatus::Downloading => {
            (item.progress * 100.0).clamp(0.0, 100.0) as f32
        }
        _ => 0.0,
    };

    let on_select = callbacks.on_select;
    let on_context_menu = callbacks.on_context_menu;
    let on_encode_item = callbacks.on_encode_item;
    let on_preset_override = callbacks.on_preset_override;
    let on_package_metadata = callbacks.on_package_metadata;
    let on_preview = std::rc::Rc::new(callbacks.on_preview);
    let on_fullscreen_play = callbacks.on_fullscreen_play;
    let on_timecode = callbacks.on_timecode;
    let on_audio_routing = std::rc::Rc::new(callbacks.on_audio_routing);
    let on_audio_routing_thumb = on_audio_routing.clone();
    let on_inspector = callbacks.on_inspector;
    let on_open_metadata_popover = callbacks.on_open_metadata_popover;
    let on_open_ocr_picker = callbacks.on_open_ocr_picker;
    let on_toggle_waveform_video = callbacks.on_toggle_waveform_video;
    let on_pick_waveform_bg = callbacks.on_pick_waveform_bg;
    let on_start_inline_comment = callbacks.on_start_inline_comment;
    let on_start_inline_rename = callbacks.on_start_inline_rename;
    let on_error_details = Rc::new(callbacks.on_error_details);
    let on_toggle_mute = callbacks.on_toggle_mute;
    let on_transcribe = callbacks.on_transcribe;
    let on_analytics = callbacks.on_analytics;
    let on_upload = callbacks.on_upload;
    let on_metadata = Rc::new(callbacks.on_metadata);
    let on_reveal = callbacks.on_reveal;
    let on_copy_path = callbacks.on_copy_path;
    let on_reorder = callbacks.on_reorder;
    let on_drop_group = callbacks.on_drop_group;
    let on_toggle_date_tag = callbacks.on_toggle_date_tag;
    let on_cancel_item = Rc::new(callbacks.on_cancel_item);
    let on_cancel_download = on_cancel_item.clone();
    let on_cancel_subtitle = callbacks.on_cancel_subtitle;
    let on_reencode_output = callbacks.on_reencode_output;
    let on_reset = callbacks.on_reset;
    let on_remove = callbacks.on_remove;
    let on_download_action = Rc::new(callbacks.on_download_action);
    let on_cancel_analytics = callbacks.on_cancel_analytics;
    let on_recursive_encoding = callbacks.on_recursive_encoding;

    let is_muted = item.audio_routing.as_ref().is_some_and(|r| r.mute_all);
    let has_bitmap_subtitles = item.metadata.as_ref().is_some_and(|m| {
        m.subtitle_streams
            .iter()
            .any(|s| s.codec.as_deref().is_some_and(is_bitmap_subtitle_codec))
    });
    let max_audio_channels = item
        .metadata
        .as_ref()
        .and_then(|m| m.audio_streams.iter().filter_map(|a| a.channels).max())
        .unwrap_or(0);
    let is_downmix_stereo = item.audio_routing.as_ref().is_some_and(|r| {
        r.mixdown_to_stereo
            || r.tracks
                .iter()
                .any(|t| t.downmix == ChannelDownmix::Stereo && t.enabled)
    });
    let has_custom_audio_routing = item
        .audio_routing
        .as_ref()
        .is_some_and(|r| r.is_custom());
    let has_audio_override = audio_badge.is_some();
    let has_sub_badge = sub_badge.is_some();
    let has_trim_or_crop = trim_badge.is_some() || crop_badge.is_some();
    let has_comment_or_overrides = comment_badge.is_some()
        || preset_override_badge.is_some()
        || meta_badge.is_some()
        || item.custom_output_stem.is_some();

    let is_downloading = item.status == ConversionStatus::Downloading;
    let is_scheduled_download = item.is_scheduled_download();
    let is_downloaded_source = item.is_downloaded_source();
    // Playlist entry waiting for its turn (Swift `isQueuedForDownload`).
    let dl_is_queued = is_downloading
        && item.download.as_ref().is_some_and(|d| d.queued_for_download);
    let dl_in_playlist = item
        .download
        .as_ref()
        .is_some_and(|d| d.playlist_batch_id.is_some());
    // A download placeholder that failed or was cancelled before finishing.
    let is_failed_download = matches!(
        item.status,
        ConversionStatus::Failed | ConversionStatus::Cancelled
    ) && item.download.as_ref().is_some_and(|d| !d.is_completed);
    let has_any_error = item.has_any_error();
    let quick_action_file = item.quick_action_file_path();
    let shareable_path = quick_action_file.as_ref().map(|(p, _)| p.clone());
    let shareable_kind = quick_action_file.as_ref().map(|(_, k)| *k);
    let shareable_is_encoded = shareable_kind == Some(QueueQuickFileKind::Encoded);
    let shareable_is_partial = shareable_kind == Some(QueueQuickFileKind::PartialDownload);
    let shareable_name = quick_action_file
        .as_ref()
        .map(|(p, kind)| {
            if *kind == QueueQuickFileKind::Encoded {
                out_name.clone()
            } else {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| source_name.clone())
            }
        })
        .unwrap_or_else(|| out_name.clone());

    let download_detail_text = if is_downloading {
        item.download.as_ref().map(|dl| {
            if let Some(ts) = dl.scheduled_at_utc {
                let now = amc_core::now_utc_secs();
                let rem = ts.saturating_sub(now);
                let countdown = if rem == 0 {
                    "starting…".to_string()
                } else {
                    let h = rem / 3600;
                    let m = (rem % 3600) / 60;
                    let s = rem % 60;
                    if h > 0 {
                        format!("in {h}h {m:02}m {s:02}s")
                    } else if m > 0 {
                        format!("in {m}m {s:02}s")
                    } else {
                        format!("in {s}s")
                    }
                };
                format!("Scheduled {countdown}")
            } else if dl.queued_for_download {
                "Waiting for its turn in the playlist".to_string()
            } else if dl.is_stopping {
                dl.stage.clone()
            } else if dl.is_live {
                dl.live_recording_text()
            } else if dl.waiting_for_stream {
                let now = amc_core::now_utc_secs();
                match dl.stream_starts_at_utc.filter(|t| *t > now) {
                    Some(start) => format!(
                        "Stream starts {}",
                        amc_core::format_wall_clock_with_day(
                            start,
                            now,
                            &amc_core::local_utc_offset_at,
                        )
                    ),
                    None => "Waiting for the stream to start".to_string(),
                }
            } else {
                let pct_part = format!("{:.0}%", (dl.progress * 100.0).clamp(0.0, 100.0));
                let mut detail = match (&dl.speed, &dl.eta) {
                    (Some(sp), Some(eta)) => format!("{pct_part} ({sp} · {eta})"),
                    (Some(sp), None) => format!("{pct_part} ({sp})"),
                    (None, Some(eta)) => format!("{pct_part} ({eta})"),
                    (None, None) => {
                        if dl.progress > 0.001 {
                            pct_part
                        } else if !dl.stage.is_empty() {
                            dl.stage.clone()
                        } else {
                            "0%".to_string()
                        }
                    }
                };
                if let Some(eng) = &dl.engine_label {
                    detail.push_str(&format!(" · {eng}"));
                }
                detail
            }
        })
    } else {
        None
    };

    let has_thumbnail = thumbnail.is_some();
    let card_drag_payload = DraggedQueueCard {
        id,
        label: if shareable_path.is_some() {
            shareable_name.clone()
        } else {
            source_name.clone()
        },
        output_path: shareable_path.clone(),
        thumbnail: thumbnail.clone(),
    };
    let chip_thumb = thumbnail.clone();
    let chip_share_name = shareable_name.clone();

    if compact {
        let status_dot = design::status::dot(item.status);
        let compact_status = if item.status == ConversionStatus::Downloading {
            if is_scheduled_download {
                "Scheduled".to_string()
            } else if dl_is_queued {
                "Queued".to_string()
            } else {
                format!("DL {:.0}%", item.progress * 100.0)
            }
        } else if item.status == ConversionStatus::Converting {
            format!("{:.0}%", item.progress * 100.0)
        } else if let Some((_, _, compact_label, _)) = upload_pill {
            compact_label.to_string()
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
            .px(if is_selected { px(10.5) } else { px(12.0) })
            .py(if is_selected { px(5.5) } else { px(7.0) })
            .rounded(design::radius::MD)
            .bg(card_bg)
            .border(card_border_width)
            .border_color(card_border)
            .shadow(card_shadow)
            .when(!is_highlighted, |el| {
                el.hover(|s| {
                    s.bg(design::surface::CARD_HOVER)
                        .border_color(design::ring::STRONG)
                })
            })
            .cursor_pointer()
            .on_click(move |ev: &ClickEvent, window, cx| {
                on_select(id, ev.modifiers(), window, cx);
            })
            .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                on_context_menu(id, ev.position, window, cx);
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
                    .border_color(design::ring::DRAG_OVER)
                    .bg(design::surface::CARD_DRAG_OVER)
            })
            .on_drop(move |drag: &DraggedQueueCard, window, cx| {
                if drag.id != id {
                    on_reorder(drag.id, id, window, cx);
                }
            })
            .drag_over::<crate::group_card::DraggedGroupCard>(|style, _, _, _| {
                style
                    .border_color(design::ring::DRAG_OVER)
                    .bg(design::surface::CARD_DRAG_OVER)
            })
            .on_drop(move |drag: &crate::group_card::DraggedGroupCard, window, cx| {
                on_drop_group(drag.id, id, window, cx);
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
                    .when(is_multi_selected, |el| {
                        el.child(
                            div()
                                .w(px(14.0))
                                .h(px(14.0))
                                .flex_shrink_0()
                                .rounded(px(4.0))
                                .bg(rgb(0x2563eb))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(AmcIcon::Check, 10.0, rgb(0xffffff))),
                        )
                    })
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
                    .when_some(merge_indicator, |el, on| {
                        el.child(render_merge_indicator(id, on, "compact"))
                    })
                    .when_some(duration_chip, |el, dur| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .flex_shrink_0()
                                .child(dur),
                        )
                    })
                    .when(videoloop_long_warning, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("q-vloop-warn-compact-{id}")))
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(design::radius::PILL)
                                .bg(design::chip::AMBER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::chip::AMBER.border)
                                .text_xs()
                                .text_color(design::chip::AMBER.fg)
                                .flex_shrink_0()
                                .tooltip(design::tooltip(
                                    "VideoLoop clips longer than 15s may produce large files",
                                ))
                                .child("⚠ >15s"),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(
                        matches!(
                            item.status,
                            ConversionStatus::Converting | ConversionStatus::Downloading
                        ),
                        |el| {
                            el.child(
                                div()
                                    .w(px(72.0))
                                    .child(
                                        Progress::new(SharedString::from(format!("prog-{id}")))
                                            .value(progress_pct),
                                    ),
                            )
                        },
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.0))
                            .rounded(design::radius::PILL)
                            .bg(badge_bg)
                            .border(design::HAIRLINE)
                            .border_color(badge_border)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(badge_fg)
                            .child(compact_status),
                    )
                    .when(has_any_error, |el| {
                        let on_err_compact = on_error_details.clone();
                        el.child(
                            div()
                                .id(SharedString::from(format!("q-err-warn-compact-{id}")))
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(design::radius::PILL)
                                .bg(design::chip::AMBER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::chip::AMBER.border)
                                .hover(|s| s.bg(design::c_rgba(0xf59e0b38)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_err_compact(id, window, cx);
                                })
                                .tooltip(design::tooltip("Click to view error details"))
                                .child(icon(AmcIcon::AlertTriangle, 12.0, rgb(0xfbbf24))),
                        )
                    })
                    .when(is_partial_download, |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(design::radius::PILL)
                                .bg(design::chip::AMBER.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::chip::AMBER.border)
                                .text_xs()
                                .text_color(design::chip::AMBER.fg)
                                .child("Partial"),
                        )
                    })
                    .when(
                        item.status == ConversionStatus::Waiting && !is_queue_converting,
                        |el| {
                            el.child(
                                Button::new(SharedString::from(format!("encode-compact-{id}")))
                                    .ghost()
                                    .xsmall()
                                    .label("Encode")
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_encode_item(id, window, cx);
                                    }),
                            )
                        },
                    )
                    .when(!is_downloading, |el| {
                        el.child(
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
                    })
                    .when_some(shareable_path, |el, share_path| {
                        let kind_txt = match shareable_kind {
                            Some(QueueQuickFileKind::Encoded) => "encoded",
                            Some(QueueQuickFileKind::PartialDownload) => "partial downloaded",
                            _ => "downloaded",
                        };
                        el.child(render_draggable_file_chip_with_warning(
                            SharedString::from(format!("drag-out-{id}")),
                            share_path,
                            chip_share_name.clone(),
                            chip_thumb.clone(),
                            shareable_is_partial,
                        ))
                        .child(
                            Button::new(SharedString::from(format!("reveal-{id}")))
                                .outline()
                                .xsmall()
                                .label(if shareable_is_partial {
                                    "Show Partial"
                                } else {
                                    "Show"
                                })
                                .tooltip(format!("Show {kind_txt} file in Finder"))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_reveal(id, window, cx);
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("copy-path-{id}")))
                                .ghost()
                                .xsmall()
                                .label("Copy")
                                .tooltip(format!("Copy {kind_txt} file path"))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_copy_path(id, window, cx);
                                }),
                        )
                    })
                    .when(
                        matches!(
                            item.status,
                            ConversionStatus::Converting | ConversionStatus::Downloading
                        ),
                        |el| {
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
                        },
                    )
                    .when(item.status.is_terminal(), |el| {
                        el.child(
                            Button::new(SharedString::from(format!("reset-{id}")))
                                .ghost()
                                .xsmall()
                                .label("Reset")
                                .on_click(move |ev: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    on_reset(id, ev.modifiers().alt, window, cx);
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

    let chip_pill = |tint: design::TintStyle, label: String| {
        div()
            .px_2()
            .py(px(2.0))
            .rounded(design::radius::PILL)
            .bg(tint.bg)
            .border(design::HAIRLINE)
            .border_color(tint.border)
            .text_xs()
            .text_color(tint.fg)
            .child(label)
    };

    let dl_is_live = item.download.as_ref().is_some_and(|d| d.is_live);
    let dl_is_waiting = item.download.as_ref().is_some_and(|d| d.waiting_for_stream);
    let status_pill_text = match item.status {
        _ if upload_pill.is_some() => upload_pill.map(|(_, label, _, _)| label.to_string()).unwrap_or_default(),
        ConversionStatus::Downloading => {
            if is_scheduled_download {
                "SCHEDULED".to_string()
            } else if dl_is_queued {
                "QUEUED".to_string()
            } else if dl_is_live {
                "LIVE".to_string()
            } else if dl_is_waiting {
                "UPCOMING".to_string()
            } else {
                "DOWNLOADING".to_string()
            }
        }
        ConversionStatus::Waiting => "WAITING".to_string(),
        ConversionStatus::Converting => {
            if let (Some(cur), Some(total)) =
                (item.recursive_current_generation, item.recursive_generations)
            {
                format!("GEN {cur}/{total} · {:.0}%", progress_pct)
            } else {
                format!("CONVERTING {:.0}%", progress_pct)
            }
        }
        ConversionStatus::Done => "DONE".to_string(),
        ConversionStatus::Failed => "FAILED".to_string(),
        ConversionStatus::Cancelled => "CANCELLED".to_string(),
    };
    let status_pill_icon = match item.status {
        _ if upload_pill.is_some() => upload_pill.map(|(_, _, _, icon)| icon).unwrap_or(AmcIcon::Clock),
        ConversionStatus::Downloading => {
            if is_scheduled_download || dl_is_waiting || dl_is_queued {
                AmcIcon::Clock
            } else if dl_is_live {
                AmcIcon::RecordCircle
            } else {
                AmcIcon::DownloadCircle
            }
        }
        ConversionStatus::Done => AmcIcon::Check,
        ConversionStatus::Failed => AmcIcon::AlertTriangle,
        _ => AmcIcon::Clock,
    };

    let v_sep = || {
        div()
            .w(design::HAIRLINE)
            .h(px(16.0))
            .mx(px(4.0))
            .bg(design::ring::DEFAULT)
    };

    let on_preview_thumb = on_preview.clone();
    let show_progress_row = item.status == ConversionStatus::Converting;
    let can_encode_now = item.status == ConversionStatus::Waiting && !is_queue_converting;
    let can_override_preset = item.status != ConversionStatus::Converting && !is_queue_converting;
    // Swift `recursiveEncodingButton`: shown once recursive encoding is on.
    let recursive_gens = item.recursive_generations;
    let can_edit_recursive = item.status != ConversionStatus::Converting
        && effective_preset.supports_recursive_encoding()
        && merge_indicator != Some(true);
    let has_preset_override = item.preset_override.is_some();
    let is_package_preset = matches!(effective_preset, ExportPreset::Dcp | ExportPreset::Imf);

    div()
        .id(SharedString::from(format!("queue-card-{id}")))
        .w_full()
        .p(if is_selected { px(10.5) } else { px(12.0) })
        .rounded(design::radius::XL)
        .bg(card_bg)
        .border(card_border_width)
        .border_color(card_border)
        .shadow(card_shadow)
        .when(!is_highlighted, |el| {
            el.hover(|s| {
                s.bg(design::surface::CARD_HOVER)
                    .border_color(design::ring::STRONG)
            })
        })
        .cursor_pointer()
        .on_click(move |ev: &ClickEvent, window, cx| {
            on_select(id, ev.modifiers(), window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            on_context_menu(id, ev.position, window, cx);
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
                .border_color(design::ring::DRAG_OVER)
                .bg(design::surface::CARD_DRAG_OVER)
        })
        .on_drop(move |drag: &DraggedQueueCard, window, cx| {
            if drag.id != id {
                on_reorder(drag.id, id, window, cx);
            }
        })
        .drag_over::<crate::group_card::DraggedGroupCard>(|style, _, _, _| {
            style
                .border_color(design::ring::DRAG_OVER)
                .bg(design::surface::CARD_DRAG_OVER)
        })
        .on_drop(move |drag: &crate::group_card::DraggedGroupCard, window, cx| {
            on_drop_group(drag.id, id, window, cx);
        })
        .flex()
        .items_center()
        .gap_4()
        .child({
            let active_crop = item.crop.as_ref().filter(|c| !c.is_full_frame()).cloned();
            let crop_short_label = active_crop.as_ref().map(|c| c.short_label());
            let thumb_w = 210.0_f32;
            let thumb_h = 118.0_f32;
            let crop_overlay_rect = active_crop.as_ref().map(|c| {
                let (sw, sh) = item
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.oriented_dimensions())
                    .unwrap_or((16, 9));
                let src_aspect = (sw.max(1) as f32) / (sh.max(1) as f32);
                let (pic_l, pic_t, pic_w, pic_h) = if thumb_w / thumb_h > src_aspect {
                    let pw = (thumb_h * src_aspect).min(thumb_w);
                    ((thumb_w - pw) * 0.5, 0.0, pw, thumb_h)
                } else {
                    let ph = (thumb_w / src_aspect).min(thumb_h);
                    (0.0, (thumb_h - ph) * 0.5, thumb_w, ph)
                };
                let cx = pic_l + (c.x.clamp(0.0, 0.99) as f32) * pic_w;
                let cy = pic_t + (c.y.clamp(0.0, 0.99) as f32) * pic_h;
                let cw = ((c.width.clamp(0.01, 1.0) as f32) * pic_w).max(4.0);
                let ch = ((c.height.clamp(0.01, 1.0) as f32) * pic_h).max(4.0);
                (
                    cx,
                    cy,
                    cw.min((thumb_w - cx).max(2.0)),
                    ch.min((thumb_h - cy).max(2.0)),
                )
            });

            // Thumbnail box (SwiftUI 16:9 proportion with 4 corner circular icon overlays + live crop overlay)
            div()
                .relative()
                .w(px(thumb_w))
                .h(px(thumb_h))
                .flex_shrink_0()
                .rounded(design::radius::LG)
                .overflow_hidden()
                .bg(design::surface::WELL)
                .border(design::HAIRLINE)
                .border_color(if active_crop.is_some() {
                    design::chip::AMBER.border
                } else {
                    design::ring::SUBTLE
                })
                .shadow(design::shadow::well_inset())
                .flex()
                .items_center()
                .justify_center()
                .when(has_alpha && thumbnail.is_some(), |el| {
                    el.child(
                        img(alpha_checkerboard_image())
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                })
                .when_some(thumbnail, |el, thumb| {
                    // Use Contain when cropped so the entire frame & crop rectangle stay visible
                    let fit = if active_crop.is_some() {
                        ObjectFit::Contain
                    } else {
                        ObjectFit::Cover
                    };
                    el.child(img(thumb).size_full().object_fit(fit))
                })
                .when_some(crop_overlay_rect, |el, (cx, cy, cw, ch)| {
                    let cr = (cx + cw).min(thumb_w);
                    let cb = (cy + ch).min(thumb_h);
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            // Dimmed outside regions
                            .when(cy > 0.5, |ov| {
                                ov.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .w_full()
                                        .h(px(cy))
                                        .bg(rgba(0x0000009e)),
                                )
                            })
                            .when(thumb_h - cb > 0.5, |ov| {
                                ov.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(cb))
                                        .w_full()
                                        .h(px((thumb_h - cb).max(0.0)))
                                        .bg(rgba(0x0000009e)),
                                )
                            })
                            .when(cx > 0.5, |ov| {
                                ov.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(cy))
                                        .w(px(cx))
                                        .h(px(ch))
                                        .bg(rgba(0x0000009e)),
                                )
                            })
                            .when(thumb_w - cr > 0.5, |ov| {
                                ov.child(
                                    div()
                                        .absolute()
                                        .left(px(cr))
                                        .top(px(cy))
                                        .w(px((thumb_w - cr).max(0.0)))
                                        .h(px(ch))
                                        .bg(rgba(0x0000009e)),
                                )
                            })
                            // Crisp crop frame outline
                            .child(
                                div()
                                    .absolute()
                                    .left(px(cx))
                                    .top(px(cy))
                                    .w(px(cw))
                                    .h(px(ch))
                                    .border(px(1.5))
                                    .border_color(rgb(0xfbbf24)),
                            ),
                    )
                })
                .when(!has_thumbnail && !item.metadata_loaded, |el| {
                    el.child(icon(
                        if is_downloading {
                            AmcIcon::DownloadCircle
                        } else {
                            AmcIcon::FilmStack
                        },
                        26.0,
                        if is_downloading {
                            design::c_rgb(0xc084fc)
                        } else {
                            design::c_rgb(0x52525b)
                        },
                    ))
                })
                // Top-left: Mute audio toggle circle
                // Top-left: State-aware Audio Routing badge (Swift VideoFileCellView+Thumbnail.swift)
                // Click opens Audio Routing; Shift-click toggles Mute directly.
                .child({
                    let (aud_bg, aud_border, aud_fg, aud_label, aud_tip) = if is_muted {
                        (
                            design::c_rgba(0x7f1d1dd9),
                            design::ring::DANGER,
                            rgb(0xfca5a5),
                            Some("Muted".to_string()),
                            "Audio muted — Click for Audio Routing, Shift+Click to unmute".to_string(),
                        )
                    } else if is_downmix_stereo {
                        (
                            design::c_rgba(0x14532dd9),
                            design::chip::GREEN.border,
                            rgb(0x86efac),
                            Some("→2ch".to_string()),
                            "Downmixing to stereo — Click for Audio Routing, Shift+Click to mute".to_string(),
                        )
                    } else if max_audio_channels > 2 {
                        let ch_lbl = if max_audio_channels == 6 {
                            "5.1".to_string()
                        } else if max_audio_channels == 8 {
                            "7.1".to_string()
                        } else {
                            format!("{max_audio_channels}ch")
                        };
                        (
                            design::c_rgba(0x92400ed9),
                            design::chip::AMBER.border,
                            rgb(0xfde68a),
                            Some(ch_lbl),
                            format!(
                                "Surround audio ({max_audio_channels}ch) — Click for Audio Routing, Shift+Click to mute"
                            ),
                        )
                    } else if has_custom_audio_routing {
                        (
                            design::c_rgba(0x1e3a8ad9),
                            design::chip::BLUE.border,
                            rgb(0x93c5fd),
                            Some("Mix".to_string()),
                            "Custom audio routing active — Click to edit, Shift+Click to mute".to_string(),
                        )
                    } else {
                        (
                            design::surface::MEDIA_OVERLAY,
                            design::ring::DEFAULT,
                            rgb(0xd4d4d8),
                            None,
                            "Audio Routing (Shift+Click to mute)".to_string(),
                        )
                    };
                    div()
                        .id(SharedString::from(format!("q-mute-{id}")))
                        .absolute()
                        .top(px(6.0))
                        .left(px(6.0))
                        .h(px(24.0))
                        .when(aud_label.is_some(), |el| el.px(px(6.0)))
                        .when(aud_label.is_none(), |el| el.w(px(26.0)))
                        .rounded(design::radius::PILL)
                        .bg(aud_bg)
                        .border(design::HAIRLINE)
                        .border_color(aud_border)
                        .hover(|s| s.border_color(design::ring::SELECTED))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |ev: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            if ev.modifiers().shift {
                                on_toggle_mute(id, window, cx);
                            } else {
                                on_audio_routing_thumb(id, window, cx);
                            }
                        })
                        .tooltip(design::tooltip(aud_tip))
                        .child(icon(
                            if is_muted {
                                AmcIcon::VolumeOff
                            } else {
                                AmcIcon::VolumeOn
                            },
                            12.0,
                            aud_fg,
                        ))
                        .when_some(aud_label, |el, lbl| {
                            el.child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(aud_fg)
                                    .child(lbl),
                            )
                        })
                })
                // Top-right: Timecode badge (SRC / MAN / NO TC) opening Timecode Configuration
                .when(has_video, |el| {
                    let (tc_label, tc_bg, tc_border, tc_fg, tc_tip) = match tc_mode {
                        TimecodeMode::Manual => {
                            let val = item
                                .metadata_edits
                                .as_ref()
                                .and_then(|e| e.timecode_override.as_deref())
                                .unwrap_or("MAN");
                            (
                                "MAN".to_string(),
                                design::c_rgba(0xd97706d9),
                                design::chip::AMBER.border,
                                rgb(0xfef3c7),
                                format!("Manual Timecode: {val} — Click to configure"),
                            )
                        }
                        TimecodeMode::Disable => (
                            "NO TC".to_string(),
                            design::surface::MEDIA_OVERLAY,
                            design::ring::DEFAULT,
                            rgb(0x9ca3af),
                            "Timecode disabled — Click to configure".to_string(),
                        ),
                        TimecodeMode::PreserveSource => {
                            if let Some(src) = source_tc {
                                (
                                    "SRC".to_string(),
                                    design::c_rgba(0x1d4ed8d9),
                                    design::chip::BLUE.border,
                                    rgb(0xdbeafe),
                                    format!("Source Timecode: {src} — Click to configure"),
                                )
                            } else {
                                (
                                    "TC".to_string(),
                                    design::surface::MEDIA_OVERLAY,
                                    design::ring::DEFAULT,
                                    rgb(0xd4d4d8),
                                    "Configure start timecode".to_string(),
                                )
                            }
                        }
                    };
                    el.child(
                        div()
                            .id(SharedString::from(format!("q-tc-corner-{id}")))
                            .absolute()
                            .top(px(6.0))
                            .right(px(6.0))
                            .px(px(7.0))
                            .h(px(22.0))
                            .rounded(design::radius::PILL)
                            .bg(tc_bg)
                            .border(design::HAIRLINE)
                            .border_color(tc_border)
                            .hover(|s| s.border_color(design::ring::SELECTED))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tc_fg)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                on_timecode(id, window, cx);
                            })
                            .tooltip(design::tooltip(tc_tip))
                            .child(tc_label),
                    )
                })
                // Center: Quick Play in Fullscreen Player button (hidden while downloading)
                .when(!is_downloading, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("q-play-center-{id}")))
                            .absolute()
                            .w(px(34.0))
                            .h(px(34.0))
                            .rounded(design::radius::PILL)
                            .bg(design::c_rgba(0x09090ba8))
                            .border(design::HAIRLINE)
                            .border_color(design::ring::STRONG)
                            .hover(|s| {
                                s.bg(design::c_rgba(0x2563ebe6))
                                    .border_color(rgb(0x93c5fd))
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                on_fullscreen_play(id, window, cx);
                            })
                            .tooltip(design::tooltip("Play in Fullscreen Player"))
                            .child(icon(AmcIcon::PlaySolid, 14.0, rgb(0xffffff))),
                    )
                })
                // Bottom-left: Trim / Preview & Crop badge (shows trimmed duration & crop ratio when active)
                .child({
                    let has_trim_label = trimmed_dur_label.is_some();
                    div()
                        .id(SharedString::from(format!("q-trim-corner-{id}")))
                        .absolute()
                        .bottom(px(6.0))
                        .left(px(6.0))
                        .h(px(26.0))
                        .when(has_trim_label || crop_short_label.is_some(), |el| {
                            el.px_2()
                        })
                        .when(!has_trim_label && crop_short_label.is_none(), |el| {
                            el.w(px(26.0))
                        })
                        .rounded(design::radius::PILL)
                        .bg(design::surface::MEDIA_OVERLAY)
                        .border(design::HAIRLINE)
                        .border_color(if has_trim_or_crop {
                            design::chip::AMBER.border
                        } else {
                            design::ring::DEFAULT
                        })
                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            on_preview_thumb(id, window, cx);
                        })
                        .tooltip(design::tooltip("Preview, trim & crop"))
                        .child(icon(
                            if crop_short_label.is_some() && !has_trim_label {
                                AmcIcon::Crop
                            } else {
                                AmcIcon::Scissors
                            },
                            13.0,
                            if has_trim_or_crop {
                                rgb(0xfbbf24)
                            } else {
                                rgb(0xe4e4e7)
                            },
                        ))
                        .when_some(trimmed_dur_label, |el, dur_txt| {
                            el.child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xfcd34d))
                                    .child(dur_txt),
                            )
                        })
                        .when_some(crop_short_label, |el, crop_txt| {
                            el.when(has_trim_label, |row| {
                                row.child(icon(AmcIcon::Crop, 12.0, rgb(0xfbbf24)))
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xfcd34d))
                                    .child(crop_txt),
                            )
                        })
                })
                // Bottom-right: Metadata Info circle
                .child(
                    div()
                        .id(SharedString::from(format!("q-info-corner-{id}")))
                        .absolute()
                        .bottom(px(6.0))
                        .right(px(6.0))
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded(design::radius::PILL)
                        .bg(design::surface::MEDIA_OVERLAY)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click({
                            let on_meta_btn = on_metadata.clone();
                            move |_, window, cx| {
                                cx.stop_propagation();
                                on_meta_btn(id, window, cx);
                            }
                        })
                        .tooltip(design::tooltip("Inspect & compare metadata"))
                        .child(icon(AmcIcon::Info, 13.0, rgb(0xe4e4e7))),
                )
                .when(is_multi_selected, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .left(px(36.0))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(design::radius::PILL)
                            .bg(rgb(0x2563eb))
                            .border(design::HAIRLINE)
                            .border_color(rgb(0x93c5fd))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(AmcIcon::Check, 12.0, rgb(0xffffff))),
                    )
                })
        })
        .child(
            // Right content stack (matches SwiftUI VideoFileCellView 4-row layout)
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    // Row 1: Bold Source → Output filename (double-click output name to rename inline)
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .truncate()
                                .child(source_name),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .flex_shrink_0()
                                .child("→"),
                        )
                        .child(if let Some(rename_input) = inline_rename_input {
                            div()
                                .id(SharedString::from(format!("inline-rename-{id}")))
                                .flex_1()
                                .min_w(px(140.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(Input::new(rename_input).xsmall())
                                .into_any_element()
                        } else {
                            let can_rename = item.status != ConversionStatus::Converting;
                            div()
                                .id(SharedString::from(format!("out-name-{id}")))
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w_0()
                                .cursor_text()
                                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                                    if ev.click_count >= 2 && can_rename {
                                        cx.stop_propagation();
                                        on_start_inline_rename(id, window, cx);
                                    }
                                })
                                .tooltip(design::tooltip(if will_overwrite_existing {
                                    "Existing file will be overwritten — Double-click to rename output"
                                } else {
                                    "Double-click to rename output file"
                                }))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if will_overwrite_existing {
                                            Hsla::from(rgb(0xfbbf24))
                                        } else {
                                            theme.foreground
                                        })
                                        .truncate()
                                        .child(out_name),
                                )
                                .when(will_overwrite_existing, |el| {
                                    el.child(
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::chip::AMBER.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::chip::AMBER.border)
                                            .text_xs()
                                            .text_color(design::chip::AMBER.fg)
                                            .flex_shrink_0()
                                            .child("Overwrite"),
                                    )
                                })
                                .into_any_element()
                        })
                        .when_some(merge_indicator, |el, on| {
                            el.child(render_merge_indicator(id, on, "full"))
                        }),
                )
                .child(
                    // Row 2: Outlined Status Pill + Active Override Chips
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .child(
                            div()
                                .id(SharedString::from(format!("q-status-pill-{id}")))
                                .px_2()
                                .py(px(2.0))
                                .rounded(design::radius::PILL)
                                .bg(badge_bg)
                                .border(design::HAIRLINE)
                                .border_color(badge_border)
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .when_some(
                                    is_downloading
                                        .then(|| {
                                            item.download
                                                .as_ref()
                                                .and_then(|d| d.engine_description(true))
                                        })
                                        .flatten(),
                                    |el, tip| el.tooltip(design::tooltip(tip)),
                                )
                                .child(icon(status_pill_icon, 11.0, badge_fg))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(badge_fg)
                                        .child(status_pill_text),
                                ),
                        )
                        .when(has_any_error, |el| {
                            let on_err_btn = on_error_details.clone();
                            el.child(
                                div()
                                    .id(SharedString::from(format!("q-err-warn-{id}")))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::chip::AMBER.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(design::chip::AMBER.border)
                                    .hover(|s| {
                                        s.bg(design::c_rgba(0xf59e0b38))
                                            .border_color(rgb(0xfbbf24))
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_err_btn(id, window, cx);
                                    })
                                    .tooltip(design::tooltip("Click to expand error details"))
                                    .child(icon(AmcIcon::AlertTriangle, 12.0, rgb(0xfbbf24)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xfde68a))
                                            .child("Error"),
                                    ),
                            )
                        })
                        .when_some(download_detail_text, |el, dl_txt| {
                            el.child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xd8b4fe))
                                    .child(dl_txt),
                            )
                        })
                        .when(
                            is_downloaded_source && item.status != ConversionStatus::Done,
                            |el| {
                                let engine_tip = item
                                    .download
                                    .as_ref()
                                    .and_then(|d| d.engine_description(false));
                                el.child(
                                    chip_pill(design::chip::PURPLE, "Downloaded".to_string())
                                        .id(SharedString::from(format!("q-downloaded-{id}")))
                                        .when_some(engine_tip, |el, tip| {
                                            el.tooltip(design::tooltip(tip))
                                        }),
                                )
                            },
                        )
                        .when(is_partial_download, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("q-partial-dl-{id}")))
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::chip::AMBER.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(design::chip::AMBER.border)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .tooltip(design::tooltip(
                                        "Download did not finish cleanly, but a partial file was saved on disk.",
                                    ))
                                    .child(icon(AmcIcon::AlertTriangle, 11.0, rgb(0xfcd34d)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(design::chip::AMBER.fg)
                                            .child("Partial file"),
                                    ),
                            )
                        })
                        .when(is_interlaced, |el| {
                            el.child(chip_pill(design::chip::AMBER, "Interlaced".to_string()))
                        })
                        .when(videoloop_long_warning, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("q-vloop-warn-{id}")))
                                    .tooltip(design::tooltip(
                                        "VideoLoop clip exceeds 15s and may not autoplay in messaging apps",
                                    ))
                                    .child(chip_pill(design::chip::AMBER, "⚠ >15s".to_string())),
                            )
                        })
                        .when_some(exported_size_label, |el, label| {
                            el.child(chip_pill(design::chip::GREEN, label))
                        })
                        .when_some(preset_override_badge, |el, label| {
                            el.child(chip_pill(design::chip::CYAN, label))
                        })
                        .when_some(
                            item.recursive_generations.filter(|&n| n >= 2),
                            |el, gens| {
                                let txt = match item.recursive_current_generation {
                                    Some(cur) if item.status == ConversionStatus::Converting => {
                                        format!("×{gens} (Gen {cur}/{gens})")
                                    }
                                    _ => format!("×{gens} Gen"),
                                };
                                el.child(chip_pill(design::chip::AMBER, txt))
                            },
                        )
                        .when_some(trim_badge, |el, label| {
                            el.child(chip_pill(design::chip::AMBER, label))
                        })
                        .when_some(crop_badge, |el, label| {
                            el.child(chip_pill(design::chip::PURPLE, label))
                        })
                        .when_some(adj_badge, |el, label| {
                            el.child(chip_pill(design::chip::EMERALD, label))
                        })
                        .when_some(comment_badge, |el, label| {
                            el.child(chip_pill(design::chip::NEUTRAL, label))
                        })
                        .when_some(date_tag_badge, |el, label| {
                            el.child(chip_pill(design::chip::SKY, label))
                        })
                        .when_some(audio_badge, |el, label| {
                            el.child(chip_pill(design::chip::EMERALD, label))
                        })
                        .when_some(loudness_badge, |el, label| {
                            el.child(chip_pill(design::chip::PINK, label))
                        })
                        .when_some(sub_badge, |el, label| {
                            el.child(chip_pill(design::chip::BLUE, label))
                        })
                        .when_some(meta_badge.clone(), |el, label| {
                            el.child(chip_pill(design::chip::TEAL, label))
                        })
                        .when_some(package_meta_badge.clone(), |el, label| {
                            el.child(chip_pill(design::chip::INDIGO, label))
                        })
                        .when_some(seq_badge, |el, label| {
                            el.child(chip_pill(design::chip::INDIGO, label))
                        })
                        .when_some(analytics_followup_badge, |el, (tint, label)| {
                            let is_running_analytics =
                                matches!(item.analytics_status, FollowUpStatus::Running(_));
                            if is_running_analytics {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .px_1p5()
                                        .py(px(1.5))
                                        .rounded(design::radius::XS)
                                        .bg(tint.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(tint.border)
                                        .child(div().text_xs().text_color(tint.fg).child(label))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "cancel-analytics-{id}"
                                                )))
                                                .px_1()
                                                .rounded(design::radius::XS)
                                                .cursor_pointer()
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(0xfca5a5))
                                                .hover(|s| s.bg(design::banner::DANGER.bg))
                                                .tooltip(design::tooltip("Cancel analytics"))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_cancel_analytics(id, window, cx);
                                                })
                                                .child("×"),
                                        ),
                                )
                            } else {
                                el.child(chip_pill(tint, label))
                            }
                        })
                        .when_some(subtitle_followup_badge, |el, (tint, label)| {
                            let is_running_sub = matches!(
                                item.subtitle_status,
                                FollowUpStatus::Running(_) | FollowUpStatus::Pending
                            );
                            if is_running_sub {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .px_1p5()
                                        .py(px(1.5))
                                        .rounded(design::radius::XS)
                                        .bg(tint.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(tint.border)
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(tint.fg)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("cancel-sub-{id}")))
                                                .px_1()
                                                .rounded(design::radius::XS)
                                                .cursor_pointer()
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(0xfca5a5))
                                                .hover(|s| s.bg(design::banner::DANGER.bg))
                                                .tooltip(design::tooltip("Cancel subtitle generation"))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_cancel_subtitle(id, window, cx);
                                                })
                                                .child("×"),
                                        ),
                                )
                            } else {
                                el.child(chip_pill(tint, label))
                            }
                        })
                        .when_some(upload_followup_badge, |el, (tint, label)| {
                            el.child(chip_pill(tint, label))
                        }),
                )
                .child(
                    // Row 3: Compact media info line (+ progress bar when actively encoding or errored)
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child({
                            let on_meta_info = on_metadata.clone();
                            div()
                                .id(SharedString::from(format!("q-info-line-{id}")))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .hover(|s| s.text_color(rgb(0x93c5fd)).underline())
                                .cursor_pointer()
                                .truncate()
                                .tooltip(design::tooltip("Click to open full Metadata Inspector"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_meta_info(id, window, cx);
                                })
                                .child(info_line)
                        })
                        .when(show_progress_row, |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .when(item.status == ConversionStatus::Converting, |row| {
                                        row.child(
                                            div().flex_1().child(
                                                Progress::new(SharedString::from(format!(
                                                    "prog-{id}"
                                                )))
                                                .value(progress_pct),
                                            ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(if item.status == ConversionStatus::Failed {
                                                Hsla::from(rgb(0xfca5a5))
                                            } else {
                                                theme.muted_foreground
                                            })
                                            .truncate()
                                            .child(progress_caption),
                                    )
                                    .when(item.status == ConversionStatus::Failed, |row| {
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "err-details-{id}"
                                            )))
                                            .outline()
                                            .xsmall()
                                            .label("Details…")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_error_details(id, window, cx);
                                            }),
                                        )
                                    }),
                            )
                        }),
                )
                .child(
                    // Row 4: SwiftUI Icon Action Bar
                    div()
                        .w_full()
                        .pt(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(4.0))
                                // Green Encode Play button (SwiftUI VideoFileCellView: encodes this item now, or Stop while converting)
                                .child(if item.status == ConversionStatus::Converting {
                                    div()
                                        .id(SharedString::from(format!("cancel-item-{id}")))
                                        .px_2()
                                        .py(px(4.0))
                                        .rounded(design::radius::SM)
                                        .bg(design::chip::RED.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::chip::RED.border)
                                        .hover(|s| s.bg(design::c_rgba(0xef444438)))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            on_cancel_item(id, window, cx);
                                        })
                                        .child(icon(AmcIcon::StopCircle, 14.0, rgb(0xf87171)))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0xfca5a5))
                                                .child("Stop"),
                                        )
                                        .into_any_element()
                                } else {
                                    let encode_tip = if can_encode_now {
                                        "Encode this file now"
                                    } else if is_queue_converting {
                                        "Wait for current conversion to finish"
                                    } else {
                                        "Reset item to encode again"
                                    };
                                    div()
                                        .id(SharedString::from(format!("encode-item-{id}")))
                                        .w(px(28.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .when(can_encode_now, |el| {
                                            el.hover(|s| s.bg(design::surface::CAPSULE))
                                                .cursor_pointer()
                                        })
                                        .when(!can_encode_now, |el| el.opacity(0.4))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            if can_encode_now {
                                                on_encode_item(id, window, cx);
                                            }
                                        })
                                        .tooltip(design::tooltip(encode_tip))
                                        .child(icon(AmcIcon::PlaySolid, 15.0, rgb(0x4ade80)))
                                        .into_any_element()
                                })
                                .when_some(recursive_gens, |el, gens| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!("recursive-enc-{id}")))
                                            .w(px(28.0))
                                            .h(px(26.0))
                                            .rounded(design::radius::SM)
                                            .when(can_edit_recursive, |el| {
                                                el.hover(|s| s.bg(design::surface::CAPSULE))
                                                    .cursor_pointer()
                                            })
                                            .when(!can_edit_recursive, |el| el.opacity(0.4))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                if can_edit_recursive {
                                                    on_recursive_encoding(id, window, cx);
                                                }
                                            })
                                            .tooltip(design::tooltip(format!(
                                                "Recursive encoding: {gens} generations. Click to configure."
                                            )))
                                            .child(icon(AmcIcon::Repeat, 14.0, rgb(0xc084fc))),
                                    )
                                })
                                // Per-item Preset Override button (SwiftUI VideoFileCellView+Preset.swift)
                                .child({
                                    let preset_tip = if has_preset_override {
                                        format!(
                                            "Preset for this item: {effective_preset_name}. Click to change."
                                        )
                                    } else {
                                        format!(
                                            "Uses queue preset ({effective_preset_name}). Click to choose a preset for this item only."
                                        )
                                    };
                                    div()
                                        .id(SharedString::from(format!("preset-override-{id}")))
                                        .px(px(6.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .bg(if has_preset_override {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .border(design::HAIRLINE)
                                        .border_color(if has_preset_override {
                                            design::chip::BLUE.border
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .when(can_override_preset, |el| {
                                            el.hover(|s| s.bg(design::surface::CAPSULE))
                                                .cursor_pointer()
                                        })
                                        .when(!can_override_preset, |el| el.opacity(0.45))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            if can_override_preset {
                                                on_preset_override(id, window, cx);
                                            }
                                        })
                                        .tooltip(design::tooltip(preset_tip))
                                        .child(icon(
                                            AmcIcon::Sparkles,
                                            13.0,
                                            if has_preset_override {
                                                rgb(0x60a5fa)
                                            } else {
                                                rgb(0xa1a1aa)
                                            },
                                        ))
                                        .when(has_preset_override, |el| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(0x93c5fd))
                                                    .max_w(px(96.0))
                                                    .truncate()
                                                    .child(effective_preset_name.clone()),
                                            )
                                        })
                                })
                                // Per-item DCP / IMF Package Metadata button (SwiftUI DCPMetadataView / IMFMetadataView)
                                .when(is_package_preset, |el| {
                                    let is_dcp = effective_preset == ExportPreset::Dcp;
                                    let has_custom = package_meta_badge.is_some();
                                    let lbl = if is_dcp { "DCP Meta" } else { "IMF Meta" };
                                    let tip = if is_dcp {
                                        "Edit DCP Composition Playlist metadata (title, kind, rating, language)"
                                    } else {
                                        "Edit IMF Composition Playlist metadata (title, kind, language)"
                                    };
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!("pkg-meta-{id}")))
                                            .px(px(7.0))
                                            .h(px(26.0))
                                            .rounded(design::radius::SM)
                                            .bg(if has_custom {
                                                design::chip::INDIGO.bg
                                            } else {
                                                design::surface::SUBSURFACE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if has_custom {
                                                design::chip::INDIGO.border
                                            } else {
                                                design::ring::DEFAULT
                                            })
                                            .hover(|s| s.bg(design::surface::CAPSULE))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_package_metadata(id, window, cx);
                                            })
                                            .tooltip(design::tooltip(tip))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if has_custom {
                                                        rgb(0xc7d2fe)
                                                    } else {
                                                        rgb(0xd4d4d8)
                                                    })
                                                    .child(lbl),
                                            ),
                                    )
                                })
                                // Audio Track Routing sliders
                                .child(
                                    div()
                                        .id(SharedString::from(format!("audio-route-{id}")))
                                        .w(px(28.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .hover(|s| s.bg(design::surface::CAPSULE))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            on_audio_routing(id, window, cx);
                                        })
                                        .tooltip(design::tooltip("Audio track routing"))
                                        .child(icon(
                                            AmcIcon::Sliders,
                                            15.0,
                                            if has_audio_override {
                                                rgb(0x60a5fa)
                                            } else {
                                                rgb(0xa1a1aa)
                                            },
                                        )),
                                )
                                .child(v_sep())
                                // Subtitles / Transcribe
                                .child(
                                    div()
                                        .id(SharedString::from(format!("transcribe-btn-{id}")))
                                        .w(px(28.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .hover(|s| s.bg(design::surface::CAPSULE))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |ev, window, cx| {
                                            cx.stop_propagation();
                                            on_transcribe(id, ev.modifiers(), window, cx);
                                        })
                                        .tooltip(design::tooltip(
                                            "Subtitle track routing (Shift+Click: Transcript Editor • Alt+Click: run SRT now • Shift+Cmd/Ctrl+Click: Settings)",
                                        ))
                                        .child(icon(
                                            AmcIcon::Subtitles,
                                            15.0,
                                            if has_sub_badge || item.auto_transcribe || routed_gen_sub_count > 0 {
                                                rgb(0xc084fc)
                                            } else {
                                                rgb(0xa1a1aa)
                                            },
                                        )),
                                )
                                // Dedicated Bitmap Subtitle OCR button (auto-shown when source has PGS/VOBSUB)
                                .when(has_bitmap_subtitles, |el| {
                                    let ocr_on = item.auto_transcribe
                                        && item.subtitle_method
                                            == SubtitleConversionMethod::BitmapOcr;
                                    el.child(
                                        Button::new(SharedString::from(format!("q-ocr-btn-{id}")))
                                            .xsmall()
                                            .when(ocr_on, |b| b.primary())
                                            .when(!ocr_on, |b| b.outline())
                                            .label(if ocr_on { "✓ OCR" } else { "OCR" })
                                            .tooltip("Bitmap OCR (Alt+Click: run SRT now • Shift+Cmd/Ctrl+Click: Settings)")
                                            .on_click(move |ev, window, cx| {
                                                cx.stop_propagation();
                                                on_open_ocr_picker(id, ev.modifiers(), window, cx);
                                            }),
                                    )
                                })
                                // Per-item Audio-Only Waveform Video toggle & custom Background Image picker
                                .when(!has_video, |el| {
                                    let wf_on = item.waveform_video_enabled;
                                    let has_bg = item.waveform_background_image.is_some();
                                    el.child(
                                        Button::new(SharedString::from(format!("q-wf-toggle-{id}")))
                                            .xsmall()
                                            .when(wf_on, |b| b.primary())
                                            .when(!wf_on, |b| b.outline())
                                            .label(if wf_on { "✓ Wave" } else { "Wave" })
                                            .tooltip("Render waveform video for this audio-only file")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_waveform_video(id, window, cx);
                                            }),
                                    )
                                    .when(wf_on, |row| {
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "q-wf-bg-{id}"
                                            )))
                                            .xsmall()
                                            .when(has_bg, |b| b.primary())
                                            .when(!has_bg, |b| b.ghost())
                                            .label(if has_bg { "BG ✓" } else { "BG…" })
                                            .tooltip("Choose background image for waveform video")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_pick_waveform_bg(id, window, cx);
                                            }),
                                        )
                                    })
                                })
                                // Tabbed Metadata Editor Popover trigger (gated by preset container comment support)
                                .when(preset_supports_comments, |el| {
                                    el.child(
                                        Button::new(SharedString::from(format!("q-meta-pop-{id}")))
                                            .xsmall()
                                            .when(meta_badge.is_some(), |b| b.primary())
                                            .when(meta_badge.is_none(), |b| b.ghost())
                                            .label("Tags")
                                            .tooltip("Open tabbed metadata editor (Comment, Description, Title, Artist)")
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_open_metadata_popover(id, window, cx);
                                            }),
                                    )
                                })
                                // Analytics
                                .child(
                                    div()
                                        .id(SharedString::from(format!("analytics-btn-{id}")))
                                        .w(px(28.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .hover(|s| s.bg(design::surface::CAPSULE))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |ev, window, cx| {
                                            cx.stop_propagation();
                                            on_analytics(id, ev.modifiers(), window, cx);
                                        })
                                        .tooltip(design::tooltip(
                                            "Audio & video quality analytics (Shift+Cmd/Ctrl+Click: Settings)",
                                        ))
                                        .child(icon(
                                            AmcIcon::BarChart,
                                            15.0,
                                            if item.auto_analytics {
                                                rgb(0x38bdf8)
                                            } else {
                                                rgb(0xa1a1aa)
                                            },
                                        )),
                                )
                                // Cloud Upload
                                .child(
                                    div()
                                        .id(SharedString::from(format!("upload-btn-{id}")))
                                        .w(px(28.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .hover(|s| s.bg(design::surface::CAPSULE))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |ev, window, cx| {
                                            cx.stop_propagation();
                                            on_upload(id, ev.modifiers(), window, cx);
                                        })
                                        .when(item.upload_status.is_active(), |el| {
                                            el.border_1().border_color(rgb(0x3b82f6))
                                        })
                                        .tooltip(design::tooltip(if item.upload_source_file {
                                            "Source file will upload (Alt+Click: disable • Shift+Cmd/Ctrl+Click: Settings)"
                                        } else if item.auto_upload {
                                            "Upload after encoding (Alt+Click: upload source file • Shift+Cmd/Ctrl+Click: Settings)"
                                        } else {
                                            "Enable upload after encoding (Alt+Click: upload source file • Shift+Cmd/Ctrl+Click: Settings)"
                                        }))
                                        .child(icon(
                                            AmcIcon::CloudUpload,
                                            15.0,
                                            if item.upload_source_file {
                                                rgb(0xfb923c)
                                            } else if item.auto_upload {
                                                rgb(0x22d3ee)
                                            } else {
                                                rgb(0xa1a1aa)
                                            },
                                        )),
                                )
                                .child(v_sep())
                                // Date Tag toggle (hidden on presets without container comment support)
                                .when(show_date_tag_button && preset_supports_comments, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!("date-tag-{id}")))
                                            .w(px(28.0))
                                            .h(px(26.0))
                                            .rounded(design::radius::SM)
                                            .bg(if item.include_date_tag {
                                                design::chip::SKY.bg
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .hover(|s| s.bg(design::surface::CAPSULE))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_toggle_date_tag(id, window, cx);
                                            })
                                            .tooltip(design::tooltip(date_tag_tooltip(
                                                item.include_date_tag,
                                                date_tag_shortcut,
                                            )))
                                            .child(icon(
                                                AmcIcon::CalendarTag,
                                                15.0,
                                                if item.include_date_tag {
                                                    rgb(0x7dd3fc)
                                                } else {
                                                    rgb(0xa1a1aa)
                                                },
                                            )),
                                    )
                                })
                                // Comment / Clip Inspector Sheet
                                .child(
                                    div()
                                        .id(SharedString::from(format!("clip-inspector-{id}")))
                                        .w(px(28.0))
                                        .h(px(26.0))
                                        .rounded(design::radius::SM)
                                        .bg(if has_comment_or_overrides {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(design::surface::CAPSULE))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            on_inspector(id, window, cx);
                                        })
                                        .tooltip(design::tooltip("Clip inspector & overrides"))
                                        .child(icon(
                                            AmcIcon::Comment,
                                            15.0,
                                            if has_comment_or_overrides {
                                                rgb(0x93c5fd)
                                            } else {
                                                rgb(0xa1a1aa)
                                            },
                                        )),
                                )
                                // Downloaded, Partial, & Encoded file shortcuts (Show, Copy Path, Drag File, Re-encode)
                                .when_some(shareable_path, |el, share_path| {
                                    let kind_txt = match shareable_kind {
                                        Some(QueueQuickFileKind::Encoded) => "encoded",
                                        Some(QueueQuickFileKind::PartialDownload) => {
                                            "partial downloaded"
                                        }
                                        _ => "downloaded",
                                    };
                                    let btn_bg = if shareable_is_partial {
                                        design::chip::AMBER.bg
                                    } else {
                                        design::surface::SUBSURFACE
                                    };
                                    let btn_border = if shareable_is_partial {
                                        design::chip::AMBER.border
                                    } else {
                                        design::ring::DEFAULT
                                    };
                                    let btn_icon_color = if shareable_is_partial {
                                        rgb(0xfcd34d)
                                    } else {
                                        rgb(0xd4d4d8)
                                    };
                                    let btn_text_color = if shareable_is_partial {
                                        rgb(0xfde68a)
                                    } else {
                                        rgb(0xe4e4e7)
                                    };
                                    el.child(v_sep())
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("reveal-{id}")))
                                                .px_2()
                                                .h(px(24.0))
                                                .rounded(design::radius::SM)
                                                .bg(btn_bg)
                                                .border(design::HAIRLINE)
                                                .border_color(btn_border)
                                                .hover(|s| {
                                                    s.bg(design::surface::CAPSULE_HOVER)
                                                        .border_color(design::ring::STRONG)
                                                })
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_reveal(id, window, cx);
                                                })
                                                .tooltip(design::tooltip(format!(
                                                    "Show {kind_txt} file in Finder"
                                                )))
                                                .child(icon(AmcIcon::Folder, 12.0, btn_icon_color))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(btn_text_color)
                                                        .child(if shareable_is_partial {
                                                            "Show Partial"
                                                        } else {
                                                            "Show"
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("copy-path-{id}")))
                                                .px_2()
                                                .h(px(24.0))
                                                .rounded(design::radius::SM)
                                                .bg(btn_bg)
                                                .border(design::HAIRLINE)
                                                .border_color(btn_border)
                                                .hover(|s| {
                                                    s.bg(design::surface::CAPSULE_HOVER)
                                                        .border_color(design::ring::STRONG)
                                                })
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_copy_path(id, window, cx);
                                                })
                                                .tooltip(design::tooltip(format!(
                                                    "Copy {kind_txt} file path to clipboard"
                                                )))
                                                .child(icon(AmcIcon::Copy, 12.0, btn_icon_color))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(btn_text_color)
                                                        .child("Copy Path"),
                                                ),
                                        )
                                        .child(render_draggable_file_chip_with_warning(
                                            SharedString::from(format!("drag-out-{id}")),
                                            share_path,
                                            chip_share_name.clone(),
                                            chip_thumb.clone(),
                                            shareable_is_partial,
                                        ))
                                        .when(shareable_is_encoded, |row| {
                                            row.child(
                                                Button::new(SharedString::from(format!(
                                                    "reencode-{id}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Re-encode")
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_reencode_output(id, window, cx);
                                                }),
                                            )
                                        })
                                }),
                        )
                        // Far-right vertical divider + optional Stop (while downloading) / Reset + red circular Remove button
                        .when(item.status != ConversionStatus::Converting, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(v_sep())
                                    // Encode automatically once downloaded (Swift
                                    // `autoEncodeButton`, shown while downloading or scheduled).
                                    .when(is_downloading, |row| {
                                        let on = item.download.as_ref().is_some_and(|d| d.auto_encode);
                                        let act = on_download_action.clone();
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "dl-auto-encode-{id}"
                                                )))
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded(design::radius::PILL)
                                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    act(id, QueueDownloadAction::ToggleAutoEncode, window, cx);
                                                })
                                                .tooltip(design::tooltip(if on {
                                                    "Auto-encode enabled"
                                                } else {
                                                    "Enable auto-encode after download"
                                                }))
                                                .child(icon(
                                                    if on { AmcIcon::PlaySolid } else { AmcIcon::PlayCircle },
                                                    14.0,
                                                    if on { rgb(0x22c55e) } else { rgb(0x94a3b8) },
                                                )),
                                        )
                                    })
                                    // Stop keeps the file (a second press forces it); nothing
                                    // is recorded while waiting for a stream, so Cancel covers it.
                                    .when(is_downloading && !is_scheduled_download && !dl_is_waiting && !dl_is_queued, |row| {
                                        let stopping = item.download.as_ref().is_some_and(|d| d.is_stopping);
                                        let act = on_download_action.clone();
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "stop-download-{id}"
                                                )))
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::c_rgba(0xf59e0b22))
                                                .border(design::HAIRLINE)
                                                .border_color(design::c_rgba(0xf59e0b55))
                                                .hover(|s| s.bg(design::c_rgba(0xf59e0b44)))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    act(id, QueueDownloadAction::Stop, window, cx);
                                                })
                                                .tooltip(design::tooltip(if stopping {
                                                    "Stop immediately without finishing the file"
                                                } else if dl_is_live {
                                                    "Stop recording and keep the file"
                                                } else {
                                                    "Stop download and keep partial file"
                                                }))
                                                .child(icon(
                                                    AmcIcon::StopCircle,
                                                    15.0,
                                                    rgb(0xf59e0b),
                                                )),
                                        )
                                    })
                                    .when(is_downloading, |row| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "cancel-download-{id}"
                                                )))
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded(design::radius::PILL)
                                                .hover(|s| s.bg(design::chip::RED.bg))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    on_cancel_download(id, window, cx);
                                                })
                                                .tooltip(design::tooltip(if is_scheduled_download {
                                                    "Cancel scheduled download"
                                                } else if dl_is_queued {
                                                    "Skip this playlist entry (right-click the row to cancel the rest of the playlist)"
                                                } else if dl_in_playlist {
                                                    "Cancel and discard download (right-click the row to cancel the rest of the playlist)"
                                                } else {
                                                    "Cancel and discard download"
                                                }))
                                                .child(icon(AmcIcon::Close, 14.0, rgb(0xf87171))),
                                        )
                                    })
                                    // Failed or cancelled download: Retry, or Redownload over the
                                    // file that already exists (Swift retry/redownload buttons).
                                    .when(is_failed_download, |row| {
                                        let redownload = item
                                            .download
                                            .as_ref()
                                            .is_some_and(|d| d.file_already_exists_path.is_some());
                                        let act = on_download_action.clone();
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "retry-download-{id}"
                                                )))
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded(design::radius::PILL)
                                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    act(
                                                        id,
                                                        if redownload {
                                                            QueueDownloadAction::Redownload
                                                        } else {
                                                            QueueDownloadAction::Retry
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                })
                                                .tooltip(design::tooltip(if redownload {
                                                    "Redownload (overwrite existing file)"
                                                } else {
                                                    "Retry download"
                                                }))
                                                .child(icon(
                                                    AmcIcon::DownloadCircle,
                                                    15.0,
                                                    rgb(0xc084fc),
                                                )),
                                        )
                                    })
                                    .when(item.status.is_terminal() && !is_failed_download, |row| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!("q-reset-bar-{id}")))
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded(design::radius::PILL)
                                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |ev: &ClickEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    on_reset(id, ev.modifiers().alt, window, cx);
                                                })
                                                .tooltip(design::tooltip("Reset conversion status (Alt+Click to toggle clearing edits)"))
                                                .child(icon(
                                                    AmcIcon::ResetCircle,
                                                    15.0,
                                                    rgb(0x60a5fa),
                                                )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("remove-{id}")))
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .rounded(design::radius::PILL)
                                            .hover(|s| s.bg(design::chip::RED.bg))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                on_remove(id, window, cx);
                                            })
                                            .tooltip(design::tooltip("Remove from queue"))
                                            .child(icon(AmcIcon::RemoveCircle, 16.0, rgb(0xef4444))),
                                    ),
                            )
                        }),
                )
                .when(is_downloading, |el| {
                    let frac = (item.progress as f32).clamp(0.0, 1.0);
                    el.child(
                        div()
                            .w_full()
                            .pt(px(2.0))
                            .child(
                                div()
                                    .w_full()
                                    .h(px(4.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::c_rgba(0xa855f724))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(frac.max(if is_scheduled_download { 0.0 } else { 0.015 })))
                                            .rounded(design::radius::PILL)
                                            .bg(rgb(0xa855f7)),
                                    ),
                            ),
                    )
                })
                .when(show_comment_field && preset_supports_comments && !is_downloading, |el| {
                    el.child({
                        // Row 5: SwiftUI-style inline metadata comment field (Tab cycles between clips)
                        let existing_comment = item
                            .comment
                            .as_deref()
                            .or_else(|| {
                                item.metadata_edits
                                    .as_ref()
                                    .and_then(|m| m.comment.as_deref())
                            })
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        if let Some(comment_input) = inline_comment_input {
                            div()
                                .id(SharedString::from(format!("inline-comment-edit-{id}")))
                                .w_full()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(Input::new(comment_input).xsmall())
                                .into_any_element()
                        } else {
                            div()
                                .id(SharedString::from(format!("inline-comment-btn-{id}")))
                                .w_full()
                                .px_2()
                                .py(px(3.0))
                                .rounded(design::radius::SM)
                                .bg(design::surface::SUBSURFACE)
                                .border(design::HAIRLINE)
                                .border_color(if existing_comment.is_some() {
                                    design::ring::DEFAULT
                                } else {
                                    design::ring::SUBTLE
                                })
                                .hover(|s| {
                                    s.bg(design::surface::CAPSULE)
                                        .border_color(design::ring::STRONG)
                                })
                                .cursor_text()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_start_inline_comment(id, window, cx);
                                })
                                .tooltip(design::tooltip(
                                    "Click to edit metadata comment inline (Tab cycles clips)",
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(if existing_comment.is_some() {
                                            theme.foreground
                                        } else {
                                            Hsla::from(design::c_rgb(0x6e6e78))
                                        })
                                        .truncate()
                                        .child(
                                            existing_comment
                                                .unwrap_or_else(|| "Add comment…".to_string()),
                                        ),
                                )
                                .when(is_selected, |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(design::c_rgb(0x6e6e78))
                                            .flex_shrink_0()
                                            .child("Tab"),
                                    )
                                })
                                .into_any_element()
                        }
                    })
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn date_tag_tooltip_shows_the_current_binding() {
        let label = amc_core::KeyBinding::new("y", true, false, true).display_label();
        let off = date_tag_tooltip(false, &label);
        assert!(off.starts_with("Include date tag in comment ("), "{off}");
        assert!(off.ends_with(&format!("{label})")), "{off}");
        assert!(!off.contains("Alt+D") && !off.contains("⌥D"), "{off}");
        assert!(date_tag_tooltip(true, &label).starts_with("Date tag enabled ("));
    }
}

use amc_core::{
    C2paStatus, MediaMetadata, QueueItem, QueueItemId, format_bitrate, format_bytes,
    format_duration,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataMode {
    Single,
    Compare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareTarget {
    QueueItem(QueueItemId),
    EncodedOutput(QueueItemId),
}

pub struct MetadataViewState {
    pub open: bool,
    pub mode: MetadataMode,
    pub left: Option<CompareTarget>,
    pub right: Option<CompareTarget>,
    pub diffs_only: bool,
    pub copied_notice: bool,
}

impl Default for MetadataViewState {
    fn default() -> Self {
        Self {
            open: false,
            mode: MetadataMode::Single,
            left: None,
            right: None,
            diffs_only: false,
            copied_notice: false,
        }
    }
}

impl MetadataViewState {
    pub fn open_for_item(&mut self, item_id: QueueItemId, items: &[QueueItem]) {
        self.open = true;
        self.copied_notice = false;
        self.left = Some(CompareTarget::QueueItem(item_id));
        // Auto-select a sensible right-hand comparison target: encoded output first, otherwise another clip
        let has_output = items
            .iter()
            .find(|i| i.id == item_id)
            .and_then(|i| i.output_metadata.as_ref())
            .is_some();
        if has_output {
            self.right = Some(CompareTarget::EncodedOutput(item_id));
        } else {
            self.right = items
                .iter()
                .find(|i| i.id != item_id)
                .map(|i| CompareTarget::QueueItem(i.id));
        }
    }
}

pub type UnitCallback = Box<dyn Fn(&mut Window, &mut App)>;
pub type ModeCallback = Box<dyn Fn(MetadataMode, &mut Window, &mut App)>;
pub type TargetCallback = Box<dyn Fn(CompareTarget, &mut Window, &mut App)>;
pub type StringCallback = Box<dyn Fn(String, &mut Window, &mut App)>;

pub struct MetadataViewerCallbacks {
    pub on_close: UnitCallback,
    pub on_set_mode: ModeCallback,
    pub on_set_left: TargetCallback,
    pub on_set_right: TargetCallback,
    pub on_toggle_diffs_only: UnitCallback,
    pub on_copy_json: StringCallback,
}

fn resolve_target(
    target: Option<CompareTarget>,
    items: &[QueueItem],
) -> Option<(String, &MediaMetadata)> {
    match target? {
        CompareTarget::QueueItem(id) => {
            let item = items.iter().find(|i| i.id == id)?;
            Some((item.file_name(), item.metadata.as_ref()?))
        }
        CompareTarget::EncodedOutput(id) => {
            let item = items.iter().find(|i| i.id == id)?;
            let name = item
                .output_path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(|n| format!("{n} (Output)"))
                .unwrap_or_else(|| format!("{} (Output)", item.file_name()));
            Some((name, item.output_metadata.as_ref()?))
        }
    }
}

fn available_targets(items: &[QueueItem]) -> Vec<(CompareTarget, String)> {
    let mut out = Vec::new();
    for item in items {
        out.push((CompareTarget::QueueItem(item.id), item.file_name()));
        if item.output_metadata.is_some() {
            let label = item
                .output_path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(|n| format!("{n} [Output]"))
                .unwrap_or_else(|| format!("{} [Output]", item.file_name()));
            out.push((CompareTarget::EncodedOutput(item.id), label));
        }
    }
    out
}

pub fn render_metadata_viewer(
    state: &MetadataViewState,
    items: &[QueueItem],
    callbacks: MetadataViewerCallbacks,
    cx: &App,
) -> impl IntoElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let mono = cx.theme().mono_font_family.clone();

    let targets = available_targets(items);
    let left_resolved = resolve_target(state.left, items);
    let right_resolved = resolve_target(state.right, items);

    let on_close = callbacks.on_close;
    let on_set_mode = std::rc::Rc::new(callbacks.on_set_mode);
    let on_set_left = std::rc::Rc::new(callbacks.on_set_left);
    let on_set_right = std::rc::Rc::new(callbacks.on_set_right);
    let on_toggle_diffs = callbacks.on_toggle_diffs_only;
    let on_copy_json = callbacks.on_copy_json;

    let copy_payload = left_resolved
        .as_ref()
        .and_then(|(_, meta)| serde_json::to_string_pretty(meta).ok());

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(rgb(0x111216))
        // Header bar
        .child(
            div()
                .w_full()
                .px_4()
                .py_3()
                .bg(rgb(0x16181e))
                .border_b_1()
                .border_color(border)
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child("Metadata Viewer"),
                        )
                        .child({
                            let cb = on_set_mode.clone();
                            let btn = Button::new("meta-mode-single")
                                .xsmall()
                                .label("Single Clip");
                            let btn = if state.mode == MetadataMode::Single {
                                btn.primary()
                            } else {
                                btn.ghost()
                            };
                            btn.on_click(move |_, w, cx| cb(MetadataMode::Single, w, cx))
                        })
                        .child({
                            let cb = on_set_mode.clone();
                            let btn = Button::new("meta-mode-compare")
                                .xsmall()
                                .label("Side-by-Side Compare");
                            let btn = if state.mode == MetadataMode::Compare {
                                btn.primary()
                            } else {
                                btn.ghost()
                            };
                            btn.on_click(move |_, w, cx| cb(MetadataMode::Compare, w, cx))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(state.mode == MetadataMode::Compare, |el| {
                            let btn = Button::new("meta-diffs-only")
                                .xsmall()
                                .label(if state.diffs_only {
                                    "Showing Differences Only"
                                } else {
                                    "Differences Only"
                                });
                            let btn = if state.diffs_only {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            el.child(btn.on_click(move |_, w, cx| on_toggle_diffs(w, cx)))
                        })
                        .when_some(copy_payload, |el, json| {
                            el.child(
                                Button::new("meta-copy-json")
                                    .outline()
                                    .xsmall()
                                    .label(if state.copied_notice {
                                        "Copied JSON"
                                    } else {
                                        "Copy JSON"
                                    })
                                    .on_click(move |_, w, cx| on_copy_json(json.clone(), w, cx)),
                            )
                        })
                        .child(
                            Button::new("meta-close")
                                .ghost()
                                .xsmall()
                                .label("Back to Queue")
                                .on_click(move |_, w, cx| on_close(w, cx)),
                        ),
                ),
        )
        // Clip selector strip
        .child(
            div()
                .w_full()
                .px_4()
                .py_2()
                .bg(rgb(0x14161b))
                .border_b_1()
                .border_color(border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .mr_1()
                                .child(if state.mode == MetadataMode::Compare {
                                    "Left (A):"
                                } else {
                                    "Clip:"
                                }),
                        )
                        .children(targets.iter().enumerate().map(|(idx, (t, label))| {
                            let target = *t;
                            let active = state.left == Some(target);
                            let cb = on_set_left.clone();
                            let btn = Button::new(SharedString::from(format!("ml-{idx}")))
                                .xsmall()
                                .label(label.clone());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(move |_, w, cx| cb(target, w, cx))
                        })),
                )
                .when(state.mode == MetadataMode::Compare, |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).mr_1().child("Right (B):"))
                            .children(targets.iter().enumerate().map(|(idx, (t, label))| {
                                let target = *t;
                                let active = state.right == Some(target);
                                let cb = on_set_right.clone();
                                let btn = Button::new(SharedString::from(format!("mr-{idx}")))
                                    .xsmall()
                                    .label(label.clone());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(move |_, w, cx| cb(target, w, cx))
                            })),
                    )
                }),
        )
        // Scrollable Body
        .child(
            div()
                .id("metadata-viewer-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .p_4()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_4()
                .child(match state.mode {
                    MetadataMode::Single => match left_resolved {
                        Some((name, meta)) => {
                            render_single_metadata(&name, meta, fg, muted, border, mono)
                        }
                        None => div()
                            .text_sm()
                            .text_color(muted)
                            .child("Add and probe a media file to inspect its full metadata.")
                            .into_any_element(),
                    },
                    MetadataMode::Compare => match (left_resolved, right_resolved) {
                        (Some((l_name, l_meta)), Some((r_name, r_meta))) => {
                            render_compare_metadata(
                                &l_name,
                                l_meta,
                                &r_name,
                                r_meta,
                                state.diffs_only,
                                fg,
                                muted,
                                border,
                                mono,
                            )
                        }
                        _ => div()
                            .text_sm()
                            .text_color(muted)
                            .child(
                                "Select two clips (or convert a clip to compare Source vs. Encoded Output side-by-side).",
                            )
                            .into_any_element(),
                    },
                }),
        )
}

fn section_card(title: &str, border: Hsla, muted: Hsla, content: AnyElement) -> AnyElement {
    div()
        .w_full()
        .p_3()
        .rounded(px(8.0))
        .bg(rgb(0x181a20))
        .border_1()
        .border_color(border)
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(title.to_uppercase()),
        )
        .child(content)
        .into_any_element()
}

fn kv_grid(rows: Vec<(&str, String)>, fg: Hsla, muted: Hsla, mono: &SharedString) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .children(rows.into_iter().map(|(k, v)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .text_xs()
                .child(div().text_color(muted).child(k.to_string()))
                .child(
                    div()
                        .text_color(fg)
                        .font_family(mono.clone())
                        .child(v),
                )
        }))
        .into_any_element()
}

fn render_single_metadata(
    name: &str,
    meta: &MediaMetadata,
    fg: Hsla,
    muted: Hsla,
    border: Hsla,
    mono: SharedString,
) -> AnyElement {
    let mut sections: Vec<AnyElement> = Vec::new();

    // 1. Container & C2PA
    let mut container_rows = vec![("File", name.to_string())];
    if let Some(f) = &meta.format_long_name {
        container_rows.push(("Format", f.clone()));
    }
    if let Some(d) = meta.duration {
        container_rows.push(("Duration", format_duration(d)));
    }
    if let Some(s) = meta.size_bytes {
        container_rows.push(("File Size", format_bytes(s)));
    }
    if let Some(br) = meta.bit_rate {
        container_rows.push(("Overall Bitrate", format_bitrate(br)));
    }
    if let Some(tc) = &meta.timecode {
        container_rows.push(("Timecode", tc.clone()));
    }
    container_rows.push(("C2PA Content Credentials", meta.c2pa.label()));

    let c2pa_badge = match &meta.c2pa {
        C2paStatus::Present { detail } => Some(
            div()
                .px_2()
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(rgba(0x16a34a33))
                .text_xs()
                .text_color(rgb(0x86efac))
                .child(format!("C2PA Credentials Detected: {detail}")),
        ),
        _ => None,
    };

    sections.push(section_card(
        "File & Container",
        border,
        muted,
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(c2pa_badge, |el, b| el.child(b))
            .child(kv_grid(container_rows, fg, muted, &mono))
            .into_any_element(),
    ));

    // 2. Video streams
    for (idx, v) in meta.video_streams.iter().enumerate() {
        let mut rows = Vec::new();
        if let Some(c) = &v.codec_long_name {
            rows.push(("Codec", c.clone()));
        } else if let Some(c) = &v.codec {
            rows.push(("Codec", c.clone()));
        }
        if let Some(p) = &v.profile {
            rows.push(("Profile", p.clone()));
        }
        if let Some((w, h)) = v.oriented_dimensions() {
            let rot = v
                .rotation
                .filter(|r| *r != 0)
                .map(|r| format!(" (rotated {r}°)"))
                .unwrap_or_default();
            rows.push(("Resolution", format!("{w}×{h}{rot}")));
        }
        if let Some(dar) = &v.display_aspect_ratio {
            rows.push(("Display Aspect Ratio", dar.display()));
        }
        if let Some(par) = &v.pixel_aspect_ratio {
            rows.push(("Pixel Aspect Ratio", par.display()));
        }
        if let Some(fr) = &v.frame_rate {
            rows.push((
                "Frame Rate",
                format!("{} ({}/{})", fr.display(), fr.numerator, fr.denominator),
            ));
        }
        if let Some(pf) = &v.pixel_format {
            rows.push((
                "Pixel Format",
                if v.has_alpha {
                    format!("{pf} (Alpha)")
                } else {
                    pf.clone()
                },
            ));
        }
        if let Some(bd) = v.bit_depth {
            rows.push(("Bit Depth", format!("{bd}-bit")));
        }
        if let Some(br) = v.bit_rate {
            rows.push(("Bitrate", format_bitrate(br)));
        }
        if let Some(dr) = v.dynamic_range_label() {
            rows.push(("Dynamic Range", dr.to_string()));
        }
        if let Some(cp) = &v.color_primaries {
            rows.push(("Color Primaries", cp.clone()));
        }
        if let Some(ct) = &v.color_transfer {
            rows.push(("Transfer Characteristics", ct.clone()));
        }
        if let Some(cs) = &v.color_space {
            rows.push(("Color Matrix / Space", cs.clone()));
        }
        if let Some(cr) = &v.color_range {
            rows.push(("Color Range", cr.clone()));
        }
        if let Some(fo) = &v.field_order {
            rows.push(("Field Order", fo.clone()));
        }
        if let Some(hdr) = &v.hdr {
            if let Some(dv) = &hdr.dolby_vision {
                rows.push(("Dolby Vision", dv.clone()));
            }
            if let Some(cll) = &hdr.content_light_level {
                rows.push(("Content Light Level", cll.clone()));
            }
        }
        sections.push(section_card(
            &format!("Video Stream #{}", idx + 1),
            border,
            muted,
            kv_grid(rows, fg, muted, &mono),
        ));
    }

    // 3. Audio streams
    for (idx, a) in meta.audio_streams.iter().enumerate() {
        let mut rows = vec![("Label", a.display_label(idx + 1))];
        if let Some(c) = a.codec_long_name.as_ref().or(a.codec.as_ref()) {
            rows.push(("Codec", c.clone()));
        }
        if let Some(ch) = a.channels {
            let layout = a
                .channel_layout
                .as_deref()
                .map(|l| format!(" ({l})"))
                .unwrap_or_default();
            rows.push(("Channels", format!("{ch}{layout}")));
        }
        if let Some(sr) = a.sample_rate {
            rows.push(("Sample Rate", format!("{sr} Hz")));
        }
        if let Some(bd) = a.bit_depth {
            rows.push(("Bit Depth", format!("{bd}-bit")));
        }
        if let Some(br) = a.bit_rate {
            rows.push(("Bitrate", format_bitrate(br)));
        }
        if let Some(lang) = &a.language {
            rows.push(("Language", lang.clone()));
        }
        sections.push(section_card(
            &format!("Audio Track #{}", idx + 1),
            border,
            muted,
            kv_grid(rows, fg, muted, &mono),
        ));
    }

    // 4. Subtitles & Data streams
    if !meta.subtitle_streams.is_empty() || !meta.data_streams.is_empty() {
        let mut rows = Vec::new();
        for (i, s) in meta.subtitle_streams.iter().enumerate() {
            let desc = format!(
                "{} {}",
                s.codec.as_deref().unwrap_or("unknown"),
                s.language
                    .as_deref()
                    .map(|l| format!("({l})"))
                    .unwrap_or_default()
            );
            rows.push((
                if i == 0 { "Subtitle" } else { "Subtitle +" },
                desc.trim().to_string(),
            ));
        }
        for (i, d) in meta.data_streams.iter().enumerate() {
            let desc = format!(
                "{} {}",
                d.codec_tag
                    .as_deref()
                    .or(d.codec.as_deref())
                    .unwrap_or("data"),
                d.handler_name
                    .as_deref()
                    .map(|h| format!("— {h}"))
                    .unwrap_or_default()
            );
            rows.push((
                if i == 0 { "Data Track" } else { "Data Track +" },
                desc.trim().to_string(),
            ));
        }
        sections.push(section_card(
            "Subtitles & Data Tracks",
            border,
            muted,
            kv_grid(rows, fg, muted, &mono),
        ));
    }

    // 5. Chapters
    if !meta.chapters.is_empty() {
        let ch_list = div()
            .flex()
            .flex_col()
            .gap_1()
            .children(meta.chapters.iter().enumerate().map(|(idx, ch)| {
                let range = match ch.end_time {
                    Some(end) => format!("{} → {}", format_duration(ch.start_time), format_duration(end)),
                    None => format_duration(ch.start_time),
                };
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(
                        div()
                            .text_color(fg)
                            .child(ch.title.clone().unwrap_or_else(|| format!("Chapter {}", idx + 1))),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_color(muted)
                            .child(range),
                    )
            }))
            .into_any_element();
        sections.push(section_card("Chapters", border, muted, ch_list));
    }

    // 6. Container Tags
    if !meta.tags.is_empty() {
        let tag_list = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(meta.tags.iter().map(|(k, v)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .text_xs()
                    .child(div().text_color(muted).child(k.clone()))
                    .child(
                        div()
                            .text_color(fg)
                            .font_family(mono.clone())
                            .max_w(px(520.0))
                            .truncate()
                            .child(v.clone()),
                    )
            }))
            .into_any_element();
        sections.push(section_card("Container Tags", border, muted, tag_list));
    }

    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(sections)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_compare_metadata(
    left_name: &str,
    left: &MediaMetadata,
    right_name: &str,
    right: &MediaMetadata,
    diffs_only: bool,
    fg: Hsla,
    muted: Hsla,
    border: Hsla,
    mono: SharedString,
) -> AnyElement {
    let rows = left.comparison_rows(right);
    let diff_count = rows.iter().filter(|r| r.differs).count();
    let visible: Vec<_> = rows
        .into_iter()
        .filter(|r| !diffs_only || r.differs)
        .collect();

    let size_delta = match (left.size_bytes, right.size_bytes) {
        (Some(l), Some(r)) if l > 0 => {
            let pct = ((r as f64 - l as f64) / l as f64) * 100.0;
            if pct < 0.0 {
                Some((format!("{pct:.1}% smaller"), rgb(0x86efac)))
            } else if pct > 0.0 {
                Some((format!("+{pct:.1}% larger"), rgb(0xfcd34d)))
            } else {
                Some(("Identical size".to_string(), rgb(0xd4d4d8)))
            }
        }
        _ => None,
    };

    div()
        .w_full()
        .rounded(px(8.0))
        .bg(rgb(0x181a20))
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Summary header
        .child(
            div()
                .px_3()
                .py_2()
                .bg(rgb(0x14161b))
                .border_b_1()
                .border_color(border)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{diff_count} field(s) differ")),
                )
                .when_some(size_delta, |el, (label, color)| {
                    el.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(label),
                    )
                }),
        )
        // Column headers
        .child(
            div()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(border)
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().w(px(170.0)).text_color(muted).child("FIELD"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(0x93c5fd))
                        .truncate()
                        .child(format!("A: {left_name}")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(0x86efac))
                        .truncate()
                        .child(format!("B: {right_name}")),
                ),
        )
        // Diff rows
        .children(visible.into_iter().map(|row| {
            let row_bg = if row.differs {
                rgba(0xf59e0b16)
            } else {
                rgba(0x00000000)
            };
            div()
                .px_3()
                .py(px(6.0))
                .bg(row_bg)
                .border_b_1()
                .border_color(rgba(0xffffff0a))
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .child(
                    div()
                        .w(px(170.0))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(if row.differs {
                            Hsla::from(rgb(0xfcd34d))
                        } else {
                            muted
                        })
                        .child(if row.differs { "Δ" } else { " " })
                        .child(format!("{} · {}", row.section, row.label)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_color(fg)
                        .truncate()
                        .child(row.left),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_color(if row.differs {
                            Hsla::from(rgb(0xfef08a))
                        } else {
                            fg
                        })
                        .truncate()
                        .child(row.right),
                )
        }))
        .into_any_element()
}

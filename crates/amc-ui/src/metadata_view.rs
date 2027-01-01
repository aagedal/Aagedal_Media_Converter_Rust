use crate::design;
use amc_core::{
    C2paData, C2paStatus, C2paThumbnail, MediaMetadata, MetadataCompareRow, QueueItem,
    QueueItemId, format_bitrate, format_bytes, format_duration, render_metadata_plain_text,
    render_metadata_report_html,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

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
    /// Optional 3rd+ targets for N-file side-by-side comparison (Swift `ComparisonMetadataView`).
    pub extra_targets: Vec<CompareTarget>,
    pub diffs_only: bool,
    pub copied_notice: bool,
    pub search_query: String,
    /// Collapsed section titles (auto-expanded when searching or filtering differences).
    pub collapsed_sections: BTreeSet<String>,
}

impl Default for MetadataViewState {
    fn default() -> Self {
        Self {
            open: false,
            mode: MetadataMode::Single,
            left: None,
            right: None,
            extra_targets: Vec::new(),
            diffs_only: false,
            copied_notice: false,
            search_query: String::new(),
            collapsed_sections: BTreeSet::new(),
        }
    }
}

impl MetadataViewState {
    pub fn open_for_item(&mut self, item_id: QueueItemId, items: &[QueueItem]) {
        self.open = true;
        self.copied_notice = false;
        self.extra_targets.clear();
        self.left = Some(CompareTarget::QueueItem(item_id));
        // Auto-select encoded output when finished and open directly in Source vs Output Compare mode
        let has_output = items
            .iter()
            .find(|i| i.id == item_id)
            .and_then(|i| i.output_metadata.as_ref())
            .is_some();
        if has_output {
            self.right = Some(CompareTarget::EncodedOutput(item_id));
            self.mode = MetadataMode::Compare;
        } else {
            self.mode = MetadataMode::Single;
            self.right = items
                .iter()
                .find(|i| i.id != item_id)
                .map(|i| CompareTarget::QueueItem(i.id));
        }
    }

    /// Opens Metadata Viewer for multiple selected queue items in N-column comparison mode.
    pub fn open_for_selection(&mut self, ids: &[QueueItemId], items: &[QueueItem]) {
        if ids.len() <= 1 {
            if let Some(&first) = ids.first() {
                self.open_for_item(first, items);
            }
            return;
        }
        self.open = true;
        self.copied_notice = false;
        self.mode = MetadataMode::Compare;
        self.left = Some(CompareTarget::QueueItem(ids[0]));
        self.right = Some(CompareTarget::QueueItem(ids[1]));
        self.extra_targets = ids[2..]
            .iter()
            .copied()
            .map(CompareTarget::QueueItem)
            .collect();
    }

    pub fn toggle_extra_target(&mut self, target: CompareTarget) {
        if self.left == Some(target) || self.right == Some(target) {
            return;
        }
        if let Some(pos) = self.extra_targets.iter().position(|t| *t == target) {
            self.extra_targets.remove(pos);
        } else {
            self.extra_targets.push(target);
        }
    }

    pub fn toggle_section(&mut self, section: &str) {
        if !self.collapsed_sections.remove(section) {
            self.collapsed_sections.insert(section.to_string());
        }
    }

    pub fn all_compare_targets(&self) -> Vec<CompareTarget> {
        let mut out = Vec::new();
        if let Some(l) = self.left {
            out.push(l);
        }
        if let Some(r) = self.right
            && !out.contains(&r)
        {
            out.push(r);
        }
        for &t in &self.extra_targets {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }
}

pub type UnitCallback = Box<dyn Fn(&mut Window, &mut App)>;
pub type ModeCallback = Box<dyn Fn(MetadataMode, &mut Window, &mut App)>;
pub type TargetCallback = Box<dyn Fn(CompareTarget, &mut Window, &mut App)>;
pub type StringCallback = Box<dyn Fn(String, &mut Window, &mut App)>;
pub type StringListCallback = Box<dyn Fn(Vec<String>, &mut Window, &mut App)>;
pub type ExportCallback = Box<dyn Fn(String, String, &mut Window, &mut App)>;
pub type ExtractAttachmentCallback = Box<dyn Fn(PathBuf, usize, String, &mut Window, &mut App)>;

pub struct MetadataViewerCallbacks {
    pub on_close: UnitCallback,
    pub on_set_mode: ModeCallback,
    pub on_set_left: TargetCallback,
    pub on_set_right: TargetCallback,
    pub on_toggle_extra_target: TargetCallback,
    pub on_toggle_diffs_only: UnitCallback,
    pub on_toggle_section: StringCallback,
    pub on_expand_all: UnitCallback,
    pub on_collapse_all: StringListCallback,
    pub on_copy_json: StringCallback,
    pub on_copy_text: StringCallback,
    pub on_export_report: ExportCallback,
    pub on_extract_attachment: ExtractAttachmentCallback,
    pub on_clear_search: UnitCallback,
}

struct ResolvedTarget<'a> {
    role_label: String,
    name: String,
    path: Option<PathBuf>,
    meta: &'a MediaMetadata,
    /// Queue row thumbnail (source files only; outputs show a placeholder).
    thumbnail: Option<Arc<RenderImage>>,
}

fn resolve_target_full<'a>(
    target: Option<CompareTarget>,
    items: &[&'a QueueItem],
    fallback_role: &str,
    thumbnails: &HashMap<QueueItemId, Arc<RenderImage>>,
) -> Option<ResolvedTarget<'a>> {
    match target? {
        CompareTarget::QueueItem(id) => {
            let item = items.iter().copied().find(|i| i.id == id)?;
            Some(ResolvedTarget {
                role_label: fallback_role.to_string(),
                name: item.file_name(),
                path: Some(item.source_path.clone()),
                meta: item.metadata.as_ref()?,
                thumbnail: thumbnails.get(&id).cloned(),
            })
        }
        CompareTarget::EncodedOutput(id) => {
            let item = items.iter().copied().find(|i| i.id == id)?;
            let name = item
                .output_path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{} (Output)", item.file_name()));
            Some(ResolvedTarget {
                role_label: "OUTPUT".to_string(),
                name,
                path: item.output_path.clone(),
                meta: item.output_metadata.as_ref()?,
                thumbnail: None,
            })
        }
    }
}

fn available_targets(items: &[&QueueItem]) -> Vec<(CompareTarget, String)> {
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
    search_input: &Entity<InputState>,
    items: &[&QueueItem],
    thumbnails: &HashMap<QueueItemId, Arc<RenderImage>>,
    callbacks: MetadataViewerCallbacks,
    cx: &App,
) -> impl IntoElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let mono = cx.theme().mono_font_family.clone();

    let targets = available_targets(items);
    let left_resolved = resolve_target_full(state.left, items, "SOURCE", thumbnails);
    let compare_targets_raw = state.all_compare_targets();
    let compare_resolved: Vec<ResolvedTarget<'_>> = compare_targets_raw
        .iter()
        .enumerate()
        .filter_map(|(i, &t)| {
            let role = if i == 0 && matches!(t, CompareTarget::QueueItem(_))
                && compare_targets_raw
                    .get(1)
                    .is_some_and(|r| matches!(r, CompareTarget::EncodedOutput(_)))
            {
                "SOURCE".to_string()
            } else {
                format!("FILE {}", i + 1)
            };
            resolve_target_full(Some(t), items, &role, thumbnails)
        })
        .collect();

    let on_close = callbacks.on_close;
    let on_set_mode = Rc::new(callbacks.on_set_mode);
    let on_set_left = Rc::new(callbacks.on_set_left);
    let on_set_right = Rc::new(callbacks.on_set_right);
    let on_toggle_extra = Rc::new(callbacks.on_toggle_extra_target);
    let on_toggle_diffs = callbacks.on_toggle_diffs_only;
    let on_toggle_section = Rc::new(callbacks.on_toggle_section);
    let on_expand_all = Rc::new(callbacks.on_expand_all);
    let on_collapse_all = Rc::new(callbacks.on_collapse_all);
    let on_copy_json = callbacks.on_copy_json;
    let on_copy_text = Rc::new(callbacks.on_copy_text);
    let on_export_report = Rc::new(callbacks.on_export_report);
    let on_extract_attachment = Rc::new(callbacks.on_extract_attachment);
    let on_clear_search = callbacks.on_clear_search;

    let search_q = state.search_query.trim().to_ascii_lowercase();

    // Compute comparison table & visible sections when in Compare mode
    let compare_metas: Vec<&MediaMetadata> = compare_resolved.iter().map(|r| r.meta).collect();
    let compare_names: Vec<String> = compare_resolved.iter().map(|r| r.name.clone()).collect();
    let all_compare_rows = if state.mode == MetadataMode::Compare && compare_metas.len() >= 2 {
        MediaMetadata::comparison_table(&compare_metas)
    } else {
        Vec::new()
    };
    let compare_sections: Vec<String> = {
        let mut secs = Vec::new();
        for r in &all_compare_rows {
            if !secs.contains(&r.section) {
                secs.push(r.section.clone());
            }
        }
        secs
    };
    let visible_compare_rows: Vec<&MetadataCompareRow> =
        amc_core::filter_comparison_rows(&all_compare_rows, &search_q, state.diffs_only);

    // Defer expensive JSON / plain-text / HTML / Markdown serialization until a Copy/Export button
    // is actually clicked instead of re-serializing full metadata on every GPUI render() frame.
    let is_compare_export = state.mode == MetadataMode::Compare && compare_resolved.len() >= 2;
    let has_export_target = is_compare_export || left_resolved.is_some();
    let export_compare_files: Vec<(String, String, MediaMetadata)> = if is_compare_export {
        compare_resolved
            .iter()
            .map(|r| (r.role_label.clone(), r.name.clone(), r.meta.clone()))
            .collect()
    } else {
        Vec::new()
    };
    let export_single_target: Option<(String, Option<PathBuf>, MediaMetadata)> =
        if !is_compare_export {
            left_resolved
                .as_ref()
                .map(|r| (r.name.clone(), r.path.clone(), r.meta.clone()))
        } else {
            None
        };
    let export_diffs_only = state.diffs_only;

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(design::surface::CANVAS)
        // Header bar
        .child(
            div()
                .w_full()
                .px_4()
                .py_3()
                .bg(design::surface::CHROME)
                .border_b(design::HAIRLINE)
                .border_color(design::ring::DEFAULT)
                .shadow(design::shadow::bar_bottom())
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
                        .when(state.mode == MetadataMode::Single && left_resolved.is_some(), |el| {
                            let mut single_secs: Vec<String> = vec![
                                "File & Container".into(),
                                "Subtitles & Data Tracks".into(),
                                "Chapters".into(),
                                C2PA_SECTION_TITLE.into(),
                                "Camera & Production".into(),
                                "XMP Metadata".into(),
                                "Container Tags".into(),
                            ];
                            if let Some(target) = left_resolved.as_ref() {
                                let m = target.meta;
                                for idx in 0..m.video_streams.len() {
                                    single_secs.push(format!("Video Stream #{}", idx + 1));
                                }
                                for idx in 0..m.audio_streams.len() {
                                    single_secs.push(format!("Audio Track #{}", idx + 1));
                                }
                                if !m.attachments.is_empty() {
                                    single_secs.push(format!(
                                        "Container Attachments ({})",
                                        m.attachments.len()
                                    ));
                                }
                            }
                            let all_collapsed = single_secs
                                .iter()
                                .all(|s| state.collapsed_sections.contains(s));
                            let exp_cb = on_expand_all.clone();
                            let col_cb = on_collapse_all.clone();
                            el.child(if all_collapsed {
                                Button::new("meta-single-expand-all")
                                    .ghost()
                                    .xsmall()
                                    .label("Expand All")
                                    .on_click(move |_, w, cx| exp_cb(w, cx))
                            } else {
                                Button::new("meta-single-collapse-all")
                                    .ghost()
                                    .xsmall()
                                    .label("Collapse All")
                                    .on_click(move |_, w, cx| {
                                        col_cb(single_secs.clone(), w, cx)
                                    })
                            })
                        })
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
                            let all_secs = compare_sections.clone();
                            el.child(btn.on_click(move |_, w, cx| on_toggle_diffs(w, cx)))
                                .when(!compare_sections.is_empty(), |el| {
                                    let all_collapsed = state.collapsed_sections.len()
                                        >= compare_sections.len();
                                    el.child(if all_collapsed {
                                        Button::new("meta-expand-all")
                                            .ghost()
                                            .xsmall()
                                            .label("Expand All")
                                            .on_click(move |_, w, cx| on_expand_all(w, cx))
                                    } else {
                                        Button::new("meta-collapse-all")
                                            .ghost()
                                            .xsmall()
                                            .label("Collapse All")
                                            .on_click(move |_, w, cx| {
                                                on_collapse_all(all_secs.clone(), w, cx)
                                            })
                                    })
                                })
                        })
                        .when(has_export_target, |el| {
                            let cb_txt = on_copy_text.clone();
                            let cmp_names_txt = compare_names.clone();
                            let cmp_rows_txt: Vec<MetadataCompareRow> =
                                visible_compare_rows.iter().copied().cloned().collect();
                            let single_txt = export_single_target.clone();

                            let cmp_files_json = export_compare_files.clone();
                            let cmp_rows_json: Vec<MetadataCompareRow> = cmp_rows_txt.clone();
                            let single_json = export_single_target.clone();
                            let cb_save_json = on_export_report.clone();
                            let json_fname = if is_compare_export {
                                format!(
                                    "{}_vs_{}_metadata.json",
                                    compare_names[0], compare_names[1]
                                )
                            } else {
                                export_single_target
                                    .as_ref()
                                    .map(|(n, _, _)| format!("{n}_metadata.json"))
                                    .unwrap_or_else(|| "metadata.json".into())
                            };
                            let build_json = std::rc::Rc::new(move || -> Option<String> {
                                if is_compare_export {
                                    serde_json::to_string_pretty(&serde_json::json!({
                                        "files": cmp_files_json
                                            .iter()
                                            .map(|(role, name, meta)| serde_json::json!({ "role": role, "name": name, "metadata": meta }))
                                            .collect::<Vec<_>>(),
                                        "comparison": cmp_rows_json,
                                    }))
                                    .ok()
                                } else {
                                    single_json
                                        .as_ref()
                                        .and_then(|(_, _, meta)| serde_json::to_string_pretty(meta).ok())
                                }
                            });
                            let build_json_copy = build_json.clone();
                            let build_json_save = build_json.clone();

                            let single_md = export_single_target.clone();
                            let cb_md = on_export_report.clone();

                            let cmp_names_html = compare_names.clone();
                            let cmp_rows_html = all_compare_rows.clone();
                            let single_html = export_single_target.clone();
                            let cb_html = on_export_report.clone();

                            el.child(
                                Button::new("meta-copy-text")
                                    .outline()
                                    .xsmall()
                                    .label("Copy Text")
                                    .on_click(move |_, w, cx| {
                                        let txt = if is_compare_export {
                                            let mut diff_text = format!(
                                                "Metadata Comparison ({})\n{}\n",
                                                cmp_names_txt.join(" vs "),
                                                "=".repeat(48)
                                            );
                                            for row in &cmp_rows_txt {
                                                let marker = if row.is_header { "── " } else { "" };
                                                diff_text.push_str(&format!(
                                                    "[{}] {marker}{}: {}\n",
                                                    row.section,
                                                    row.label,
                                                    row.values.join("  |  ")
                                                ));
                                            }
                                            Some(diff_text)
                                        } else {
                                            single_txt.as_ref().map(|(name, _, meta)| {
                                                render_metadata_plain_text(name, meta)
                                            })
                                        };
                                        if let Some(txt) = txt {
                                            cb_txt(txt, w, cx);
                                        }
                                    }),
                            )
                            .child(
                                Button::new("meta-copy-json")
                                    .outline()
                                    .xsmall()
                                    .label(if state.copied_notice {
                                        "Copied"
                                    } else {
                                        "Copy JSON"
                                    })
                                    .on_click(move |_, w, cx| {
                                        if let Some(json) = build_json_copy() {
                                            on_copy_json(json, w, cx);
                                        }
                                    }),
                            )
                            .child(
                                Button::new("meta-save-json")
                                    .outline()
                                    .xsmall()
                                    .label("Save JSON")
                                    .on_click(move |_, w, cx| {
                                        if let Some(json) = build_json_save() {
                                            cb_save_json(json_fname.clone(), json, w, cx);
                                        }
                                    }),
                            )
                            .when_some(single_md, |b, (name, path_opt, meta)| {
                                b.child(
                                    Button::new("meta-save-md")
                                        .outline()
                                        .xsmall()
                                        .label("Export .md")
                                        .on_click(move |_, w, cx| {
                                            let p = path_opt
                                                .clone()
                                                .unwrap_or_else(|| PathBuf::from(&name));
                                            let md_body = amc_core::render_metadata_sidecar(
                                                &p,
                                                &p,
                                                "Metadata Inspection",
                                                Some(&meta),
                                                None,
                                                amc_core::MetadataSidecarFormat::Markdown,
                                            );
                                            cb_md(format!("{name}_metadata.md"), md_body, w, cx);
                                        }),
                                )
                            })
                            .child(
                                Button::new("meta-export-html")
                                    .outline()
                                    .xsmall()
                                    .label("Export HTML")
                                    .on_click(move |_, w, cx| {
                                        let payload = if is_compare_export {
                                            Some((
                                                format!(
                                                    "{}_vs_{}_metadata.html",
                                                    cmp_names_html[0], cmp_names_html[1]
                                                ),
                                                render_multi_comparison_html(
                                                    &cmp_names_html,
                                                    &cmp_rows_html,
                                                    export_diffs_only,
                                                ),
                                            ))
                                        } else {
                                            single_html.as_ref().map(|(name, _, meta)| {
                                                (
                                                    format!("{name}_metadata.html"),
                                                    render_metadata_report_html(name, meta),
                                                )
                                            })
                                        };
                                        if let Some((fname, html)) = payload {
                                            cb_html(fname, html, w, cx);
                                        }
                                    }),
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
                .bg(design::surface::PANEL)
                .border_b(design::HAIRLINE)
                .border_color(design::ring::SUBTLE)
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
                    .when(targets.len() > 2, |el| {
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
                                        .mr_1()
                                        .child("Add Columns (C+):"),
                                )
                                .children(targets.iter().enumerate().filter_map(|(idx, (t, label))| {
                                    if state.left == Some(*t) || state.right == Some(*t) {
                                        return None;
                                    }
                                    let target = *t;
                                    let active = state.extra_targets.contains(&target);
                                    let cb = on_toggle_extra.clone();
                                    let btn = Button::new(SharedString::from(format!("mx-{idx}")))
                                        .xsmall()
                                        .label(if active {
                                            format!("✓ {label}")
                                        } else {
                                            format!("+ {label}")
                                        });
                                    let btn = if active { btn.primary() } else { btn.ghost() };
                                    Some(btn.on_click(move |_, w, cx| cb(target, w, cx)))
                                })),
                        )
                    })
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(muted).child("Filter:"))
                        .child(div().w(px(280.0)).child(Input::new(search_input).small()))
                        .when(!search_q.is_empty(), |el| {
                            el.child(
                                Button::new("meta-search-clear")
                                    .ghost()
                                    .xsmall()
                                    .label("Clear")
                                    .on_click(move |_, w, cx| on_clear_search(w, cx)),
                            )
                        })
                        .when(state.mode == MetadataMode::Compare && compare_resolved.len() >= 2, |el| {
                            let diff_total = all_compare_rows.iter().filter(|r| r.differs).count();
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!(
                                        "{} matching field(s) · {} differ · {} files",
                                        visible_compare_rows.len(),
                                        diff_total,
                                        compare_resolved.len()
                                    )),
                            )
                        }),
                ),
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
                        Some(target) => div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(render_file_header_card(&target, 0, fg, muted))
                            .child(render_single_metadata(
                                &target.name,
                                target.path.clone(),
                                target.meta,
                                &search_q,
                                &state.collapsed_sections,
                                on_toggle_section.clone(),
                                on_extract_attachment.clone(),
                                fg,
                                muted,
                                border,
                                mono,
                            ))
                            .into_any_element(),
                        None => {
                            let is_probing = matches!(
                                state.left,
                                Some(CompareTarget::QueueItem(id))
                                    if items.iter().any(|i| i.id == id && i.metadata.is_none())
                            );
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(if is_probing {
                                    "Probing metadata…"
                                } else {
                                    "Add and probe a media file to inspect its full metadata."
                                })
                                .into_any_element()
                        }
                    },
                    MetadataMode::Compare => {
                        if compare_resolved.len() >= 2 {
                            render_multi_compare_metadata(
                                &compare_resolved,
                                &all_compare_rows,
                                state.diffs_only,
                                &search_q,
                                &state.collapsed_sections,
                                on_toggle_section,
                                on_copy_text,
                                fg,
                                muted,
                                mono,
                            )
                        } else {
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(
                                    "Select two or more clips (or convert a clip to compare Source vs. Encoded Output side-by-side).",
                                )
                                .into_any_element()
                        }
                    }
                }),
        )
}

fn render_highlighted_text(text: &str, query: &str, color: Hsla) -> AnyElement {
    if query.is_empty() {
        return div().text_color(color).child(text.to_string()).into_any_element();
    }
    let lower_text = text.to_ascii_lowercase();
    let lower_q = query.to_ascii_lowercase();
    if !lower_text.contains(&lower_q) {
        return div().text_color(color).child(text.to_string()).into_any_element();
    }
    let mut parts: Vec<AnyElement> = Vec::new();
    let mut cursor = 0usize;
    let qlen = lower_q.len();
    while cursor < text.len() {
        if let Some(rel) = lower_text[cursor..].find(&lower_q) {
            let start = cursor + rel;
            let end = (start + qlen).min(text.len());
            if text.is_char_boundary(start) && text.is_char_boundary(end) {
                if start > cursor {
                    parts.push(
                        div()
                            .text_color(color)
                            .child(text[cursor..start].to_string())
                            .into_any_element(),
                    );
                }
                parts.push(
                    div()
                        .px(px(2.0))
                        .rounded(px(2.0))
                        .bg(rgba(0xf59e0b55))
                        .text_color(rgb(0xfef08a))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(text[start..end].to_string())
                        .into_any_element(),
                );
                cursor = end;
                continue;
            }
        }
        parts.push(
            div()
                .text_color(color)
                .child(text[cursor..].to_string())
                .into_any_element(),
        );
        break;
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .children(parts)
        .into_any_element()
}

type SectionToggleCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;
type AttachmentExtractCallback = Rc<dyn Fn(PathBuf, usize, String, &mut Window, &mut App)>;

fn section_card_collapsible(
    title: &str,
    collapsed: &BTreeSet<String>,
    force_expand: bool,
    on_toggle: &SectionToggleCallback,
    muted: Hsla,
    content: AnyElement,
) -> AnyElement {
    let key = title.to_string();
    let is_collapsed = !force_expand && collapsed.contains(title);
    let cb = on_toggle.clone();
    div()
        .w_full()
        .p_3()
        .rounded(design::radius::LG)
        .bg(design::surface::CARD)
        .border(design::HAIRLINE)
        .border_color(design::ring::DEFAULT)
        .shadow(design::shadow::card())
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .id(SharedString::from(format!("meta-single-sec-{title}")))
                .flex()
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .on_click(move |_, w, cx| cb(key.clone(), w, cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if is_collapsed { "▸" } else { "▾" }),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(title.to_uppercase()),
                ),
        )
        .when(!is_collapsed, |el| el.child(content))
        .into_any_element()
}

fn matches_query(query: &str, k: &str, v: &str) -> bool {
    query.is_empty()
        || k.to_ascii_lowercase().contains(query)
        || v.to_ascii_lowercase().contains(query)
}

fn kv_grid_filtered(
    rows: Vec<(&str, String)>,
    query: &str,
    fg: Hsla,
    muted: Hsla,
    mono: &SharedString,
) -> Option<AnyElement> {
    let filtered: Vec<(&str, String)> = rows
        .into_iter()
        .filter(|(k, v)| matches_query(query, k, v))
        .collect();
    if filtered.is_empty() {
        return None;
    }
    let highlight = !query.is_empty();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .children(filtered.into_iter().enumerate().map(|(row_idx, (k, v))| {
                let copy_text = format!("{k}: {v}");
                div()
                    .px(if highlight { px(4.0) } else { px(0.0) })
                    .py(if highlight { px(2.0) } else { px(0.0) })
                    .rounded(px(4.0))
                    .when(highlight, |el| el.bg(rgba(0xf59e0b16)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .text_xs()
                    .child(render_highlighted_text(k, query, muted))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .child(render_highlighted_text(&v, query, fg)),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "meta-kv-cp-{row_idx}-{k}"
                                )))
                                .ghost()
                                .xsmall()
                                .label("⎘")
                                .tooltip("Copy field value")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                }),
                            ),
                    )
            }))
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_single_metadata(
    name: &str,
    source_path: Option<PathBuf>,
    meta: &MediaMetadata,
    query: &str,
    collapsed: &BTreeSet<String>,
    on_toggle_section: SectionToggleCallback,
    on_extract_attachment: AttachmentExtractCallback,
    fg: Hsla,
    muted: Hsla,
    border: Hsla,
    mono: SharedString,
) -> AnyElement {
    let force_expand = !query.is_empty();
    let section_card = |title: &str, _b: Hsla, m: Hsla, content: AnyElement| -> AnyElement {
        section_card_collapsible(title, collapsed, force_expand, &on_toggle_section, m, content)
    };
    let mut sections: Vec<AnyElement> = Vec::new();

    // 1. Container & C2PA
    let timecode_rows = MediaMetadata::timecode_rows(&[meta]);
    let mut container_rows = vec![("File", name.to_string())];
    if let Some(f) = &meta.format_long_name {
        container_rows.push(("Format", f.clone()));
    }
    if let Some(nf) = &meta.native_format
        && meta.format_long_name.as_deref() != Some(nf.as_str())
    {
        container_rows.push(("Native Format", nf.clone()));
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
    if let Some(url) = meta.source_url() {
        container_rows.push(("Source URL", url));
    }
    if let Some(created) = meta.date_created_display() {
        container_rows.push(("Date Created", created));
    }
    if let Some(modified) = meta.date_modified_display() {
        container_rows.push(("Date Modified", modified));
    }
    for (label, values) in &timecode_rows {
        if let Some(Some(tc)) = values.first() {
            container_rows.push((label.as_str(), tc.clone()));
        }
    }
    if !meta.broadcast_services.is_empty() {
        container_rows.push(("Broadcast Service", meta.broadcast_services.join("\n")));
    }
    if let Some(id) = meta.live_photo_id() {
        container_rows.push(("Live Photo ID", id));
    }
    if !meta.warnings.is_empty() {
        container_rows.push(("Warnings", meta.warnings.join("\n")));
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

    if let Some(grid) = kv_grid_filtered(container_rows, query, fg, muted, &mono) {
        sections.push(section_card(
            "File & Container",
            border,
            muted,
            div()
                .flex()
                .flex_col()
                .gap_2()
                .when_some(c2pa_badge, |el, b| el.child(b))
                .child(grid)
                .into_any_element(),
        ));
    }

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
        if let Some(cs) = v.chroma_subsampling() {
            rows.push(("Chroma Subsampling", cs.to_string()));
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
        if let Some(cl) = &v.chroma_location {
            rows.push(("Chroma Location", cl.clone()));
        }
        if let Some(fo) = &v.field_order {
            rows.push(("Field Order", fo.clone()));
        }
        if let Some(interlaced) = v.is_interlaced {
            rows.push((
                "Scan Type",
                if interlaced { "Interlaced" } else { "Progressive" }.to_string(),
            ));
        }
        if let Some(hdr) = &v.hdr {
            if let Some(dv) = &hdr.dolby_vision {
                rows.push(("Dolby Vision", dv.clone()));
            }
            if let Some(md) = &hdr.mastering_display {
                rows.push(("Mastering Display", md.clone()));
            }
            if let Some(cll) = &hdr.content_light_level {
                rows.push(("Content Light Level", cll.clone()));
            }
        }
        if v.has_closed_captions {
            rows.push(("Closed Captions", "Embedded (CEA-608/708)".to_string()));
        }
        if let Some(grid) = kv_grid_filtered(rows, query, fg, muted, &mono) {
            sections.push(section_card(
                &format!("Video Stream #{}", idx + 1),
                border,
                muted,
                grid,
            ));
        }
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
        if let Some(label) = &a.mca_label {
            rows.push(("Channel Label", label.clone()));
        }
        if let Some(group) = &a.mca_soundfield_group {
            rows.push(("Soundfield Group", group.clone()));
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
            rows.push(("Language", amc_core::language_name(lang)));
        }
        if let Some(grid) = kv_grid_filtered(rows, query, fg, muted, &mono) {
            sections.push(section_card(
                &format!("Audio Track #{}", idx + 1),
                border,
                muted,
                grid,
            ));
        }
    }

    // 4. Subtitles & Data streams
    if !meta.subtitle_streams.is_empty() || !meta.data_streams.is_empty() {
        let mut rows = Vec::new();
        for (i, s) in meta.subtitle_streams.iter().enumerate() {
            let mut desc = s.codec.as_deref().unwrap_or("unknown").to_string();
            if let Some(lang) = s.language.as_deref() {
                desc.push_str(&format!(" ({})", amc_core::language_name(lang)));
            }
            if let Some(title) = s.title.as_deref().filter(|t| !t.is_empty()) {
                desc.push_str(&format!(" — {title}"));
            }
            if s.is_hearing_impaired {
                desc.push_str(" · SDH");
            }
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
        if let Some(grid) = kv_grid_filtered(rows, query, fg, muted, &mono) {
            sections.push(section_card("Subtitles & Data Tracks", border, muted, grid));
        }
    }

    // 4b. Container Attachments (Matroska subtitle fonts, cover art, etc.) with Extract button
    if !meta.attachments.is_empty() {
        let mut att_rows: Vec<AnyElement> = Vec::new();
        for (i, att) in meta.attachments.iter().enumerate() {
            let fname = att
                .file_name
                .as_deref()
                .unwrap_or("attachment.bin")
                .to_string();
            let mut parts = vec![fname.clone()];
            if let Some(mime) = att.mime_type.as_deref() {
                parts.push(mime.to_string());
            }
            if let Some(sz) = att.size_bytes {
                parts.push(format_bytes(sz));
            }
            if let Some(desc) = att.description.as_deref().filter(|d| !d.is_empty()) {
                parts.push(desc.to_string());
            }
            let summary = parts.join(" · ");
            if !matches_query(query, "Attachment", &summary) {
                continue;
            }
            let src_opt = source_path.clone();
            let cb_ext = on_extract_attachment.clone();
            let stream_idx = att.index.unwrap_or(i);
            att_rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono.clone())
                            .text_color(fg)
                            .truncate()
                            .child(summary),
                    )
                    .when_some(src_opt, |el, sp| {
                        el.child(
                            Button::new(SharedString::from(format!("meta-att-ext-{i}")))
                                .outline()
                                .xsmall()
                                .label("Extract…")
                                .on_click(move |_, w, cx| {
                                    cb_ext(sp.clone(), stream_idx, fname.clone(), w, cx);
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }
        if !att_rows.is_empty() {
            sections.push(section_card(
                &format!("Container Attachments ({})", meta.attachments.len()),
                border,
                muted,
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(att_rows)
                    .into_any_element(),
            ));
        }
    }

    // 5. Chapters
    if !meta.chapters.is_empty() {
        let filtered_chapters: Vec<(usize, &amc_core::Chapter)> = meta
            .chapters
            .iter()
            .enumerate()
            .filter(|(idx, ch)| {
                let title = ch
                    .title
                    .clone()
                    .unwrap_or_else(|| format!("Chapter {}", idx + 1));
                matches_query(query, "chapter", &title)
            })
            .collect();
        if !filtered_chapters.is_empty() {
            let ch_list = div()
                .flex()
                .flex_col()
                .gap_1()
                .children(filtered_chapters.into_iter().map(|(idx, ch)| {
                    let range = match ch.end_time {
                        Some(end) => {
                            format!("{} → {}", format_duration(ch.start_time), format_duration(end))
                        }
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
                                .child(
                                    ch.title
                                        .clone()
                                        .unwrap_or_else(|| format!("Chapter {}", idx + 1)),
                                ),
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
    }

    // 5b. Content Credentials: Swift's `C2PADisplayField` rows, then the signed thumbnails,
    // disclosure note and verification links.
    if let Some(c2pa) = &meta.c2pa_data
        && c2pa.active_manifest().is_some()
    {
        let mut rows = amc_core::c2pa_display_rows(c2pa);
        rows.push(("Stored In", c2pa.source.clone()));
        if let Some(grid) = kv_grid_filtered(rows, query, fg, muted, &mono) {
            sections.push(section_card(
                C2PA_SECTION_TITLE,
                border,
                muted,
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(grid)
                    .child(render_c2pa_disclosure(
                        "c2pa",
                        &[("This file".into(), c2pa)],
                        fg,
                        muted,
                    ))
                    .into_any_element(),
            ));
        }
    }

    // 5c. Camera & Production Metadata (Sony NRT / EXIF / QuickTime / BRAW)
    if let Some(cam) = &meta.camera {
        let mut rows = Vec::new();
        let make_model: Vec<&str> = [cam.make.as_deref(), cam.model.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        if !make_model.is_empty() {
            rows.push(("Camera", make_model.join(" ")));
        }
        if let Some(sn) = &cam.serial_number {
            rows.push(("Serial Number", sn.clone()));
        }
        if let Some(lens) = &cam.lens_model {
            rows.push(("Lens", lens.clone()));
        }
        if let Some(fw) = &cam.firmware {
            rows.push(("Firmware", fw.clone()));
        }
        if let Some(gamma) = &cam.capture_gamma {
            rows.push(("Capture Gamma", gamma.clone()));
        }
        if let Some(prim) = &cam.capture_color_primaries {
            rows.push(("Color Primaries", prim.clone()));
        }
        if let Some(mode) = &cam.recording_mode {
            rows.push(("Recording Mode", mode.clone()));
        }
        if let Some(fps) = cam.capture_fps {
            rows.push(("Capture FPS", format!("{fps:.2} fps")));
        }
        if let Some(iso) = cam.iso {
            rows.push(("ISO", iso.to_string()));
        }
        if let Some(ei) = cam.exposure_index {
            rows.push(("Exposure Index", format!("EI {ei}")));
        }
        if let Some(angle) = cam.shutter_angle {
            rows.push(("Shutter Angle", format!("{angle:.1}°")));
        }
        if let Some(st) = &cam.shutter_time {
            rows.push(("Shutter Speed", st.clone()));
        }
        if let Some(fnum) = cam.f_number {
            rows.push(("Aperture", format!("f/{fnum:.1}")));
        }
        if let Some(fl) = cam.focal_length_mm {
            rows.push(("Focal Length", format!("{fl:.1} mm")));
        }
        if let Some(wb) = cam.white_balance_k {
            rows.push(("White Balance", format!("{wb} K")));
        }
        if let Some(nd) = &cam.nd_filter {
            rows.push(("ND Filter", nd.clone()));
        }
        let slate: Vec<String> = [
            cam.reel.as_deref().map(|r| format!("Reel {r}")),
            cam.scene.as_deref().map(|s| format!("Scene {s}")),
            cam.take.as_deref().map(|t| format!("Take {t}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !slate.is_empty() {
            rows.push(("Slate", slate.join(" · ")));
        }
        if let (Some(lat), Some(lon)) = (cam.gps_latitude, cam.gps_longitude) {
            let alt = cam
                .gps_altitude
                .map(|a| format!(" ({a:.1} m)"))
                .unwrap_or_default();
            rows.push(("GPS Location", format!("{lat:.6}, {lon:.6}{alt}")));
        }
        if let Some(cdl) = &cam.asc_cdl
            && !cdl.is_identity()
        {
            rows.push(("ASC CDL", cdl.summary()));
        }
        if let Some(grid) = kv_grid_filtered(rows, query, fg, muted, &mono) {
            sections.push(section_card("Camera & Production", border, muted, grid));
        }
    }

    // 5d. XMP Metadata
    if let Some(xmp) = &meta.xmp {
        let mut rows = Vec::new();
        if let Some(t) = &xmp.title {
            rows.push(("Title", t.clone()));
        }
        if let Some(d) = &xmp.description {
            rows.push(("Description", d.clone()));
        }
        if !xmp.creators.is_empty() {
            rows.push(("Creators", xmp.creators.join(", ")));
        }
        if let Some(r) = &xmp.rights {
            rows.push(("Rights", r.clone()));
        }
        if !xmp.keywords.is_empty() {
            rows.push(("Keywords", xmp.keywords.join(", ")));
        }
        if let Some(rating) = xmp.rating {
            rows.push(("Rating", format!("{rating} / 5")));
        }
        if let Some(label) = &xmp.label {
            rows.push(("Label", label.clone()));
        }
        if let Some(tool) = &xmp.creator_tool {
            rows.push(("Creator Tool", tool.clone()));
        }
        if let Some(dst) = &xmp.digital_source_type {
            rows.push(("Digital Source Type", dst.clone()));
        }
        if let Some(cd) = &xmp.create_date {
            rows.push(("Create Date", cd.clone()));
        }
        if let Some(grid) = kv_grid_filtered(rows, query, fg, muted, &mono) {
            sections.push(section_card("XMP Metadata", border, muted, grid));
        }
    }

    // 6. Container Tags
    if !meta.tags.is_empty() {
        let filtered_tags: Vec<(&String, &String)> = meta
            .tags
            .iter()
            .filter(|(k, v)| matches_query(query, k, v))
            .collect();
        if !filtered_tags.is_empty() {
            let tag_list = div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(filtered_tags.into_iter().map(|(k, v)| {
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
    }

    if sections.is_empty() && !query.is_empty() {
        return div()
            .text_sm()
            .text_color(muted)
            .child(format!("No metadata fields matched \"{query}\"."))
            .into_any_element();
    }

    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(sections)
        .into_any_element()
}

fn render_file_header_card(
    target: &ResolvedTarget<'_>,
    idx: usize,
    fg: Hsla,
    muted: Hsla,
) -> AnyElement {
    let hdr_label = target
        .meta
        .primary_video()
        .and_then(|v| v.dynamic_range_label())
        .filter(|d| *d != "SDR");
    let has_c2pa = target.meta.c2pa_data.is_some()
        || matches!(target.meta.c2pa, C2paStatus::Present { .. });
    let has_ai = target
        .meta
        .c2pa_data
        .as_ref()
        .is_some_and(|d| d.manifests.iter().any(|m| m.is_ai_generated));
    let role_color = match target.role_label.as_str() {
        "SOURCE" => rgb(0x93c5fd),
        "OUTPUT" => rgb(0x86efac),
        _ => rgb(0xc4b5fd),
    };
    let reveal_path = target.path.clone();
    // Swift `ComparisonMetadataView.thumbnail(for:)`: the queue thumbnail, else a film or
    // waveform placeholder.
    let thumb = match target.thumbnail.clone() {
        Some(image) => div()
            .h(px(96.0))
            .max_w_full()
            .rounded(design::radius::SM)
            .overflow_hidden()
            .child(img(image).h_full().object_fit(ObjectFit::Contain))
            .into_any_element(),
        None => div()
            .w(px(140.0))
            .h(px(80.0))
            .rounded(design::radius::SM)
            .bg(design::c_rgba(0xffffff14))
            .flex()
            .items_center()
            .justify_center()
            .text_xl()
            .text_color(muted)
            .child(if target.meta.has_video() { "🎞" } else { "🎵" })
            .into_any_element(),
    };

    div()
        .flex_1()
        .min_w(px(220.0))
        .p_3()
        .rounded(design::radius::MD)
        .bg(design::surface::CARD)
        .border(design::HAIRLINE)
        .border_color(design::ring::DEFAULT)
        .shadow(design::shadow::card())
        .flex()
        .flex_col()
        .gap_1()
        .child(thumb)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(role_color)
                        .child(target.role_label.clone()),
                )
                .when_some(reveal_path, |el, p| {
                    el.child(
                        Button::new(SharedString::from(format!("meta-reveal-{idx}")))
                            .ghost()
                            .xsmall()
                            .label("Reveal")
                            .on_click(move |_, _, _| crate::reveal_path_on_disk(&p)),
                    )
                }),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .truncate()
                .child(target.name.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_1()
                .when_some(target.meta.video_format_summary(), |el, summary| {
                    el.child(div().text_xs().text_color(muted).child(summary))
                })
                .when_some(hdr_label, |el, hdr| {
                    el.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(design::radius::XS)
                            .bg(rgba(0xf59e0b2a))
                            .text_xs()
                            .text_color(rgb(0xfcd34d))
                            .child(hdr),
                    )
                })
                .when(has_c2pa, |el| {
                    el.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(design::radius::XS)
                            .bg(rgba(0x38bdf824))
                            .text_xs()
                            .text_color(rgb(0x7dd3fc))
                            .child("Content Credentials"),
                    )
                })
                .when(has_ai, |el| {
                    el.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(design::radius::XS)
                            .bg(rgba(0xf43f5e24))
                            .text_xs()
                            .text_color(rgb(0xfda4af))
                            .child("Generative AI"),
                    )
                }),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_multi_compare_metadata(
    targets: &[ResolvedTarget<'_>],
    all_rows: &[MetadataCompareRow],
    diffs_only: bool,
    query: &str,
    collapsed_sections: &BTreeSet<String>,
    on_toggle_section: Rc<StringCallback>,
    on_copy_row: Rc<StringCallback>,
    fg: Hsla,
    muted: Hsla,
    mono: SharedString,
) -> AnyElement {
    let diff_count = all_rows.iter().filter(|r| r.is_field() && r.differs).count();
    let field_count = all_rows.iter().filter(|r| r.is_field()).count();
    let visible: Vec<&MetadataCompareRow> =
        amc_core::filter_comparison_rows(all_rows, query, diffs_only);
    let file_names: Vec<String> = targets.iter().map(|t| t.name.clone()).collect();
    // Each file's signed thumbnails are captioned with its name.
    let c2pa_entries: Vec<(SharedString, &C2paData)> = targets
        .iter()
        .filter_map(|t| Some((SharedString::from(t.name.clone()), t.meta.c2pa_data.as_ref()?)))
        .collect();
    let any_c2pa = !c2pa_entries.is_empty()
        || targets
            .iter()
            .any(|t| matches!(t.meta.c2pa, C2paStatus::Present { .. }));

    let size_delta = if targets.len() == 2 {
        match (targets[0].meta.size_bytes, targets[1].meta.size_bytes) {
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
        }
    } else {
        None
    };

    // Group visible rows by section in original order
    let mut grouped: Vec<(String, Vec<&MetadataCompareRow>)> = Vec::new();
    for row in visible {
        if let Some(last) = grouped.last_mut()
            && last.0 == row.section
        {
            last.1.push(row);
        } else {
            grouped.push((row.section.clone(), vec![row]));
        }
    }
    let force_expand = !query.is_empty() || diffs_only;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        // File header cards row (SwiftUI ComparisonMetadataView fileCardsRow)
        .child(
            div()
                .w_full()
                .flex()
                .items_stretch()
                .flex_wrap()
                .gap_2()
                .children(
                    targets
                        .iter()
                        .enumerate()
                        .map(|(i, t)| render_file_header_card(t, i, fg, muted)),
                ),
        )
        // Summary strip
        .child(
            div()
                .px_3()
                .py_2()
                .rounded(design::radius::MD)
                .bg(design::surface::SUBSURFACE)
                .border(design::HAIRLINE)
                .border_color(design::ring::SUBTLE)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!(
                            "{diff_count} field(s) differ across {} files ({field_count} total fields)",
                            targets.len(),
                        )),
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
        // Empty states when filtered to zero rows
        .when(grouped.is_empty(), |el| {
            el.child(
                div()
                    .p_6()
                    .rounded(design::radius::LG)
                    .bg(design::surface::CARD)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(if diffs_only && query.is_empty() {
                                "No Differences"
                            } else {
                                "No Matching Fields"
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(if diffs_only && query.is_empty() {
                                "All compared metadata fields are identical across the selected files."
                            } else {
                                "Try clearing the filter or showing all fields."
                            }),
                    ),
            )
        })
        // Collapsible section cards
        .children(grouped.into_iter().enumerate().map(|(sidx, (sec_name, sec_rows))| {
            let is_collapsed = !force_expand && collapsed_sections.contains(&sec_name);
            let sec_diffs = sec_rows.iter().filter(|r| r.is_field() && r.differs).count();
            let row_count = sec_rows.iter().filter(|r| r.is_field()).count();
            let file_names = file_names.clone();
            let toggle_cb = on_toggle_section.clone();
            let sec_key = sec_name.clone();
            let copy_cb = on_copy_row.clone();

            div()
                .w_full()
                .rounded(design::radius::LG)
                .bg(design::surface::CARD)
                .border(design::HAIRLINE)
                .border_color(design::ring::DEFAULT)
                .shadow(design::shadow::card())
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("meta-sec-hdr-{sidx}")))
                        .px_3()
                        .py_2()
                        .bg(design::surface::SUBSURFACE)
                        .border_b(if is_collapsed { px(0.0) } else { design::HAIRLINE })
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(move |_, w, cx| toggle_cb(sec_key.clone(), w, cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(if is_collapsed { "▸" } else { "▾" }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(sec_name.to_uppercase()),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(design::radius::PILL)
                                        .bg(design::surface::PILL_NEUTRAL)
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("{row_count}")),
                                ),
                        )
                        .when(sec_diffs > 0, |el| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::c_rgba(0x3b82f624))
                                    .text_xs()
                                    .text_color(rgb(0x93c5fd))
                                    .child(format!("{sec_diffs} differ")),
                            )
                        }),
                )
                .when(!is_collapsed, |el| {
                    // Stripes restart after each stream header (Swift `rowView` striping).
                    let mut stripe = 0usize;
                    el.children(sec_rows.into_iter().enumerate().map(|(ridx, row)| {
                        let is_header = row.is_header;
                        let striped = if is_header {
                            stripe = 0;
                            false
                        } else {
                            stripe += 1;
                            stripe % 2 == 1
                        };
                        let highlight = row.differs && !is_header;
                        let cell_bg = if highlight {
                            design::c_rgba(0x3b82f61a)
                        } else {
                            rgba(0x00000000)
                        };
                        let cell_border = if highlight {
                            design::c_rgba(0x60a5fa2e)
                        } else {
                            rgba(0x00000000)
                        };
                        let row_bg = if is_header {
                            design::c_rgba(0xffffff0f)
                        } else if striped {
                            design::c_rgba(0xffffff06)
                        } else {
                            rgba(0x00000000)
                        };
                        let row_copy_text = format!(
                            "{} · {}: {}",
                            row.section,
                            row.label,
                            row.values.join(" | ")
                        );
                        let copy_row = copy_cb.clone();
                        let multi = row.values.len() > 1;
                        div()
                            .px_3()
                            .pt(px(if is_header { 8.0 } else { 5.0 }))
                            .pb(px(5.0))
                            .bg(row_bg)
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .items_start()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .w(px(155.0))
                                    .flex_shrink_0()
                                    .when(is_header, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(render_highlighted_text(
                                        &row.label,
                                        query,
                                        if row.differs || is_header { fg } else { muted },
                                    )),
                            )
                            .children(row.values.iter().enumerate().map(|(ci, val)| {
                                let val_color = if is_header {
                                    muted
                                } else if row.differs && ci > 0 {
                                    Hsla::from(rgb(0xbfdbfe))
                                } else {
                                    fg
                                };
                                let copy_val = copy_cb.clone();
                                let value_text = val.clone();
                                let file_label = file_names
                                    .get(ci)
                                    .cloned()
                                    .unwrap_or_else(|| format!("File {}", ci + 1));
                                div()
                                    .flex_1()
                                    .min_w(px(150.0))
                                    .flex()
                                    .items_start()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::XS)
                                            .bg(cell_bg)
                                            .border(design::HAIRLINE)
                                            .border_color(cell_border)
                                            .when(!is_header, |d| d.font_family(mono.clone()))
                                            .when(is_header, |d| d.font_weight(FontWeight::MEDIUM))
                                            .child(render_highlighted_text(val, query, val_color)),
                                    )
                                    .when(multi && !is_header && val != "—", |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!(
                                                "mc-copy-{sidx}-{ridx}-{ci}"
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label("⧉")
                                            .tooltip(format!("Copy Value from {file_label}"))
                                            .on_click(move |_, w, cx| {
                                                copy_val(value_text.clone(), w, cx)
                                            }),
                                        )
                                    })
                            }))
                            .child(
                                Button::new(SharedString::from(format!("mc-copy-{sidx}-{ridx}")))
                                    .ghost()
                                    .xsmall()
                                    .label("Copy")
                                    .tooltip(format!(
                                        "Copy \"{}\"",
                                        if row.label.is_empty() { "Value" } else { row.label.as_str() }
                                    ))
                                    .on_click(move |_, w, cx| {
                                        copy_row(row_copy_text.clone(), w, cx)
                                    }),
                            )
                    }))
                })
        }))
        .when(any_c2pa, |el| {
            el.child(
                div()
                    .w_full()
                    .p_3()
                    .rounded(design::radius::LG)
                    .bg(design::surface::CARD)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .child(render_c2pa_disclosure("mc-c2pa", &c2pa_entries, fg, muted)),
            )
        })
        .into_any_element()
}


const C2PA_SECTION_TITLE: &str = "Content Authenticity (C2PA)";

/// Swift `ComparisonMetadataView.c2paDisclosureView`: the signed thumbnails, the note that
/// signatures aren't verified here, and links to services that do verify them. `entries`
/// pairs a caption (the file name, or "This file") with each file's credentials.
fn render_c2pa_disclosure(
    id_prefix: &str,
    entries: &[(SharedString, &C2paData)],
    fg: Hsla,
    muted: Hsla,
) -> AnyElement {
    const VERIFICATION_LINKS: [(&str, &str); 3] = [
        ("Content Credentials", "https://verify.contentauthenticity.org/"),
        (
            "Adobe Content Authenticity",
            "https://contentauthenticity.adobe.com/inspect",
        ),
        (
            "Sony Self Checker",
            "https://digitalsignatureself-checker.authenticity.sony.net",
        ),
    ];
    let thumbnail = |thumb: &C2paThumbnail, caption: SharedString| {
        let format = c2pa_thumbnail_format(thumb)?;
        let image = Arc::new(Image::from_bytes(format, thumb.data.clone()));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .max_w(px(160.0))
                .child(
                    div()
                        .h(px(100.0))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .child(img(image).h_full().object_fit(ObjectFit::Contain)),
                )
                .child(div().text_xs().text_color(muted).truncate().child(caption)),
        )
    };
    let thumbnails: Vec<Div> = entries
        .iter()
        .filter_map(|(caption, data)| {
            let manifest = data.active_manifest()?;
            let images: Vec<Div> = [
                manifest
                    .claim_thumbnail
                    .as_ref()
                    .and_then(|t| thumbnail(t, caption.clone())),
                manifest
                    .ingredient_thumbnail
                    .as_ref()
                    .and_then(|t| thumbnail(t, "Ingredient".into())),
            ]
            .into_iter()
            .flatten()
            .collect();
            (!images.is_empty()).then(|| div().flex().items_start().gap_2().children(images))
        })
        .collect();
    div()
        .p_2()
        .rounded(design::radius::SM)
        .bg(design::surface::SUBSURFACE)
        .border(design::HAIRLINE)
        .border_color(design::ring::SUBTLE)
        .flex()
        .flex_col()
        .gap_1()
        .when(!thumbnails.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child("Signed Thumbnails"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_4()
                    .pb_1()
                    .children(thumbnails),
            )
        })
        .child(div().text_xs().text_color(muted).child(
            "Signer details are read from the signing certificate. This app does not verify \
             C2PA signatures or check signers against a trust list; use one of the services \
             below for that.",
        ))
        .child(
            div()
                .mt_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child("Verification Resources"),
        )
        .child(
            div().flex().flex_wrap().items_center().gap_2().children(
                VERIFICATION_LINKS.iter().enumerate().map(|(i, (title, url))| {
                    let url = *url;
                    Button::new(SharedString::from(format!("{id_prefix}-verify-{i}")))
                        .outline()
                        .xsmall()
                        .label(format!("{title} ↗"))
                        .on_click(move |_, _, cx| cx.open_url(url))
                }),
            ),
        )
        .into_any_element()
}

/// The image format of a signed thumbnail, by its bytes (then its declared media type);
/// `None` for formats GPUI can't draw, such as HEIC.
fn c2pa_thumbnail_format(thumb: &C2paThumbnail) -> Option<ImageFormat> {
    let data = thumb.data.as_slice();
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormat::Jpeg);
    }
    if data.starts_with(b"\x89PNG") {
        return Some(ImageFormat::Png);
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    match thumb.media_type.as_deref()?.to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/png" => Some(ImageFormat::Png),
        "image/webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

fn render_multi_comparison_html(
    names: &[String],
    rows: &[MetadataCompareRow],
    diffs_only: bool,
) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let th_cols: String = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("<th>File {}: {}</th>", i + 1, esc(n)))
        .collect();
    let mut tr = String::new();
    for row in amc_core::filter_comparison_rows(rows, "", diffs_only) {
        let cls = if row.is_header {
            " class=\"hdr\""
        } else if row.differs {
            " class=\"diff\""
        } else {
            ""
        };
        let tds: String = row
            .values
            .iter()
            .map(|v| format!("<td>{}</td>", esc(v)))
            .collect();
        tr.push_str(&format!(
            "<tr{cls}><td>{} · {}</td>{tds}</tr>\n",
            esc(&row.section),
            esc(&row.label),
        ));
    }
    let filter_note = if diffs_only {
        " (differences only)"
    } else {
        ""
    };
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Metadata Comparison</title>\
         <style>@page{{size:A4;margin:14mm;}}body{{background:#111216;color:#e5e7eb;font-family:system-ui,sans-serif;padding:24px}}\
         table{{border-collapse:collapse;width:100%}}th,td{{border:1px solid #2b2f3a;padding:8px 10px;text-align:left;font-size:13px}}\
         td{{white-space:pre-line}}th{{background:#181b22}}tr.diff{{background:rgba(59,130,246,0.14)}}tr.hdr td{{font-weight:600;background:rgba(255,255,255,0.06)}}\
         @media print{{body{{background:#ffffff;color:#0f172a;padding:0;}}th{{background:#f1f5f9;color:#0f172a;}}th,td{{border-color:#cbd5e1;color:#0f172a;}}tr.diff{{background:#dbeafe;}}}}</style>\
         </head><body><h1>Metadata Comparison{filter_note}</h1>\
         <table><thead><tr><th>Field</th>{th_cols}</tr></thead><tbody>\n{tr}</tbody></table></body></html>"
    )
}

#[cfg(test)]
#[allow(dead_code)]
fn render_metadata_comparison_html(
    left_name: &str,
    right_name: &str,
    rows: &[amc_core::MetadataDiffRow],
    diffs_only: bool,
) -> String {
    let converted: Vec<MetadataCompareRow> = rows
        .iter()
        .map(|r| MetadataCompareRow {
            section: r.section.to_string(),
            label: r.label.to_string(),
            values: vec![r.left.clone(), r.right.clone()],
            differs: r.differs,
            is_header: false,
            group: None,
        })
        .collect();
    render_multi_comparison_html(
        &[left_name.to_string(), right_name.to_string()],
        &converted,
        diffs_only,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn renders_escaped_metadata_comparison_html_with_diff_filtering() {
        let rows = vec![
            amc_core::MetadataDiffRow {
                section: "Video",
                label: "Codec",
                left: "h264 <8bit>".into(),
                right: "hevc & 10bit".into(),
                differs: true,
            },
            amc_core::MetadataDiffRow {
                section: "Audio",
                label: "Sample Rate",
                left: "48000 Hz".into(),
                right: "48000 Hz".into(),
                differs: false,
            },
        ];
        let diff_html = render_metadata_comparison_html("A<1>", "B&2", &rows, true);
        assert!(diff_html.contains("A&lt;1&gt;"));
        assert!(diff_html.contains("B&amp;2"));
        assert!(diff_html.contains("h264 &lt;8bit&gt;"));
        assert!(diff_html.contains("hevc &amp; 10bit"));
        assert!(!diff_html.contains("Sample Rate"));

        let all_html = render_metadata_comparison_html("A", "B", &rows, false);
        assert!(all_html.contains("Sample Rate"));
    }
}

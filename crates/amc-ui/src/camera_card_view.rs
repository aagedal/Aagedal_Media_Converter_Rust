use crate::design;
use amc_core::{
    CameraCardKind, CardClipEntry, CardGroupingMode, ExportPreset, MergeClip, MergeCompatibility,
    MergeMode, TrimPlan, format_duration, propose_card_groups,
};
use amc_media::{
    CancelFlag, MediaBinaries, prepare_p2_shot, probe_card_entries, probe_file, scan_camera_card,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum CameraCardEvent {
    OpenInTimeline {
        clips: Vec<MergeClip>,
        master_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
    },
    ImportAsGroups {
        groups: Vec<(String, Vec<PathBuf>)>,
        preset: ExportPreset,
        concat_enabled: bool,
    },
    ImportToQueue {
        paths: Vec<PathBuf>,
    },
    Close,
}

const CARD_PRESETS: &[ExportPreset] = &[
    ExportPreset::StreamCopy,
    ExportPreset::H264,
    ExportPreset::H265,
    ExportPreset::ProRes,
    ExportPreset::DnxHr,
    ExportPreset::Av1,
];

pub struct CameraCardImportView {
    binaries: MediaBinaries,
    card_root: Option<PathBuf>,
    folder_name: String,
    card_kind: CameraCardKind,
    removable: bool,
    entries: Vec<CardClipEntry>,

    master_name_input: Entity<InputState>,
    selected_preset: ExportPreset,
    grouping_mode: CardGroupingMode,

    is_scanning: bool,
    is_preparing_p2: bool,
    p2_progress: f32,
    p2_status: Option<String>,
    cancel_flag: Option<CancelFlag>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for CameraCardImportView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<CameraCardEvent> for CameraCardImportView {}

impl CameraCardImportView {
    pub fn new(binaries: MediaBinaries, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let master_name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Card_Master_Name");
            st.set_value("CameraCard", window, cx);
            st
        });
        let name_sub = cx.subscribe_in(&master_name_input, window, |_, _, ev, _, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                cx.notify();
            }
        });

        Self {
            binaries,
            card_root: None,
            folder_name: String::new(),
            card_kind: CameraCardKind::GenericFolder,
            removable: false,
            entries: Vec::new(),
            master_name_input,
            selected_preset: ExportPreset::StreamCopy,
            grouping_mode: CardGroupingMode::SingleTimeline,
            is_scanning: false,
            is_preparing_p2: false,
            p2_progress: 0.0,
            p2_status: None,
            cancel_flag: None,
            notice: None,
            _subscriptions: vec![name_sub],
        }
    }

    pub fn sync_binaries(&mut self, binaries: MediaBinaries, cx: &mut Context<Self>) {
        self.binaries = binaries;
        cx.notify();
    }

    pub fn pick_card_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_scanning || self.is_preparing_p2 {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Memory Card or Camera Folder")
                        .pick_folder()
                })
                .await;
            if let Some(folder) = picked {
                let _ = this.update_in(cx, |view, window, cx| {
                    view.scan_folder(folder, window, cx);
                });
            }
        })
        .detach();
    }

    pub fn scan_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let folder_name = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("CameraCard")
            .to_string();
        let default_master = folder_name.replace(['/', '\\', ':'], "_");
        self.master_name_input.update(cx, |input, cx| {
            input.set_value(default_master, window, cx);
        });

        self.card_root = Some(root.clone());
        self.folder_name = folder_name;
        self.entries.clear();
        self.is_scanning = true;
        self.notice = None;
        cx.notify();

        let binaries = self.binaries.clone();
        cx.spawn(async move |this, cx| {
            let (scan, entries) = cx
                .background_executor()
                .spawn(async move {
                    let scan = scan_camera_card(&root);
                    let entries = probe_card_entries(&scan, &binaries);
                    (scan, entries)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.card_kind = scan.kind;
                view.removable = scan.removable;
                view.entries = entries;
                view.is_scanning = false;
                if view.entries.is_empty() {
                    view.notice = Some(format!(
                        "No supported video clips found inside \"{}\".",
                        view.folder_name
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resolved_master_name(&self, cx: &App) -> String {
        let raw = self.master_name_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            "CameraCard".to_string()
        } else {
            raw.replace(['/', '\\', ':'], "_")
        }
    }

    fn toggle_entry(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.selected = !e.selected;
            cx.notify();
        }
    }

    fn select_all(&mut self, selected: bool, cx: &mut Context<Self>) {
        for e in &mut self.entries {
            e.selected = selected;
        }
        cx.notify();
    }

    fn p2_cache_dir() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg)
                .join("aagedal-media-converter")
                .join("p2-rewraps");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join(".cache")
                .join("aagedal-media-converter")
                .join("p2-rewraps");
        }
        std::env::temp_dir().join("amc-p2-rewraps")
    }

    fn open_clips_in_timeline(
        &mut self,
        group_clips: Vec<CardClipEntry>,
        group_name: String,
        compat: MergeCompatibility,
        cx: &mut Context<Self>,
    ) {
        if group_clips.is_empty() || self.is_preparing_p2 {
            return;
        }
        let preset = self.selected_preset;
        let preferred_mode = if preset == ExportPreset::StreamCopy && compat.is_compatible() {
            MergeMode::StreamCopy
        } else {
            MergeMode::Reencode
        };
        let target_preset = if preset == ExportPreset::StreamCopy {
            ExportPreset::H264
        } else {
            preset
        };

        let needs_p2 = group_clips.iter().any(|c| c.p2_shot.is_some());
        if !needs_p2 {
            let merge_clips = group_clips
                .into_iter()
                .map(|c| c.to_merge_clip(c.source_path.clone()))
                .collect();
            cx.emit(CameraCardEvent::OpenInTimeline {
                clips: merge_clips,
                master_name: group_name,
                preset: target_preset,
                preferred_mode,
            });
            return;
        }

        self.prepare_and_dispatch(group_clips, true, group_name, target_preset, preferred_mode, cx);
    }

    fn import_groups_to_queue(&mut self, cx: &mut Context<Self>) {
        if self.is_preparing_p2 {
            return;
        }
        let master_name = self.resolved_master_name(cx);
        let proposed = propose_card_groups(&self.entries, self.grouping_mode, &master_name);
        if proposed.is_empty() {
            self.notice = Some("Select at least one clip to import.".into());
            cx.notify();
            return;
        }
        let preset = self.selected_preset;
        let needs_p2 = proposed
            .iter()
            .any(|g| g.clips.iter().any(|c| c.p2_shot.is_some()));

        if !needs_p2 {
            let groups = proposed
                .into_iter()
                .map(|g| {
                    let paths = g.clips.into_iter().map(|c| c.source_path).collect();
                    (g.label, paths)
                })
                .collect();
            cx.emit(CameraCardEvent::ImportAsGroups {
                groups,
                preset,
                concat_enabled: true,
            });
            return;
        }

        // Prepare P2 shots group-by-group before emitting ImportAsGroups
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel.clone());
        self.is_preparing_p2 = true;
        self.p2_progress = 0.0;
        self.p2_status = Some("Preparing Panasonic P2 clips for groups…".into());
        self.notice = None;
        cx.notify();

        let binaries = self.binaries.clone();
        let cache_dir = Self::p2_cache_dir();

        cx.spawn(async move |this, cx| {
            let total: usize = proposed.iter().map(|g| g.clips.len()).sum::<usize>().max(1);
            let mut done = 0usize;
            let mut out_groups: Vec<(String, Vec<PathBuf>)> = Vec::new();
            let mut err_msg: Option<String> = None;

            'outer: for g in proposed {
                let mut paths = Vec::with_capacity(g.clips.len());
                for entry in g.clips {
                    let name = entry.display_name.clone();
                    let _ = this.update(cx, |view, cx| {
                        view.p2_progress = done as f32 / total as f32;
                        view.p2_status = Some(format!(
                            "Rewrapping P2 clip {}/{}: {name}",
                            done + 1,
                            total
                        ));
                        cx.notify();
                    });
                    let bins_bg = binaries.clone();
                    let cache_bg = cache_dir.clone();
                    let cancel_bg = cancel.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            if let Some(shot) = &entry.p2_shot {
                                prepare_p2_shot(shot, &cache_bg, &bins_bg, cancel_bg)
                            } else {
                                Ok(entry.source_path)
                            }
                        })
                        .await;
                    match res {
                        Ok(p) => {
                            paths.push(p);
                            done += 1;
                        }
                        Err(e) => {
                            err_msg = Some(e.to_string());
                            break 'outer;
                        }
                    }
                }
                out_groups.push((g.label, paths));
            }

            let _ = this.update(cx, |view, cx| {
                view.is_preparing_p2 = false;
                view.cancel_flag = None;
                view.p2_status = None;
                if let Some(err) = err_msg {
                    view.notice = Some(err);
                } else {
                    cx.emit(CameraCardEvent::ImportAsGroups {
                        groups: out_groups,
                        preset,
                        concat_enabled: true,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_selected_to_queue(&mut self, cx: &mut Context<Self>) {
        if self.is_preparing_p2 {
            return;
        }
        let selected: Vec<CardClipEntry> = self
            .entries
            .iter()
            .filter(|e| e.selected)
            .cloned()
            .collect();
        if selected.is_empty() {
            self.notice = Some("Select at least one clip to import.".into());
            cx.notify();
            return;
        }

        let needs_p2 = selected.iter().any(|c| c.p2_shot.is_some());
        if !needs_p2 {
            let paths = selected.into_iter().map(|c| c.source_path).collect();
            cx.emit(CameraCardEvent::ImportToQueue { paths });
            return;
        }

        let master_name = self.resolved_master_name(cx);
        self.prepare_and_dispatch(
            selected,
            false,
            master_name,
            self.selected_preset,
            MergeMode::StreamCopy,
            cx,
        );
    }

    fn prepare_and_dispatch(
        &mut self,
        entries: Vec<CardClipEntry>,
        for_timeline: bool,
        master_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
        cx: &mut Context<Self>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel.clone());
        self.is_preparing_p2 = true;
        self.p2_progress = 0.0;
        self.p2_status = Some("Preparing Panasonic P2 OP-Atom clips…".into());
        self.notice = None;
        cx.notify();

        let binaries = self.binaries.clone();
        let cache_dir = Self::p2_cache_dir();

        cx.spawn(async move |this, cx| {
            let total = entries.len().max(1);
            let mut prepared_clips: Vec<MergeClip> = Vec::with_capacity(entries.len());
            let mut prepared_paths: Vec<PathBuf> = Vec::with_capacity(entries.len());
            let mut err_msg: Option<String> = None;

            for (idx, entry) in entries.into_iter().enumerate() {
                let name = entry.display_name.clone();
                let _ = this.update(cx, |view, cx| {
                    view.p2_progress = idx as f32 / total as f32;
                    view.p2_status = Some(format!(
                        "Rewrapping P2 clip {}/{}: {name}",
                        idx + 1,
                        total
                    ));
                    cx.notify();
                });

                let bins_bg = binaries.clone();
                let cache_bg = cache_dir.clone();
                let cancel_bg = cancel.clone();

                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let resolved = if let Some(shot) = &entry.p2_shot {
                            prepare_p2_shot(shot, &cache_bg, &bins_bg, cancel_bg)?
                        } else {
                            entry.source_path.clone()
                        };
                        let meta = bins_bg
                            .ffprobe
                            .as_deref()
                            .and_then(|p| probe_file(p, &resolved).ok())
                            .or(entry.metadata);
                        Ok::<_, amc_media::CameraCardError>((
                            MergeClip::from_metadata(entry.id, resolved.clone(), TrimPlan::default(), meta.as_ref()),
                            resolved,
                        ))
                    })
                    .await;

                match res {
                    Ok((clip, path)) => {
                        prepared_clips.push(clip);
                        prepared_paths.push(path);
                    }
                    Err(e) => {
                        err_msg = Some(e.to_string());
                        break;
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                view.is_preparing_p2 = false;
                view.cancel_flag = None;
                view.p2_status = None;
                if let Some(err) = err_msg {
                    view.notice = Some(err);
                } else if for_timeline {
                    cx.emit(CameraCardEvent::OpenInTimeline {
                        clips: prepared_clips,
                        master_name,
                        preset,
                        preferred_mode,
                    });
                } else {
                    cx.emit(CameraCardEvent::ImportToQueue {
                        paths: prepared_paths,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CameraCardImportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;

        let master_name = self.resolved_master_name(cx);
        let groups = propose_card_groups(&self.entries, self.grouping_mode, &master_name);
        let selected_count = self.entries.iter().filter(|e| e.selected).count();
        let total_dur: f64 = self
            .entries
            .iter()
            .filter(|e| e.selected)
            .map(|e| e.duration().unwrap_or(0.0))
            .sum();
        let busy = self.is_scanning || self.is_preparing_p2;

        let first_group = groups.first().cloned();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            // ── TOP BAR ───────────────────────────────────────────────────────
            .child(
                div()
                    .w_full()
                    .px_5()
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
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Memory Card Import"),
                                    )
                                    .when(self.card_root.is_some(), |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .text_xs()
                                                .text_color(design::chip::BLUE.fg)
                                                .child(self.card_kind.label()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(if let Some(root) = &self.card_root {
                                        format!(
                                            "{}  ·  {selected_count}/{} clips selected  ·  Total {}",
                                            root.display(),
                                            self.entries.len(),
                                            format_duration(total_dur)
                                        )
                                    } else {
                                        "Select a Sony XAVC, Panasonic P2, DCIM, or cinema memory card folder".to_string()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("card-pick-folder")
                                    .outline()
                                    .small()
                                    .disabled(busy)
                                    .label("Choose Card Folder…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_card_folder(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("card-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(CameraCardEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Removable media advisory
            .when(self.removable, |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::INFO.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::INFO.border)
                        .text_xs()
                        .text_color(rgb(0xbfdbfe))
                        .child("ⓘ Removable media detected: editing directly from an SD/CFexpress/P2 card can be slower for long recordings. Copying the card to local storage first is recommended, or continue directly from the card."),
                )
            })
            // Notice banner
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .text_xs()
                        .text_color(design::banner::WARNING.fg)
                        .child(msg),
                )
            })
            // P2 preparation progress banner
            .when(self.is_preparing_p2, |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_3()
                        .bg(design::banner::INFO.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::INFO.border)
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x93c5fd))
                                .child(self.p2_status.clone().unwrap_or_else(|| "Preparing P2 clips…".into())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(Progress::new("p2-prep-progress").value(self.p2_progress * 100.0)),
                        )
                        .child(
                            Button::new("p2-prep-cancel")
                                .danger()
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(flag) = &this.cancel_flag {
                                        flag.store(true, Ordering::Relaxed);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            // ── MAIN CONTENT ──────────────────────────────────────────────────
            .child(
                div()
                    .id("card-import-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when(self.card_root.is_none() && !self.is_scanning, |el| {
                        el.child(
                            div()
                                .w_full()
                                .py_12()
                                .rounded(px(14.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Import from Memory Card"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("Supports Sony XAVC / XDCAM, Panasonic P2 (OP-Atom MXF auto-rewrap), DCIM, and nested camera folders."),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("Tip: You can also drag & drop a camera card folder straight onto the app window."),
                                )
                                .child(
                                    Button::new("card-empty-pick")
                                        .primary()
                                        .small()
                                        .label("Select Memory Card Folder…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.pick_card_folder(window, cx);
                                        })),
                                ),
                        )
                    })
                    .when(self.is_scanning, |el| {
                        el.child(
                            div()
                                .w_full()
                                .p_6()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .text_sm()
                                .text_color(rgb(0x93c5fd))
                                .child(format!(
                                    "Scanning \"{}\" and probing clip metadata…",
                                    self.folder_name
                                )),
                        )
                    })
                    .when(!self.entries.is_empty() && !self.is_scanning, |el| {
                        let first_for_timeline = first_group.clone();
                        el.child(
                            // Import configuration panel
                            div()
                                .w_full()
                                .p_4()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_3()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Master Name:"),
                                        )
                                        .child(
                                            div()
                                                .w(px(260.0))
                                                .child(Input::new(&self.master_name_input).small()),
                                        )
                                        .child(
                                            Button::new("card-sel-all")
                                                .ghost()
                                                .xsmall()
                                                .label("Select All")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.select_all(true, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("card-sel-none")
                                                .ghost()
                                                .xsmall()
                                                .label("Deselect All")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.select_all(false, cx);
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Export Preset:"),
                                        )
                                        .children(CARD_PRESETS.iter().copied().map(|p| {
                                            let active = self.selected_preset == p;
                                            let btn = Button::new(SharedString::from(format!(
                                                "cpreset-{p:?}"
                                            )))
                                            .xsmall()
                                            .label(p.display_name());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_preset = p;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Grouping:"),
                                        )
                                        .children(CardGroupingMode::ALL.iter().copied().map(|m| {
                                            let active = self.grouping_mode == m;
                                            let btn = Button::new(SharedString::from(format!(
                                                "cgroup-{m:?}"
                                            )))
                                            .xsmall()
                                            .label(m.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.grouping_mode = m;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .pt_2()
                                        .border_t(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child(format!(
                                                    "{} proposed group(s) from {selected_count} selected clip(s)",
                                                    groups.len()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    Button::new("card-import-queue-btn")
                                                        .ghost()
                                                        .small()
                                                        .disabled(selected_count == 0 || busy)
                                                        .label(format!("Import Individual ({selected_count})"))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.import_selected_to_queue(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("card-import-groups-btn")
                                                        .outline()
                                                        .small()
                                                        .disabled(groups.is_empty() || busy)
                                                        .label(format!(
                                                            "Import as {} Group(s)",
                                                            groups.len()
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.import_groups_to_queue(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("card-open-timeline-btn")
                                                        .primary()
                                                        .small()
                                                        .disabled(first_for_timeline.is_none() || busy)
                                                        .label("Open in Timeline Editor →")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if let Some(g) = first_for_timeline.clone() {
                                                                this.open_clips_in_timeline(
                                                                    g.clips,
                                                                    g.label,
                                                                    g.compatibility,
                                                                    cx,
                                                                );
                                                            }
                                                        })),
                                                ),
                                        ),
                                ),
                        )
                        // Proposed groups list
                        .children(groups.into_iter().enumerate().map(|(gidx, group)| {
                            let (cbg, cfg, clabel) = match &group.compatibility {
                                MergeCompatibility::Compatible => (
                                    rgba(0x16a34a33),
                                    rgb(0x86efac),
                                    "✓ Stream Copy Compatible".to_string(),
                                ),
                                MergeCompatibility::Unknown => (
                                    rgba(0x3f3f4655),
                                    rgb(0xd4d4d8),
                                    "Compatibility Unverified".to_string(),
                                ),
                                MergeCompatibility::Incompatible { reasons } => (
                                    rgba(0xd9770633),
                                    rgb(0xfcd34d),
                                    format!("⚠ Re-encode needed ({})", reasons.join("; ")),
                                ),
                            };
                            let group_clips_for_btn = group.clips.clone();
                            let group_label_for_btn = group.label.clone();
                            let group_compat_for_btn = group.compatibility.clone();
                            let group_dur = group.total_duration();

                            div()
                                .w_full()
                                .p_4()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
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
                                                .items_center()
                                                .flex_wrap()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(group.label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(format!(
                                                            "{} clip(s) · {}",
                                                            group.clips.len(),
                                                            format_duration(group_dur)
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded(px(999.0))
                                                        .bg(cbg)
                                                        .text_xs()
                                                        .text_color(cfg)
                                                        .child(clabel),
                                                ),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "card-open-group-{gidx}"
                                            )))
                                            .outline()
                                            .xsmall()
                                            .disabled(busy)
                                            .label("Edit in Timeline")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_clips_in_timeline(
                                                    group_clips_for_btn.clone(),
                                                    group_label_for_btn.clone(),
                                                    group_compat_for_btn.clone(),
                                                    cx,
                                                );
                                            })),
                                        ),
                                )
                                .children(group.clips.iter().map(|entry| {
                                    let eid = entry.id;
                                    let mut parts = Vec::new();
                                    if let Some(d) = entry.duration() {
                                        parts.push(format_duration(d));
                                    }
                                    parts.push(entry.format_summary());
                                    if let Some(day) = &entry.recording_day {
                                        parts.push(day.clone());
                                    }
                                    if let Some(shot) = &entry.p2_shot
                                        && shot.is_missing_parts()
                                    {
                                        parts.push("⚠ Missing spanned part".to_string());
                                    }

                                    div()
                                        .id(SharedString::from(format!("card-entry-{eid}")))
                                        .w_full()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(7.0))
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_entry(eid, cx);
                                        }))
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
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(if entry.selected {
                                                            rgb(0x60a5fa)
                                                        } else {
                                                            rgb(0x71717a)
                                                        })
                                                        .child(if entry.selected { "☑" } else { "☐" }),
                                                )
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .truncate()
                                                        .child(entry.display_name.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .truncate()
                                                .child(parts.join("  ·  ")),
                                        )
                                }))
                        }))
                        // Unselected clips tray (so deselected clips can still be re-checked)
                        .when(selected_count < self.entries.len(), |el| {
                            let unselected: Vec<_> =
                                self.entries.iter().filter(|e| !e.selected).cloned().collect();
                            el.child(
                                div()
                                    .w_full()
                                    .p_4()
                                    .rounded(px(12.0))
                                    .bg(design::surface::SUBSURFACE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_muted)
                                            .child(format!("EXCLUDED CLIPS ({})", unselected.len())),
                                    )
                                    .children(unselected.into_iter().map(|entry| {
                                        let eid = entry.id;
                                        div()
                                            .id(SharedString::from(format!("card-unselected-{eid}")))
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .rounded(px(7.0))
                                            .bg(design::surface::PANEL)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_entry(eid, cx);
                                            }))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(0x71717a))
                                                    .child("☐"),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme_muted)
                                                    .truncate()
                                                    .child(entry.display_name),
                                            )
                                    })),
                            )
                        })
                    }),
            )
    }
}

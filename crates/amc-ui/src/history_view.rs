use crate::design;
use amc_core::{
    CategoryStatsRow, DcpValidationReport, DcpValidationSeverity, EncodeHistoryEntry,
    EncodeHistoryStore, EncodeOutcome, ImfPackageSummary, ImfValidationReport, LastSessionSnapshot,
    SavedEncodingGroup, SavedQueueItem, StatisticsPeriod, format_bytes, format_duration,
    format_utc_timestamp, parse_imf_package, relink_sibling_paths,
    validate_dcp_directory_with_progress, validate_imf_package,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistorySubTab {
    History,
    Statistics,
    LastSession,
    PackageTools,
}

impl HistorySubTab {
    const ALL: &'static [Self] = &[
        Self::History,
        Self::Statistics,
        Self::LastSession,
        Self::PackageTools,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::History => "Encode History",
            Self::Statistics => "Statistics",
            Self::LastSession => "Last Session",
            Self::PackageTools => "DCP / IMF Tools",
        }
    }
}

#[derive(Debug, Clone)]
pub enum HistoryEvent {
    RequeueFiles(Vec<PathBuf>),
    RequeueItems(Vec<SavedQueueItem>),
    RestoreSession(LastSessionSnapshot),
    DiscardSession,
    RevealPath(PathBuf),
    RelinkSourcePaths(Vec<(PathBuf, PathBuf)>),
    RemoveEntry(Uuid),
    ClearHistory,
    Close,
    /// The Encode Statistics period changed; the app persists it in settings.
    StatisticsPeriodChanged(StatisticsPeriod),
}

pub struct HistoryView {
    tab: HistorySubTab,
    embedded_tab: Option<HistorySubTab>,
    store: EncodeHistoryStore,
    last_session: Option<LastSessionSnapshot>,
    current_session_id: Uuid,
    expanded_entries: BTreeSet<Uuid>,
    /// Relinked replacement paths for missing files in History or Last Session.
    relinked_paths: BTreeMap<PathBuf, PathBuf>,
    /// Selected indices in Last Session (`(is_group, idx)` — all existing selected by default).
    session_deselected_items: BTreeSet<usize>,
    session_deselected_groups: BTreeSet<usize>,
    session_deselected_group_items: BTreeSet<(usize, usize)>,
    stats_period: StatisticsPeriod,
    stats_device_filter: Option<String>,
    outcome_filter: Option<EncodeOutcome>,
    show_all_history: bool,
    search_query: String,
    search_input: Entity<InputState>,
    dcp_report: Option<DcpValidationReport>,
    dcp_verify_hashes: bool,
    dcp_show_info: bool,
    dcp_progress: Option<(f32, String)>,
    dcp_cancel: Option<Arc<AtomicBool>>,
    imf_summary: Option<ImfPackageSummary>,
    imf_report: Option<ImfValidationReport>,
    imf_verify_hashes: bool,
    cinema_busy: bool,
    confirm_clear_history: bool,
    interrupted_banner_dismissed: bool,
    preset_options: amc_core::PresetOptions,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

impl HistoryView {
    pub fn new(
        store: EncodeHistoryStore,
        last_session: Option<LastSessionSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by filename, preset, group, or error…")
        });
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        Self {
            tab: HistorySubTab::History,
            embedded_tab: None,
            store,
            last_session,
            current_session_id: Uuid::new_v4(),
            expanded_entries: BTreeSet::new(),
            relinked_paths: BTreeMap::new(),
            session_deselected_items: BTreeSet::new(),
            session_deselected_groups: BTreeSet::new(),
            session_deselected_group_items: BTreeSet::new(),
            stats_period: StatisticsPeriod::Days30,
            stats_device_filter: None,
            outcome_filter: None,
            show_all_history: false,
            search_query: String::new(),
            search_input,
            dcp_report: None,
            dcp_verify_hashes: true,
            dcp_show_info: true,
            dcp_progress: None,
            dcp_cancel: None,
            imf_summary: None,
            imf_report: None,
            imf_verify_hashes: false,
            cinema_busy: false,
            confirm_clear_history: false,
            interrupted_banner_dismissed: false,
            preset_options: amc_core::PresetOptions::default(),
            notice: None,
            _subscriptions: vec![sub],
        }
    }

    pub fn set_preset_options(&mut self, options: amc_core::PresetOptions) {
        self.preset_options = options;
    }

    pub fn set_current_session_id(&mut self, id: Uuid) {
        self.current_session_id = id;
    }

    /// Restores the remembered Encode Statistics period.
    pub fn set_stats_period(&mut self, period: StatisticsPeriod) {
        self.stats_period = period;
    }

    pub fn open_last_session_tab(&mut self, cx: &mut Context<Self>) {
        self.embedded_tab = None;
        self.tab = HistorySubTab::LastSession;
        cx.notify();
    }

    /// Swift's "Validate DCP…" menu item: shows Package Tools and asks for a DCP folder.
    pub fn open_dcp_validator(&mut self, cx: &mut Context<Self>) {
        self.embedded_tab = None;
        self.tab = HistorySubTab::PackageTools;
        self.pick_and_validate_dcp(cx);
        cx.notify();
    }

    /// Switches between standalone full-page mode (`None`) and embedded Settings-tab mode (`Some(tab)`).
    pub fn set_embedded_tab(&mut self, embedded: Option<HistorySubTab>, cx: &mut Context<Self>) {
        self.embedded_tab = embedded;
        if let Some(t) = embedded {
            self.tab = t;
        }
        cx.notify();
    }

    pub fn sync_data(
        &mut self,
        store: EncodeHistoryStore,
        last_session: Option<LastSessionSnapshot>,
        cx: &mut Context<Self>,
    ) {
        self.store = store;
        self.last_session = last_session;
        self.session_deselected_items.clear();
        self.session_deselected_groups.clear();
        self.session_deselected_group_items.clear();
        cx.notify();
    }

    fn resolve_path(&self, original: &PathBuf) -> PathBuf {
        self.relinked_paths
            .get(original)
            .cloned()
            .unwrap_or_else(|| original.clone())
    }

    fn locate_missing_file(
        &mut self,
        missing_path: PathBuf,
        all_missing: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let fname = missing_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title(format!("Locate missing file: {fname}"))
                        .pick_file()
                })
                .await;
            let Some(located) = picked else { return };
            let siblings = relink_sibling_paths(&all_missing, &located);
            let _ = this.update(cx, |view, cx| {
                let mut pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
                view.relinked_paths.insert(missing_path.clone(), located.clone());
                pairs.push((missing_path.clone(), located.clone()));
                let mut sibling_count = 0usize;
                for (orig, found) in siblings {
                    if orig != missing_path {
                        sibling_count += 1;
                    }
                    pairs.push((orig.clone(), found.clone()));
                    view.relinked_paths.insert(orig, found);
                }
                cx.emit(HistoryEvent::RelinkSourcePaths(pairs));
                view.notice = Some(if sibling_count > 0 {
                    format!(
                        "Relinked {} and auto-matched {sibling_count} sibling file(s) in the same folder.",
                        located
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("file")
                    )
                } else {
                    format!("Relinked to {}", located.display())
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn requeue_entry(&self, entry: &EncodeHistoryEntry, cx: &mut Context<Self>) {
        let fallback_preset = amc_core::parse_preset_name(&entry.preset_name, &self.preset_options);
        if let Some(mut recipe) = entry.recipe.clone() {
            recipe.source_path = self.resolve_path(&recipe.source_path);
            if recipe.preset_override.is_none() {
                recipe.preset_override = fallback_preset;
            }
            if recipe.source_path.exists() {
                cx.emit(HistoryEvent::RequeueItems(vec![recipe]));
                return;
            }
        }
        let paths: Vec<PathBuf> = if !entry.source_paths.is_empty() {
            entry
                .source_paths
                .iter()
                .map(|p| self.resolve_path(p))
                .filter(|p| p.exists())
                .collect()
        } else {
            let p = self.resolve_path(&entry.source_path);
            if p.exists() { vec![p] } else { Vec::new() }
        };
        if !paths.is_empty() {
            if let Some(preset) = fallback_preset {
                let items: Vec<SavedQueueItem> = paths
                    .into_iter()
                    .map(|p| {
                        let mut item = amc_core::QueueItem::new(p);
                        item.preset_override = Some(preset);
                        SavedQueueItem::from_queue_item(&item)
                    })
                    .collect();
                cx.emit(HistoryEvent::RequeueItems(items));
            } else {
                cx.emit(HistoryEvent::RequeueFiles(paths));
            }
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = HistorySubTab::History;
        self.search_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
        });
        cx.notify();
    }

    fn export_history_file(&mut self, ext: &'static str, contents: String, cx: &mut Context<Self>) {
        self.export_named_file(format!("aagedal_encode_history.{ext}"), contents, cx);
    }

    fn export_named_file(&mut self, default_name: String, contents: String, cx: &mut Context<Self>) {
        let handle = cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_file_name(&default_name)
                        .save_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path_bg, contents) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.notice = Some(match res {
                        Ok(()) => format!("Exported to {}", path.display()),
                        Err(e) => format!("Export failed: {e}"),
                    });
                    cx.notify();
                });
            }
        });
        handle.detach();
    }

    fn validate_dcp_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.cinema_busy {
            return;
        }
        let target_dir = if dir.is_file() {
            dir.parent().map(PathBuf::from).unwrap_or(dir)
        } else {
            dir
        };
        let verify_hashes = self.dcp_verify_hashes;
        let cancel = Arc::new(AtomicBool::new(false));
        let shared_prog: Arc<Mutex<(f32, String)>> = Arc::new(Mutex::new((
            0.02,
            format!(
                "Validating DCP ({})…",
                target_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("folder")
            ),
        )));
        self.cinema_busy = true;
        self.dcp_cancel = Some(cancel.clone());
        self.dcp_progress = Some((0.02, "Starting DCP validation…".into()));
        self.notice = None;
        cx.notify();

        let prog_poll = shared_prog.clone();
        let cancel_bg = cancel.clone();
        cx.spawn(async move |this, cx| {
            let done_flag = Arc::new(AtomicBool::new(false));
            let done_poll = done_flag.clone();
            let bg = cx.background_executor().spawn(async move {
                let rep = validate_dcp_directory_with_progress(
                    &target_dir,
                    verify_hashes,
                    &cancel_bg,
                    |frac, msg| {
                        if let Ok(mut g) = shared_prog.lock() {
                            *g = (frac, msg);
                        }
                    },
                );
                done_flag.store(true, Ordering::Relaxed);
                rep
            });
            let this_poll = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                while !done_poll.load(Ordering::Relaxed) {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    let snap = prog_poll.lock().ok().map(|g| g.clone());
                    if let Some((f, m)) = snap
                        && this_poll
                            .update(cx, |view, cx| {
                                view.dcp_progress = Some((f, m));
                                cx.notify();
                            })
                            .is_err()
                    {
                        break;
                    }
                }
            });
            let report = bg.await;
            drop(poll_task);
            let _ = this.update(cx, |view, cx| {
                view.cinema_busy = false;
                view.dcp_cancel = None;
                view.dcp_progress = None;
                view.notice = Some(report.summary_line());
                view.dcp_report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_and_validate_dcp(&mut self, cx: &mut Context<Self>) {
        if self.cinema_busy {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select DCP Package Folder")
                        .pick_folder()
                })
                .await;
            let Some(dir) = picked else { return };
            let _ = this.update(cx, |view, cx| {
                view.validate_dcp_dir(dir, cx);
            });
        })
        .detach();
    }

    fn pick_and_inspect_imf(&mut self, cx: &mut Context<Self>) {
        if self.cinema_busy {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select IMF Package Folder")
                        .pick_folder()
                })
                .await;
            let Some(dir) = picked else { return };
            let _ = this.update(cx, |view, cx| {
                view.inspect_imf_dir(dir, cx);
            });
        })
        .detach();
    }

    fn inspect_imf_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.cinema_busy {
            return;
        }
        let verify_hashes = self.imf_verify_hashes;
        self.cinema_busy = true;
        self.notice = Some("Inspecting & validating IMF package…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (parsed, report) = cx
                .background_executor()
                .spawn(async move {
                    let summary = parse_imf_package(&dir);
                    let validation = validate_imf_package(&dir, verify_hashes);
                    (summary, validation)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.cinema_busy = false;
                let err_count = report
                    .issues
                    .iter()
                    .filter(|i| i.severity == DcpValidationSeverity::Error)
                    .count();
                let warn_count = report
                    .issues
                    .iter()
                    .filter(|i| i.severity == DcpValidationSeverity::Warning)
                    .count();
                view.imf_report = Some(report);
                match parsed {
                    Ok(summary) => {
                        view.notice = Some(format!(
                            "IMF '{}': {} essence file(s) · {} error(s), {} warning(s).",
                            summary.title,
                            summary.essence_files.len(),
                            err_count,
                            warn_count
                        ));
                        view.imf_summary = Some(summary);
                    }
                    Err(err) => {
                        view.notice = Some(format!(
                            "IMF parse error: {err} ({err_count} validation error(s))."
                        ));
                        view.imf_summary = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn filtered_entries(&self) -> Vec<&EncodeHistoryEntry> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.store
            .entries
            .iter()
            .filter(|e| {
                if let Some(out) = self.outcome_filter
                    && e.outcome != out
                {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                e.file_name().to_ascii_lowercase().contains(&q)
                    || e.preset_name.to_ascii_lowercase().contains(&q)
                    || e.group_name
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                    || e.error_message
                        .as_deref()
                        .is_some_and(|m| m.to_ascii_lowercase().contains(&q))
                    || e.output_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                    || e.machine_name
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                    || e.source_facts.as_ref().is_some_and(|f| {
                        f.video_codec
                            .as_deref()
                            .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                            || f.audio_codec
                                .as_deref()
                                .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                            || f.container
                                .as_deref()
                                .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                    })
                    || e.package_metadata
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    fn render_history_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.filtered_entries();
        let muted = cx.theme().muted_foreground;
        let card_bg = design::surface::CARD;

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .children(
                        [
                            (None, "All"),
                            (Some(EncodeOutcome::Succeeded), "Done"),
                            (Some(EncodeOutcome::Failed), "Failed"),
                            (Some(EncodeOutcome::Cancelled), "Cancelled"),
                            (Some(EncodeOutcome::Interrupted), "Interrupted"),
                        ]
                        .into_iter()
                        .map(|(flt, lbl)| {
                            let b = Button::new(SharedString::from(format!("hist-out-{lbl}")))
                                .xsmall()
                                .label(lbl);
                            let b = if self.outcome_filter == flt {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.outcome_filter = flt;
                                cx.notify();
                            }))
                        }),
                    )
                    .when(entries.len() > 150, |row| {
                        let total = entries.len();
                        let showing_all = self.show_all_history;
                        row.child(
                            Button::new("hist-show-all-toggle")
                                .outline()
                                .xsmall()
                                .label(if showing_all {
                                    "Show First 150".to_string()
                                } else {
                                    format!("Show All ({total})")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_all_history = !this.show_all_history;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.search_input).small()))
                    .child(
                        Button::new("hist-exp-json")
                            .label("Export JSON")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let json = this.store.export_json();
                                this.export_history_file("json", json, cx);
                            })),
                    )
                    .child(
                        Button::new("hist-exp-csv")
                            .label("Export CSV")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let csv = this.store.export_csv();
                                this.export_history_file("csv", csv, cx);
                            })),
                    )
                    .child(if self.confirm_clear_history {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("hist-clear-confirm")
                                    .label("Confirm Clear All")
                                    .xsmall()
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_clear_history = false;
                                        cx.emit(HistoryEvent::ClearHistory);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("hist-clear-cancel")
                                    .label("Cancel")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_clear_history = false;
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                    } else {
                        Button::new("hist-clear")
                            .label("Clear All")
                            .xsmall()
                            .danger()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_clear_history = true;
                                cx.notify();
                            }))
                            .into_any_element()
                    }),
            )
            .when(!self.show_all_history && entries.len() > 150, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!(
                            "Showing most recent 150 of {} matching encodes (export JSON/CSV for full log).",
                            entries.len()
                        )),
                )
            })
            .when(entries.is_empty(), |el| {
                el.child(
                    div()
                        .p_6()
                        .rounded(px(8.0))
                        .bg(card_bg)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .shadow(design::shadow::card())
                        .text_sm()
                        .text_color(muted)
                        .child("No encode history entries match yet. Completed conversions are recorded automatically."),
                )
            })
            // Interrupted-session notice banner (Swift EncodeHistoryOverlay.interruptedNotice)
            .when(
                !self.interrupted_banner_dismissed
                    && entries
                        .iter()
                        .any(|e| e.outcome == EncodeOutcome::Interrupted),
                |el| {
                    let interrupted_entries: Vec<EncodeHistoryEntry> = entries
                        .iter()
                        .filter(|e| e.outcome == EncodeOutcome::Interrupted)
                        .map(|e| (*e).clone())
                        .collect();
                    let cnt = interrupted_entries.len();
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::MD)
                            .bg(rgba(0xf59e0b1a))
                            .border(design::HAIRLINE)
                            .border_color(rgba(0xf59e0b55))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xfcd34d))
                                    .child(format!(
                                        "{cnt} encode(s) were interrupted by an unexpected exit."
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new("hist-requeue-interrupted")
                                            .label("Re-queue Interrupted")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let mut recipes = Vec::new();
                                                let mut raw_paths = Vec::new();
                                                for e in &interrupted_entries {
                                                    if let Some(mut r) = e.recipe.clone() {
                                                        r.source_path = this.resolve_path(&r.source_path);
                                                        if r.source_path.exists() {
                                                            recipes.push(r);
                                                        }
                                                    } else {
                                                        let p = this.resolve_path(&e.source_path);
                                                        if p.exists() {
                                                            raw_paths.push(p);
                                                        }
                                                    }
                                                }
                                                if !recipes.is_empty() {
                                                    cx.emit(HistoryEvent::RequeueItems(recipes));
                                                }
                                                if !raw_paths.is_empty() {
                                                    cx.emit(HistoryEvent::RequeueFiles(raw_paths));
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("hist-dismiss-interrupted")
                                            .label("Dismiss")
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.interrupted_banner_dismissed = true;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                },
            )
            // Session-grouped history rows with expandable details & missing-file relinking
            .children({
                let all_missing_sources: Vec<PathBuf> = entries
                    .iter()
                    .map(|e| e.source_path.clone())
                    .filter(|p| !crate::cached_path_exists(&self.resolve_path(p)))
                    .collect();

                // Group consecutive entries by session_id (or UTC date when session_id is None)
                let mut sessions: Vec<(String, bool, Vec<EncodeHistoryEntry>)> = Vec::new();
                let limit = if self.show_all_history { usize::MAX } else { 150 };
                for e in entries.into_iter().take(limit) {
                    let is_current = e.session_id == Some(self.current_session_id);
                    let key = if is_current {
                        "Current Session".to_string()
                    } else if let Some(sid) = e.session_id {
                        let ts = format_utc_timestamp(e.timestamp_utc);
                        format!("Session · {ts} ({})", &sid.to_string()[..6])
                    } else {
                        let day = format_utc_timestamp(e.timestamp_utc);
                        format!("Day · {}", day.get(..10).unwrap_or("Earlier"))
                    };
                    if let Some(last) = sessions.last_mut()
                        && last.0 == key
                    {
                        last.2.push(e.clone());
                    } else {
                        sessions.push((key, is_current, vec![e.clone()]));
                    }
                }

                let mut global_idx = 0usize;
                sessions.into_iter().enumerate().map(move |(sidx, (sess_label, is_current, sess_entries))| {
                    let has_interrupted = sess_entries
                        .iter()
                        .any(|e| e.outcome == EncodeOutcome::Interrupted);
                    let sess_for_requeue = sess_entries.clone();
                    let sess_count = sess_entries.len();

                    let row_elements: Vec<AnyElement> = sess_entries
                        .into_iter()
                        .map(|e| {
                            let idx = global_idx;
                            global_idx += 1;
                            let id = e.id;
                            let entry_clone = e.clone();
                            let resolved_src = self.resolve_path(&e.source_path);
                            let src_exists = crate::cached_path_exists(&resolved_src);
                            let out_opt = e.output_path.clone();
                            let out_exists = out_opt
                                .as_ref()
                                .is_some_and(|p| crate::cached_path_exists(p));
                            let is_expanded = self.expanded_entries.contains(&id);
                            let status_color = match e.outcome {
                                EncodeOutcome::Succeeded => rgb(0x4ade80),
                                EncodeOutcome::Failed => rgb(0xf87171),
                                EncodeOutcome::Cancelled => rgb(0xfbbf24),
                                EncodeOutcome::Interrupted => rgb(0xfb923c),
                            };
                            let ratio_txt = e
                                .size_ratio()
                                .map(|r| format!("{:.0}% of source", r * 100.0))
                                .unwrap_or_default();
                            let speed_txt = e
                                .speed_factor()
                                .map(|s| format!("{s:.2}x"))
                                .unwrap_or_else(|| format!("{:.1}s", e.encode_duration_secs));
                            let missing_for_locate = e.source_path.clone();
                            let all_missing_cl = all_missing_sources.clone();
                            let src_for_reveal = resolved_src.clone();
                            let facts_line = e
                                .source_facts
                                .as_ref()
                                .map(|f| f.summary_line())
                                .filter(|s| !s.is_empty());
                            let recipe_lines = e
                                .recipe
                                .as_ref()
                                .map(|r| r.summary_lines())
                                .unwrap_or_default();

                            div()
                                .id(("hist-row", idx))
                                .rounded(px(8.0))
                                .bg(card_bg)
                                .border(design::HAIRLINE)
                                .border_color(if is_expanded {
                                    design::ring::SELECTED
                                } else {
                                    design::ring::DEFAULT
                                })
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .id(("hist-row-hdr", idx))
                                        .px_3()
                                        .py_2()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.expanded_entries.remove(&id) {
                                                this.expanded_entries.insert(id);
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .flex_wrap()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(muted)
                                                                .child(if is_expanded {
                                                                    "▾"
                                                                } else {
                                                                    "▸"
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .px_2()
                                                                .py(px(1.0))
                                                                .rounded(px(4.0))
                                                                .bg(rgba(0xffffff10))
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(status_color)
                                                                .child(e.outcome.label()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .truncate()
                                                                .child(e.file_name()),
                                                        )
                                                        .child(
                                                            div()
                                                                .px_2()
                                                                .py(px(1.0))
                                                                .rounded(px(4.0))
                                                                .bg(rgba(0x3b82f622))
                                                                .text_xs()
                                                                .text_color(rgb(0x93c5fd))
                                                                .child(e.preset_name.clone()),
                                                        )
                                                        .when_some(
                                                            e.group_name.clone().filter(|g| !g.trim().is_empty()),
                                                            |el, group| {
                                                                el.child(
                                                                    div()
                                                                        .px_2()
                                                                        .py(px(1.0))
                                                                        .rounded(px(4.0))
                                                                        .bg(rgba(0xa855f722))
                                                                        .text_xs()
                                                                        .text_color(rgb(0xd8b4fe))
                                                                        .truncate()
                                                                        .child(group),
                                                                )
                                                            },
                                                        )
                                                        .when(!src_exists, |el| {
                                                            el.child(
                                                                div()
                                                                    .px_1p5()
                                                                    .py(px(1.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(rgba(0xf59e0b22))
                                                                    .text_xs()
                                                                    .text_color(rgb(0xfcd34d))
                                                                    .child("Source Missing"),
                                                            )
                                                        })
                                                        .when_some(e.machine_name.clone(), |el, host| {
                                                            el.child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child(format!("· {host}")),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .child(format!(
                                                            "{} · {} → {} {} · {}",
                                                            format_utc_timestamp(e.timestamp_utc),
                                                            format_bytes(e.input_size_bytes),
                                                            format_bytes(e.output_size_bytes),
                                                            ratio_txt,
                                                            speed_txt,
                                                        )),
                                                )
                                                .when_some(e.error_message.clone(), |el, err| {
                                                    el.child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0xfca5a5))
                                                            .truncate()
                                                            .child(err),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .when(!src_exists, |el| {
                                                    el.child(
                                                        Button::new(("hist-locate", idx))
                                                            .label("Locate…")
                                                            .xsmall()
                                                            .outline()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.locate_missing_file(
                                                                        missing_for_locate.clone(),
                                                                        all_missing_cl.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    Button::new(("hist-requeue", idx))
                                                        .label(if e.recipe.is_some() {
                                                            "Re-queue Recipe"
                                                        } else {
                                                            "Re-queue"
                                                        })
                                                        .xsmall()
                                                        .ghost()
                                                        .disabled(!src_exists)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.requeue_entry(&entry_clone, cx);
                                                            },
                                                        )),
                                                )
                                                .when_some(out_opt.clone(), |el, out_path| {
                                                    el.child(
                                                        Button::new(("hist-reveal", idx))
                                                            .label("Output")
                                                            .xsmall()
                                                            .ghost()
                                                            .disabled(!out_exists)
                                                            .on_click(cx.listener(
                                                                move |_, _, _, cx| {
                                                                    cx.emit(
                                                                        HistoryEvent::RevealPath(
                                                                            out_path.clone(),
                                                                        ),
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    Button::new(("hist-del", idx))
                                                        .label("✕")
                                                        .xsmall()
                                                        .ghost()
                                                        .on_click(cx.listener(
                                                            move |_, _, _, cx| {
                                                                cx.emit(HistoryEvent::RemoveEntry(
                                                                    id,
                                                                ));
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                // Expandable details drawer (Swift EncodeHistoryOverlay.recordDetails)
                                .when(is_expanded, |el| {
                                    el.child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .bg(design::surface::SUBSURFACE)
                                            .border_t(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .text_xs()
                                            .when_some(facts_line, |el, fl| {
                                                el.child(
                                                    div()
                                                        .text_color(rgb(0x93c5fd))
                                                        .child(format!("Source: {fl}")),
                                                )
                                            })
                                            .when(!recipe_lines.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_color(rgb(0xc4b5fd))
                                                        .child(format!(
                                                            "Recipe: {}",
                                                            recipe_lines.join(" · ")
                                                        )),
                                                )
                                            })
                                            .when_some(e.package_metadata.clone(), |el, pm| {
                                                el.child(
                                                    div()
                                                        .text_color(muted)
                                                        .child(format!("Package: {pm}")),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_color(muted)
                                                            .truncate()
                                                            .child(format!(
                                                                "Input: {}",
                                                                resolved_src.display()
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("hist-show-src", idx))
                                                            .label("Show Source")
                                                            .xsmall()
                                                            .ghost()
                                                            .disabled(!src_exists)
                                                            .on_click(cx.listener(
                                                                move |_, _, _, cx| {
                                                                    cx.emit(
                                                                        HistoryEvent::RevealPath(
                                                                            src_for_reveal.clone(),
                                                                        ),
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            )
                                            .when_some(out_opt, |el, out_p| {
                                                el.child(
                                                    div()
                                                        .text_color(muted)
                                                        .truncate()
                                                        .child(format!(
                                                            "Output: {}{}",
                                                            out_p.display(),
                                                            if out_exists { "" } else { " (deleted)" }
                                                        )),
                                                )
                                            }),
                                    )
                                })
                                .into_any_element()
                        })
                        .collect();

                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .px_1()
                                .pt_1()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_current {
                                                    Hsla::from(rgb(0x93c5fd))
                                                } else {
                                                    muted
                                                })
                                                .child(format!("{sess_label} ({sess_count})")),
                                        )
                                        .when(has_interrupted, |el| {
                                            el.child(
                                                div()
                                                    .px_1p5()
                                                    .py(px(1.0))
                                                    .rounded(design::radius::XS)
                                                    .bg(rgba(0xf9731622))
                                                    .text_xs()
                                                    .text_color(rgb(0xfb923c))
                                                    .child("Unexpected exit"),
                                            )
                                        }),
                                )
                                .child(
                                    Button::new(("hist-sess-requeue", sidx))
                                        .label("Re-queue Session")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let mut recipes = Vec::new();
                                            let mut raw = Vec::new();
                                            for e in &sess_for_requeue {
                                                if let Some(mut r) = e.recipe.clone() {
                                                    r.source_path = this.resolve_path(&r.source_path);
                                                    if r.source_path.exists() {
                                                        recipes.push(r);
                                                    }
                                                } else {
                                                    let p = this.resolve_path(&e.source_path);
                                                    if p.exists() {
                                                        raw.push(p);
                                                    }
                                                }
                                            }
                                            if !recipes.is_empty() {
                                                cx.emit(HistoryEvent::RequeueItems(recipes));
                                            }
                                            if !raw.is_empty() {
                                                cx.emit(HistoryEvent::RequeueFiles(raw));
                                            }
                                        })),
                                ),
                        )
                        .children(row_elements)
                })
            })
            .into_any_element()
    }

    fn render_statistics_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let stats = self
            .store
            .statistics_filtered(self.stats_period, self.stats_device_filter.as_deref());
        let devices = self.store.distinct_devices();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let card_bg = design::surface::CARD;

        let saved = stats.net_bytes_saved();
        let saved_label = if saved >= 0 {
            format!(
                "{} ({:.1}%)",
                format_bytes(saved as u64),
                stats.savings_percent().unwrap_or(0.0)
            )
        } else {
            format!("+{}", format_bytes((-saved) as u64))
        };
        let speed_label = stats
            .average_speed_factor()
            .map(|s| format!("{s:.2}x realtime"))
            .unwrap_or_else(|| "—".into());

        let max_preset_count = stats
            .by_preset
            .iter()
            .map(|r| r.count)
            .max()
            .unwrap_or(1)
            .max(1);
        let max_bucket = stats
            .timeline
            .iter()
            .map(|b| b.total())
            .max()
            .unwrap_or(1)
            .max(1);

        let mut jobs_sub = if stats.interrupted_jobs > 0 {
            format!(
                "{} done · {} fail · {} cancel · {} interrupted",
                stats.succeeded_jobs,
                stats.failed_jobs,
                stats.cancelled_jobs,
                stats.interrupted_jobs
            )
        } else {
            format!(
                "{} done · {} failed · {} cancelled",
                stats.succeeded_jobs, stats.failed_jobs, stats.cancelled_jobs
            )
        };
        if stats.unexpected_exits > 0 {
            jobs_sub.push_str(&format!(" · {} unexpected exit(s)", stats.unexpected_exits));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            // Top bar: title + export actions
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!(
                                "Encoding Statistics · {}",
                                self.stats_period.label()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("stats-export-encodes-csv")
                                    .label("Encodes CSV")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let csv = this.store.export_csv_filtered(
                                            this.stats_period,
                                            this.stats_device_filter.as_deref(),
                                        );
                                        this.export_history_file("csv", csv, cx);
                                    })),
                            )
                            .child(
                                Button::new("stats-export-summary-csv")
                                    .label("Summary CSV")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let csv = this.store.export_summary_csv_filtered(
                                            this.stats_period,
                                            this.stats_device_filter.as_deref(),
                                        );
                                        this.export_history_file("csv", csv, cx);
                                    })),
                            )
                            .child(
                                Button::new("stats-export-html")
                                    .label("HTML / PDF Report")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let html = this.store.export_report_html_filtered(
                                            this.stats_period,
                                            this.stats_device_filter.as_deref(),
                                        );
                                        this.export_history_file("html", html, cx);
                                    })),
                            )
                            .child(
                                Button::new("stats-export-md")
                                    .label("Markdown")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let md = this.store.export_markdown_report_filtered(
                                            this.stats_period,
                                            this.stats_device_filter.as_deref(),
                                        );
                                        this.export_history_file("md", md, cx);
                                    })),
                            ),
                    ),
            )
            // Period filter + Device filter bar
            .child(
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
                            .children(StatisticsPeriod::ALL.iter().enumerate().map(|(i, &p)| {
                                let active = self.stats_period == p;
                                let btn = Button::new(("stats-period", i))
                                    .xsmall()
                                    .label(p.label());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if this.stats_period != p {
                                        this.stats_period = p;
                                        cx.emit(HistoryEvent::StatisticsPeriodChanged(p));
                                    }
                                    cx.notify();
                                }))
                            })),
                    )
                    .when(devices.len() > 1, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let active = self.stats_device_filter.is_none();
                                    let btn = Button::new("stats-dev-all")
                                        .xsmall()
                                        .label("All Devices");
                                    let btn = if active { btn.primary() } else { btn.ghost() };
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.stats_device_filter = None;
                                        cx.notify();
                                    }))
                                })
                                .children(devices.iter().enumerate().map(|(i, dev)| {
                                    let active = self.stats_device_filter.as_deref() == Some(dev.as_str());
                                    let dev_cl = dev.clone();
                                    let btn = Button::new(("stats-dev", i))
                                        .xsmall()
                                        .label(dev.clone());
                                    let btn = if active { btn.primary() } else { btn.ghost() };
                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                        this.stats_device_filter = Some(dev_cl.clone());
                                        cx.notify();
                                    }))
                                })),
                        )
                    }),
            )
            // Summary metric cards
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(stat_card(
                        "Total Encodes",
                        format!("{}", stats.total_jobs),
                        jobs_sub,
                        border,
                        muted,
                    ))
                    .child(stat_card(
                        "Space Saved",
                        saved_label,
                        format!(
                            "{} in → {} out",
                            format_bytes(stats.total_input_bytes),
                            format_bytes(stats.total_output_bytes)
                        ),
                        border,
                        muted,
                    ))
                    .child(stat_card(
                        "Average Speed",
                        speed_label,
                        format!(
                            "{} encoded in {}",
                            format_duration(stats.total_media_duration_secs),
                            format_duration(stats.total_encode_duration_secs)
                        ),
                        border,
                        muted,
                    )),
            )
            // Stacked Encodes-Over-Time Bar Chart (Swift EncodeStatisticsChart)
            .when(!stats.timeline.is_empty(), |el| {
                el.child(
                    div()
                        .p_4()
                        .rounded(px(8.0))
                        .bg(card_bg)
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
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(muted)
                                        .child("ENCODES OVER TIME"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .text_xs()
                                        .child(div().text_color(rgb(0x4ade80)).child("■ Done"))
                                        .child(div().text_color(rgb(0xf87171)).child("■ Failed"))
                                        .child(div().text_color(rgb(0xfbbf24)).child("■ Other")),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(108.0))
                                .pt_2()
                                .flex()
                                .items_end()
                                .gap_1()
                                .children(stats.timeline.iter().map(|b| {
                                    let scale = 78.0 / max_bucket as f32;
                                    let h_ok = (b.succeeded as f32 * scale).max(if b.succeeded > 0 { 3.0 } else { 0.0 });
                                    let h_fail = (b.failed as f32 * scale).max(if b.failed > 0 { 3.0 } else { 0.0 });
                                    let h_oth = (b.other as f32 * scale).max(if b.other > 0 { 3.0 } else { 0.0 });
                                    let short_lbl = b
                                        .label
                                        .get(5..)
                                        .unwrap_or(&b.label)
                                        .to_string();
                                    div()
                                        .flex_1()
                                        .min_w(px(14.0))
                                        .h_full()
                                        .flex()
                                        .flex_col()
                                        .justify_end()
                                        .items_center()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .w_full()
                                                .max_w(px(28.0))
                                                .flex()
                                                .flex_col()
                                                .justify_end()
                                                .rounded(px(3.0))
                                                .overflow_hidden()
                                                .when(h_oth > 0.0, |el| {
                                                    el.child(div().w_full().h(px(h_oth)).bg(rgb(0xfbbf24)))
                                                })
                                                .when(h_fail > 0.0, |el| {
                                                    el.child(div().w_full().h(px(h_fail)).bg(rgb(0xf87171)))
                                                })
                                                .when(h_ok > 0.0, |el| {
                                                    el.child(div().w_full().h(px(h_ok)).bg(rgb(0x4ade80)))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .truncate()
                                                .child(short_lbl),
                                        )
                                })),
                        ),
                )
            })
            // Preset Breakdown
            .child(
                div()
                    .p_4()
                    .rounded(px(8.0))
                    .bg(card_bg)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("TOP PRESETS"),
                    )
                    .when(stats.by_preset.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("No completed encodes in this period."),
                        )
                    })
                    .children(stats.by_preset.iter().map(|row| {
                        let frac = (row.count as f32 / max_preset_count as f32).clamp(0.05, 1.0);
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_xs()
                                    .child(row.preset_name.clone())
                                    .child(
                                        div().text_color(muted).child(format!(
                                            "{} file(s) · {} → {}",
                                            row.count,
                                            format_bytes(row.input_bytes),
                                            format_bytes(row.output_bytes)
                                        )),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.0))
                                    .rounded(px(3.0))
                                    .bg(rgba(0xffffff12))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(frac))
                                            .rounded(px(3.0))
                                            .bg(rgb(0x3b82f6)),
                                    ),
                            )
                    })),
            )
            // Multi-Category Rankings grid (Top Video Codecs, Containers, Resolutions, Devices)
            .when(
                !stats.by_video_codec.is_empty()
                    || !stats.by_container.is_empty()
                    || !stats.by_resolution.is_empty()
                    || stats.by_device.len() > 1,
                |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .when(!stats.by_video_codec.is_empty(), |el| {
                                el.child(category_rank_card(
                                    "TOP SOURCE CODECS",
                                    &stats.by_video_codec,
                                    rgb(0x38bdf8),
                                    muted,
                                ))
                            })
                            .when(!stats.by_container.is_empty(), |el| {
                                el.child(category_rank_card(
                                    "TOP CONTAINERS",
                                    &stats.by_container,
                                    rgb(0xa78bfa),
                                    muted,
                                ))
                            })
                            .when(!stats.by_resolution.is_empty(), |el| {
                                el.child(category_rank_card(
                                    "TOP RESOLUTIONS",
                                    &stats.by_resolution,
                                    rgb(0x34d399),
                                    muted,
                                ))
                            })
                            .when(stats.by_device.len() > 1, |el| {
                                el.child(category_rank_card(
                                    "ENCODES BY MACHINE",
                                    &stats.by_device,
                                    rgb(0xfbbf24),
                                    muted,
                                ))
                            }),
                    )
                },
            )
            .into_any_element()
    }

    fn render_last_session_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let card_bg = design::surface::CARD;

        let Some(snap) = self.last_session.clone() else {
            return div()
                .p_6()
                .rounded(px(8.0))
                .bg(card_bg)
                .border(design::HAIRLINE)
                .border_color(design::ring::DEFAULT)
                .shadow(design::shadow::card())
                .text_sm()
                .text_color(muted)
                .child("No saved queue session yet. Adding clips automatically saves your session for one-click restore.")
                .into_any_element();
        };

        // Gather all missing paths across items and groups for sibling auto-relink
        let all_missing: Vec<PathBuf> = snap
            .items
            .iter()
            .chain(snap.groups.iter().flat_map(|g| g.items.iter()))
            .map(|i| i.source_path.clone())
            .filter(|p| !crate::cached_path_exists(&self.resolve_path(p)))
            .collect();

        // Build filtered snapshot honoring per-item & per-group selection + relinked paths
        let (kept_items, selected_items): (Vec<usize>, Vec<SavedQueueItem>) = snap
            .items
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.session_deselected_items.contains(i))
            .filter_map(|(i, item)| {
                let mut cloned = item.clone();
                cloned.source_path = self.resolve_path(&cloned.source_path);
                crate::cached_path_exists(&cloned.source_path).then_some((i, cloned))
            })
            .unzip();
        let (kept_groups, selected_groups): (Vec<usize>, Vec<SavedEncodingGroup>) = snap
            .groups
            .iter()
            .enumerate()
            .filter(|(gi, _)| !self.session_deselected_groups.contains(gi))
            .filter_map(|(gi, g)| {
                let items: Vec<SavedQueueItem> = g
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(ci, _)| !self.session_deselected_group_items.contains(&(gi, *ci)))
                    .filter_map(|(_, it)| {
                        let mut cloned = it.clone();
                        cloned.source_path = self.resolve_path(&cloned.source_path);
                        crate::cached_path_exists(&cloned.source_path).then_some(cloned)
                    })
                    .collect();
                if items.is_empty() {
                    None
                } else {
                    Some((
                        gi,
                        SavedEncodingGroup {
                            items,
                            ..g.clone()
                        },
                    ))
                }
            })
            .unzip();

        let total_clips = snap.total_clip_count();
        let selected_clip_count = selected_items.len()
            + selected_groups.iter().map(|g| g.items.len()).sum::<usize>();
        // Dropped files whose P2 clips weren't prepared before the app quit; they're added
        // with any restore.
        let pending_imports = snap
            .pending_imports
            .iter()
            .filter(|p| crate::cached_path_exists(p))
            .count();
        let restore_snap = LastSessionSnapshot {
            saved_at_utc: snap.saved_at_utc,
            selected_preset: snap.selected_preset,
            items: selected_items,
            groups: selected_groups,
            order: amc_core::queue_order::remap_saved_queue_slots(
                &snap.order,
                &kept_items,
                &kept_groups,
            ),
            pending_imports: snap.pending_imports.clone(),
        };
        let item_count = snap.items.len();
        let group_count = snap.groups.len();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .p_4()
                    .rounded(px(8.0))
                    .bg(card_bg)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!(
                                        "Last Saved Queue ({total_clips} clip(s) across {item_count} item(s) & {group_count} group(s))"
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!(
                                        "Saved at {} UTC · Preset: {} · {} missing{}",
                                        format_utc_timestamp(snap.saved_at_utc),
                                        snap.selected_preset
                                            .map(|p| p.display_name())
                                            .unwrap_or("Default"),
                                        all_missing.len(),
                                        if pending_imports > 0 {
                                            format!(
                                                " · {pending_imports} P2 card file(s) still to prepare"
                                            )
                                        } else {
                                            String::new()
                                        }
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("session-sel-all")
                                    .label("Select All")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.session_deselected_items.clear();
                                        this.session_deselected_groups.clear();
                                        this.session_deselected_group_items.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("session-sel-none")
                                    .label("None")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.session_deselected_items = (0..item_count).collect();
                                        this.session_deselected_groups = (0..group_count).collect();
                                        this.session_deselected_group_items.clear();
                                        if let Some(snap) = &this.last_session {
                                            for (gi, g) in snap.groups.iter().enumerate() {
                                                for ci in 0..g.items.len() {
                                                    this.session_deselected_group_items
                                                        .insert((gi, ci));
                                                }
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("discard-session-btn")
                                    .label("Discard")
                                    .xsmall()
                                    .danger()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(HistoryEvent::DiscardSession);
                                    })),
                            )
                            .child(
                                Button::new("restore-session-btn")
                                    .label(format!("Restore Selected ({selected_clip_count})"))
                                    .small()
                                    .primary()
                                    .disabled(selected_clip_count == 0 && pending_imports == 0)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(HistoryEvent::RestoreSession(restore_snap.clone()));
                                    })),
                            ),
                    ),
            )
            // Saved Encoding Groups section (previously omitted!)
            .when(!snap.groups.is_empty(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(format!("ENCODING GROUPS ({})", snap.groups.len())),
                )
                .children(snap.groups.iter().enumerate().map(|(gi, grp)| {
                    let is_checked = !self.session_deselected_groups.contains(&gi);
                    let avail = grp
                        .items
                        .iter()
                        .filter(|it| crate::cached_path_exists(&self.resolve_path(&it.source_path)))
                        .count();
                    let all_missing_cl = all_missing.clone();
                    div()
                        .id(("sess-grp", gi))
                        .p_3()
                        .rounded(px(8.0))
                        .bg(design::surface::GROUP_CARD)
                        .border(design::HAIRLINE)
                        .border_color(if is_checked {
                            design::ring::ACCENT_SUBTLE
                        } else {
                            design::ring::DEFAULT
                        })
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Button::new(("sess-grp-chk", gi))
                                                .xsmall()
                                                .ghost()
                                                .label(if is_checked { "☑" } else { "☐" })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.session_deselected_groups.remove(&gi) {
                                                        this.session_deselected_groups.insert(gi);
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0xf8fafc))
                                                .child(grp.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(format!(
                                                    "{avail}/{} clips · {}",
                                                    grp.items.len(),
                                                    if grp.concat_enabled { "Merge" } else { "Separate" }
                                                )),
                                        ),
                                )
                                .when_some(grp.preset, |el, p| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x93c5fd))
                                            .child(p.display_name()),
                                    )
                                }),
                        )
                        .children(grp.items.iter().enumerate().map(|(ci, child)| {
                            let resolved = self.resolve_path(&child.source_path);
                            let exists = crate::cached_path_exists(&resolved);
                            let orig = child.source_path.clone();
                            let am = all_missing_cl.clone();
                            let name = resolved
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Clip")
                                .to_string();
                            let child_checked = is_checked
                                && !self.session_deselected_group_items.contains(&(gi, ci));
                            div()
                                .pl_6()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .min_w_0()
                                        .child(
                                            Button::new(("sess-grp-item-chk", gi * 1000 + ci))
                                                .xsmall()
                                                .ghost()
                                                .disabled(!is_checked)
                                                .label(if child_checked { "☑" } else { "☐" })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this
                                                        .session_deselected_group_items
                                                        .remove(&(gi, ci))
                                                    {
                                                        this.session_deselected_group_items
                                                            .insert((gi, ci));
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .text_color(if exists {
                                                    rgb(0xd4d4d8)
                                                } else {
                                                    rgb(0xf87171)
                                                })
                                                .truncate()
                                                .child(if exists {
                                                    name
                                                } else {
                                                    format!("{name} (missing)")
                                                }),
                                        ),
                                )
                                .when(!exists, |el| {
                                    el.child(
                                        Button::new(("sess-grp-loc", gi * 1000 + ci))
                                            .label("Locate…")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.locate_missing_file(
                                                    orig.clone(),
                                                    am.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                        }))
                }))
            })
            // Standalone Queue Items section
            .when(!snap.items.is_empty(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(format!("QUEUE ITEMS ({})", snap.items.len())),
                )
                .children(snap.items.iter().enumerate().map(|(i, item)| {
                    let resolved = self.resolve_path(&item.source_path);
                    let exists = crate::cached_path_exists(&resolved);
                    let is_checked = !self.session_deselected_items.contains(&i);
                    let orig = item.source_path.clone();
                    let all_missing_cl = all_missing.clone();
                    let name = resolved
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Untitled")
                        .to_string();
                    let tags = item.summary_lines();
                    div()
                        .id(("sess-item", i))
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(card_bg)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .shadow(design::shadow::card())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    Button::new(("sess-item-chk", i))
                                        .xsmall()
                                        .ghost()
                                        .label(if is_checked { "☑" } else { "☐" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.session_deselected_items.remove(&i) {
                                                this.session_deselected_items.insert(i);
                                            }
                                            cx.notify();
                                        })),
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
                                                .text_color(if exists {
                                                    rgb(0xf8fafc)
                                                } else {
                                                    rgb(0xf87171)
                                                })
                                                .truncate()
                                                .child(if exists {
                                                    name
                                                } else {
                                                    format!("{name} (missing)")
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .truncate()
                                                .child(resolved.display().to_string()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(!tags.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x93c5fd))
                                            .child(tags.join(" · ")),
                                    )
                                })
                                .when(!exists, |el| {
                                    el.child(
                                        Button::new(("sess-item-loc", i))
                                            .label("Locate…")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.locate_missing_file(
                                                    orig.clone(),
                                                    all_missing_cl.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        )
                }))
            })
            .into_any_element()
    }

    fn render_package_tools_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let card_bg = design::surface::CARD;

        div()
            .flex()
            .flex_col()
            .gap_4()
            // DCP Validator Card (supports folder picker + drag-and-drop of DCP folder or ASSETMAP/CPL)
            .child(
                div()
                    .p_4()
                    .rounded(px(8.0))
                    .bg(card_bg)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        if let Some(first) = paths.paths().first().cloned() {
                            this.validate_dcp_dir(first, cx);
                        }
                    }))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("SMPTE / Interop DCP Validator"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Drop a DCP folder / ASSETMAP here or browse to verify VOLINDEX, ASSETMAP, PKL, CPL, sizes & SHA-1 digests."),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("dcp-hash-toggle")
                                            .label(if self.dcp_verify_hashes {
                                                "SHA-1: On"
                                            } else {
                                                "SHA-1: Off"
                                            })
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dcp_verify_hashes = !this.dcp_verify_hashes;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("dcp-info-toggle")
                                            .label(if self.dcp_show_info {
                                                "Info: Shown"
                                            } else {
                                                "Info: Hidden"
                                            })
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dcp_show_info = !this.dcp_show_info;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("dcp-validate-btn")
                                            .label("Validate DCP Folder…")
                                            .small()
                                            .primary()
                                            .disabled(self.cinema_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_and_validate_dcp(cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.dcp_progress.clone(), |el, (frac, status_msg)| {
                        el.child(
                            div()
                                .p_2p5()
                                .rounded(px(6.0))
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(format!("{status_msg} ({:.0}%)", frac * 100.0)),
                                        )
                                        .child(Progress::new("dcp-val-prog").value(frac * 100.0)),
                                )
                                .child(
                                    Button::new("dcp-val-cancel")
                                        .danger()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(flag) = &this.dcp_cancel {
                                                flag.store(true, Ordering::Relaxed);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when_some(self.dcp_report.clone(), |el, report| {
                        let valid = report.is_valid();
                        let text_export = report.to_plain_text();
                        let text_copy = text_export.clone();
                        let report_dir = report.directory.clone();
                        let show_info = self.dcp_show_info;
                        let mut sorted_issues = report.issues.clone();
                        sorted_issues.sort_by_key(|i| i.severity);
                        el.child(
                            div()
                                .p_3()
                                .rounded(px(6.0))
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(if valid { rgb(0x22c55e) } else { rgb(0xef4444) })
                                .shadow(design::shadow::well_inset())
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
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if valid {
                                                    rgb(0x4ade80)
                                                } else {
                                                    rgb(0xf87171)
                                                })
                                                .child(format!(
                                                    "{} — {}",
                                                    if valid { "PASS" } else { "FAILED" },
                                                    report.summary_line()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    Button::new("dcp-revalidate")
                                                        .label("Validate Again")
                                                        .xsmall()
                                                        .ghost()
                                                        .disabled(self.cinema_busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.validate_dcp_dir(
                                                                    report_dir.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new("dcp-copy-report")
                                                        .label("Copy Report")
                                                        .xsmall()
                                                        .ghost()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        text_copy.clone(),
                                                                    ),
                                                                );
                                                                this.notice = Some(
                                                                    "Copied DCP validation report to clipboard."
                                                                        .into(),
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new("dcp-export-report")
                                                        .label("Save Report")
                                                        .xsmall()
                                                        .ghost()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.export_named_file(
                                                                    "dcp_validation_report.txt"
                                                                        .into(),
                                                                    text_export.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .children(report.compositions.iter().map(|c| {
                                    let pic = c
                                        .picture_size
                                        .as_deref()
                                        .map(|s| format!(" · {s}"))
                                        .unwrap_or_default();
                                    let ch = c
                                        .sound_channels
                                        .map(|n| format!(" · {n}ch PCM"))
                                        .unwrap_or_default();
                                    let enc = if c.encrypted { " · [ENCRYPTED]" } else { "" };
                                    div().text_xs().text_color(rgb(0x93c5fd)).child(format!(
                                        "CPL: {} [{}, {}] · {} reel(s), {} frames @ {}{pic}{ch}{enc}",
                                        c.title,
                                        c.standard,
                                        c.content_kind,
                                        c.reel_count,
                                        c.duration_frames,
                                        c.edit_rate
                                    ))
                                }))
                                .children(
                                    sorted_issues
                                        .into_iter()
                                        .filter(move |iss| {
                                            show_info
                                                || iss.severity != DcpValidationSeverity::Info
                                        })
                                        .map(|iss| {
                                            let col = match iss.severity {
                                                DcpValidationSeverity::Error => rgb(0xf87171),
                                                DcpValidationSeverity::Warning => rgb(0xfbbf24),
                                                DcpValidationSeverity::Bv21 => rgb(0x60a5fa),
                                                DcpValidationSeverity::Info => rgb(0x4ade80),
                                            };
                                            let file_tag = iss
                                                .file
                                                .as_deref()
                                                .map(|f| format!(" ({f})"))
                                                .unwrap_or_default();
                                            div()
                                                .text_xs()
                                                .text_color(col)
                                                .child(format!(
                                                    "[{}] {}: {}{}",
                                                    iss.severity.label(),
                                                    iss.code,
                                                    iss.message,
                                                    file_tag
                                                ))
                                        }),
                                ),
                        )
                    }),
            )
            // IMF Package Validator & Importer Card (supports folder drag-and-drop)
            .child(
                div()
                    .p_4()
                    .rounded(px(8.0))
                    .bg(card_bg)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        if let Some(first) = paths.paths().first() {
                            let dir = if first.is_dir() {
                                first.clone()
                            } else {
                                first.parent().unwrap_or(first).to_path_buf()
                            };
                            this.inspect_imf_dir(dir, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("IMF Package Validator & Importer (ST 2067-3)"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Drop or open an IMF folder to validate ASSETMAP/PKL/CPL/SHA-1 hashes and enqueue MXF essence."),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("imf-hash-toggle")
                                            .label(if self.imf_verify_hashes {
                                                "SHA-1: On"
                                            } else {
                                                "SHA-1: Off"
                                            })
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.imf_verify_hashes = !this.imf_verify_hashes;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("imf-import-btn")
                                            .label("Validate & Open IMF…")
                                            .small()
                                            .primary()
                                            .disabled(self.cinema_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_and_inspect_imf(cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.imf_report.clone(), |el, rep| {
                        let ok = rep.valid;
                        let err_count = rep
                            .issues
                            .iter()
                            .filter(|i| i.severity == DcpValidationSeverity::Error)
                            .count();
                        let warn_count = rep
                            .issues
                            .iter()
                            .filter(|i| i.severity == DcpValidationSeverity::Warning)
                            .count();
                        let badge_bg = if ok {
                            rgba(0x22c55e24)
                        } else {
                            rgba(0xef444424)
                        };
                        let badge_fg = if ok { rgb(0x86efac) } else { rgb(0xfca5a5) };
                        el.child(
                            div()
                                .p_3()
                                .rounded(px(6.0))
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(badge_bg)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(badge_fg)
                                                .child(if ok {
                                                    format!("VALID IMF · {warn_count} warning(s)")
                                                } else {
                                                    format!(
                                                        "INVALID IMF · {err_count} error(s), {warn_count} warning(s)"
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(format!(
                                                    "{} resource(s) · {}",
                                                    rep.resource_count,
                                                    if rep.hashes_verified > 0 {
                                                        format!("{} SHA-1 verified", rep.hashes_verified)
                                                    } else {
                                                        "Structure checked".to_string()
                                                    }
                                                )),
                                        ),
                                )
                                .children(rep.issues.iter().take(12).map(|iss| {
                                    let col: Hsla = match iss.severity {
                                        DcpValidationSeverity::Error => rgb(0xfca5a5).into(),
                                        DcpValidationSeverity::Warning | DcpValidationSeverity::Bv21 => {
                                            rgb(0xfcd34d).into()
                                        }
                                        DcpValidationSeverity::Info => muted,
                                    };
                                    div()
                                        .text_xs()
                                        .text_color(col)
                                        .child(format!("[{}] {}", iss.code, iss.message))
                                })),
                        )
                    })
                    .when_some(self.imf_summary.clone(), |el, imf| {
                        let imf_title = imf.title.clone();
                        let imf_tracks = imf.tracks.clone();
                        let essence = imf.essence_files.clone();
                        el.child(
                            div()
                                .p_3()
                                .rounded(px(6.0))
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
                                .shadow(design::shadow::well_inset())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!(
                                                    "{} @ {} ({} track(s))",
                                                    imf.title,
                                                    imf.edit_rate,
                                                    imf.tracks.len()
                                                )),
                                        )
                                        .child(
                                            Button::new("imf-enqueue-btn")
                                                .label("Add Essence to Queue")
                                                .xsmall()
                                                .primary()
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    if !imf_tracks.is_empty() {
                                                        let items: Vec<SavedQueueItem> = imf_tracks
                                                            .iter()
                                                            .filter(|t| t.file_path.exists())
                                                            .enumerate()
                                                            .map(|(i, t)| {
                                                                let mut qi = amc_core::QueueItem::new(
                                                                    t.file_path.clone(),
                                                                );
                                                                let clean_title: String = imf_title
                                                                    .chars()
                                                                    .map(|c| {
                                                                        if c.is_ascii_alphanumeric()
                                                                            || c == '-'
                                                                            || c == '_'
                                                                        {
                                                                            c
                                                                        } else {
                                                                            '_'
                                                                        }
                                                                    })
                                                                    .collect();
                                                                let kind_tag =
                                                                    t.kind.to_ascii_lowercase();
                                                                qi.custom_output_stem = Some(
                                                                    format!(
                                                                        "{clean_title}_{kind_tag}_{}",
                                                                        i + 1
                                                                    ),
                                                                );
                                                                SavedQueueItem::from_queue_item(&qi)
                                                            })
                                                            .collect();
                                                        if !items.is_empty() {
                                                            cx.emit(HistoryEvent::RequeueItems(
                                                                items,
                                                            ));
                                                            return;
                                                        }
                                                    }
                                                    cx.emit(HistoryEvent::RequeueFiles(
                                                        essence.clone(),
                                                    ));
                                                })),
                                        ),
                                )
                                .children(imf.tracks.iter().map(|t| {
                                    div().text_xs().text_color(muted).child(format!(
                                        "[{}] {}",
                                        t.kind,
                                        t.file_path
                                            .file_name()
                                            .and_then(|s| s.to_str())
                                            .unwrap_or("track.mxf")
                                    ))
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn stat_card(
    title: &'static str,
    value: String,
    subtitle: String,
    _border: Hsla,
    muted: Hsla,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(210.0))
        .p_4()
        .rounded(design::radius::LG)
        .bg(design::surface::CARD)
        .border(design::HAIRLINE)
        .border_color(design::ring::DEFAULT)
        .shadow(design::shadow::card())
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(muted).child(title))
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(0xf8fafc))
                .child(value),
        )
        .child(div().text_xs().text_color(muted).child(subtitle))
}

fn category_rank_card(
    title: &'static str,
    rows: &[CategoryStatsRow],
    bar_color: Rgba,
    muted: Hsla,
) -> Div {
    let max_cnt = rows.iter().map(|r| r.count).max().unwrap_or(1).max(1);
    div()
        .flex_1()
        .min_w(px(230.0))
        .p_3()
        .rounded(px(8.0))
        .bg(design::surface::CARD)
        .border(design::HAIRLINE)
        .border_color(design::ring::DEFAULT)
        .shadow(design::shadow::card())
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(title),
        )
        .children(rows.iter().take(6).map(|row| {
            let frac = (row.count as f32 / max_cnt as f32).clamp(0.06, 1.0);
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(div().truncate().child(row.label.clone()))
                        .child(
                            div().text_color(muted).child(format!(
                                "{} · {}",
                                row.count,
                                format_bytes(row.output_bytes)
                            )),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(5.0))
                        .rounded(px(3.0))
                        .bg(rgba(0xffffff12))
                        .child(
                            div()
                                .h_full()
                                .w(relative(frac))
                                .rounded(px(3.0))
                                .bg(bar_color),
                        ),
                )
        }))
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;

        if let Some(sub) = self.embedded_tab {
            return div()
                .w_full()
                .flex()
                .flex_col()
                .gap_3()
                .when_some(self.notice.clone(), |el, msg| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::MD)
                            .bg(design::banner::INFO.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::banner::INFO.border)
                            .text_xs()
                            .text_color(design::banner::INFO.fg)
                            .child(msg),
                    )
                })
                .child(match sub {
                    HistorySubTab::History => self.render_history_tab(cx),
                    HistorySubTab::Statistics => self.render_statistics_tab(cx),
                    HistorySubTab::LastSession => self.render_last_session_tab(cx),
                    HistorySubTab::PackageTools => self.render_package_tools_tab(cx),
                })
                .when(
                    self.store.entries.is_empty() && sub == HistorySubTab::Statistics,
                    |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Tip: Statistics update live after every encode."),
                        )
                    },
                )
                .into_any_element();
        }

        div()
            .size_full()
            .bg(design::surface::CANVAS)
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(HistorySubTab::ALL.iter().copied().enumerate().map(
                                |(i, t)| {
                                    let active = self.tab == t;
                                    let btn = Button::new(("hist-tab", i))
                                        .label(t.label())
                                        .xsmall()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.tab = t;
                                            cx.notify();
                                        }));
                                    if active { btn.primary() } else { btn.ghost() }
                                },
                            )),
                    )
                    .child(
                        Button::new("hist-close")
                            .label("Back to Queue")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(HistoryEvent::Close);
                            })),
                    ),
            )
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .px_4()
                        .py_2()
                        .bg(design::banner::INFO.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::INFO.border)
                        .text_xs()
                        .text_color(design::banner::INFO.fg)
                        .child(msg),
                )
            })
            .child(
                div()
                    .id("history-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .child(match self.tab {
                        HistorySubTab::History => self.render_history_tab(cx),
                        HistorySubTab::Statistics => self.render_statistics_tab(cx),
                        HistorySubTab::LastSession => self.render_last_session_tab(cx),
                        HistorySubTab::PackageTools => self.render_package_tools_tab(cx),
                    }),
            )
            .when(self.store.entries.is_empty() && self.tab == HistorySubTab::Statistics, |el| {
                el.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_xs()
                        .text_color(muted)
                        .child("Tip: Statistics update live after every encode."),
                )
            })
            .into_any_element()
    }
}

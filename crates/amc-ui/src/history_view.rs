use crate::design;
use amc_core::{
    DcpValidationReport, DcpValidationSeverity, EncodeHistoryEntry, EncodeHistoryStore,
    EncodeOutcome, ImfPackageSummary, LastSessionSnapshot, format_bytes, format_duration,
    format_utc_timestamp, parse_imf_package, validate_dcp_directory,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistorySubTab {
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
    RestoreSession(LastSessionSnapshot),
    RevealPath(PathBuf),
    RemoveEntry(Uuid),
    ClearHistory,
    Close,
}

pub struct HistoryView {
    tab: HistorySubTab,
    store: EncodeHistoryStore,
    last_session: Option<LastSessionSnapshot>,
    search_query: String,
    search_input: Entity<InputState>,
    dcp_report: Option<DcpValidationReport>,
    dcp_verify_hashes: bool,
    dcp_show_info: bool,
    imf_summary: Option<ImfPackageSummary>,
    cinema_busy: bool,
    confirm_clear_history: bool,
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
            InputState::new(window, cx).placeholder("Filter by filename, preset, or error…")
        });
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        Self {
            tab: HistorySubTab::History,
            store,
            last_session,
            search_query: String::new(),
            search_input,
            dcp_report: None,
            dcp_verify_hashes: true,
            dcp_show_info: true,
            imf_summary: None,
            cinema_busy: false,
            confirm_clear_history: false,
            notice: None,
            _subscriptions: vec![sub],
        }
    }

    pub fn sync_data(
        &mut self,
        store: EncodeHistoryStore,
        last_session: Option<LastSessionSnapshot>,
        cx: &mut Context<Self>,
    ) {
        self.store = store;
        self.last_session = last_session;
        cx.notify();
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
        self.cinema_busy = true;
        self.notice = Some(format!(
            "Validating DCP package ({})…",
            target_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("folder")
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { validate_dcp_directory(&target_dir, verify_hashes) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.cinema_busy = false;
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
                view.cinema_busy = true;
                view.notice = Some("Inspecting IMF package…".into());
                cx.notify();
            });
            let parsed = cx
                .background_executor()
                .spawn(async move { parse_imf_package(&dir) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.cinema_busy = false;
                match parsed {
                    Ok(summary) => {
                        view.notice = Some(format!(
                            "Parsed IMF '{}' ({} essence file(s)).",
                            summary.title,
                            summary.essence_files.len()
                        ));
                        view.imf_summary = Some(summary);
                    }
                    Err(err) => {
                        view.notice = Some(format!("IMF parse error: {err}"));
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
        if q.is_empty() {
            return self.store.entries.iter().collect();
        }
        self.store
            .entries
            .iter()
            .filter(|e| {
                e.file_name().to_ascii_lowercase().contains(&q)
                    || e.preset_name.to_ascii_lowercase().contains(&q)
                    || e.error_message
                        .as_deref()
                        .is_some_and(|m| m.to_ascii_lowercase().contains(&q))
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
            .when(entries.len() > 150, |el| {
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
            .children(entries.into_iter().take(150).enumerate().map(|(idx, e)| {
                let id = e.id;
                let src = e.source_path.clone();
                let out = e.output_path.clone();
                let status_color = match e.outcome {
                    EncodeOutcome::Succeeded => rgb(0x4ade80),
                    EncodeOutcome::Failed => rgb(0xf87171),
                    EncodeOutcome::Cancelled => rgb(0xfbbf24),
                };
                let ratio_txt = e
                    .size_ratio()
                    .map(|r| format!("{:.0}% of source", r * 100.0))
                    .unwrap_or_default();
                let speed_txt = e
                    .speed_factor()
                    .map(|s| format!("{s:.2}x"))
                    .unwrap_or_else(|| format!("{:.1}s", e.encode_duration_secs));

                div()
                    .id(("hist-row", idx))
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .bg(card_bg)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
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
                                    .gap_2()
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
                                    ),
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
                            .child(
                                Button::new(("hist-requeue", idx))
                                    .label("Re-queue")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(HistoryEvent::RequeueFiles(vec![src.clone()]));
                                    })),
                            )
                            .when_some(out, |el, out_path| {
                                el.child(
                                    Button::new(("hist-reveal", idx))
                                        .label("Reveal")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(HistoryEvent::RevealPath(out_path.clone()));
                                        })),
                                )
                            })
                            .child(
                                Button::new(("hist-del", idx))
                                    .label("✕")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(HistoryEvent::RemoveEntry(id));
                                    })),
                            ),
                    )
            }))
            .into_any_element()
    }

    fn render_statistics_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let stats = self.store.statistics();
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

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Lifetime Encoding Statistics"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("stats-export-summary-csv")
                                    .label("Summary CSV")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let csv = this.store.export_summary_csv();
                                        this.export_history_file("csv", csv, cx);
                                    })),
                            )
                            .child(
                                Button::new("stats-export-html")
                                    .label("HTML Report")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let html = this.store.export_report_html();
                                        this.export_history_file("html", html, cx);
                                    })),
                            )
                            .child(
                                Button::new("stats-export-md")
                                    .label("Markdown")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let md = this.store.export_markdown_report();
                                        this.export_history_file("md", md, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(stat_card(
                        "Total Encodes",
                        format!("{}", stats.total_jobs),
                        format!(
                            "{} done · {} failed · {} cancelled",
                            stats.succeeded_jobs, stats.failed_jobs, stats.cancelled_jobs
                        ),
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
                            .child("PRESET BREAKDOWN"),
                    )
                    .when(stats.by_preset.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("No completed encodes recorded yet."),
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

        let existing = snap.existing_items();
        let snap_for_btn = snap.clone();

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
                                        "Last Saved Queue ({} item(s), {} available on disk)",
                                        snap.items.len(),
                                        existing.len()
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!(
                                        "Saved at {} UTC · Preset: {}",
                                        format_utc_timestamp(snap.saved_at_utc),
                                        snap.selected_preset
                                            .map(|p| p.display_name())
                                            .unwrap_or("Default")
                                    )),
                            ),
                    )
                    .child(
                        Button::new("restore-session-btn")
                            .label("Restore Queue Session")
                            .small()
                            .primary()
                            .disabled(existing.is_empty())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(HistoryEvent::RestoreSession(snap_for_btn.clone()));
                            })),
                    ),
            )
            .children(snap.items.iter().enumerate().map(|(i, item)| {
                let exists = item.source_path.exists();
                let name = item
                    .source_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Untitled")
                    .to_string();
                let mut tags = Vec::new();
                if let Some(p) = item.preset_override {
                    tags.push(p.display_name().to_string());
                }
                if item.trim_start.is_some() || item.trim_end.is_some() {
                    tags.push("Trimmed".into());
                }
                if item.crop.is_some() {
                    tags.push("Cropped".into());
                }
                if item.adjustments.as_ref().is_some_and(|a| a.is_active()) {
                    tags.push("Adjusted".into());
                }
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
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if exists { rgb(0xf8fafc) } else { rgb(0xf87171) })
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
                                    .child(item.source_path.display().to_string()),
                            ),
                    )
                    .child(div().text_xs().text_color(rgb(0x93c5fd)).child(tags.join(" · ")))
            }))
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
            // IMF Package Importer Card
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
                                            .child("IMF Package Importer"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("Parses ASSETMAP + CPL XML in an IMF package and resolves MXF essence files into the queue."),
                                    ),
                            )
                            .child(
                                Button::new("imf-import-btn")
                                    .label("Open IMF Package…")
                                    .small()
                                    .primary()
                                    .disabled(self.cinema_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_and_inspect_imf(cx);
                                    })),
                            ),
                    )
                    .when_some(self.imf_summary.clone(), |el, imf| {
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

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;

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
    }
}

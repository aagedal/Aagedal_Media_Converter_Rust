//! Conversions that agents run through the MCP server, shown as rows in the queue (Swift
//! `synchronizeApplicationJobs`). The MCP server runs in its own process and keeps its jobs in
//! `mcp_jobs.json`; this polls that file and asks for cancellation through
//! `amc_core::agent_jobs`.

use super::*;
use amc_core::agent_jobs::{
    AgentJob, agent_jobs_path, load_agent_jobs, request_agent_job_cancel, visible_agent_jobs,
};
use std::collections::HashSet;
use std::time::SystemTime;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct AgentJobs {
    all: Vec<AgentJob>,
    pub(super) visible: Vec<AgentJob>,
    dismissed: HashSet<Uuid>,
    /// Finished jobs show if they ended after this (a minute before launch, like Swift).
    since_utc: u64,
}

impl AgentJobs {
    fn refresh_visible(&mut self) -> bool {
        let visible = visible_agent_jobs(self.all.clone(), self.since_utc, &self.dismissed);
        let changed = visible != self.visible;
        self.visible = visible;
        changed
    }
}

impl ConverterAppView {
    /// Re-reads `mcp_jobs.json` whenever it changes, once a second.
    pub(super) fn start_agent_job_sync(&mut self, cx: &mut Context<Self>) {
        self.agent_jobs.since_utc = amc_core::now_utc_secs().saturating_sub(60);
        let Some(file) = agent_jobs_path() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let mut stamp: Option<(Option<SystemTime>, u64)> = None;
            loop {
                let path = file.clone();
                let previous = stamp;
                let (new_stamp, jobs) = cx
                    .background_executor()
                    .spawn(async move {
                        let new_stamp = std::fs::metadata(&path)
                            .ok()
                            .map(|m| (m.modified().ok(), m.len()));
                        let jobs = (new_stamp != previous).then(|| load_agent_jobs(&path));
                        (new_stamp, jobs)
                    })
                    .await;
                stamp = new_stamp;
                if let Some(jobs) = jobs {
                    let alive = this
                        .update(cx, |view, cx| {
                            view.agent_jobs.all = jobs;
                            if view.agent_jobs.refresh_visible() {
                                cx.notify();
                            }
                        })
                        .is_ok();
                    if !alive {
                        return;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    fn cancel_agent_job(&mut self, id: Uuid) {
        let Some(file) = agent_jobs_path() else {
            return;
        };
        if let Err(err) = request_agent_job_cancel(&file, id) {
            self.status_notice = Some(format!("Couldn't cancel the agent's job: {err}"));
        }
    }

    /// Removes the row; a running job is cancelled first, as in Swift.
    fn dismiss_agent_job(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self
            .agent_jobs
            .visible
            .iter()
            .any(|job| job.id == id && job.is_active())
        {
            self.cancel_agent_job(id);
        }
        self.agent_jobs.dismissed.insert(id);
        self.agent_jobs.refresh_visible();
        cx.notify();
    }

    pub(super) fn render_agent_job_cards(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let query = self.queue_search_query.trim().to_ascii_lowercase();
        self.agent_jobs
            .visible
            .iter()
            .filter(|job| self.queue_filter.matches(job.queue_status()))
            .filter(|job| {
                query.is_empty()
                    || job
                        .input_path
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains(&query)
            })
            .map(|job| {
                let id = job.id;
                let name = job
                    .input_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| job.input_path.display().to_string());
                let preset =
                    amc_core::parse_preset_name(&job.preset, &self.settings.preset_options)
                        .map(|p| p.resolved_display_name(&self.settings.preset_options))
                        .unwrap_or_else(|| job.preset.clone());
                let (chip, status) = match job.state.as_str() {
                    "queued" => (design::chip::AMBER, "WAITING".to_string()),
                    "running" => (
                        design::chip::BLUE,
                        format!("CONVERTING {:.0}%", job.progress * 100.0),
                    ),
                    "cancelling" => (design::chip::AMBER, "CANCELLING".to_string()),
                    "done" => (design::chip::GREEN, "DONE".to_string()),
                    "cancelled" => (design::chip::RED, "CANCELLED".to_string()),
                    _ => (design::chip::RED, "FAILED".to_string()),
                };
                let caption = if let Some(err) = job.error.as_ref().filter(|_| !job.is_active()) {
                    err.clone()
                } else if job.state == "running" {
                    let meta: Vec<&str> = [job.speed.as_deref(), job.eta.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect();
                    if meta.is_empty() {
                        preset.clone()
                    } else {
                        format!("{preset}  •  {}", meta.join(" · "))
                    }
                } else if job.state == "done" {
                    job.output_path.display().to_string()
                } else {
                    preset.clone()
                };
                let output = job.output_path.clone();
                let done = job.state == "done";
                let active = job.is_active();
                let can_cancel = matches!(job.state.as_str(), "queued" | "running");

                div()
                    .id(SharedString::from(format!("agent-job-{id}")))
                    .w_full()
                    .p(px(12.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::CARD)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::card())
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(AmcIcon::Sparkles, 16.0, muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .rounded(design::radius::SM)
                                    .bg(design::chip::SKY.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(design::chip::SKY.border)
                                    .text_xs()
                                    .text_color(design::chip::SKY.fg)
                                    .child("Agent"),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .rounded(design::radius::SM)
                                    .bg(chip.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(chip.border)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(chip.fg)
                                    .child(status),
                            )
                            .when(can_cancel, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("agent-cancel-{id}")))
                                        .outline()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cancel_agent_job(id);
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(done, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("agent-reveal-{id}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Reveal")
                                        .on_click(move |_, _, _| {
                                            crate::reveal_path_on_disk(&output);
                                        }),
                                )
                            })
                            .when(!active, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("agent-dismiss-{id}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Remove")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.dismiss_agent_job(id, cx);
                                        })),
                                )
                            }),
                    )
                    .when(job.state == "running", |el| {
                        el.child(
                            Progress::new(SharedString::from(format!("agent-prog-{id}")))
                                .value((job.progress * 100.0).clamp(0.0, 100.0) as f32),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(if job.state == "failed" {
                                Hsla::from(rgb(0xfca5a5))
                            } else {
                                muted
                            })
                            .truncate()
                            .child(caption),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

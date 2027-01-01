//! Automatic yt-dlp, Deno and yt-dlp-rs updates (Swift `ManagedToolUpdateScheduler`): shortly
//! after launch, then hourly. Each tool is checked at most once a day; a verified update is
//! only switched to while no web download is running.

use super::*;
use amc_media::{ManagedTool, run_scheduled_managed_tool_update};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const LAUNCH_DELAY: Duration = Duration::from_secs(45);
const TICK: Duration = Duration::from_secs(60 * 60);
/// How often the "downloads running" flag is refreshed while an update waits on it.
const BUSY_REFRESH: Duration = Duration::from_secs(5);
/// Give up on switching to a downloaded update after this long; the next check retries.
const MAX_IDLE_WAIT: Duration = Duration::from_secs(6 * 60 * 60);

struct ToolCheck {
    tool: ManagedTool,
    resolved: Option<PathBuf>,
    enabled: bool,
    auto_update: bool,
}

impl ConverterAppView {
    fn managed_tool_checks(&self) -> Vec<ToolCheck> {
        let s = &self.settings;
        let b = &self.binaries;
        vec![
            ToolCheck {
                tool: ManagedTool::YtDlp,
                resolved: b.yt_dlp.clone(),
                enabled: true,
                auto_update: s.ytdlp_auto_update,
            },
            ToolCheck {
                tool: ManagedTool::Deno,
                resolved: b.deno.clone(),
                enabled: true,
                auto_update: s.deno_auto_update,
            },
            ToolCheck {
                tool: ManagedTool::YtDlpRs,
                resolved: b.yt_dlp_rs.clone(),
                enabled: s.prefer_ytdlp_rs,
                auto_update: s.ytdlp_rs_auto_update,
            },
        ]
    }

    pub(super) fn start_managed_tool_update_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LAUNCH_DELAY).await;
            loop {
                let Ok((checks, busy_now)) = this.update(cx, |view, cx| {
                    let busy = view.download_view.read(cx).active_count() > 0;
                    (view.managed_tool_checks(), busy)
                }) else {
                    break;
                };
                let busy = Arc::new(AtomicBool::new(busy_now));
                let done = Arc::new(AtomicBool::new(false));
                let job = cx.background_executor().spawn({
                    let (busy, done) = (busy.clone(), done.clone());
                    async move {
                        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
                        let wait_until_idle = || {
                            let started = Instant::now();
                            while busy.load(Ordering::Acquire) {
                                if started.elapsed() > MAX_IDLE_WAIT {
                                    return false;
                                }
                                std::thread::sleep(Duration::from_secs(2));
                            }
                            true
                        };
                        let mut installed = Vec::new();
                        for check in checks {
                            match run_scheduled_managed_tool_update(
                                check.tool,
                                check.resolved.as_deref(),
                                check.enabled,
                                check.auto_update,
                                &cancel,
                                &wait_until_idle,
                            ) {
                                Ok(Some(result)) => installed.push(result),
                                Ok(None) => {}
                                Err(err) => tracing::warn!(
                                    "Scheduled {} update failed: {err}",
                                    check.tool.binary_name()
                                ),
                            }
                        }
                        done.store(true, Ordering::Release);
                        installed
                    }
                });
                // Versions never switch under a running download.
                while !done.load(Ordering::Acquire) {
                    cx.background_executor().timer(BUSY_REFRESH).await;
                    let Ok(active) = this.update(cx, |view, cx| {
                        view.download_view.read(cx).active_count() > 0
                    }) else {
                        busy.store(false, Ordering::Release);
                        break;
                    };
                    busy.store(active, Ordering::Release);
                }
                let installed = job.await;
                if !installed.is_empty()
                    && this
                        .update(cx, |view, cx| {
                            let names: Vec<String> = installed
                                .iter()
                                .map(|r| {
                                    format!(
                                        "{} {}",
                                        r.tool.display_name(),
                                        r.version.as_deref().unwrap_or_default()
                                    )
                                })
                                .collect();
                            tracing::info!("Updated {}", names.join(", "));
                            view.binaries = MediaBinaries::discover_from_settings(&view.settings);
                            view.sync_all_child_views(cx);
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
                cx.background_executor().timer(TICK).await;
            }
        })
        .detach();
    }
}

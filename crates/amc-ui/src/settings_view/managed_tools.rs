//! Version controls for the app-managed yt-dlp, Deno and yt-dlp-rs (Swift
//! `ManagedToolVersionControls` and the yt-dlp-rs status row).

use super::*;
use amc_core::managed_tools::ManagedToolPin;
use amc_media::{ManagedToolSnapshot, managed_tool_snapshot, set_managed_tool_pin};
use std::collections::HashMap;

impl SettingsView {
    fn resolved_tool_path(&self, tool: ManagedTool) -> Option<PathBuf> {
        match tool {
            ManagedTool::YtDlp => self.binaries.yt_dlp.clone(),
            ManagedTool::Deno => self.binaries.deno.clone(),
            ManagedTool::YtDlpRs => self.binaries.yt_dlp_rs.clone(),
        }
    }

    fn tool_auto_update(&self, tool: ManagedTool) -> bool {
        match tool {
            ManagedTool::YtDlp => self.settings.ytdlp_auto_update,
            ManagedTool::Deno => self.settings.deno_auto_update,
            ManagedTool::YtDlpRs => self.settings.ytdlp_rs_auto_update,
        }
    }

    fn toggle_tool_auto_update(&mut self, tool: ManagedTool, cx: &mut Context<Self>) {
        let flag = match tool {
            ManagedTool::YtDlp => &mut self.settings.ytdlp_auto_update,
            ManagedTool::Deno => &mut self.settings.deno_auto_update,
            ManagedTool::YtDlpRs => &mut self.settings.ytdlp_rs_auto_update,
        };
        *flag = !*flag;
        self.commit(cx);
    }

    /// Reads installed versions, pins and the active copy of each tool in the background.
    pub(super) fn refresh_managed_tools(&mut self, cx: &mut Context<Self>) {
        let resolved: Vec<(ManagedTool, Option<PathBuf>)> = ManagedTool::ALL
            .into_iter()
            .map(|tool| (tool, self.resolved_tool_path(tool)))
            .collect();
        cx.spawn(async move |this, cx| {
            let snapshots = cx
                .background_executor()
                .spawn(async move {
                    resolved
                        .into_iter()
                        .map(|(tool, path)| (tool, managed_tool_snapshot(tool, path.as_deref())))
                        .collect::<HashMap<_, _>>()
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.managed_tool_snapshots = snapshots;
                cx.notify();
            });
        })
        .detach();
    }

    /// Switches `tool` to `pin` (a rollback, or back to the newest) and re-detects binaries.
    fn choose_managed_tool_version(
        &mut self,
        tool: ManagedTool,
        pin: ManagedToolPin,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { set_managed_tool_pin(tool, &pin) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = result {
                    view.tool_dl_error = Some(format!(
                        "Couldn't switch {} version: {err}",
                        tool.display_name()
                    ));
                }
                view.binaries = MediaBinaries::discover_from_settings(&view.settings);
                cx.emit(SettingsEvent::RedetectBinaries);
                view.refresh_versions(cx);
            });
        })
        .detach();
    }

    /// "Update automatically", the version picker and the pinned note for one tool.
    pub(super) fn render_managed_tool_versions(
        &self,
        tool: ManagedTool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let snapshot: Option<&ManagedToolSnapshot> = self.managed_tool_snapshots.get(&tool);
        let auto = self.tool_auto_update(tool);
        let auto_button = {
            let b = Button::new(SharedString::from(format!(
                "mt-auto-{}",
                tool.binary_name()
            )))
            .xsmall()
            .label(if auto {
                "Update automatically: On"
            } else {
                "Update automatically: Off"
            });
            let b = if auto { b.primary() } else { b.outline() };
            b.on_click(cx.listener(move |this, _, _, cx| this.toggle_tool_auto_update(tool, cx)))
                .into_any_element()
        };

        let mut version_buttons: Vec<AnyElement> = Vec::new();
        if let Some(snapshot) = snapshot.filter(|s| s.app_managed && s.has_choices()) {
            let busy = self.tool_dl_active.is_some();
            let mut choices: Vec<(ManagedToolPin, String)> =
                vec![(ManagedToolPin::Automatic, snapshot.newest_label())];
            choices.extend(
                snapshot
                    .installed_versions
                    .iter()
                    .map(|v| (ManagedToolPin::Version(v.clone()), v.clone())),
            );
            if let Some(bundled) = &snapshot.bundled_version {
                choices.push((
                    ManagedToolPin::Bundled,
                    format!("{bundled} (included with the app)"),
                ));
            }
            for (i, (pin, label)) in choices.into_iter().enumerate() {
                let active = snapshot.pin == pin;
                let b = Button::new(SharedString::from(format!(
                    "mt-ver-{}-{i}",
                    tool.binary_name()
                )))
                .xsmall()
                .disabled(busy)
                .label(label);
                let b = if active { b.primary() } else { b.outline() };
                version_buttons.push(
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_managed_tool_version(tool, pin.clone(), cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        let pinned = snapshot.is_some_and(|s| s.pin.is_pinned());

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.pill_row("", vec![auto_button], cx))
            .when(!version_buttons.is_empty(), |el| {
                el.child(self.pill_row("Version:", version_buttons, cx))
            })
            .when(pinned, |el| {
                el.child(
                    div()
                        .pl(px(158.0))
                        .text_xs()
                        .text_color(rgb(0xfb923c))
                        .child(
                            "Automatic updates are paused because a specific version is chosen. Choose Newest to resume them.",
                        ),
                )
            })
            .child(div().pl(px(158.0)).text_xs().text_color(muted).child(
                "Checks at most once a day and never switches versions while a download is running. The last 3 downloaded versions are kept, so you can roll back by choosing an older version.",
            ))
            .into_any_element()
    }

    /// yt-dlp-rs status, download/update and override (Swift's yt-dlp-rs rows).
    pub(super) fn render_ytdlp_rs_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let found = self.binaries.yt_dlp_rs.clone();
        let version = self
            .managed_tool_snapshots
            .get(&ManagedTool::YtDlpRs)
            .filter(|s| s.app_managed)
            .and_then(|s| s.active_version().map(str::to_string));
        let status = match (&found, &version) {
            (Some(path), Some(v)) => format!("{v} — {}", path.display()),
            (Some(path), None) => format!("Detected: {}", path.display()),
            (None, _) => "Not installed".to_string(),
        };
        let chip = if found.is_some() {
            design::chip::GREEN
        } else {
            design::chip::NEUTRAL
        };
        let downloading = self.tool_dl_active == Some(ManagedTool::YtDlpRs);
        self.pill_row(
            "yt-dlp-rs",
            vec![
                div()
                    .px_2()
                    .py(px(2.0))
                    .rounded(design::radius::SM)
                    .bg(chip.bg)
                    .text_xs()
                    .text_color(if found.is_some() {
                        Hsla::from(chip.fg)
                    } else {
                        muted
                    })
                    .child(status)
                    .into_any_element(),
                Button::new("si-ytdlp-rs-dl")
                    .primary()
                    .xsmall()
                    .disabled(self.tool_dl_active.is_some())
                    .label(if downloading {
                        "Downloading…"
                    } else if found.is_some() {
                        "Update yt-dlp-rs"
                    } else {
                        "Download yt-dlp-rs"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_managed_tool_download(ManagedTool::YtDlpRs, cx);
                    }))
                    .into_any_element(),
                Button::new("si-ytdlp-rs-pick")
                    .outline()
                    .xsmall()
                    .label("Override…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_binary_override("yt-dlp-rs", BinaryOverrideTarget::YtDlpRs, cx);
                    }))
                    .into_any_element(),
                Button::new("si-ytdlp-rs-reset")
                    .ghost()
                    .xsmall()
                    .disabled(self.settings.ytdlp_rs_path_override.is_none())
                    .label("Reset")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_binary_override(BinaryOverrideTarget::YtDlpRs, None, cx);
                    }))
                    .into_any_element(),
            ],
            cx,
        )
    }
}

//! Live settings sync (Swift `SettingsSyncService` monitoring): settings another machine writes
//! to the sync folder are applied while the app runs, with a short notice naming that machine.

use super::*;
use std::path::Path;
use std::time::SystemTime;

/// How often the sync file is checked. Swift watches the folder; a poll keeps this simple and
/// works on network and FUSE-backed sync folders that don't report changes.
const SETTINGS_SYNC_POLL: Duration = Duration::from_secs(3);
/// How long "Settings updated from …" stays up (Swift `showSettingsSyncNotice`).
const SETTINGS_SYNC_NOTICE: Duration = Duration::from_secs(4);

impl ConverterAppView {
    pub(super) fn start_settings_sync_loop(&mut self, cx: &mut Context<Self>) {
        let (local_device_id, _) = local_history_device_identity();
        cx.spawn(async move |this, cx| {
            // The modification time already looked at, per sync folder.
            let mut seen: Option<(PathBuf, Option<SystemTime>)> = None;
            loop {
                cx.background_executor().timer(SETTINGS_SYNC_POLL).await;
                let Ok(folder) = this.update(cx, |view, _| {
                    view.settings
                        .settings_sync_enabled
                        .then(|| view.settings.settings_sync_folder.clone())
                        .flatten()
                }) else {
                    break;
                };
                let Some(folder) = folder else {
                    seen = None;
                    continue;
                };
                let modified = std::fs::metadata(folder.join(SETTINGS_SYNC_FILE_NAME))
                    .and_then(|meta| meta.modified())
                    .ok();
                match &seen {
                    // The launch sync already reconciled whatever was there.
                    None => {
                        seen = Some((folder, modified));
                        continue;
                    }
                    Some((seen_folder, seen_modified))
                        if *seen_folder == folder && *seen_modified == modified =>
                    {
                        continue;
                    }
                    Some((seen_folder, _)) if *seen_folder != folder => {
                        seen = Some((folder, modified));
                        continue;
                    }
                    _ => {}
                }
                seen = Some((folder.clone(), modified));
                let device_id = local_device_id.clone();
                let read_folder = folder.clone();
                let remote = cx
                    .background_executor()
                    .spawn(async move {
                        AppSettings::read_remote_sync_snapshot(&read_folder, &device_id)
                    })
                    .await;
                let remote = match remote {
                    Ok(Some(remote)) => remote,
                    Ok(None) => continue,
                    Err(err) => {
                        tracing::warn!("Settings sync: {err}");
                        continue;
                    }
                };
                let alive = this
                    .update(cx, |view, cx| {
                        view.apply_remote_settings(remote, &folder, cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// Applies a snapshot from another machine through the Settings view, so every page picks
    /// it up as if it had been edited here, and says where it came from.
    fn apply_remote_settings(
        &mut self,
        remote: RemoteSettingsSnapshot,
        folder: &Path,
        cx: &mut Context<Self>,
    ) {
        let adopted = self.settings.adopt_synced_snapshot(remote.settings, folder);
        if !adopted.differs_for_sync(&self.settings) {
            return;
        }
        // Keep the current settings recoverable, as a launch-time pull does.
        let backup = self.settings.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = backup.write_local_backup() {
                    tracing::warn!("Settings sync: backup before applying failed: {err}");
                }
            })
            .detach();
        self.settings_view
            .update(cx, |sv, cx| sv.apply_synced_settings(adopted, cx));
        let device = remote
            .device_name
            .unwrap_or_else(|| "another computer".to_string());
        self.show_settings_sync_notice(format!("Settings updated from {device}"), cx);
    }

    fn show_settings_sync_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.settings_sync_notice = Some(message.clone());
        cx.notify();
        self._settings_sync_notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTINGS_SYNC_NOTICE).await;
            let _ = this.update(cx, |view, cx| {
                if view.settings_sync_notice.as_deref() == Some(message.as_str()) {
                    view.settings_sync_notice = None;
                    cx.notify();
                }
            });
        }));
    }
}

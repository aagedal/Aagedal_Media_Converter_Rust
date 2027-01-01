//! Upload secrets in the desktop keyring (Swift `KeychainCredentialManager`): loaded after
//! launch, moved out of settings.toml, and kept in step with edits in Settings › Upload and
//! on the Upload page.

use super::*;
use amc_core::RcloneConfig;
use amc_media::{hydrate_upload_secrets, persist_upload_secrets, removed_upload_profiles};
use uuid::Uuid;

/// Quiet time after the last edit before secrets are written, so typing a password doesn't
/// reach the keyring on every keystroke.
const UPLOAD_SECRET_DEBOUNCE: Duration = Duration::from_millis(750);

#[derive(Default)]
pub(super) struct UploadSecretSync {
    /// A load or store is running; edits meanwhile queue another store after it.
    busy: bool,
    rerun: bool,
    /// Profiles removed since the last store, whose secrets are still to be deleted.
    removed: Vec<Uuid>,
    debounce: Option<Task<()>>,
}

impl ConverterAppView {
    /// Reads keyring secrets and moves any plaintext ones into the keyring. Nothing touches
    /// the keyring when no profile has a secret.
    pub(super) fn load_upload_secrets(&mut self, cx: &mut Context<Self>) {
        let rclone = &self.settings.rclone;
        if !rclone.has_plaintext_secrets() && !rclone.profiles.iter().any(|p| p.secrets_in_keyring)
        {
            return;
        }
        self.run_upload_secret_task(true, cx);
    }

    /// After an edit from `previous`: store changed secrets and forget removed profiles'.
    pub(super) fn sync_upload_secrets_after_edit(
        &mut self,
        previous: &RcloneConfig,
        cx: &mut Context<Self>,
    ) {
        self.settings.rclone.carry_keyring_state_from(previous);
        let removed = removed_upload_profiles(previous, &self.settings.rclone);
        let changed = previous.secret_fingerprint() != self.settings.rclone.secret_fingerprint();
        // Plaintext left by a failed keyring write is retried at the next launch, not per edit.
        if !changed && removed.is_empty() {
            return;
        }
        self.upload_secret_sync.removed.extend(removed);
        self.upload_secret_sync.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UPLOAD_SECRET_DEBOUNCE).await;
            let _ = this.update(cx, |view, cx| view.run_upload_secret_task(false, cx));
        }));
    }

    fn run_upload_secret_task(&mut self, hydrate: bool, cx: &mut Context<Self>) {
        if self.upload_secret_sync.busy {
            self.upload_secret_sync.rerun = true;
            return;
        }
        self.upload_secret_sync.busy = true;
        let removed = std::mem::take(&mut self.upload_secret_sync.removed);
        let mut rclone = self.settings.rclone.clone();
        cx.spawn(async move |this, cx| {
            let (rclone, failures) = cx
                .background_executor()
                .spawn(async move {
                    let mut failures = Vec::new();
                    if hydrate {
                        failures.extend(hydrate_upload_secrets(&mut rclone));
                    }
                    failures.extend(persist_upload_secrets(&mut rclone, &removed));
                    (rclone, failures)
                })
                .await;
            for (profile, err) in &failures {
                tracing::warn!(
                    "Upload profile {profile}: keyring unavailable ({err}); its secret stays in settings.toml"
                );
            }
            let _ = this.update(cx, |view, cx| {
                view.settings.rclone.merge_keyring_state_from(&rclone);
                view.save_settings_safely();
                let merged = view.settings.rclone.clone();
                view.settings_view
                    .update(cx, |sv, cx| sv.merge_upload_keyring_state(&merged, cx));
                view.upload_view
                    .update(cx, |uv, cx| uv.merge_keyring_state(&merged, cx));
                view.upload_secret_sync.busy = false;
                if std::mem::take(&mut view.upload_secret_sync.rerun) {
                    view.run_upload_secret_task(false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

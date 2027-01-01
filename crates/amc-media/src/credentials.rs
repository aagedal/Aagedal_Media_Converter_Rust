//! Upload passwords and S3 secret keys in the desktop keyring (Swift
//! `KeychainCredentialManager`). On Linux this is the Secret Service, or the secret portal
//! inside Flatpak. Without a keyring the secrets stay in settings.toml, as before.

use amc_core::{RcloneConfig, UploadProfile};
use uuid::Uuid;

/// Which secret of an upload profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadSecretKind {
    Password,
    S3SecretAccessKey,
}

impl UploadSecretKind {
    const ALL: [Self; 2] = [Self::Password, Self::S3SecretAccessKey];

    fn attribute(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::S3SecretAccessKey => "s3-secret-access-key",
        }
    }

    fn value(self, profile: &UploadProfile) -> Option<&str> {
        match self {
            Self::Password => profile.password.as_deref(),
            Self::S3SecretAccessKey => profile.s3_secret_access_key.as_deref(),
        }
        .filter(|secret| !secret.is_empty())
    }

    fn set(self, profile: &mut UploadProfile, secret: Option<String>) {
        match self {
            Self::Password => profile.password = secret,
            Self::S3SecretAccessKey => profile.s3_secret_access_key = secret,
        }
    }
}

/// Where secrets are kept: the system keyring, or a map in tests.
trait SecretStore {
    fn store(
        &self,
        profile: Uuid,
        kind: UploadSecretKind,
        label: &str,
        secret: &str,
    ) -> Result<(), String>;
    fn load(&self, profile: Uuid, kind: UploadSecretKind) -> Result<Option<String>, String>;
    fn delete(&self, profile: Uuid, kind: UploadSecretKind) -> Result<(), String>;
}

struct SystemKeyring;

impl SecretStore for SystemKeyring {
    fn store(
        &self,
        profile: Uuid,
        kind: UploadSecretKind,
        label: &str,
        secret: &str,
    ) -> Result<(), String> {
        backend::store(profile, kind, label, secret)
    }

    fn load(&self, profile: Uuid, kind: UploadSecretKind) -> Result<Option<String>, String> {
        backend::load(profile, kind)
    }

    fn delete(&self, profile: Uuid, kind: UploadSecretKind) -> Result<(), String> {
        backend::delete(profile, kind)
    }
}

#[cfg(target_os = "linux")]
mod backend {
    use super::UploadSecretKind;
    use futures_lite::future::block_on;
    use uuid::Uuid;

    const APPLICATION: &str = "com.aagedal.MediaConverter";

    fn attributes(profile: Uuid, kind: UploadSecretKind) -> Vec<(&'static str, String)> {
        vec![
            ("application", APPLICATION.to_string()),
            ("upload-profile", profile.to_string()),
            ("secret", kind.attribute().to_string()),
        ]
    }

    fn as_refs<'a>(attributes: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
        attributes.iter().map(|(k, v)| (*k, v.as_str())).collect()
    }

    async fn keyring() -> Result<oo7::Keyring, String> {
        let keyring = oo7::Keyring::new().await.map_err(|e| e.to_string())?;
        keyring.unlock().await.map_err(|e| e.to_string())?;
        Ok(keyring)
    }

    pub fn store(
        profile: Uuid,
        kind: UploadSecretKind,
        label: &str,
        secret: &str,
    ) -> Result<(), String> {
        block_on(async {
            let attrs = attributes(profile, kind);
            keyring()
                .await?
                .create_item(label, &as_refs(&attrs), secret, true)
                .await
                .map_err(|e| e.to_string())
        })
    }

    pub fn load(profile: Uuid, kind: UploadSecretKind) -> Result<Option<String>, String> {
        block_on(async {
            let attrs = attributes(profile, kind);
            let items = keyring()
                .await?
                .search_items(&as_refs(&attrs))
                .await
                .map_err(|e| e.to_string())?;
            let Some(item) = items.into_iter().next() else {
                return Ok(None);
            };
            item.unlock().await.map_err(|e| e.to_string())?;
            let secret = item.secret().await.map_err(|e| e.to_string())?;
            String::from_utf8(secret.as_bytes().to_vec())
                .map(Some)
                .map_err(|_| "The stored secret isn't text.".to_string())
        })
    }

    pub fn delete(profile: Uuid, kind: UploadSecretKind) -> Result<(), String> {
        block_on(async {
            let attrs = attributes(profile, kind);
            keyring()
                .await?
                .delete(&as_refs(&attrs))
                .await
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod backend {
    use super::UploadSecretKind;
    use uuid::Uuid;

    pub fn store(_: Uuid, _: UploadSecretKind, _: &str, _: &str) -> Result<(), String> {
        Err("No keyring support on this platform yet.".to_string())
    }

    pub fn load(_: Uuid, _: UploadSecretKind) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn delete(_: Uuid, _: UploadSecretKind) -> Result<(), String> {
        Ok(())
    }
}

/// Reads the secrets of profiles that keep them in the keyring. Blocks on the keyring, which
/// may ask to unlock it; run it off the UI thread. Returns the profiles that couldn't be read,
/// with the reason; they stay unloaded so nothing is deleted by mistake.
pub fn hydrate_upload_secrets(config: &mut RcloneConfig) -> Vec<(String, String)> {
    hydrate_with(&SystemKeyring, config)
}

fn hydrate_with(keyring: &impl SecretStore, config: &mut RcloneConfig) -> Vec<(String, String)> {
    let mut failures = Vec::new();
    for profile in config.profiles.iter_mut().filter(|p| !p.keyring_loaded) {
        if !profile.secrets_in_keyring {
            profile.keyring_loaded = true;
            continue;
        }
        let loaded: Result<Vec<_>, String> = UploadSecretKind::ALL
            .iter()
            .map(|&kind| keyring.load(profile.id, kind).map(|secret| (kind, secret)))
            .collect();
        match loaded {
            Ok(secrets) => {
                for (kind, secret) in secrets {
                    if kind.value(profile).is_none() {
                        kind.set(profile, secret);
                    }
                }
                profile.keyring_loaded = true;
            }
            Err(err) => failures.push((profile.name.clone(), err)),
        }
    }
    failures
}

/// Moves plaintext secrets into the keyring and keeps it in step with edits: each write is
/// read back before the profile is marked, a cleared secret is removed, and `removed`
/// profiles lose theirs. A profile whose keyring write fails keeps its plaintext secret.
/// Blocks on the keyring; run it off the UI thread.
pub fn persist_upload_secrets(
    config: &mut RcloneConfig,
    removed: &[Uuid],
) -> Vec<(String, String)> {
    persist_with(&SystemKeyring, config, removed)
}

fn persist_with(
    keyring: &impl SecretStore,
    config: &mut RcloneConfig,
    removed: &[Uuid],
) -> Vec<(String, String)> {
    let mut failures = Vec::new();
    for &id in removed {
        for kind in UploadSecretKind::ALL {
            if let Err(err) = keyring.delete(id, kind) {
                failures.push((id.to_string(), err));
            }
        }
    }
    for profile in &mut config.profiles {
        // Not read from the keyring yet: an empty secret here isn't a deletion.
        if profile.secrets_in_keyring && !profile.keyring_loaded {
            continue;
        }
        let mut stored_any = false;
        let mut result = Ok(());
        for kind in UploadSecretKind::ALL {
            let step = match kind.value(profile) {
                Some(secret) => {
                    store_verified(keyring, profile, kind, secret).map(|()| stored_any = true)
                }
                None if profile.secrets_in_keyring => keyring.delete(profile.id, kind),
                None => Ok(()),
            };
            if let Err(err) = step {
                result = Err(err);
                break;
            }
        }
        match result {
            Ok(()) => {
                profile.secrets_in_keyring = stored_any;
                profile.keyring_loaded = true;
            }
            Err(err) => {
                // Plaintext until the keyring works; the secret is still in memory.
                profile.secrets_in_keyring = false;
                failures.push((profile.name.clone(), err));
            }
        }
    }
    failures
}

/// Stores a secret unless the keyring already holds it, and reads it back.
fn store_verified(
    keyring: &impl SecretStore,
    profile: &UploadProfile,
    kind: UploadSecretKind,
    secret: &str,
) -> Result<(), String> {
    if keyring.load(profile.id, kind)?.as_deref() == Some(secret) {
        return Ok(());
    }
    let what = match kind {
        UploadSecretKind::Password => "password",
        UploadSecretKind::S3SecretAccessKey => "S3 secret key",
    };
    let label = format!("Aagedal Media Converter upload {what} ({})", profile.name);
    keyring.store(profile.id, kind, &label, secret)?;
    match keyring.load(profile.id, kind)? {
        Some(stored) if stored == secret => Ok(()),
        _ => Err("The keyring didn't keep the secret.".to_string()),
    }
}

/// Profiles the edit from `previous` to `current` removed.
pub fn removed_upload_profiles(previous: &RcloneConfig, current: &RcloneConfig) -> Vec<Uuid> {
    previous
        .profiles
        .iter()
        .filter(|p| p.secrets_in_keyring && !current.profiles.iter().any(|c| c.id == p.id))
        .map(|p| p.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use amc_core::UploadBackendType;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemoryKeyring {
        items: RefCell<HashMap<(Uuid, &'static str), String>>,
        broken: bool,
    }

    impl SecretStore for MemoryKeyring {
        fn store(
            &self,
            profile: Uuid,
            kind: UploadSecretKind,
            _: &str,
            secret: &str,
        ) -> Result<(), String> {
            if self.broken {
                return Err("locked".into());
            }
            self.items
                .borrow_mut()
                .insert((profile, kind.attribute()), secret.to_string());
            Ok(())
        }

        fn load(&self, profile: Uuid, kind: UploadSecretKind) -> Result<Option<String>, String> {
            if self.broken {
                return Err("locked".into());
            }
            Ok(self
                .items
                .borrow()
                .get(&(profile, kind.attribute()))
                .cloned())
        }

        fn delete(&self, profile: Uuid, kind: UploadSecretKind) -> Result<(), String> {
            if self.broken {
                return Err("locked".into());
            }
            self.items.borrow_mut().remove(&(profile, kind.attribute()));
            Ok(())
        }
    }

    fn config_with_password(password: &str) -> RcloneConfig {
        let mut profile = UploadProfile::new_for_backend(UploadBackendType::Sftp);
        profile.name = "Server".into();
        profile.password = Some(password.into());
        RcloneConfig {
            profiles: vec![profile],
            ..Default::default()
        }
    }

    #[test]
    fn plaintext_secrets_move_into_the_keyring_and_come_back_on_load() {
        let keyring = MemoryKeyring::default();
        let mut config = config_with_password("hunter2");
        assert!(persist_with(&keyring, &mut config, &[]).is_empty());
        assert!(config.profiles[0].secrets_in_keyring);
        assert!(!config.has_plaintext_secrets());

        // What settings.toml holds, read back at the next launch.
        let mut stored = config.clone();
        stored.strip_keyring_secrets();
        stored.profiles[0].keyring_loaded = false;
        assert_eq!(stored.profiles[0].password, None);
        // Unloaded, an empty secret isn't a deletion.
        assert!(persist_with(&keyring, &mut stored, &[]).is_empty());
        assert!(hydrate_with(&keyring, &mut stored).is_empty());
        assert_eq!(stored.profiles[0].password.as_deref(), Some("hunter2"));

        // Clearing it removes it from the keyring; removing the profile forgets it.
        stored.profiles[0].password = None;
        assert!(persist_with(&keyring, &mut stored, &[]).is_empty());
        assert!(!stored.profiles[0].secrets_in_keyring);
        assert!(keyring.items.borrow().is_empty());

        let mut config = config_with_password("s3cret");
        persist_with(&keyring, &mut config, &[]);
        let gone = removed_upload_profiles(&config, &RcloneConfig::default());
        assert_eq!(gone, vec![config.profiles[0].id]);
        persist_with(&keyring, &mut RcloneConfig::default(), &gone);
        assert!(keyring.items.borrow().is_empty());
    }

    #[test]
    fn a_locked_keyring_keeps_secrets_in_plaintext_and_unloaded() {
        let keyring = MemoryKeyring {
            broken: true,
            ..Default::default()
        };
        let mut config = config_with_password("hunter2");
        assert_eq!(persist_with(&keyring, &mut config, &[]).len(), 1);
        assert!(!config.profiles[0].secrets_in_keyring);
        assert!(config.has_plaintext_secrets());

        let mut stored = config_with_password("");
        stored.profiles[0].password = None;
        stored.profiles[0].secrets_in_keyring = true;
        assert_eq!(hydrate_with(&keyring, &mut stored).len(), 1);
        assert!(!stored.profiles[0].keyring_loaded);
        // Still unloaded, so a later store can't mistake the empty secret for a deletion.
        assert!(persist_with(&keyring, &mut stored, &[]).is_empty());
        assert!(stored.profiles[0].secrets_in_keyring);
    }
}

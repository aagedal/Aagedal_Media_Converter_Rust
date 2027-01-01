//! File layout for versioned, app-managed tools (Swift `ManagedToolStore`):
//!
//! ```text
//! <root>/versions/<tool>/<version>/<executable>
//! <root>/versions/<tool>/.staging-<uuid>/<executable>     (not yet published)
//! <root>/<executable> -> versions/<tool>/<version>/<executable>
//! <root>/managed-tools.json                               (pins and last checks)
//! ```
//!
//! New versions are staged and verified in a hidden directory, then published with a
//! directory rename. The stable link is swapped with a rename, so a running process keeps
//! its own version, and binary discovery keeps finding `<root>/<executable>`.

use crate::binaries::managed_tools_dir;
use crate::tool_download::ManagedTool;
use amc_core::managed_tools::{LegacyMigration, ManagedToolPin};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const STATE_FILE: &str = "managed-tools.json";
const STAGING_PREFIX: &str = ".staging-";

/// Per-tool choices kept next to the tools: they belong to this machine's installs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManagedToolState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_check_utc: Option<u64>,
    /// Active version where links aren't available (a copy stands in for the link).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ManagedToolStore {
    root: PathBuf,
}

impl Default for ManagedToolStore {
    fn default() -> Self {
        Self::new(managed_tools_dir())
    }
}

impl ManagedToolStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn executable_name(tool: ManagedTool) -> String {
        format!("{}{}", tool.binary_name(), std::env::consts::EXE_SUFFIX)
    }

    pub fn versions_dir(&self, tool: ManagedTool) -> PathBuf {
        self.root.join("versions").join(tool.binary_name())
    }

    pub fn version_dir(&self, tool: ManagedTool, version: &str) -> PathBuf {
        self.versions_dir(tool).join(version)
    }

    pub fn executable_path(&self, tool: ManagedTool, version: &str) -> PathBuf {
        self.version_dir(tool, version)
            .join(Self::executable_name(tool))
    }

    /// `<root>/<executable>`, the path binary discovery has always used.
    pub fn stable_link(&self, tool: ManagedTool) -> PathBuf {
        self.root.join(Self::executable_name(tool))
    }

    /// Published versions that contain their executable.
    pub fn installed_versions(&self, tool: ManagedTool) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.versions_dir(tool)) else {
            return Vec::new();
        };
        entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.') && self.executable_path(tool, name).is_file())
            .collect()
    }

    /// The version the stable link points at, when it's a managed link.
    pub fn linked_version(&self, tool: ManagedTool) -> Option<String> {
        #[cfg(unix)]
        {
            let target = fs::read_link(self.stable_link(tool)).ok()?;
            let parts: Vec<String> = target
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            (parts.len() == 4
                && parts[0] == "versions"
                && parts[1] == tool.binary_name()
                && parts[3] == Self::executable_name(tool))
            .then(|| parts[2].clone())
        }
        #[cfg(not(unix))]
        {
            self.state(tool)
                .linked
                .filter(|_| self.stable_link(tool).is_file())
        }
    }

    /// `<root>/<executable>` is a plain file from before versioning.
    pub fn has_legacy_install(&self, tool: ManagedTool) -> bool {
        let is_file =
            fs::symlink_metadata(self.stable_link(tool)).is_ok_and(|m| m.file_type().is_file());
        #[cfg(not(unix))]
        {
            is_file && self.state(tool).linked.is_none()
        }
        #[cfg(unix)]
        {
            is_file
        }
    }

    /// Moves a legacy install into the versioned layout without downloading it again. The
    /// legacy path is replaced by the link in one rename, so it never disappears.
    pub fn migrate_legacy_install(
        &self,
        tool: ManagedTool,
        plan: &LegacyMigration,
    ) -> io::Result<()> {
        let version = match plan {
            LegacyMigration::Adopt(version) => {
                let destination = self.executable_path(tool, version);
                if !destination.is_file() {
                    fs::create_dir_all(self.version_dir(tool, version))?;
                    if fs::hard_link(self.stable_link(tool), &destination).is_err() {
                        fs::copy(self.stable_link(tool), &destination)?;
                    }
                }
                make_executable(&destination)?;
                version
            }
            LegacyMigration::LinkExisting(version) => version,
        };
        self.point_stable_link(tool, version)
    }

    /// An empty hidden directory to stage a new version in.
    pub fn make_staging_dir(&self, tool: ManagedTool) -> io::Result<PathBuf> {
        let dir = self
            .versions_dir(tool)
            .join(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Publishes a verified staging directory as `version`.
    pub fn publish(&self, staging: &Path, tool: ManagedTool, version: &str) -> io::Result<()> {
        let destination = self.version_dir(tool, version);
        if destination.exists() {
            fs::remove_dir_all(&destination)?;
        }
        fs::rename(staging, destination)
    }

    /// Points `<root>/<executable>` at `version`, replacing whatever was there in one rename.
    pub fn point_stable_link(&self, tool: ManagedTool, version: &str) -> io::Result<()> {
        let link = self.stable_link(tool);
        let temp = self.root.join(format!(
            ".{}.link-{}",
            Self::executable_name(tool),
            uuid::Uuid::new_v4().simple()
        ));
        #[cfg(unix)]
        {
            let target = Path::new("versions")
                .join(tool.binary_name())
                .join(version)
                .join(Self::executable_name(tool));
            std::os::unix::fs::symlink(target, &temp)?;
        }
        #[cfg(not(unix))]
        {
            fs::copy(self.executable_path(tool, version), &temp)?;
        }
        if let Err(err) = fs::rename(&temp, &link) {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        #[cfg(not(unix))]
        self.update_state(tool, |s| s.linked = Some(version.to_string()))?;
        Ok(())
    }

    /// Removes the stable link, so discovery falls through to a bundled or system copy. Leaves
    /// a legacy plain file alone.
    pub fn remove_stable_link(&self, tool: ManagedTool) -> io::Result<()> {
        let link = self.stable_link(tool);
        if self.linked_version(tool).is_some() {
            fs::remove_file(&link)?;
            #[cfg(not(unix))]
            self.update_state(tool, |s| s.linked = None)?;
        }
        Ok(())
    }

    pub fn remove_version(&self, tool: ManagedTool, version: &str) -> io::Result<()> {
        fs::remove_dir_all(self.version_dir(tool, version))
    }

    /// Removes half-finished stagings and links from an earlier run.
    pub fn remove_leftovers(&self, tool: ManagedTool) {
        if let Ok(entries) = fs::read_dir(self.versions_dir(tool)) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(STAGING_PREFIX)
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        let link_prefix = format!(".{}.link-", Self::executable_name(tool));
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&link_prefix)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    fn state_path(&self) -> PathBuf {
        self.root.join(STATE_FILE)
    }

    fn all_states(&self) -> BTreeMap<String, ManagedToolState> {
        fs::read_to_string(self.state_path())
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn state(&self, tool: ManagedTool) -> ManagedToolState {
        self.all_states()
            .remove(tool.binary_name())
            .unwrap_or_default()
    }

    pub fn update_state(
        &self,
        tool: ManagedTool,
        edit: impl FnOnce(&mut ManagedToolState),
    ) -> io::Result<()> {
        let mut states = self.all_states();
        let state = states.entry(tool.binary_name().to_string()).or_default();
        edit(state);
        if *state == ManagedToolState::default() {
            states.remove(tool.binary_name());
        }
        fs::create_dir_all(&self.root)?;
        let json = serde_json::to_string_pretty(&states).map_err(io::Error::other)?;
        let temp = self
            .root
            .join(format!(".{STATE_FILE}.{}", uuid::Uuid::new_v4().simple()));
        fs::write(&temp, json)?;
        fs::rename(&temp, self.state_path())
    }

    pub fn pin(&self, tool: ManagedTool) -> ManagedToolPin {
        ManagedToolPin::from_storage(self.state(tool).pin.as_deref())
    }

    pub fn set_pin(&self, tool: ManagedTool, pin: &ManagedToolPin) -> io::Result<()> {
        self.update_state(tool, |s| s.pin = pin.storage_value())
    }
}

pub(crate) fn make_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_executable(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
        make_executable(path).unwrap();
    }

    #[test]
    fn versions_publish_link_and_migrate_legacy_installs() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManagedToolStore::new(dir.path());
        let tool = ManagedTool::YtDlp;

        // A pre-versioning download becomes a version behind the stable link.
        fake_executable(&store.stable_link(tool), "legacy");
        assert!(store.has_legacy_install(tool));
        store
            .migrate_legacy_install(tool, &LegacyMigration::Adopt("2026.1.1".into()))
            .unwrap();
        assert!(!store.has_legacy_install(tool));
        assert_eq!(store.linked_version(tool).as_deref(), Some("2026.1.1"));
        assert_eq!(
            fs::read_to_string(store.stable_link(tool)).unwrap(),
            "legacy"
        );

        // Stage, publish and switch to a new version; leftovers are cleaned up.
        let staging = store.make_staging_dir(tool).unwrap();
        fake_executable(&staging.join("yt-dlp"), "new");
        let abandoned = store.make_staging_dir(tool).unwrap();
        store.publish(&staging, tool, "2026.2.1").unwrap();
        store.point_stable_link(tool, "2026.2.1").unwrap();
        assert_eq!(fs::read_to_string(store.stable_link(tool)).unwrap(), "new");
        let mut installed = store.installed_versions(tool);
        installed.sort();
        assert_eq!(installed, ["2026.1.1", "2026.2.1"]);
        store.remove_leftovers(tool);
        assert!(!abandoned.exists());

        store.remove_version(tool, "2026.1.1").unwrap();
        assert_eq!(store.installed_versions(tool), ["2026.2.1"]);
        store.remove_stable_link(tool).unwrap();
        assert!(!store.stable_link(tool).exists());
    }

    #[test]
    fn keeps_pins_and_checks_per_tool() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManagedToolStore::new(dir.path());
        assert_eq!(store.pin(ManagedTool::Deno), ManagedToolPin::Automatic);
        store
            .set_pin(ManagedTool::Deno, &ManagedToolPin::Version("2.5.4".into()))
            .unwrap();
        store
            .update_state(ManagedTool::YtDlpRs, |s| s.last_check_utc = Some(42))
            .unwrap();
        assert_eq!(
            store.pin(ManagedTool::Deno),
            ManagedToolPin::Version("2.5.4".into())
        );
        assert_eq!(store.state(ManagedTool::YtDlpRs).last_check_utc, Some(42));
        assert_eq!(store.pin(ManagedTool::YtDlp), ManagedToolPin::Automatic);
        store
            .set_pin(ManagedTool::Deno, &ManagedToolPin::Automatic)
            .unwrap();
        assert_eq!(store.state(ManagedTool::Deno), ManagedToolState::default());
    }
}

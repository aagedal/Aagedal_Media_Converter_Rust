//! Version decisions for app-managed download helpers (yt-dlp, Deno, yt-dlp-rs), ported from
//! Swift `ManagedToolVersioning.swift`. Everything that touches the file system or the network
//! lives in `amc-media`.

use std::cmp::Ordering;
use std::collections::HashSet;

/// Downloaded versions kept per tool, so an update can be rolled back.
pub const MANAGED_TOOL_RETAINED_VERSIONS: usize = 3;
/// Automatic update checks run at most this often per tool.
pub const MANAGED_TOOL_CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;
/// Name given to a pre-versioning install whose version can't be read.
pub const LEGACY_VERSION_NAME: &str = "legacy";

/// Orders yt-dlp date versions (`2026.10.21`, nightly `2026.10.21.232415`), Deno semver
/// (`v2.5.4`) and yt-dlp-rs semver with pre-release suffixes
/// (`0.3.0-beta.1` < `0.3.0-beta.2` < `0.3.0-rc.1` < `0.3.0`).
#[derive(Debug, Clone)]
pub struct ManagedToolVersion {
    numeric: Vec<u64>,
    pre_release: Vec<String>,
}

impl ManagedToolVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut text = raw.trim();
        text = text
            .strip_prefix('v')
            .or_else(|| text.strip_prefix('V'))
            .unwrap_or(text);
        if let Some(plus) = text.find('+') {
            text = &text[..plus];
        }
        if text.is_empty() {
            return None;
        }
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let numeric = core
            .split('.')
            .map(|part| {
                (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| part.parse::<u64>().ok())
                    .flatten()
            })
            .collect::<Option<Vec<_>>>()?;
        let pre_release = match pre {
            Some(pre) => {
                let ids: Vec<String> = pre.split('.').map(str::to_string).collect();
                if ids.iter().any(String::is_empty) {
                    return None;
                }
                ids
            }
            None => Vec::new(),
        };
        Some(Self {
            numeric,
            pre_release,
        })
    }

    pub fn is_pre_release(&self) -> bool {
        !self.pre_release.is_empty()
    }
}

impl Ord for ManagedToolVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let count = self.numeric.len().max(other.numeric.len());
        for i in 0..count {
            let left = self.numeric.get(i).copied().unwrap_or(0);
            let right = other.numeric.get(i).copied().unwrap_or(0);
            if left != right {
                return left.cmp(&right);
            }
        }
        // A release ranks above any of its pre-releases.
        match (self.pre_release.is_empty(), other.pre_release.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        for (left, right) in self.pre_release.iter().zip(&other.pre_release) {
            if left == right {
                continue;
            }
            return match (left.parse::<u64>(), right.parse::<u64>()) {
                (Ok(l), Ok(r)) => l.cmp(&r),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => left.cmp(right),
            };
        }
        self.pre_release.len().cmp(&other.pre_release.len())
    }
}

impl PartialOrd for ManagedToolVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for ManagedToolVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ManagedToolVersion {}

/// The user's version choice for one tool.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ManagedToolPin {
    /// Use the newest available version; automatic updates apply.
    #[default]
    Automatic,
    /// Keep the copy bundled with the app (yt-dlp-rs only).
    Bundled,
    /// Keep this downloaded version; automatic updates are paused.
    Version(String),
}

impl ManagedToolPin {
    pub const BUNDLED_STORAGE_VALUE: &'static str = "@bundled";

    pub fn from_storage(value: Option<&str>) -> Self {
        match value {
            None | Some("") => Self::Automatic,
            Some(Self::BUNDLED_STORAGE_VALUE) => Self::Bundled,
            Some(version) => Self::Version(version.to_string()),
        }
    }

    pub fn storage_value(&self) -> Option<String> {
        match self {
            Self::Automatic => None,
            Self::Bundled => Some(Self::BUNDLED_STORAGE_VALUE.to_string()),
            Self::Version(version) => Some(version.clone()),
        }
    }

    pub fn is_pinned(&self) -> bool {
        *self != Self::Automatic
    }
}

/// Which copy of a tool is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedToolActiveChoice {
    Bundled,
    Installed(String),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledCheckSkip {
    ToolDisabled,
    NotAppManaged,
    AutoUpdateDisabled,
    Pinned,
    CheckedRecently,
}

/// How to move a pre-versioning install (a plain file at `<tools>/<executable>`) into the
/// versioned layout without downloading it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyMigration {
    /// Move it into `versions/<tool>/<version>/`.
    Adopt(String),
    /// That version is already installed; just point the stable link at it.
    LinkExisting(String),
}

/// Directory-safe version label without a leading "v". `None` for labels that can't be one
/// path component.
pub fn normalized_version_name(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix(['v', 'V'])
        && rest.starts_with(|c: char| c.is_ascii_digit())
    {
        text = rest;
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-');
    (!text.starts_with('.') && text.chars().count() <= 64 && text.chars().all(allowed))
        .then(|| text.to_string())
}

/// Newest first. Labels that don't parse (e.g. "legacy") come after every version, in a
/// stable alphabetical order.
pub fn sorted_newest_first(versions: &[String]) -> Vec<String> {
    let mut sorted = versions.to_vec();
    sorted.sort_by(|lhs, rhs| {
        match (
            ManagedToolVersion::parse(lhs),
            ManagedToolVersion::parse(rhs),
        ) {
            (Some(l), Some(r)) => r.cmp(&l).then_with(|| rhs.cmp(lhs)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => lhs.cmp(rhs),
        }
    });
    sorted
}

/// Whether `candidate` is strictly newer than `reference`. A reference that doesn't parse is
/// older than any candidate that does.
pub fn is_newer(candidate: &str, reference: Option<&str>) -> bool {
    let Some(candidate) = ManagedToolVersion::parse(candidate) else {
        return false;
    };
    match reference.map(ManagedToolVersion::parse) {
        None | Some(None) => true,
        Some(Some(reference)) => candidate > reference,
    }
}

/// The pinned copy if it's still there, otherwise the newest of the installed versions and the
/// bundled copy. Ties go to the bundled copy.
pub fn active_choice(
    installed: &[String],
    bundled: Option<&str>,
    pin: &ManagedToolPin,
) -> ManagedToolActiveChoice {
    match pin {
        ManagedToolPin::Bundled if bundled.is_some() => return ManagedToolActiveChoice::Bundled,
        ManagedToolPin::Version(version) if installed.contains(version) => {
            return ManagedToolActiveChoice::Installed(version.clone());
        }
        _ => {}
    }
    let Some(newest) = sorted_newest_first(installed).into_iter().next() else {
        return if bundled.is_some() {
            ManagedToolActiveChoice::Bundled
        } else {
            ManagedToolActiveChoice::None
        };
    };
    if let Some(bundled) = bundled
        && !is_newer(&newest, Some(bundled))
    {
        // An installed label that doesn't parse never outranks the bundled copy.
        return ManagedToolActiveChoice::Bundled;
    }
    ManagedToolActiveChoice::Installed(newest)
}

/// Whether a release should be downloaded: newer than every installed version and the bundled
/// copy, and not already there.
pub fn should_install(latest: &str, installed: &[String], bundled: Option<&str>) -> bool {
    let Some(latest) = normalized_version_name(latest) else {
        return false;
    };
    let Some(latest_version) = ManagedToolVersion::parse(&latest) else {
        return false;
    };
    if installed
        .iter()
        .any(|v| ManagedToolVersion::parse(v).is_some_and(|v| v == latest_version))
    {
        return false;
    }
    let mut known: Vec<String> = installed.to_vec();
    known.extend(bundled.map(str::to_string));
    let newest_known = sorted_newest_first(&known)
        .into_iter()
        .find(|v| ManagedToolVersion::parse(v).is_some());
    is_newer(&latest, newest_known.as_deref())
}

/// Versions to delete: keep the `keep` newest plus anything protected (the active and pinned
/// versions).
pub fn versions_to_prune(
    installed: &[String],
    keep: usize,
    protected: &HashSet<String>,
) -> Vec<String> {
    let mut kept = 0;
    let mut removable = Vec::new();
    for version in sorted_newest_first(installed) {
        if protected.contains(&version) {
            continue;
        }
        if kept < keep {
            kept += 1;
        } else {
            removable.push(version);
        }
    }
    removable
}

/// Whether a scheduled check should run for a tool now.
pub fn scheduled_check_decision(
    tool_enabled: bool,
    app_managed: bool,
    auto_update: bool,
    pin: &ManagedToolPin,
    last_check_utc: Option<u64>,
    now_utc: u64,
) -> Result<(), ScheduledCheckSkip> {
    if !tool_enabled {
        return Err(ScheduledCheckSkip::ToolDisabled);
    }
    if !app_managed {
        return Err(ScheduledCheckSkip::NotAppManaged);
    }
    if !auto_update {
        return Err(ScheduledCheckSkip::AutoUpdateDisabled);
    }
    if pin.is_pinned() {
        return Err(ScheduledCheckSkip::Pinned);
    }
    if let Some(last) = last_check_utc
        && last <= now_utc
        && now_utc - last < MANAGED_TOOL_CHECK_INTERVAL_SECS
    {
        return Err(ScheduledCheckSkip::CheckedRecently);
    }
    Ok(())
}

/// Whether `--version` output reports `expected` ("2026.10.21", "deno 2.5.4 (stable, …)",
/// "yt-dlp-rs 0.3.0-beta.1").
pub fn version_output_matches(output: &str, expected: &str) -> bool {
    let Some(expected) = ManagedToolVersion::parse(expected) else {
        return false;
    };
    output
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
        .filter_map(ManagedToolVersion::parse)
        .any(|v| v == expected && v.pre_release == expected.pre_release)
}

/// The first token of `--version` output that reads as a version, normalized.
pub fn version_from_output(output: &str) -> Option<String> {
    output
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
        .find(|token| ManagedToolVersion::parse(token).is_some())
        .and_then(normalized_version_name)
}

/// How to bring a pre-versioning install into the versioned layout.
pub fn legacy_migration(
    legacy_is_regular_file: bool,
    recorded_version: Option<&str>,
    installed: &[String],
) -> Option<LegacyMigration> {
    if !legacy_is_regular_file {
        return None;
    }
    let version = recorded_version
        .and_then(normalized_version_name)
        .unwrap_or_else(|| LEGACY_VERSION_NAME.to_string());
    Some(if installed.contains(&version) {
        LegacyMigration::LinkExisting(version)
    } else {
        LegacyMigration::Adopt(version)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> ManagedToolVersion {
        ManagedToolVersion::parse(s).unwrap()
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn orders_date_semver_and_pre_release_versions() {
        assert!(v("2026.10.21") < v("2026.10.21.232415"));
        assert!(v("2026.9.30") < v("2026.10.1"));
        assert!(v("v2.5.4") == v("2.5.4"));
        assert!(v("2.5") == v("2.5.0"));
        assert!(v("0.3.0-beta.1") < v("0.3.0-beta.2"));
        assert!(v("0.3.0-beta.2") < v("0.3.0-rc.1"));
        assert!(v("0.3.0-rc.1") < v("0.3.0"));
        assert!(v("1.0.0-alpha") < v("1.0.0-alpha.1"));
        assert!(v("1.0.0+build.5") == v("1.0.0"));
        for bad in ["", "legacy", "1..2", "1.x", "1.0-", "1.0-a..b"] {
            assert!(ManagedToolVersion::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn normalizes_and_sorts_version_labels() {
        assert_eq!(
            normalized_version_name(" v2.5.4 ").as_deref(),
            Some("2.5.4")
        );
        assert_eq!(
            normalized_version_name("version").as_deref(),
            Some("version")
        );
        assert_eq!(normalized_version_name("../evil"), None);
        assert_eq!(normalized_version_name(".hidden"), None);
        assert_eq!(normalized_version_name("a/b"), None);
        assert_eq!(
            sorted_newest_first(&strings(&[
                "legacy",
                "2026.1.2",
                "2026.10.1",
                "zeta",
                "2026.2.1"
            ])),
            strings(&["2026.10.1", "2026.2.1", "2026.1.2", "legacy", "zeta"])
        );
    }

    #[test]
    fn picks_the_active_copy() {
        let installed = strings(&["1.0.1", "1.0.2"]);
        assert_eq!(
            active_choice(&installed, None, &ManagedToolPin::Automatic),
            ManagedToolActiveChoice::Installed("1.0.2".into())
        );
        assert_eq!(
            active_choice(&installed, None, &ManagedToolPin::Version("1.0.1".into())),
            ManagedToolActiveChoice::Installed("1.0.1".into())
        );
        // A pin whose version is gone falls back to the newest.
        assert_eq!(
            active_choice(&installed, None, &ManagedToolPin::Version("0.9".into())),
            ManagedToolActiveChoice::Installed("1.0.2".into())
        );
        assert_eq!(
            active_choice(&installed, Some("1.0.2"), &ManagedToolPin::Automatic),
            ManagedToolActiveChoice::Bundled
        );
        assert_eq!(
            active_choice(&installed, Some("1.0.0"), &ManagedToolPin::Bundled),
            ManagedToolActiveChoice::Bundled
        );
        assert_eq!(
            active_choice(
                &strings(&["legacy"]),
                Some("1.0.0"),
                &ManagedToolPin::Automatic
            ),
            ManagedToolActiveChoice::Bundled
        );
        assert_eq!(
            active_choice(&[], None, &ManagedToolPin::Bundled),
            ManagedToolActiveChoice::None
        );
    }

    #[test]
    fn installs_only_newer_releases_and_prunes_old_ones() {
        let installed = strings(&["2026.10.1", "legacy"]);
        assert!(should_install("2026.11.1", &installed, None));
        assert!(!should_install("2026.10.1", &installed, None));
        assert!(!should_install("2026.9.1", &installed, None));
        assert!(!should_install("1.0.1", &[], Some("1.0.2")));
        assert!(should_install("v1.0.3", &[], Some("1.0.2")));
        assert!(should_install("2026.1.1", &strings(&["legacy"]), None));

        let protected: HashSet<String> = ["2026.1.1".to_string()].into();
        let installed = strings(&["2026.1.1", "2026.2.1", "2026.3.1", "2026.4.1", "2026.5.1"]);
        assert_eq!(
            versions_to_prune(&installed, 3, &protected),
            strings(&["2026.2.1"])
        );
    }

    #[test]
    fn schedules_checks_once_a_day_for_unpinned_app_managed_tools() {
        let day = MANAGED_TOOL_CHECK_INTERVAL_SECS;
        let auto = ManagedToolPin::Automatic;
        assert_eq!(
            scheduled_check_decision(true, true, true, &auto, None, day),
            Ok(())
        );
        assert_eq!(
            scheduled_check_decision(true, true, true, &auto, Some(day), day + 60),
            Err(ScheduledCheckSkip::CheckedRecently)
        );
        assert_eq!(
            scheduled_check_decision(true, true, true, &auto, Some(day), 2 * day),
            Ok(())
        );
        // A clock that went backwards doesn't block checks.
        assert_eq!(
            scheduled_check_decision(true, true, true, &auto, Some(3 * day), day),
            Ok(())
        );
        assert_eq!(
            scheduled_check_decision(
                true,
                true,
                true,
                &ManagedToolPin::Version("1".into()),
                None,
                0
            ),
            Err(ScheduledCheckSkip::Pinned)
        );
        assert_eq!(
            scheduled_check_decision(true, false, true, &auto, None, 0),
            Err(ScheduledCheckSkip::NotAppManaged)
        );
        assert_eq!(
            scheduled_check_decision(false, true, true, &auto, None, 0),
            Err(ScheduledCheckSkip::ToolDisabled)
        );
        assert_eq!(
            scheduled_check_decision(true, true, false, &auto, None, 0),
            Err(ScheduledCheckSkip::AutoUpdateDisabled)
        );
    }

    #[test]
    fn reads_versions_from_version_output_and_plans_legacy_moves() {
        assert!(version_output_matches("2026.10.21\n", "2026.10.21"));
        assert!(version_output_matches(
            "deno 2.5.4 (stable, release, x86_64)",
            "v2.5.4"
        ));
        assert!(version_output_matches(
            "yt-dlp-rs 0.3.0-beta.1",
            "0.3.0-beta.1"
        ));
        assert!(!version_output_matches("yt-dlp-rs 0.3.0", "0.3.0-beta.1"));
        assert_eq!(
            version_from_output("deno 2.5.4 (stable, release)\nv8 14.0").as_deref(),
            Some("2.5.4")
        );
        assert_eq!(
            version_from_output("yt-dlp-rs v1.0.2").as_deref(),
            Some("1.0.2")
        );

        assert_eq!(legacy_migration(false, Some("1.0"), &[]), None);
        assert_eq!(
            legacy_migration(true, Some("v2.5.4"), &[]),
            Some(LegacyMigration::Adopt("2.5.4".into()))
        );
        assert_eq!(
            legacy_migration(true, None, &strings(&["legacy"])),
            Some(LegacyMigration::LinkExisting("legacy".into()))
        );
    }
}

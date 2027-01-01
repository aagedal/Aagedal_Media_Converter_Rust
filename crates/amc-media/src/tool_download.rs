//! Downloads, versions and updates the app-managed `yt-dlp`, `deno` and `yt-dlp-rs` (Swift
//! `YTDLPUpdateService` and `ManagedToolUpdateScheduler`).
//!
//! Binaries live in the user-writable [`managed_tools_dir`] (`<data_local_dir>/bin`), so
//! installs and updates work even when the app runs from a read-only AppImage, Flatpak
//! (`/app`) or signed macOS `.app` bundle. Each version gets its own directory and
//! `<dir>/<executable>` links to the active one (see [`ManagedToolStore`]); the last
//! [`MANAGED_TOOL_RETAINED_VERSIONS`] downloads are kept for rollback.

use crate::binaries::{MediaBinaries, bundled_binary_path, managed_tools_dir, probe_tool_version};
use crate::converter::CancelFlag;
use crate::diagnostics::inspect_binary_architecture;
use crate::managed_tool_store::{ManagedToolStore, make_executable};
use amc_core::managed_tools::{
    MANAGED_TOOL_RETAINED_VERSIONS, ManagedToolActiveChoice, ManagedToolPin, ManagedToolVersion,
    active_choice, legacy_migration, normalized_version_name, scheduled_check_decision,
    should_install, sorted_newest_first, version_from_output, version_output_matches,
    versions_to_prune,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ManagedTool {
    YtDlp,
    Deno,
    YtDlpRs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Plain,
    Zip,
    TarGz,
}

impl ManagedTool {
    pub const ALL: [Self; 3] = [Self::YtDlp, Self::Deno, Self::YtDlpRs];

    pub fn binary_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "deno",
            Self::YtDlpRs => "yt-dlp-rs",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "Deno JS Runtime",
            Self::YtDlpRs => "yt-dlp-rs",
        }
    }

    /// Rough expected download size in bytes for progress bar estimation.
    pub fn approx_download_bytes(self) -> u64 {
        match self {
            Self::YtDlp => 34 * 1024 * 1024,
            Self::Deno => 48 * 1024 * 1024,
            Self::YtDlpRs => 12 * 1024 * 1024,
        }
    }

    fn archive(self) -> ArchiveKind {
        match self {
            Self::YtDlp => ArchiveKind::Plain,
            Self::Deno => ArchiveKind::Zip,
            Self::YtDlpRs => ArchiveKind::TarGz,
        }
    }

    /// A copy ships with the app (yt-dlp-rs), and stays selectable next to downloads.
    pub fn has_bundled_baseline(self) -> bool {
        self == Self::YtDlpRs
    }

    /// `latest/download` URL used when the release list can't be read. None for yt-dlp-rs,
    /// whose asset names carry the version.
    pub fn download_url(self) -> Option<&'static str> {
        download_url_for(self, std::env::consts::OS, std::env::consts::ARCH)
    }

    /// `<managed dir>/<executable>`: the link to the active version.
    pub fn managed_path(self) -> PathBuf {
        ManagedToolStore::default().stable_link(self)
    }

    fn releases_api_url(self) -> &'static str {
        match self {
            Self::YtDlp => "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest",
            Self::Deno => "https://api.github.com/repos/denoland/deno/releases/latest",
            Self::YtDlpRs => "https://api.github.com/repos/aagedal/yt-dlp-rs/releases?per_page=20",
        }
    }

    /// The release asset for `(os, arch)`, and the asset holding its SHA-256.
    fn release_assets(self, tag: &str, os: &str, arch: &str) -> Option<(String, String)> {
        let asset = match (self, os, arch) {
            (Self::YtDlp, "linux", "x86_64") => "yt-dlp_linux".to_string(),
            (Self::YtDlp, "linux", "aarch64") => "yt-dlp_linux_aarch64".to_string(),
            (Self::YtDlp, "macos", "aarch64" | "x86_64") => "yt-dlp_macos".to_string(),
            (Self::Deno, "linux", "x86_64" | "aarch64") => {
                format!("deno-{arch}-unknown-linux-gnu.zip")
            }
            (Self::Deno, "macos", "x86_64" | "aarch64") => format!("deno-{arch}-apple-darwin.zip"),
            (Self::YtDlpRs, "linux", "x86_64" | "aarch64") => {
                format!("yt-dlp-rs-{tag}-{arch}-unknown-linux-gnu.tar.gz")
            }
            (Self::YtDlpRs, "macos", "x86_64" | "aarch64") => {
                format!("yt-dlp-rs-{tag}-{arch}-apple-darwin.tar.gz")
            }
            _ => return None,
        };
        let checksums = match self {
            Self::YtDlp => "SHA2-256SUMS".to_string(),
            Self::Deno => format!("{asset}.sha256sum"),
            Self::YtDlpRs => "SHA256SUMS".to_string(),
        };
        Some((asset, checksums))
    }
}

/// Returns the official upstream GitHub release download URL for a managed tool on `(os, arch)`.
pub fn download_url_for(tool: ManagedTool, os: &str, arch: &str) -> Option<&'static str> {
    match (tool, os, arch) {
        (ManagedTool::YtDlp, "linux", "x86_64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux")
        }
        (ManagedTool::YtDlp, "linux", "aarch64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64")
        }
        (ManagedTool::YtDlp, "macos", "aarch64" | "x86_64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos")
        }
        (ManagedTool::Deno, "linux", "x86_64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip")
        }
        (ManagedTool::Deno, "linux", "aarch64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-unknown-linux-gnu.zip")
        }
        (ManagedTool::Deno, "macos", "aarch64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-apple-darwin.zip")
        }
        (ManagedTool::Deno, "macos", "x86_64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-apple-darwin.zip")
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct ToolDownloadProgress {
    pub tool: ManagedTool,
    pub fraction: f64,
    pub downloaded_bytes: u64,
    pub approx_total_bytes: u64,
    pub stage: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedToolInstallResult {
    pub tool: ManagedTool,
    pub path: PathBuf,
    pub version: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Error)]
pub enum ToolDownloadError {
    #[error("Automatic download is not supported for {tool} on {os}/{arch}")]
    UnsupportedPlatform {
        tool: &'static str,
        os: &'static str,
        arch: &'static str,
    },
    #[error("Download cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Failed to download {tool}: {detail}")]
    DownloadFailed { tool: &'static str, detail: String },
    #[error("Failed to extract {tool} archive: {detail}")]
    ExtractFailed { tool: &'static str, detail: String },
    #[error("Downloaded {tool} binary failed verification: {detail}")]
    VerificationFailed { tool: &'static str, detail: String },
}

/// One downloadable release of a managed tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedToolRelease {
    pub tool: ManagedTool,
    /// Directory-safe version label (`2026.12.12`, `2.5.4`, `1.0.2`).
    pub version: String,
    pub asset_url: String,
    /// Where the asset's SHA-256 is published.
    pub checksum_url: Option<String>,
    pub asset_name: String,
}

fn release_from_json(
    tool: ManagedTool,
    release: &serde_json::Value,
    os: &str,
    arch: &str,
) -> Option<(ManagedToolVersion, ManagedToolRelease)> {
    if release.get("draft").and_then(|d| d.as_bool()) == Some(true) {
        return None;
    }
    let tag = release.get("tag_name")?.as_str()?;
    let version = normalized_version_name(tag)?;
    let parsed = ManagedToolVersion::parse(&version)?;
    let (asset_name, checksum_name) = tool.release_assets(tag, os, arch)?;
    let url_of = |name: &str| {
        release.get("assets")?.as_array()?.iter().find_map(|asset| {
            let url = asset.get("browser_download_url")?.as_str()?;
            (asset.get("name")?.as_str()? == name && url.starts_with("https://"))
                .then(|| url.to_string())
        })
    };
    let asset_url = url_of(&asset_name)?;
    let checksum_url = url_of(&checksum_name);
    // yt-dlp-rs only ships with its checksums (Swift `YTDLPRSReleaseSelector`).
    if tool == ManagedTool::YtDlpRs && checksum_url.is_none() {
        return None;
    }
    Some((
        parsed,
        ManagedToolRelease {
            tool,
            version,
            asset_url,
            checksum_url,
            asset_name,
        },
    ))
}

/// The newest usable release in a GitHub `releases/latest` object or `releases` list.
pub fn newest_release_from_json(
    tool: ManagedTool,
    json: &str,
    os: &str,
    arch: &str,
) -> Option<ManagedToolRelease> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let releases = match value.as_array() {
        Some(list) => list.iter().collect::<Vec<_>>(),
        None => vec![&value],
    };
    releases
        .into_iter()
        .filter_map(|r| release_from_json(tool, r, os, arch))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, release)| release)
}

/// The SHA-256 listed for `asset` in a checksum file (`<hash>  <name>` lines, or one bare hash).
fn checksum_for(asset: &str, sums: &str) -> Option<String> {
    let is_hash = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let mut tokens_per_line = sums.lines().map(|l| l.split_whitespace().collect::<Vec<_>>());
    let listed = tokens_per_line.clone().find_map(|tokens| match tokens.as_slice() {
        [hash, name, ..] if is_hash(hash) && name.trim_start_matches('*') == asset => {
            Some(hash.to_ascii_lowercase())
        }
        _ => None,
    });
    listed.or_else(|| {
        let lines: Vec<_> = tokens_per_line.by_ref().filter(|t| !t.is_empty()).collect();
        match lines.as_slice() {
            [tokens] if is_hash(tokens[0]) => Some(tokens[0].to_ascii_lowercase()),
            _ => None,
        }
    })
}

fn curl_base() -> Command {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--retry",
        "2",
        "--connect-timeout",
        "20",
        "--silent",
        "--show-error",
        "-A",
        "AagedalMediaConverter",
    ])
    .stdin(Stdio::null());
    cmd
}

fn fetch_text(tool: ManagedTool, url: &str) -> Result<String, ToolDownloadError> {
    let out = curl_base()
        .args(["-H", "Accept: application/vnd.github+json", "--max-time", "60", "--"])
        .arg(url)
        .output()
        .map_err(|e| ToolDownloadError::DownloadFailed {
            tool: tool.display_name(),
            detail: format!("Failed to start curl: {e}"),
        })?;
    if !out.status.success() {
        return Err(ToolDownloadError::DownloadFailed {
            tool: tool.display_name(),
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Asks GitHub for the newest release of `tool` for this platform.
pub fn latest_managed_tool_release(tool: ManagedTool) -> Result<ManagedToolRelease, ToolDownloadError> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    if tool.release_assets("v0", os, arch).is_none() {
        return Err(ToolDownloadError::UnsupportedPlatform {
            tool: tool.display_name(),
            os,
            arch,
        });
    }
    let json = fetch_text(tool, tool.releases_api_url())?;
    newest_release_from_json(tool, &json, os, arch).ok_or_else(|| ToolDownloadError::DownloadFailed {
        tool: tool.display_name(),
        detail: "No release with a download for this platform.".into(),
    })
}

/// Downloads `url` into `dest` with curl, reporting bytes written until it finishes. `name`
/// labels errors.
pub(crate) fn download_to(
    name: &'static str,
    url: &str,
    dest: &Path,
    cancel: &CancelFlag,
    mut on_bytes: impl FnMut(u64),
) -> Result<(), ToolDownloadError> {
    let mut child = curl_base()
        .arg("-o")
        .arg(dest)
        .arg("--")
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ToolDownloadError::DownloadFailed {
            tool: name,
            detail: format!("Failed to start curl: {e}"),
        })?;
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ToolDownloadError::Cancelled);
        }
        if let Ok(meta) = fs::metadata(dest) {
            on_bytes(meta.len());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(std::time::Duration::from_millis(120)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
    };
    let err_text = stderr_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Err(ToolDownloadError::Cancelled);
    }
    if !status.success() {
        return Err(ToolDownloadError::DownloadFailed {
            tool: name,
            detail: if err_text.trim().is_empty() {
                format!("curl exited with status {:?}", status.code())
            } else {
                err_text.trim().to_string()
            },
        });
    }
    Ok(())
}

pub(crate) fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Finds `name` in an extracted archive (the executable may sit in a top-level folder).
fn find_file_named(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        } else if entry.file_name() == name {
            return Some(path);
        }
    }
    if depth == 0 {
        return None;
    }
    subdirs
        .into_iter()
        .find_map(|sub| find_file_named(&sub, name, depth - 1))
}

/// Puts the executable from `download` at `dest` (moves, unzips or untars it).
fn place_executable(tool: ManagedTool, download: &Path, staging: &Path, dest: &Path) -> Result<(), String> {
    match tool.archive() {
        ArchiveKind::Plain => fs::rename(download, dest).map_err(|e| e.to_string()),
        ArchiveKind::Zip => extract_single_file_from_zip(download, tool.binary_name(), dest),
        ArchiveKind::TarGz => {
            let extract = staging.join(".extract");
            fs::create_dir_all(&extract).map_err(|e| e.to_string())?;
            let out = Command::new("tar")
                .arg("-xzf")
                .arg(download)
                .arg("-C")
                .arg(&extract)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Failed to start tar: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            let exe = format!("{}{}", tool.binary_name(), std::env::consts::EXE_SUFFIX);
            let found = find_file_named(&extract, &exe, 2)
                .ok_or_else(|| format!("`{exe}` isn't in the archive."))?;
            fs::rename(found, dest).map_err(|e| e.to_string())?;
            let _ = fs::remove_dir_all(extract);
            Ok(())
        }
    }
}

/// Checks a staged binary: size, architecture, and that `--version` runs (and reports
/// `expected`, when known). Returns the version label to publish it under.
fn verify_staged(path: &Path, expected: Option<&str>) -> Result<String, String> {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size < 512 * 1024 {
        return Err(format!("Downloaded binary is unexpectedly small ({size} bytes)."));
    }
    let mut header = vec![0u8; 4096];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut header))
        .map_err(|e| e.to_string())?;
    header.truncate(n);
    let (arch, compatible) = inspect_binary_architecture(&header);
    if !compatible {
        return Err(format!(
            "Architecture `{arch}` is incompatible with host `{}`.",
            std::env::consts::ARCH
        ));
    }
    make_executable(path).map_err(|e| e.to_string())?;
    let output = probe_tool_version(path, "--version")
        .ok_or_else(|| "It failed its `--version` self-check.".to_string())?;
    match expected {
        Some(expected) if version_output_matches(&output, expected) => Ok(expected.to_string()),
        Some(expected) => Err(format!("It reports `{output}`, not {expected}.")),
        None => version_from_output(&output)
            .ok_or_else(|| format!("Couldn't read a version from `{output}`.")),
    }
}

fn now_utc_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The version of the copy bundled with the app, if there is one (yt-dlp-rs).
fn bundled_version(tool: ManagedTool) -> Option<String> {
    if !tool.has_bundled_baseline() {
        return None;
    }
    let path = bundled_binary_path(tool.binary_name())?;
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(known) = cache.lock().ok()?.get(&path) {
        return known.clone();
    }
    let version = probe_tool_version(&path, "--version")
        .as_deref()
        .and_then(version_from_output);
    cache.lock().ok()?.insert(path, version.clone());
    version
}

/// Points the link at the pinned or newest version (or away from downloads, when the bundled
/// copy wins), and drops pins whose version is gone.
fn sync_active_version(store: &ManagedToolStore, tool: ManagedTool) -> ManagedToolActiveChoice {
    let installed = store.installed_versions(tool);
    let bundled = bundled_version(tool);
    let pin = store.pin(tool);
    let stale = match &pin {
        ManagedToolPin::Version(v) => !installed.contains(v),
        ManagedToolPin::Bundled => bundled.is_none(),
        ManagedToolPin::Automatic => false,
    };
    let pin = if stale {
        let _ = store.set_pin(tool, &ManagedToolPin::Automatic);
        ManagedToolPin::Automatic
    } else {
        pin
    };
    let choice = active_choice(&installed, bundled.as_deref(), &pin);
    if store.has_legacy_install(tool) {
        return choice;
    }
    let result = match &choice {
        ManagedToolActiveChoice::Installed(version) if store.linked_version(tool).as_ref() != Some(version) => {
            store.point_stable_link(tool, version)
        }
        ManagedToolActiveChoice::Installed(_) => Ok(()),
        ManagedToolActiveChoice::Bundled | ManagedToolActiveChoice::None => store.remove_stable_link(tool),
    };
    if let Err(err) = result {
        eprintln!("[amc-media] Could not switch {} to {choice:?}: {err}", tool.binary_name());
    }
    choice
}

fn prune_versions(store: &ManagedToolStore, tool: ManagedTool, active: &ManagedToolActiveChoice) {
    let mut protected = HashSet::new();
    if let ManagedToolActiveChoice::Installed(v) = active {
        protected.insert(v.clone());
    }
    if let ManagedToolPin::Version(v) = store.pin(tool) {
        protected.insert(v);
    }
    protected.extend(store.linked_version(tool));
    let installed = store.installed_versions(tool);
    for version in versions_to_prune(&installed, MANAGED_TOOL_RETAINED_VERSIONS, &protected) {
        if let Err(err) = store.remove_version(tool, &version) {
            eprintln!("[amc-media] Could not remove old {} {version}: {err}", tool.binary_name());
        }
    }
}

/// Cleans up after earlier runs (first call only) and moves pre-versioning downloads into the
/// versioned layout. Cheap after the first call.
pub fn prepare_managed_tools() {
    static FIRST: AtomicBool = AtomicBool::new(true);
    let store = ManagedToolStore::default();
    let first = FIRST.swap(false, Ordering::AcqRel);
    for tool in ManagedTool::ALL {
        if first {
            // Later leftovers may be installs in progress.
            store.remove_leftovers(tool);
        }
        if store.has_legacy_install(tool) {
            let recorded = probe_tool_version(&store.stable_link(tool), "--version")
                .as_deref()
                .and_then(version_from_output);
            if let Some(plan) = legacy_migration(true, recorded.as_deref(), &store.installed_versions(tool))
                && let Err(err) = store.migrate_legacy_install(tool, &plan)
            {
                eprintln!("[amc-media] Could not move {} into versioned layout: {err}", tool.binary_name());
            }
        }
        if first {
            sync_active_version(&store, tool);
        }
    }
}

/// Downloads `release` (or, without one, the `latest/download` asset), verifies it, and
/// makes it active. With an `activation_gate` (scheduled updates) the switch waits until the
/// gate allows it; without one (the user asked) a pin is dropped, since "update" means newest.
fn install_release(
    store: &ManagedToolStore,
    tool: ManagedTool,
    release: Option<&ManagedToolRelease>,
    cancel: &CancelFlag,
    activation_gate: Option<&dyn Fn() -> bool>,
    on_progress: &mut dyn FnMut(ToolDownloadProgress),
) -> Result<ManagedToolInstallResult, ToolDownloadError> {
    let name = tool.display_name();
    let url = match release {
        Some(release) => release.asset_url.as_str(),
        None => tool.download_url().ok_or(ToolDownloadError::UnsupportedPlatform {
            tool: name,
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        })?,
    };
    let expected = tool.approx_download_bytes().max(1);
    let mut report = |fraction: f64, bytes: u64, stage: String| {
        on_progress(ToolDownloadProgress {
            tool,
            fraction,
            downloaded_bytes: bytes,
            approx_total_bytes: expected,
            stage,
        });
    };
    report(0.0, 0, format!("Downloading {name}…"));

    let staging = store.make_staging_dir(tool)?;
    let cleanup = |err: ToolDownloadError| {
        let _ = fs::remove_dir_all(&staging);
        err
    };
    let download = staging.join(".download.part");
    download_to(name, url, &download, cancel, |bytes| {
        let fraction = (bytes as f64 / expected as f64).clamp(0.0, 0.92);
        report(fraction, bytes, format!("Downloading {name}…"));
    })
    .map_err(cleanup)?;

    if let Some(release) = release
        && let Some(checksum_url) = &release.checksum_url
    {
        report(0.93, expected, format!("Checking {name}…"));
        let sums = fetch_text(tool, checksum_url).map_err(cleanup)?;
        let listed = checksum_for(&release.asset_name, &sums);
        let actual = sha256_hex(&download).map_err(|e| cleanup(e.into()))?;
        if listed.as_deref() != Some(actual.as_str()) {
            return Err(cleanup(ToolDownloadError::VerificationFailed {
                tool: name,
                detail: "Its SHA-256 doesn't match the published checksum.".into(),
            }));
        }
    }

    report(0.94, expected, format!("Extracting {name}…"));
    let exe = staging.join(format!("{}{}", tool.binary_name(), std::env::consts::EXE_SUFFIX));
    place_executable(tool, &download, &staging, &exe).map_err(|detail| {
        cleanup(ToolDownloadError::ExtractFailed { tool: name, detail })
    })?;
    let _ = fs::remove_file(&download);

    report(0.97, expected, format!("Verifying {name}…"));
    let version = verify_staged(&exe, release.map(|r| r.version.as_str()))
        .map_err(|detail| cleanup(ToolDownloadError::VerificationFailed { tool: name, detail }))?;
    let size_bytes = fs::metadata(&exe).map(|m| m.len()).unwrap_or(0);

    if let Some(gate) = activation_gate
        && (!gate() || cancel.load(Ordering::Relaxed))
    {
        return Err(cleanup(ToolDownloadError::Cancelled));
    }
    store
        .publish(&staging, tool, &version)
        .map_err(|e| cleanup(e.into()))?;
    if activation_gate.is_none() {
        store.set_pin(tool, &ManagedToolPin::Automatic)?;
    }
    let active = sync_active_version(store, tool);
    prune_versions(store, tool, &active);
    store.update_state(tool, |s| s.last_check_utc = Some(now_utc_secs()))?;

    report(1.0, size_bytes, format!("{name} ready"));
    let path = if store.linked_version(tool).as_deref() == Some(version.as_str()) {
        store.stable_link(tool)
    } else {
        store.executable_path(tool, &version)
    };
    Ok(ManagedToolInstallResult {
        tool,
        path,
        version: Some(version),
        size_bytes,
    })
}

/// Downloads the newest `tool` and makes it active (a user-requested install or update). A
/// version that's already installed is switched to without downloading again.
pub fn download_managed_tool<F>(
    tool: ManagedTool,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<ManagedToolInstallResult, ToolDownloadError>
where
    F: FnMut(ToolDownloadProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(ToolDownloadError::Cancelled);
    }
    prepare_managed_tools();
    let store = ManagedToolStore::default();
    fs::create_dir_all(managed_tools_dir())?;
    let release = match latest_managed_tool_release(tool) {
        Ok(release) => Some(release),
        // Rate-limited or offline API: fall back to the `latest/download` asset.
        Err(err) if tool.download_url().is_some() => {
            eprintln!("[amc-media] {}: release list unavailable ({err}); downloading latest", tool.binary_name());
            None
        }
        Err(err) => return Err(err),
    };
    if let Some(release) = &release {
        let installed = store.installed_versions(tool);
        let bundled = bundled_version(tool);
        if !should_install(&release.version, &installed, bundled.as_deref()) {
            // Already have it (or the bundled copy is as new): just use the newest.
            store.set_pin(tool, &ManagedToolPin::Automatic)?;
            let active = sync_active_version(&store, tool);
            let (path, version) = match &active {
                ManagedToolActiveChoice::Installed(v) => (store.stable_link(tool), Some(v.clone())),
                _ => (
                    bundled_binary_path(tool.binary_name()).unwrap_or_else(|| store.stable_link(tool)),
                    bundled,
                ),
            };
            store.update_state(tool, |s| s.last_check_utc = Some(now_utc_secs()))?;
            let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            on_progress(ToolDownloadProgress {
                tool,
                fraction: 1.0,
                downloaded_bytes: size_bytes,
                approx_total_bytes: size_bytes,
                stage: format!("{} is up to date", tool.display_name()),
            });
            return Ok(ManagedToolInstallResult {
                tool,
                path,
                version,
                size_bytes,
            });
        }
    }
    install_release(&store, tool, release.as_ref(), &cancel, None, &mut on_progress)
}

/// Whether the copy in use is the app's own (downloaded, or bundled for yt-dlp-rs), so
/// versions and automatic updates apply. A custom override or system copy isn't.
pub fn is_app_managed(tool: ManagedTool, resolved: Option<&Path>) -> bool {
    let store = ManagedToolStore::default();
    match resolved {
        Some(path) => {
            path == store.stable_link(tool)
                || (tool.has_bundled_baseline()
                    && bundled_binary_path(tool.binary_name()).as_deref() == Some(path))
        }
        // yt-dlp-rs is always the app's to provide; yt-dlp and Deno install on first use.
        None => tool.has_bundled_baseline(),
    }
}

/// State of one managed tool for Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedToolSnapshot {
    pub tool: ManagedTool,
    /// Downloaded versions, newest first.
    pub installed_versions: Vec<String>,
    pub bundled_version: Option<String>,
    pub active: ManagedToolActiveChoice,
    pub pin: ManagedToolPin,
    /// False for a custom or system copy; versions don't apply then.
    pub app_managed: bool,
    pub last_check_utc: Option<u64>,
}

impl ManagedToolSnapshot {
    pub fn active_version(&self) -> Option<&str> {
        match &self.active {
            ManagedToolActiveChoice::Bundled => self.bundled_version.as_deref(),
            ManagedToolActiveChoice::Installed(v) => Some(v),
            ManagedToolActiveChoice::None => None,
        }
    }

    /// More than one copy to choose from, or a choice already made.
    pub fn has_choices(&self) -> bool {
        self.installed_versions.len() + usize::from(self.bundled_version.is_some()) > 1
            || self.pin.is_pinned()
    }

    /// "Newest (<version>)": the copy the automatic choice would use.
    pub fn newest_label(&self) -> String {
        let newest = active_choice(
            &self.installed_versions,
            self.bundled_version.as_deref(),
            &ManagedToolPin::Automatic,
        );
        match newest {
            ManagedToolActiveChoice::Installed(v) => format!("Newest ({v})"),
            ManagedToolActiveChoice::Bundled => {
                format!("Newest ({})", self.bundled_version.as_deref().unwrap_or_default())
            }
            ManagedToolActiveChoice::None => "Newest".to_string(),
        }
    }
}

/// Current state of `tool` for Settings. `resolved` is the binary discovery picked.
pub fn managed_tool_snapshot(tool: ManagedTool, resolved: Option<&Path>) -> ManagedToolSnapshot {
    prepare_managed_tools();
    let store = ManagedToolStore::default();
    let installed = sorted_newest_first(&store.installed_versions(tool));
    let bundled = bundled_version(tool);
    let pin = store.pin(tool);
    ManagedToolSnapshot {
        tool,
        active: active_choice(&installed, bundled.as_deref(), &pin),
        installed_versions: installed,
        bundled_version: bundled,
        pin,
        app_managed: is_app_managed(tool, resolved),
        last_check_utc: store.state(tool).last_check_utc,
    }
}

/// Chooses a version (rollback) or returns to the newest. A specific version pauses
/// automatic updates for the tool. Takes effect at once; running processes keep theirs.
pub fn set_managed_tool_pin(tool: ManagedTool, pin: &ManagedToolPin) -> std::io::Result<ManagedToolActiveChoice> {
    let store = ManagedToolStore::default();
    store.set_pin(tool, pin)?;
    Ok(sync_active_version(&store, tool))
}

/// One scheduled update check (Swift `runScheduledUpdates`): at most daily, only for an
/// unpinned app-managed copy with "Update automatically" on. A newer release is downloaded
/// and verified right away but only switched to once `wait_until_idle` says no download is
/// using the tools. Returns the install, if one happened.
pub fn run_scheduled_managed_tool_update(
    tool: ManagedTool,
    resolved: Option<&Path>,
    tool_enabled: bool,
    auto_update: bool,
    cancel: &CancelFlag,
    wait_until_idle: &dyn Fn() -> bool,
) -> Result<Option<ManagedToolInstallResult>, ToolDownloadError> {
    prepare_managed_tools();
    let store = ManagedToolStore::default();
    let decision = scheduled_check_decision(
        tool_enabled,
        is_app_managed(tool, resolved),
        auto_update,
        &store.pin(tool),
        store.state(tool).last_check_utc,
        now_utc_secs(),
    );
    if decision.is_err() {
        return Ok(None);
    }
    let release = latest_managed_tool_release(tool)?;
    store.update_state(tool, |s| s.last_check_utc = Some(now_utc_secs()))?;
    let bundled = bundled_version(tool);
    if !should_install(&release.version, &store.installed_versions(tool), bundled.as_deref()) {
        return Ok(None);
    }
    install_release(&store, tool, Some(&release), cancel, Some(wait_until_idle), &mut |_| {}).map(Some)
}

/// Ensures `yt-dlp` (required) and `deno` (JS runtime for YouTube extraction) are installed.
/// When `force_update` is `false`, skips tools already present in `binaries`.
pub fn ensure_ytdlp_and_deno<F>(
    binaries: &MediaBinaries,
    force_update: bool,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(PathBuf, Option<PathBuf>), ToolDownloadError>
where
    F: FnMut(ToolDownloadProgress),
{
    let ytdlp_path = if force_update || binaries.yt_dlp.is_none() {
        download_managed_tool(ManagedTool::YtDlp, cancel.clone(), &mut on_progress)?.path
    } else {
        binaries.yt_dlp.clone().expect("checked is_some")
    };

    let deno_path = if force_update || binaries.deno.is_none() {
        match download_managed_tool(ManagedTool::Deno, cancel, &mut on_progress) {
            Ok(res) => Some(res.path),
            Err(ToolDownloadError::Cancelled) => return Err(ToolDownloadError::Cancelled),
            Err(_) if !force_update => binaries.deno.clone(),
            Err(e) => return Err(e),
        }
    } else {
        binaries.deno.clone()
    };

    Ok((ytdlp_path, deno_path))
}

/// Removes every downloaded version of `tool` and its link (and any pre-versioning file),
/// returning `true` if anything was deleted.
pub fn remove_managed_tool(tool: ManagedTool) -> std::io::Result<bool> {
    let store = ManagedToolStore::default();
    let link = store.stable_link(tool);
    let had_link = fs::symlink_metadata(&link).is_ok();
    if had_link {
        fs::remove_file(&link)?;
    }
    let versions = store.versions_dir(tool);
    let had_versions = versions.is_dir();
    if had_versions {
        fs::remove_dir_all(&versions)?;
    }
    store.set_pin(tool, &ManagedToolPin::Automatic)?;
    Ok(had_link || had_versions)
}

/// Extracts a single named entry (`member`) from a `.zip` archive into `dest_path`, trying
/// `unzip`, `bsdtar`, and `python3` in order so it works in minimal Linux/AppImage/Flatpak/macOS environments.
pub(crate) fn extract_single_file_from_zip(
    zip_path: &Path,
    member: &str,
    dest_path: &Path,
) -> Result<(), String> {
    // 1. `unzip -p <zip> <member>`
    if let Ok(out) = Command::new("unzip")
        .arg("-p")
        .arg(zip_path)
        .arg(member)
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && !out.stdout.is_empty()
    {
        fs::write(dest_path, &out.stdout).map_err(|e| e.to_string())?;
        return Ok(());
    }

    // 2. `bsdtar -xOf <zip> <member>`
    if let Ok(out) = Command::new("bsdtar")
        .args(["-xOf"])
        .arg(zip_path)
        .arg(member)
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && !out.stdout.is_empty()
    {
        fs::write(dest_path, &out.stdout).map_err(|e| e.to_string())?;
        return Ok(());
    }

    // 3. `python3` stdlib `zipfile`
    let py_script = "import sys, zipfile; z=zipfile.ZipFile(sys.argv[1]); open(sys.argv[3],'wb').write(z.read(sys.argv[2]))";
    if let Ok(out) = Command::new("python3")
        .args(["-c", py_script])
        .arg(zip_path)
        .arg(member)
        .arg(dest_path)
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && dest_path.is_file()
    {
        return Ok(());
    }

    Err(format!(
        "Could not extract `{member}` from {} (tried unzip, bsdtar, python3)",
        zip_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_official_download_urls_for_supported_targets() {
        assert_eq!(
            download_url_for(ManagedTool::YtDlp, "linux", "x86_64"),
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux")
        );
        assert_eq!(
            download_url_for(ManagedTool::YtDlp, "linux", "aarch64"),
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64")
        );
        assert_eq!(
            download_url_for(ManagedTool::YtDlp, "macos", "aarch64"),
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "linux", "x86_64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "linux", "aarch64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-unknown-linux-gnu.zip")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "macos", "aarch64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-apple-darwin.zip")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "macos", "x86_64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-apple-darwin.zip")
        );
        assert_eq!(download_url_for(ManagedTool::Deno, "windows", "x86_64"), None);
    }

    #[test]
    fn picks_the_newest_release_with_this_platforms_asset_and_checksums() {
        let list = r#"[
            {"tag_name": "v1.1.0", "draft": true, "assets": []},
            {"tag_name": "v1.0.2", "assets": [
                {"name": "yt-dlp-rs-v1.0.2-x86_64-unknown-linux-gnu.tar.gz", "browser_download_url": "https://example.com/a.tar.gz"},
                {"name": "SHA256SUMS", "browser_download_url": "https://example.com/SHA256SUMS"}]},
            {"tag_name": "v1.0.3-beta.1", "assets": [
                {"name": "yt-dlp-rs-v1.0.3-beta.1-aarch64-apple-darwin.tar.gz", "browser_download_url": "https://example.com/b.tar.gz"},
                {"name": "SHA256SUMS", "browser_download_url": "https://example.com/SHA256SUMS"}]},
            {"tag_name": "v1.0.1", "assets": [
                {"name": "yt-dlp-rs-v1.0.1-x86_64-unknown-linux-gnu.tar.gz", "browser_download_url": "https://example.com/c.tar.gz"},
                {"name": "SHA256SUMS", "browser_download_url": "https://example.com/SHA256SUMS"}]}
        ]"#;
        let release = newest_release_from_json(ManagedTool::YtDlpRs, list, "linux", "x86_64").unwrap();
        assert_eq!(release.version, "1.0.2");
        assert_eq!(release.asset_url, "https://example.com/a.tar.gz");
        let mac = newest_release_from_json(ManagedTool::YtDlpRs, list, "macos", "aarch64").unwrap();
        assert_eq!(mac.version, "1.0.3-beta.1");

        let latest = r#"{"tag_name": "v2.5.4", "assets": [
            {"name": "deno-x86_64-unknown-linux-gnu.zip", "browser_download_url": "https://example.com/deno.zip"},
            {"name": "deno-x86_64-unknown-linux-gnu.zip.sha256sum", "browser_download_url": "https://example.com/deno.zip.sha256sum"}]}"#;
        let deno = newest_release_from_json(ManagedTool::Deno, latest, "linux", "x86_64").unwrap();
        assert_eq!(deno.version, "2.5.4");
        assert_eq!(deno.checksum_url.as_deref(), Some("https://example.com/deno.zip.sha256sum"));
        assert!(newest_release_from_json(ManagedTool::Deno, latest, "linux", "aarch64").is_none());
    }

    #[test]
    fn reads_checksums_from_sum_files() {
        let hash = "a".repeat(64);
        let other = "b".repeat(64);
        let sums = format!("{other}  yt-dlp_macos\n{hash}  yt-dlp_linux\n");
        assert_eq!(checksum_for("yt-dlp_linux", &sums), Some(hash.clone()));
        assert_eq!(checksum_for("yt-dlp_linux", &format!("{hash} *yt-dlp_linux")), Some(hash.clone()));
        assert_eq!(checksum_for("deno.zip", &format!("{}\n", hash.to_uppercase())), Some(hash.clone()));
        assert_eq!(checksum_for("missing", &sums), None);
    }

    /// Run alone, with `AMC_MANAGED_TOOLS_DIR` set to a scratch folder:
    /// `cargo test -p amc-media downloads_verifies_and_pins -- --ignored --exact`.
    #[test]
    #[ignore = "downloads from GitHub"]
    fn downloads_verifies_and_pins_managed_tools() {
        assert!(std::env::var_os("AMC_MANAGED_TOOLS_DIR").is_some());
        let store = ManagedToolStore::default();
        let cancel: CancelFlag = std::sync::Arc::new(AtomicBool::new(false));
        for tool in ManagedTool::ALL {
            let installed = download_managed_tool(tool, cancel.clone(), |_| {}).unwrap();
            let version = installed.version.clone().unwrap();
            eprintln!("{tool:?}: {version} at {}", installed.path.display());
            assert!(probe_tool_version(&installed.path, "--version").is_some());

            // Roll back to an older copy and return to the newest.
            let older = store.executable_path(tool, "0.0.1");
            fs::create_dir_all(older.parent().unwrap()).unwrap();
            fs::copy(store.executable_path(tool, &version), &older).unwrap();
            let pinned = ManagedToolPin::Version("0.0.1".into());
            set_managed_tool_pin(tool, &pinned).unwrap();
            assert_eq!(store.linked_version(tool).as_deref(), Some("0.0.1"));
            let snapshot = managed_tool_snapshot(tool, Some(&store.stable_link(tool)));
            assert!(snapshot.has_choices() && snapshot.app_managed);
            assert_eq!(snapshot.active_version(), Some("0.0.1"));
            set_managed_tool_pin(tool, &ManagedToolPin::Automatic).unwrap();
            assert_eq!(store.linked_version(tool).as_deref(), Some(version.as_str()));

            // Checked just now: the scheduler leaves it; asking again doesn't re-download.
            let scheduled = run_scheduled_managed_tool_update(
                tool,
                Some(&store.stable_link(tool)),
                true,
                true,
                &cancel,
                &|| true,
            )
            .unwrap();
            assert!(scheduled.is_none());
            let again = download_managed_tool(tool, cancel.clone(), |_| {}).unwrap();
            assert_eq!(again.version.as_deref(), Some(version.as_str()));
            fs::remove_dir_all(store.version_dir(tool, "0.0.1")).unwrap();
        }
    }

    #[test]
    fn extracts_member_from_zip_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("deno.zip");
        let dest = dir.path().join("deno");

        // Build a minimal valid zip archive using python3 (available on Linux/macOS dev hosts).
        let ok = Command::new("python3")
            .args([
                "-c",
                "import sys, zipfile; z=zipfile.ZipFile(sys.argv[1],'w'); z.writestr('deno', b'hello-deno-binary'); z.close()",
            ])
            .arg(&zip_path)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return;
        }

        extract_single_file_from_zip(&zip_path, "deno", &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"hello-deno-binary");
    }
}

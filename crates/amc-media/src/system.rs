use crate::binaries::MediaBinaries;
use amc_core::{ExportPreset, MxfWrapperMode, PresetOptions, PreviewCacheCleanupPolicy};
use directories::ProjectDirs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime};
use std::sync::{Mutex, OnceLock};

// ============================================================================
// Cross-platform System Sleep / Idle Power Assertion
// ============================================================================

struct AssertionState {
    holders: usize,
    children: Vec<Child>,
}

/// What a [`PowerAssertionGuard`] keeps awake (Swift `PowerAssertion.shared` / `.display`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PowerAssertionKind {
    /// Prevents idle system sleep; the display may still blank.
    System,
    /// Also keeps the display on and the session unlocked (screen recording needs this: a
    /// locked or blanked session stops delivering frames).
    Display,
}

static POWER_ASSERTION: OnceLock<Mutex<AssertionState>> = OnceLock::new();
static DISPLAY_POWER_ASSERTION: OnceLock<Mutex<AssertionState>> = OnceLock::new();

fn state(kind: PowerAssertionKind) -> &'static Mutex<AssertionState> {
    let cell = match kind {
        PowerAssertionKind::System => &POWER_ASSERTION,
        PowerAssertionKind::Display => &DISPLAY_POWER_ASSERTION,
    };
    cell.get_or_init(|| {
        Mutex::new(AssertionState {
            holders: 0,
            children: Vec::new(),
        })
    })
}

/// RAII token that keeps the system awake while held (ref-counted across concurrent jobs).
///
/// - On Linux: spawns `systemd-inhibit --what=idle:sleep --mode=block sleep infinity` when available.
/// - On macOS: spawns `caffeinate -i -s -w <pid>` (plus `-d` for [`Self::acquire_display`]).
/// - Gracefully no-ops if the OS helper binary is unavailable.
pub struct PowerAssertionGuard {
    active: bool,
    kind: PowerAssertionKind,
}

impl PowerAssertionGuard {
    /// Prevents idle system sleep (downloads, conversions, watch folders).
    pub fn acquire(reason: &str) -> Self {
        Self::acquire_kind(PowerAssertionKind::System, reason)
    }

    /// Prevents idle display sleep and screen locking as well as system sleep, for screen
    /// recordings and the wait for a scheduled one (Swift `PowerAssertion.display`).
    pub fn acquire_display(reason: &str) -> Self {
        Self::acquire_kind(PowerAssertionKind::Display, reason)
    }

    fn acquire_kind(kind: PowerAssertionKind, reason: &str) -> Self {
        let Ok(mut guard) = state(kind).lock() else {
            return Self {
                active: false,
                kind,
            };
        };
        guard.holders += 1;
        if guard.holders == 1 && guard.children.is_empty() {
            guard.children = spawn_inhibitors(kind, reason);
        }
        Self { active: true, kind }
    }
}

impl Drop for PowerAssertionGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let children_to_stop = {
            let Ok(mut guard) = state(self.kind).lock() else {
                return;
            };
            guard.holders = guard.holders.saturating_sub(1);
            if guard.holders == 0 {
                std::mem::take(&mut guard.children)
            } else {
                Vec::new()
            }
        };
        for mut child in children_to_stop {
            terminate_inhibitor_child(&mut child);
        }
    }
}

fn terminate_inhibitor_child(child: &mut Child) {
    #[cfg(unix)]
    {
        // Inhibitor children on Unix are spawned into their own process group (pgid == pid),
        // so signaling `-pid` terminates both the wrapper (e.g. `systemd-inhibit`) and its
        // `sleep infinity` child instead of orphaning `sleep` to PID 1.
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const SIGTERM: i32 = 15;
        const SIGKILL: i32 = 9;
        let pid = child.id() as i32;
        if pid > 0 {
            unsafe {
                let _ = kill(-pid, SIGTERM);
            }
            for _ in 0..10 {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            unsafe {
                let _ = kill(-pid, SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_inhibitors(kind: PowerAssertionKind, reason: &str) -> Vec<Child> {
    #[cfg(target_os = "linux")]
    {
        let mut children: Vec<Child> = spawn_inhibitor(reason).into_iter().collect();
        // logind's `idle` inhibitor covers hypridle, swayidle and KDE, but GNOME blanks and
        // locks the screen on its own session-manager idle state. Hold that too while
        // recording, unless it is already the inhibitor in use.
        if kind == PowerAssertionKind::Display
            && !children.is_empty()
            && let Some(child) = spawn_gnome_idle_inhibitor(reason)
        {
            children.push(child);
        }
        children
    }
    #[cfg(target_os = "macos")]
    {
        spawn_caffeinate(kind == PowerAssertionKind::Display)
            .into_iter()
            .collect()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (kind, reason);
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
fn spawn_in_own_pgroup(mut cmd: Command) -> Option<Child> {
    use std::os::unix::process::CommandExt;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            unsafe extern "C" {
                fn setpgid(pid: i32, pgid: i32) -> i32;
            }
            let _ = setpgid(0, 0);
            Ok(())
        });
    }
    cmd.spawn().ok()
}

/// `gnome-session-inhibit --inhibit idle`, only when the primary inhibitor is
/// `systemd-inhibit` (otherwise `spawn_inhibitor` already fell back to GNOME's).
#[cfg(target_os = "linux")]
fn spawn_gnome_idle_inhibitor(reason: &str) -> Option<Child> {
    let primary_is_systemd =
        !Path::new("/.flatpak-info").exists() && which::which("systemd-inhibit").is_ok();
    if !primary_is_systemd {
        return None;
    }
    let gnome_inhibit = which::which("gnome-session-inhibit").ok()?;
    let mut cmd = Command::new(gnome_inhibit);
    cmd.args([
        "--inhibit",
        "idle",
        "--app-id",
        "com.aagedal.MediaConverter",
        "--reason",
        reason,
        "sleep",
        "infinity",
    ]);
    spawn_in_own_pgroup(cmd)
}

#[cfg(target_os = "linux")]
fn spawn_inhibitor(reason: &str) -> Option<Child> {
    {
        let spawn_pgroup = spawn_in_own_pgroup;

        let in_flatpak = Path::new("/.flatpak-info").exists();
        if !in_flatpak && let Ok(inhibit) = which::which("systemd-inhibit") {
            let mut cmd = Command::new(inhibit);
            cmd.args([
                "--what=idle:sleep",
                "--who=Aagedal Media Converter",
                &format!("--why={reason}"),
                "--mode=block",
                "sleep",
                "infinity",
            ]);
            if let Some(child) = spawn_pgroup(cmd) {
                return Some(child);
            }
        }
        // Fallback to `gnome-session-inhibit` (which stays alive and holds the session lock
        // until terminated, unlike one-shot `gdbus call` which immediately releases the lock).
        if let Ok(gnome_inhibit) = which::which("gnome-session-inhibit") {
            let mut cmd = Command::new(gnome_inhibit);
            cmd.args([
                "--inhibit",
                "suspend:idle",
                "--app-id",
                "com.aagedal.MediaConverter",
                "--reason",
                reason,
                "sleep",
                "infinity",
            ]);
            if let Some(child) = spawn_pgroup(cmd) {
                return Some(child);
            }
        }
        None
    }
}

/// `caffeinate -i -s -w <pid>`, with `-d` to keep the display awake too.
#[cfg(target_os = "macos")]
fn spawn_caffeinate(keep_display_awake: bool) -> Option<Child> {
    use std::os::unix::process::CommandExt;
    let pid = std::process::id().to_string();
    let mut cmd = Command::new("caffeinate");
    if keep_display_awake {
        cmd.arg("-d");
    }
    cmd.args(["-i", "-s", "-w", &pid])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            unsafe extern "C" {
                fn setpgid(pid: i32, pgid: i32) -> i32;
            }
            let _ = setpgid(0, 0);
            Ok(())
        });
    }
    cmd.spawn().ok()
}

// ============================================================================
// Conversion Dependency Preflight (Swift `ConversionDependencyPreflight.swift`)
// ============================================================================

/// Validates required external binaries before starting an encode or package job.
/// Returns `Ok(())` when all required helpers are available, or an actionable error message.
pub fn check_conversion_preflight(
    preset: ExportPreset,
    options: &PresetOptions,
    binaries: &MediaBinaries,
) -> Result<(), String> {
    if binaries.ffmpeg.is_none() {
        return Err("ffmpeg not found on PATH (or configure its path in Settings -> Tools).".into());
    }

    match preset {
        ExportPreset::Av2 => {
            if binaries.avmenc.is_none() {
                return Err(
                    "AV2 preset requires `avmenc` (install AVM encoder or set its path in Settings → Tools)."
                        .to_string(),
                );
            }
        }
        ExportPreset::TvAvcIntra | ExportPreset::XdcamHd422 => {
            let requires_bmx = !matches!(
                options.mxf_wrapper,
                MxfWrapperMode::AutoBmx | MxfWrapperMode::FfmpegOnly
            );
            if requires_bmx && binaries.bmxtranswrap.is_none() {
                return Err(format!(
                    "{} requires `bmxtranswrap` for {} wrapping (install bmxtools or switch MXF wrapper mode to Auto/FFmpeg in Settings).",
                    preset.display_name(),
                    options.mxf_wrapper.label()
                ));
            }
        }
        ExportPreset::DnxHr
            if options.dnxhr_container == amc_core::DnxHrContainer::Mxf
                && !matches!(
                    options.mxf_wrapper,
                    MxfWrapperMode::AutoBmx | MxfWrapperMode::FfmpegOnly
                )
                && binaries.bmxtranswrap.is_none() =>
        {
            return Err(format!(
                "DNxHR MXF requires `bmxtranswrap` for {} wrapping (install bmxtools or switch MXF wrapper mode to Auto/FFmpeg in Settings).",
                options.mxf_wrapper.label()
            ));
        }
        ExportPreset::Dcp => {
            if options.dcp_max_bitrate_mbps == 0 || options.dcp_fps == 0 {
                return Err("Invalid DCP settings: frame rate and max bitrate must be greater than zero.".into());
            }
        }
        ExportPreset::Imf
            if options.imf_profile != amc_core::ImfProfile::App2eJ2k
                && options.mxf_wrapper != MxfWrapperMode::FfmpegOnly
                && binaries.bmxtranswrap.is_none()
                && binaries.raw2bmx.is_none() =>
        {
            // Non-fatal fallback exists via FFmpeg; only enforce strict BMX when explicitly requested.
            if !matches!(options.mxf_wrapper, MxfWrapperMode::AutoBmx) {
                return Err(format!(
                    "{} requires `bmxtranswrap` or `raw2bmx` for strict MXF wrapping.",
                    options.imf_profile.label()
                ));
            }
        }
        _ => {}
    }

    Ok(())
}

/// Moves a file or directory to the user's OS Trash (XDG Trash on Linux, `~/.Trash` / Finder on macOS).
/// Never silently deletes files across volumes (`EXDEV`) on macOS.
fn path_entry_exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

#[cfg(any(test, target_os = "macos"))]
fn unique_trash_entry(dir: &Path, name: &str) -> (String, std::path::PathBuf) {
    let direct = dir.join(name);
    if !path_entry_exists(&direct) {
        return (name.to_string(), direct);
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let candidate_name = format!("{ts}_{name}");
    let candidate = dir.join(&candidate_name);
    if !path_entry_exists(&candidate) {
        return (candidate_name, candidate);
    }
    for n in 2u32..=10_000 {
        let next_name = format!("{ts}_{n}_{name}");
        let next = dir.join(&next_name);
        if !path_entry_exists(&next) {
            return (next_name, next);
        }
    }
    let fallback_name = format!("{ts}_{}_{name}", uuid::Uuid::new_v4());
    let fallback = dir.join(&fallback_name);
    (fallback_name, fallback)
}

/// Atomically reserves a unique `<dest_name>.trashinfo` via `O_CREAT | O_EXCL` per Freedesktop
/// Trash specification so concurrent trashes of files sharing a basename cannot overwrite each
/// other in `Trash/files`.
#[cfg(all(unix, not(target_os = "macos")))]
fn reserve_xdg_trash_entry(
    files_dir: &Path,
    info_dir: &Path,
    name: &str,
    info_content: &str,
) -> std::io::Result<(std::path::PathBuf, std::path::PathBuf)> {
    use std::io::Write as _;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let try_reserve = |cand_name: &str| -> std::io::Result<Option<(std::path::PathBuf, std::path::PathBuf)>> {
        let dest = files_dir.join(cand_name);
        if path_entry_exists(&dest) {
            return Ok(None);
        }
        let info_path = info_dir.join(format!("{cand_name}.trashinfo"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_path)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(info_content.as_bytes()) {
                    let _ = std::fs::remove_file(&info_path);
                    return Err(e);
                }
                Ok(Some((dest, info_path)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(e),
        }
    };
    if let Some(pair) = try_reserve(name)? {
        return Ok(pair);
    }
    let first_ts = format!("{ts}_{name}");
    if let Some(pair) = try_reserve(&first_ts)? {
        return Ok(pair);
    }
    for n in 2u32..=1_000 {
        let cand = format!("{ts}_{n}_{name}");
        if let Some(pair) = try_reserve(&cand)? {
            return Ok(pair);
        }
    }
    let fallback = format!("{ts}_{}_{name}", uuid::Uuid::new_v4());
    try_reserve(&fallback)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AlreadyExists, "failed to reserve trash slot")
    })
}

#[cfg(test)]
std::thread_local! {
    static TEST_TRASH_DIR: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_trash_dir<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    struct ResetGuard(Option<std::path::PathBuf>);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            TEST_TRASH_DIR.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_TRASH_DIR.with(|slot| slot.borrow_mut().replace(dir.to_path_buf()));
    let _guard = ResetGuard(prev);
    f()
}

pub fn move_to_trash(path: &Path) -> std::io::Result<()> {
    if !path_entry_exists(path) {
        return Ok(());
    }
    #[cfg(test)]
    if let Some(test_dir) = TEST_TRASH_DIR.with(|slot| slot.borrow().clone()) {
        std::fs::create_dir_all(&test_dir)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing filename"))?;
        let (_dest_name, dest) = unique_trash_entry(&test_dir, name);
        return std::fs::rename(path, &dest);
    }
    #[cfg(target_os = "macos")]
    {
        let mut rename_err: Option<std::io::Error> = None;
        if let Ok(home) = std::env::var("HOME") {
            let trash_dir = std::path::PathBuf::from(home).join(".Trash");
            if trash_dir.is_dir()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                let (_dest_name, dest) = unique_trash_entry(&trash_dir, name);
                match std::fs::rename(path, &dest) {
                    Ok(()) => return Ok(()),
                    Err(e) => rename_err = Some(e),
                }
            }
        }
        // Handle external drives / secondary APFS volumes (EXDEV = 18 on macOS) via Finder Trash.
        if let Ok(status) = Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "tell application \"Finder\" to delete (POSIX file (item 1 of argv) as alias)",
                "-e",
                "end run",
                "--",
            ])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            && status.success()
            && !path.exists()
        {
            return Ok(());
        }
        let kind = rename_err
            .as_ref()
            .map(|e| e.kind())
            .unwrap_or(std::io::ErrorKind::Other);
        let detail = rename_err
            .map(|e| format!(": {e}"))
            .unwrap_or_default();
        Err(std::io::Error::new(
            kind,
            format!(
                "Refusing to permanently delete '{}' after macOS Trash move failed{detail}",
                path.display()
            ),
        ))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Try `gio trash` first (standard Freedesktop Trash implementation that writes `.trashinfo` properly).
        if let Ok(status) = Command::new("gio")
            .args(["trash", "--"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            && status.success()
        {
            return Ok(());
        }
        // Pure-Rust Freedesktop Trash fallback (`$XDG_DATA_HOME/Trash/files` + `info/*.trashinfo`).
        let mut rename_err: Option<std::io::Error> = None;
        let data_home = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| std::path::PathBuf::from(h).join(".local/share"))
            });
        if let Some(base) = data_home {
            let files_dir = base.join("Trash/files");
            let info_dir = base.join("Trash/info");
            if std::fs::create_dir_all(&files_dir).is_ok()
                && std::fs::create_dir_all(&info_dir).is_ok()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                // Preserve the symlink's own path in `.trashinfo` (canonicalize only its parent
                // directory rather than dereferencing the symlink target itself).
                let orig = if let Some(parent) = path.parent() {
                    let base_parent = std::fs::canonicalize(parent)
                        .unwrap_or_else(|_| parent.to_path_buf());
                    base_parent.join(name)
                } else {
                    path.to_path_buf()
                };
                let encoded_path = percent_encode_trash_path(&orig.to_string_lossy());
                let deletion_date = format_utc_trash_timestamp();
                let info_content = format!(
                    "[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n"
                );
                match reserve_xdg_trash_entry(&files_dir, &info_dir, name, &info_content) {
                    Ok((dest, info_path)) => match std::fs::rename(path, &dest) {
                        Ok(()) => return Ok(()),
                        Err(err) => {
                            let _ = std::fs::remove_file(&info_path);
                            rename_err = Some(err);
                        }
                    },
                    Err(err) => rename_err = Some(err),
                }
            }
        }
        let kind = rename_err
            .as_ref()
            .map(|e| e.kind())
            .unwrap_or(std::io::ErrorKind::Other);
        let detail = rename_err
            .map(|e| format!(": {e}"))
            .unwrap_or_default();
        Err(std::io::Error::new(
            kind,
            format!(
                "Refusing to permanently delete '{}' after Freedesktop Trash move failed{detail}",
                path.display()
            ),
        ))
    }
    #[cfg(not(unix))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!(
                "OS Trash is unsupported on this platform; refusing to permanently delete '{}'",
                path.display()
            ),
        ))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn percent_encode_trash_path(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(all(unix, not(target_os = "macos")))]
fn format_utc_trash_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    // Civil date from Unix epoch days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}")
}

// ============================================================================
// Cross-platform Desktop Completion Notification
// ============================================================================

fn spawn_and_reap(mut cmd: Command) {
    if let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        let _ = std::thread::Builder::new()
            .name("amc-child-reaper".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }
}

/// Sends a non-blocking OS desktop notification when a batch conversion finishes.
pub fn send_desktop_notification(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(notify) = which::which("notify-send") {
            let mut cmd = Command::new(notify);
            cmd.args(["-a", "Aagedal Media Converter", "--", title, body]);
            spawn_and_reap(cmd);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| {
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace(['\r', '\n'], " ")
        };
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            esc(body),
            esc(title)
        );
        let mut cmd = Command::new("osascript");
        cmd.args(["-e", &script]);
        spawn_and_reap(cmd);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (title, body);
    }
}

/// Synthesizes a subtle, pleasant 16-bit 22.05 kHz mono PCM WAV chime in memory
/// (ascending C5 -> E5 for success, gentle descending E4 -> C4 for error) so no
/// binary audio assets need to be bundled (Swift `SoundManager.swift` parity).
pub fn generate_chime_wav(is_error: bool) -> Vec<u8> {
    const SAMPLE_RATE: u32 = 22_050;
    let notes: &[(f64, f64)] = if is_error {
        &[(329.63, 0.14), (261.63, 0.22)]
    } else {
        &[(523.25, 0.11), (659.25, 0.20)]
    };

    let mut samples: Vec<i16> = Vec::new();
    for &(freq, dur_secs) in notes {
        let count = (SAMPLE_RATE as f64 * dur_secs) as usize;
        for i in 0..count {
            let t = i as f64 / SAMPLE_RATE as f64;
            let progress = i as f64 / count.max(1) as f64;
            // Smooth Hann-like attack/decay envelope to avoid clicks.
            let env = (std::f64::consts::PI * progress).sin().powf(0.85);
            let tone = (2.0 * std::f64::consts::PI * freq * t).sin()
                + 0.25 * (2.0 * std::f64::consts::PI * freq * 2.0 * t).sin();
            let amp = (tone * env * 0.22 * i16::MAX as f64).clamp(i16::MIN as f64, i16::MAX as f64);
            samples.push(amp as i16);
        }
    }

    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

/// Plays a non-blocking completion chime (`is_error = false` for success, `true` for error)
/// using the platform audio player (`paplay` / `pw-play` / `aplay` on Linux, `afplay` on macOS).
pub fn play_completion_sound(is_error: bool) {
    let sounds_dir = if let Some(proj) =
        directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
    {
        proj.cache_dir().join("sounds")
    } else {
        std::env::temp_dir().join("amc-sounds")
    };
    if std::fs::create_dir_all(&sounds_dir).is_err() {
        return;
    }
    let wav_path = sounds_dir.join(if is_error { "error.wav" } else { "done.wav" });
    if !wav_path.is_file() {
        let wav = generate_chime_wav(is_error);
        if std::fs::write(&wav_path, wav).is_err() {
            return;
        }
    }

    #[cfg(target_os = "linux")]
    {
        for bin in ["paplay", "pw-play", "aplay"] {
            if let Ok(path) = which::which(bin) {
                let mut cmd = Command::new(path);
                if bin == "aplay" {
                    cmd.arg("-q");
                }
                cmd.arg(&wav_path);
                spawn_and_reap(cmd);
                return;
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("afplay");
        cmd.arg(&wav_path);
        spawn_and_reap(cmd);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = wav_path;
    }
}

// ============================================================================
// Managed Preview Cache Cleanup Policy (Swift PreviewCacheCleanupPolicy.swift)
// ============================================================================

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewCacheCleanupReport {
    pub removed_files: usize,
    pub reclaimed_bytes: u64,
    pub remaining_bytes: u64,
}

/// Returns the managed preview/thumbnail/waveform cache directory for Aagedal Media Converter.
pub fn preview_cache_dir() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "aagedal", "AagedalMediaConverter") {
        return dirs.cache_dir().join("previews");
    }
    std::env::temp_dir().join("aagedal-media-converter-previews")
}

/// Computes a content-addressed cache file path inside [`preview_cache_dir()`] keyed by the
/// input file's canonical path, byte length, modification timestamp, artifact `kind`, and `params`.
pub fn preview_cache_artifact_path(
    kind: &str,
    input: &Path,
    params: &str,
    ext: &str,
) -> Option<PathBuf> {
    let meta = std::fs::metadata(input).ok()?;
    let size = meta.len();
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let canon = std::fs::canonicalize(input).unwrap_or_else(|_| input.to_path_buf());
    let key_material = format!("{kind}|{}|{size}|{mtime_nanos}|{params}", canon.display());
    let hash = amc_core::sha256_hex(key_material.as_bytes());
    Some(preview_cache_dir().join(format!("{kind}_{}.{ext}", &hash[..24])))
}

/// Reads a cached preview artifact if present and non-empty.
pub fn read_preview_cache_bytes(
    kind: &str,
    input: &Path,
    params: &str,
    ext: &str,
) -> Option<Vec<u8>> {
    let path = preview_cache_artifact_path(kind, input, params, ext)?;
    let bytes = std::fs::read(&path).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// Atomically writes a preview artifact into [`preview_cache_dir()`] (best-effort; never fails caller).
pub fn write_preview_cache_bytes(
    kind: &str,
    input: &Path,
    params: &str,
    ext: &str,
    bytes: &[u8],
) {
    if bytes.is_empty() {
        return;
    }
    let Some(path) = preview_cache_artifact_path(kind, input, params, ext) else {
        return;
    };
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let tmp = path.with_extension(format!(
        "{ext}.tmp.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Measures total disk usage in bytes under `dir` (recursively, never following symlinks).
pub fn measure_dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            total = total.saturating_add(measure_dir_bytes(&p));
        } else if ft.is_file()
            && let Ok(meta) = entry.metadata()
        {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Measures total disk usage in bytes of the managed preview cache.
pub fn measure_preview_cache_bytes() -> u64 {
    measure_dir_bytes(&preview_cache_dir())
}

/// Applies `policy` to a cache directory, deleting files older than the policy window.
pub fn apply_preview_cache_policy_in_dir(
    dir: &Path,
    policy: PreviewCacheCleanupPolicy,
) -> PreviewCacheCleanupReport {
    let mut report = PreviewCacheCleanupReport::default();
    if !dir.is_dir() {
        return report;
    }
    let Some(max_age_secs) = policy.max_age_secs() else {
        report.remaining_bytes = measure_dir_bytes(dir);
        return report;
    };

    let now = SystemTime::now();
    let cutoff = Duration::from_secs(max_age_secs);

    fn walk_clean(
        dir: &Path,
        now: SystemTime,
        cutoff: Duration,
        purge_all: bool,
        report: &mut PreviewCacheCleanupReport,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let p = entry.path();
            if ft.is_dir() {
                walk_clean(&p, now, cutoff, purge_all, report);
                let _ = std::fs::remove_dir(&p);
            } else if ft.is_file()
                && let Ok(meta) = entry.metadata()
            {
                let size = meta.len();
                let expired = if purge_all {
                    true
                } else {
                    let ts = meta
                        .accessed()
                        .ok()
                        .or_else(|| meta.modified().ok())
                        .unwrap_or(now);
                    now.duration_since(ts).unwrap_or_default() >= cutoff
                };
                if expired {
                    if std::fs::remove_file(&p).is_ok() {
                        report.removed_files += 1;
                        report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(size);
                    }
                } else {
                    report.remaining_bytes = report.remaining_bytes.saturating_add(size);
                }
            }
        }
    }

    walk_clean(dir, now, cutoff, max_age_secs == 0, &mut report);
    report
}

/// Applies the configured `PreviewCacheCleanupPolicy` to the default managed preview cache.
pub fn apply_preview_cache_policy(policy: PreviewCacheCleanupPolicy) -> PreviewCacheCleanupReport {
    apply_preview_cache_policy_in_dir(&preview_cache_dir(), policy)
}

/// Immediately clears all files in the managed preview cache.
pub fn clear_preview_cache() -> PreviewCacheCleanupReport {
    apply_preview_cache_policy(PreviewCacheCleanupPolicy::PurgeOnLaunch)
}

// ---------------------------------------------------------------------------
// Output Ownership Safety & Growing Recording Registry
// (ported from Swift `FileSafetyUtils.swift` & `GrowingRecordingTag.swift`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompletedOutputMarker {
    pub path: std::path::PathBuf,
    pub size_bytes: u64,
    pub modified_secs: u64,
    pub completed_at_utc: u64,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CompletedOutputLedger {
    pub entries: std::collections::BTreeMap<String, CompletedOutputMarker>,
}

impl CompletedOutputLedger {
    fn process_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    /// Runs a synchronized read-modify-write update on the default `CompletedOutputLedger`
    /// file so concurrent completion markers and cleanup passes cannot clobber each other.
    pub fn update_default<R>(f: impl FnOnce(&mut Self) -> R) -> R {
        let _guard = Self::process_lock().lock().unwrap_or_else(|e| e.into_inner());
        let path = Self::default_path();
        let mut ledger = Self::load_from(&path);
        let res = f(&mut ledger);
        let _ = ledger.save_to(&path);
        res
    }

    pub fn default_path() -> std::path::PathBuf {
        if let Some(proj) = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        {
            proj.cache_dir().join("completed_outputs.json")
        } else {
            std::env::temp_dir().join("amc-completed-outputs.json")
        }
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        amc_core::atomic_write_string(path, &json)
    }

    /// Records `(size, mtime)` of a completed regular non-symlink output file so future
    /// automated cleanup only deletes outputs still owned and unmodified externally.
    pub fn mark_completed(&mut self, output: &std::path::Path) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(output) else {
            return false;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            return false;
        }
        let modified_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let completed_at_utc = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let canonical = std::fs::canonicalize(output).unwrap_or_else(|_| output.to_path_buf());
        let key = canonical.to_string_lossy().into_owned();
        self.entries.insert(
            key,
            CompletedOutputMarker {
                path: canonical,
                size_bytes: meta.len(),
                modified_secs,
                completed_at_utc,
            },
        );
        true
    }

    /// Returns true only if `output` is a recorded completed output whose current file size and
    /// modification timestamp still match the recorded values.
    pub fn is_unmodified_owned_output(&self, output: &std::path::Path) -> bool {
        let raw_key = output.to_string_lossy();
        let marker = self.entries.get(raw_key.as_ref()).or_else(|| {
            std::fs::canonicalize(output)
                .ok()
                .and_then(|c| self.entries.get(c.to_string_lossy().as_ref()))
        });
        let Some(marker) = marker else {
            return false;
        };
        let Ok(meta) = std::fs::symlink_metadata(output) else {
            return false;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            return false;
        }
        let modified_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        meta.len() == marker.size_bytes && modified_secs == marker.modified_secs
    }
}

/// Tracks active screen-capture / growing recording paths so any crash-orphaned recording tags
/// can be inspected or cleared cleanly on next launch (ported from Swift `GrowingRecordingTag.swift`).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct GrowingRecordingRegistry {
    pub active_paths: Vec<std::path::PathBuf>,
}

impl GrowingRecordingRegistry {
    fn process_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    /// Runs a synchronized read-modify-write update on the default `GrowingRecordingRegistry`
    /// file so overlapping capture start/stop calls cannot lose updates.
    pub fn update_default<R>(f: impl FnOnce(&mut Self) -> R) -> R {
        let _guard = Self::process_lock().lock().unwrap_or_else(|e| e.into_inner());
        let path = Self::default_path();
        let mut reg = Self::load_from(&path);
        let res = f(&mut reg);
        let _ = reg.save_to(&path);
        res
    }

    pub fn default_path() -> std::path::PathBuf {
        if let Some(proj) = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        {
            proj.cache_dir().join("growing_recordings.json")
        } else {
            std::env::temp_dir().join("amc-growing-recordings.json")
        }
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        amc_core::atomic_write_string(path, &json)
    }

    pub fn register(&mut self, recording_path: std::path::PathBuf) {
        if !self.active_paths.contains(&recording_path) {
            self.active_paths.push(recording_path);
        }
    }

    pub fn clear(&mut self, recording_path: &std::path::Path) {
        self.active_paths.retain(|p| p != recording_path);
    }

    /// Drains all stale paths left behind from a previous crashed session.
    pub fn drain_stale(&mut self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.active_paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn preflight_detects_missing_ffmpeg_and_bmxtranswrap() {
        let empty = MediaBinaries {
            ffmpeg: None,
            ffprobe: None,
            mpv: None,
            raw2bmx: None,
            bmxtranswrap: None,
            mxf2raw: None,
            yt_dlp: None,
            yt_dlp_rs: None,
            deno: None,
            whisper: None,
            rclone: None,
            tesseract: None,
            mkvextract: None,
            avmenc: None,
            avmdec: None,
            ssimulacra2: None,
            silero_vad: None,
            mcp_server: None,
        };
        assert!(check_conversion_preflight(ExportPreset::H264, &PresetOptions::default(), &empty).is_err());

        let ffmpeg_only = MediaBinaries {
            ffmpeg: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ..empty.clone()
        };
        assert!(check_conversion_preflight(ExportPreset::H264, &PresetOptions::default(), &ffmpeg_only).is_ok());

        let rdd9_opts = PresetOptions {
            mxf_wrapper: MxfWrapperMode::BmxRdd9,
            ..Default::default()
        };
        assert!(check_conversion_preflight(ExportPreset::XdcamHd422, &rdd9_opts, &ffmpeg_only).is_err());
        assert!(check_conversion_preflight(ExportPreset::Av2, &PresetOptions::default(), &ffmpeg_only).is_err());

        let with_bmx = MediaBinaries {
            bmxtranswrap: Some(PathBuf::from("/usr/bin/bmxtranswrap")),
            avmenc: Some(PathBuf::from("/usr/bin/avmenc")),
            ..ffmpeg_only
        };
        assert!(check_conversion_preflight(ExportPreset::Av2, &PresetOptions::default(), &with_bmx).is_ok());
        assert!(check_conversion_preflight(ExportPreset::XdcamHd422, &rdd9_opts, &with_bmx).is_ok());
    }

    #[test]
    fn preview_cache_policy_measures_and_purges_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("thumb1.png"), vec![1u8; 256]).unwrap();
        std::fs::write(dir.path().join("thumb2.png"), vec![2u8; 512]).unwrap();
        assert_eq!(measure_dir_bytes(dir.path()), 768);

        let manual = apply_preview_cache_policy_in_dir(dir.path(), PreviewCacheCleanupPolicy::Manual);
        assert_eq!(manual.removed_files, 0);
        assert_eq!(manual.remaining_bytes, 768);

        let keep = apply_preview_cache_policy_in_dir(dir.path(), PreviewCacheCleanupPolicy::Keep3Days);
        assert_eq!(keep.removed_files, 0);
        assert_eq!(keep.remaining_bytes, 768);

        let purge = apply_preview_cache_policy_in_dir(dir.path(), PreviewCacheCleanupPolicy::PurgeOnLaunch);
        assert_eq!(purge.removed_files, 2);
        assert_eq!(purge.reclaimed_bytes, 768);
        assert_eq!(purge.remaining_bytes, 0);
    }

    #[cfg(unix)]
    #[test]
    fn preview_cache_policy_skips_symlinks_pointing_outside_cache_dir() {
        let cache_dir = tempfile::tempdir().unwrap();
        let outside_dir = tempfile::tempdir().unwrap();
        let secret = outside_dir.path().join("important.mov");
        std::fs::write(&secret, vec![9u8; 1024]).unwrap();

        let link_file = cache_dir.path().join("escape_file.mov");
        std::os::unix::fs::symlink(&secret, &link_file).unwrap();
        let link_dir = cache_dir.path().join("escape_dir");
        std::os::unix::fs::symlink(outside_dir.path(), &link_dir).unwrap();

        // Symlinks must not be counted or traversed/deleted
        assert_eq!(measure_dir_bytes(cache_dir.path()), 0);
        let report = apply_preview_cache_policy_in_dir(
            cache_dir.path(),
            PreviewCacheCleanupPolicy::PurgeOnLaunch,
        );
        assert_eq!(report.removed_files, 0);
        assert!(secret.exists(), "external symlink target must never be deleted");
    }

    #[test]
    fn completed_output_ledger_detects_external_modifications() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out.mp4");
        std::fs::write(&file, b"original-bytes").unwrap();

        let ledger_path = dir.path().join("ledger.json");
        let mut ledger = CompletedOutputLedger::default();
        assert!(ledger.mark_completed(&file));
        ledger.save_to(&ledger_path).unwrap();

        let reloaded = CompletedOutputLedger::load_from(&ledger_path);
        assert!(reloaded.is_unmodified_owned_output(&file));

        // External overwrite changes size -> no longer eligible for automated cleanup!
        std::fs::write(&file, b"user-edited-different-content").unwrap();
        assert!(!reloaded.is_unmodified_owned_output(&file));
    }

    #[test]
    fn generates_valid_pcm_wav_completion_chimes() {
        for is_error in [false, true] {
            let wav = generate_chime_wav(is_error);
            assert!(wav.len() > 44);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[36..40], b"data");
            let pcm = &wav[44..];
            assert!(pcm.iter().any(|&b| b != 0));
        }
    }
}

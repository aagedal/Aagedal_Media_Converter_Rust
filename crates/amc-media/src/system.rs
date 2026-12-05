use crate::binaries::MediaBinaries;
use amc_core::{ExportPreset, MxfWrapperMode, PresetOptions};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

// ============================================================================
// Cross-platform System Sleep / Idle Power Assertion
// ============================================================================

struct AssertionState {
    holders: usize,
    child: Option<Child>,
}

static POWER_ASSERTION: OnceLock<Mutex<AssertionState>> = OnceLock::new();

fn state() -> &'static Mutex<AssertionState> {
    POWER_ASSERTION.get_or_init(|| {
        Mutex::new(AssertionState {
            holders: 0,
            child: None,
        })
    })
}

/// RAII token that keeps the system awake while held (ref-counted across concurrent jobs).
///
/// - On Linux: spawns `systemd-inhibit --what=idle:sleep --mode=block sleep infinity` when available.
/// - On macOS: spawns `caffeinate -i -s -w <pid>`.
/// - Gracefully no-ops if the OS helper binary is unavailable.
pub struct PowerAssertionGuard {
    active: bool,
}

impl PowerAssertionGuard {
    pub fn acquire(reason: &str) -> Self {
        let Ok(mut guard) = state().lock() else {
            return Self { active: false };
        };
        guard.holders += 1;
        if guard.holders == 1 && guard.child.is_none() {
            guard.child = spawn_inhibitor(reason);
        }
        Self { active: true }
    }
}

impl Drop for PowerAssertionGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let Ok(mut guard) = state().lock() else {
            return;
        };
        guard.holders = guard.holders.saturating_sub(1);
        if guard.holders == 0
            && let Some(mut child) = guard.child.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn spawn_inhibitor(reason: &str) -> Option<Child> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(inhibit) = which::which("systemd-inhibit") {
            return Command::new(inhibit)
                .args([
                    "--what=idle:sleep",
                    "--who=Aagedal Media Converter",
                    &format!("--why={reason}"),
                    "--mode=block",
                    "sleep",
                    "infinity",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let _ = reason;
        let pid = std::process::id().to_string();
        Command::new("caffeinate")
            .args(["-i", "-s", "-w", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = reason;
        None
    }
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
        _ => {}
    }

    Ok(())
}

// ============================================================================
// Cross-platform Desktop Completion Notification
// ============================================================================

/// Sends a non-blocking OS desktop notification when a batch conversion finishes.
pub fn send_desktop_notification(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(notify) = which::which("notify-send") {
            let _ = Command::new(notify)
                .args(["-a", "Aagedal Media Converter", title, body])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            esc(body),
            esc(title)
        );
        let _ = Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (title, body);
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
            whisper: None,
            rclone: None,
            tesseract: None,
            silero_vad: None,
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

        let with_bmx = MediaBinaries {
            bmxtranswrap: Some(PathBuf::from("/usr/bin/bmxtranswrap")),
            ..ffmpeg_only
        };
        assert!(check_conversion_preflight(ExportPreset::XdcamHd422, &rdd9_opts, &with_bmx).is_ok());
    }
}

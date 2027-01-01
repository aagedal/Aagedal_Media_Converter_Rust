use crate::binaries::MediaBinaries;
use amc_core::{
    CaptureAudioDevice, CaptureBackend, CaptureDisplay, CaptureRegion, CaptureRequest,
};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("No screen capture backend found (install gpu-screen-recorder, wl-screenrec, wf-recorder, or ffmpeg)")]
    NoBackendAvailable,
    #[error("Interactive region selection requires `slurp` on Wayland")]
    RegionPickerUnavailable,
    #[error("Region selection cancelled")]
    Cancelled,
    #[error("Preview capture unavailable (install `grim` on Wayland or `ffmpeg`)")]
    PreviewUnavailable,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Screen capture failed: {0}")]
    ProcessFailed(String),
}

/// Discovered screen capture binaries & platform capabilities.
#[derive(Debug, Clone, Default)]
pub struct CaptureCapabilities {
    pub gpu_screen_recorder: Option<PathBuf>,
    pub wl_screenrec: Option<PathBuf>,
    pub wf_recorder: Option<PathBuf>,
    pub slurp: Option<PathBuf>,
    pub grim: Option<PathBuf>,
    pub hyprctl: Option<PathBuf>,
    pub pactl: Option<PathBuf>,
    /// PulseAudio/PipeWire recorder used for the capture level meters.
    pub parec: Option<PathBuf>,
    pub xrandr: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffmpeg_x11grab: bool,
    /// FFmpeg can read PulseAudio sources (meter fallback without `parec`).
    pub ffmpeg_pulse: bool,
    pub is_wayland: bool,
    pub x11_display: Option<String>,
}

fn probe_ffmpeg_x11grab(ffmpeg_path: Option<&Path>) -> bool {
    probe_ffmpeg_input_device(ffmpeg_path, "x11grab")
}

fn probe_ffmpeg_input_device(ffmpeg_path: Option<&Path>, device: &str) -> bool {
    let Some(ffmpeg) = ffmpeg_path else {
        return false;
    };
    let Ok(out) = Command::new(ffmpeg)
        .args(["-hide_banner", "-devices"])
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let flags = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        flags.contains('D') && name == device
    })
}

impl CaptureCapabilities {
    pub fn discover(binaries: &MediaBinaries) -> Self {
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11_display = std::env::var("DISPLAY").ok().filter(|d| !d.trim().is_empty());
        let ffmpeg_x11grab = x11_display.is_some() && probe_ffmpeg_x11grab(binaries.ffmpeg.as_deref());
        let parec = which::which("parec").ok();
        let ffmpeg_pulse = cfg!(target_os = "linux")
            && parec.is_none()
            && probe_ffmpeg_input_device(binaries.ffmpeg.as_deref(), "pulse");

        Self {
            gpu_screen_recorder: which::which("gpu-screen-recorder").ok(),
            wl_screenrec: which::which("wl-screenrec").ok(),
            wf_recorder: which::which("wf-recorder").ok(),
            slurp: which::which("slurp").ok(),
            grim: which::which("grim").ok(),
            hyprctl: which::which("hyprctl").ok(),
            pactl: which::which("pactl").ok(),
            parec,
            xrandr: which::which("xrandr").ok(),
            ffmpeg: binaries.ffmpeg.clone(),
            ffmpeg_x11grab,
            ffmpeg_pulse,
            is_wayland,
            x11_display,
        }
    }

    pub fn available_backends(&self) -> Vec<CaptureBackend> {
        let mut out = Vec::new();
        #[cfg(target_os = "macos")]
        {
            if self.ffmpeg.is_some() {
                out.push(CaptureBackend::FfmpegAvFoundation);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            if self.gpu_screen_recorder.is_some() {
                out.push(CaptureBackend::GpuScreenRecorder);
            }
            if self.is_wayland && self.wl_screenrec.is_some() {
                out.push(CaptureBackend::WlScreenrec);
            }
            if self.is_wayland && self.wf_recorder.is_some() {
                out.push(CaptureBackend::WfRecorder);
            }
            if self.ffmpeg.is_some() && self.x11_display.is_some() && self.ffmpeg_x11grab {
                out.push(CaptureBackend::FfmpegX11Grab);
            }
        }
        out
    }

    pub fn preferred_backend(&self) -> Option<CaptureBackend> {
        self.available_backends().into_iter().next()
    }

    pub fn can_pick_region(&self) -> bool {
        self.is_wayland && self.slurp.is_some()
    }

    pub fn can_preview(&self) -> bool {
        (self.is_wayland && self.grim.is_some())
            || (self.ffmpeg.is_some()
                && ((self.x11_display.is_some() && self.ffmpeg_x11grab) || cfg!(target_os = "macos")))
    }
}

/// Parses `hyprctl monitors -j` JSON output into `CaptureDisplay` entries.
pub fn parse_hyprctl_monitors_json(raw: &str) -> Vec<CaptureDisplay> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut displays = Vec::new();
    for item in arr {
        let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let width = item.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let height = item.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let x = item.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = item.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let refresh = item.get("refreshRate").and_then(|v| v.as_f64());
        let focused = item.get("focused").and_then(|v| v.as_bool()).unwrap_or(false);
        let desc = item
            .get("description")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());
        let label = match desc {
            Some(d) => format!("{name} — {}", d.chars().take(28).collect::<String>()),
            None => name.to_string(),
        };
        let supports_hdr = item
            .get("currentFormat")
            .and_then(|v| v.as_str())
            .is_some_and(|f| f.contains("10") || f.to_ascii_lowercase().contains("hdr"))
            || item
                .get("colorManagementPreset")
                .and_then(|v| v.as_str())
                .is_some_and(|f| f.to_ascii_lowercase().contains("hdr"));
        displays.push(CaptureDisplay {
            id: name.to_string(),
            name: label,
            width,
            height,
            x,
            y,
            refresh_hz: refresh,
            is_primary: focused,
            supports_hdr,
        });
    }
    displays
}

/// Parses `xrandr --query` stdout into `CaptureDisplay` entries for X11 multi-monitor capture.
pub fn parse_xrandr_monitors(raw: &str) -> Vec<CaptureDisplay> {
    let mut displays: Vec<CaptureDisplay> = Vec::new();
    for line in raw.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 && parts[1] == "connected" {
                let id = parts[0].to_string();
                let is_primary = parts.get(2).copied() == Some("primary");
                // Find geometry token `WxH+X+Y`
                let geom = parts.iter().skip(2).find_map(|tok| {
                    let (dims, rest) = tok.split_once('+')?;
                    let (w_s, h_s) = dims.split_once('x')?;
                    let (x_s, y_s) = rest.split_once('+')?;
                    Some((
                        w_s.parse::<u32>().ok()?,
                        h_s.parse::<u32>().ok()?,
                        x_s.parse::<i32>().ok()?,
                        y_s.parse::<i32>().ok()?,
                    ))
                });
                if let Some((width, height, x, y)) = geom {
                    displays.push(CaptureDisplay {
                        id: id.clone(),
                        name: id,
                        width,
                        height,
                        x,
                        y,
                        refresh_hz: None,
                        is_primary,
                        supports_hdr: false,
                    });
                }
            }
        } else if let Some(last) = displays.last_mut()
            && last.refresh_hz.is_none()
            && line.contains('*')
        {
            // Active mode line e.g. `   2560x1440     143.91*+  59.95`
            for tok in line.split_whitespace().skip(1) {
                if tok.contains('*') {
                    let cleaned = tok.trim_end_matches(['*', '+']);
                    if let Ok(hz) = cleaned.parse::<f64>()
                        && hz.is_finite()
                        && hz > 0.0
                    {
                        last.refresh_hz = Some(hz);
                        break;
                    }
                }
            }
        }
    }
    displays
}

/// Parses `gpu-screen-recorder --list-monitors` (`NAME|WxH`) output.
pub fn parse_gsr_monitors(raw: &str) -> Vec<CaptureDisplay> {
    let mut displays = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        let Some((name, dims)) = trimmed.split_once('|') else {
            continue;
        };
        let (w, h) = dims
            .split_once('x')
            .and_then(|(ws, hs)| Some((ws.parse::<u32>().ok()?, hs.parse::<u32>().ok()?)))
            .unwrap_or((0, 0));
        displays.push(CaptureDisplay {
            id: name.to_string(),
            name: name.to_string(),
            width: w,
            height: h,
            x: 0,
            y: 0,
            refresh_hz: None,
            is_primary: idx == 0,
            supports_hdr: false,
        });
    }
    displays
}

/// Floor of the capture level meters, as Swift's `ScreenCaptureManager.audioLevels`.
pub const CAPTURE_METER_FLOOR_DB: f32 = -60.0;
const CAPTURE_METER_RATE: usize = 48_000;
/// One reading per 50 ms, as Swift throttles its sample buffers.
const CAPTURE_METER_WINDOW_FRAMES: usize = CAPTURE_METER_RATE / 20;
/// Readings older than this show silence, e.g. after the source stops delivering audio.
const CAPTURE_METER_STALE: Duration = Duration::from_millis(500);

/// Sample peaks of one capture audio source, in dBFS (Swift `AudioLevels`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureAudioLevels {
    pub left_db: f32,
    pub right_db: f32,
}

impl CaptureAudioLevels {
    pub const SILENCE: Self = Self {
        left_db: CAPTURE_METER_FLOOR_DB,
        right_db: CAPTURE_METER_FLOOR_DB,
    };

    /// Peaks of interleaved stereo `f32le` PCM, floored at -60 dBFS.
    pub fn from_stereo_f32le(bytes: &[u8]) -> Self {
        let mut peaks = [0f32; 2];
        for (index, sample) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let value = f32::from_le_bytes(*sample);
            if value.is_finite() {
                let peak = &mut peaks[index % 2];
                *peak = peak.max(value.abs());
            }
        }
        let db = |amplitude: f32| {
            if amplitude > 0.0 {
                (20.0 * amplitude.log10()).max(CAPTURE_METER_FLOOR_DB)
            } else {
                CAPTURE_METER_FLOOR_DB
            }
        };
        Self {
            left_db: db(peaks[0]),
            right_db: db(peaks[1]),
        }
    }
}

/// Which capture input a level meter follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMeterSource {
    SystemAudio,
    Microphone,
}

/// The recorder command for a level meter: `parec`, or FFmpeg's PulseAudio input. A `None`
/// device follows the default output's monitor or the default input.
pub fn capture_meter_command(
    caps: &CaptureCapabilities,
    source: CaptureMeterSource,
    device: Option<&str>,
) -> Option<(PathBuf, Vec<String>)> {
    let device = device.map(str::to_string).unwrap_or_else(|| {
        match source {
            CaptureMeterSource::SystemAudio => "@DEFAULT_MONITOR@",
            CaptureMeterSource::Microphone => "@DEFAULT_SOURCE@",
        }
        .to_string()
    });
    let rate = CAPTURE_METER_RATE.to_string();
    if let Some(parec) = &caps.parec {
        let args = vec![
            "--raw".to_string(),
            "--format=float32le".to_string(),
            "--channels=2".to_string(),
            format!("--rate={rate}"),
            "--latency-msec=50".to_string(),
            format!("--device={device}"),
            "--client-name=Aagedal Media Converter".to_string(),
            "--stream-name=Capture level meter".to_string(),
        ];
        return Some((parec.clone(), args));
    }
    if caps.ffmpeg_pulse
        && let Some(ffmpeg) = &caps.ffmpeg
    {
        let args = [
            "-hide_banner", "-loglevel", "error", "-nostdin", "-f", "pulse", "-fragment_size",
            "3840", "-i", &device, "-ac", "2", "-ar", &rate, "-f", "f32le", "pipe:1",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
        return Some((ffmpeg.clone(), args));
    }
    None
}

/// Live sample peaks of one capture input, read from a recorder process that runs until this
/// is dropped (Swift meters the ScreenCaptureKit audio it captures).
pub struct CaptureLevelMonitor {
    child: Child,
    latest: std::sync::Arc<std::sync::Mutex<(CaptureAudioLevels, Instant)>>,
}

impl CaptureLevelMonitor {
    pub fn start(
        caps: &CaptureCapabilities,
        source: CaptureMeterSource,
        device: Option<&str>,
    ) -> Result<Self, CaptureError> {
        let (program, args) =
            capture_meter_command(caps, source, device).ok_or(CaptureError::NoBackendAvailable)?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdout = child.stdout.take().ok_or_else(|| {
            CaptureError::ProcessFailed("level meter has no output".to_string())
        })?;
        let latest = std::sync::Arc::new(std::sync::Mutex::new((
            CaptureAudioLevels::SILENCE,
            Instant::now(),
        )));
        let writer = latest.clone();
        std::thread::spawn(move || {
            let window = CAPTURE_METER_WINDOW_FRAMES * 8;
            let mut pending = Vec::with_capacity(window * 2);
            let mut buffer = vec![0u8; window];
            while let Ok(read) = stdout.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                pending.extend_from_slice(&buffer[..read]);
                while pending.len() >= window {
                    let levels = CaptureAudioLevels::from_stereo_f32le(&pending[..window]);
                    pending.drain(..window);
                    if let Ok(mut slot) = writer.lock() {
                        *slot = (levels, Instant::now());
                    }
                }
            }
        });
        Ok(Self { child, latest })
    }

    /// The latest reading, or silence once readings stop arriving.
    pub fn levels(&self) -> CaptureAudioLevels {
        self.latest
            .lock()
            .ok()
            .filter(|slot| slot.1.elapsed() < CAPTURE_METER_STALE)
            .map_or(CaptureAudioLevels::SILENCE, |slot| slot.0)
    }
}

impl Drop for CaptureLevelMonitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Parses `pactl list short sources` output into `CaptureAudioDevice` entries.
pub fn parse_pactl_sources(raw: &str) -> Vec<CaptureAudioDevice> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        let id = cols[1].trim();
        if id.is_empty() {
            continue;
        }
        let is_monitor = id.ends_with(".monitor");
        let label = id
            .trim_start_matches("alsa_output.")
            .trim_start_matches("alsa_input.")
            .replace(".monitor", " (System Audio)")
            .replace('_', " ");
        out.push(CaptureAudioDevice {
            id: id.to_string(),
            label,
            is_monitor,
        });
    }
    out
}

/// Parses `slurp -f "%x %y %w %h"` stdout into a `CaptureRegion`.
pub fn parse_slurp_region(raw: &str) -> Option<CaptureRegion> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() != 4 {
        return None;
    }
    let x = parts[0].parse::<i32>().ok()?;
    let y = parts[1].parse::<i32>().ok()?;
    let width = parts[2].parse::<u32>().ok()?;
    let height = parts[3].parse::<u32>().ok()?;
    let region = CaptureRegion {
        x,
        y,
        width,
        height,
    };
    region.is_valid().then_some(region)
}

/// Parses `wlr-randr --json` output into `CaptureDisplay` entries (Sway / Niri / River / Wayfire).
pub fn parse_wlr_randr_json(raw: &str) -> Vec<CaptureDisplay> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if item.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let current_mode = item
            .get("modes")
            .and_then(|v| v.as_array())
            .and_then(|modes| {
                modes
                    .iter()
                    .find(|m| m.get("current").and_then(|c| c.as_bool()) == Some(true))
                    .or_else(|| modes.first())
            });
        let width = current_mode
            .and_then(|m| m.get("width"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let height = current_mode
            .and_then(|m| m.get("height"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let refresh_hz = current_mode
            .and_then(|m| m.get("refresh"))
            .and_then(|v| v.as_f64())
            .filter(|r| *r > 1.0);
        let x = item
            .get("position")
            .and_then(|p| p.get("x"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        let y = item
            .get("position")
            .and_then(|p| p.get("y"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        let desc = item
            .get("description")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(name);
        out.push(CaptureDisplay {
            id: name.to_string(),
            name: if desc == name {
                name.to_string()
            } else {
                format!("{name} ({desc})")
            },
            width,
            height,
            x,
            y,
            refresh_hz,
            is_primary: out.is_empty(),
            supports_hdr: false,
        });
    }
    out
}

/// Parses `swaymsg -t get_outputs` JSON output into `CaptureDisplay` entries.
pub fn parse_swaymsg_outputs_json(raw: &str) -> Vec<CaptureDisplay> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if item.get("active").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let mode = item.get("current_mode");
        let rect = item.get("rect");
        let width = mode
            .and_then(|m| m.get("width"))
            .or_else(|| rect.and_then(|r| r.get("width")))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let height = mode
            .and_then(|m| m.get("height"))
            .or_else(|| rect.and_then(|r| r.get("height")))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let refresh_hz = mode
            .and_then(|m| m.get("refresh"))
            .and_then(|v| v.as_f64())
            .map(|mhz| if mhz > 1000.0 { mhz / 1000.0 } else { mhz })
            .filter(|r| *r > 1.0);
        let x = rect
            .and_then(|r| r.get("x"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        let y = rect
            .and_then(|r| r.get("y"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        let focused = item
            .get("focused")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let model = item
            .get("model")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(name);
        out.push(CaptureDisplay {
            id: name.to_string(),
            name: if model == name {
                name.to_string()
            } else {
                format!("{name} ({model})")
            },
            width,
            height,
            x,
            y,
            refresh_hz,
            is_primary: focused || out.is_empty(),
            supports_hdr: false,
        });
    }
    out
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy)]
struct MacDisplayGeometry {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    refresh_hz: Option<f64>,
    is_main: bool,
}

#[cfg(target_os = "macos")]
fn query_macos_display_geometries() -> Vec<MacDisplayGeometry> {
    #[repr(C)]
    #[derive(Copy, Clone)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Copy, Clone)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Copy, Clone)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    type CGDirectDisplayID = u32;
    type CGDisplayModeRef = *const std::ffi::c_void;

    let Ok(lib) = (unsafe {
        libloading::Library::new("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
    }) else {
        return Vec::new();
    };

    unsafe {
        let Ok(get_active): Result<
            libloading::Symbol<unsafe extern "C" fn(u32, *mut CGDirectDisplayID, *mut u32) -> i32>,
            _,
        > = lib.get(b"CGGetActiveDisplayList\0") else {
            return Vec::new();
        };
        let Ok(main_id_fn): Result<
            libloading::Symbol<unsafe extern "C" fn() -> CGDirectDisplayID>,
            _,
        > = lib.get(b"CGMainDisplayID\0") else {
            return Vec::new();
        };
        let Ok(bounds_fn): Result<
            libloading::Symbol<unsafe extern "C" fn(CGDirectDisplayID) -> CGRect>,
            _,
        > = lib.get(b"CGDisplayBounds\0") else {
            return Vec::new();
        };
        let Ok(copy_mode_fn): Result<
            libloading::Symbol<unsafe extern "C" fn(CGDirectDisplayID) -> CGDisplayModeRef>,
            _,
        > = lib.get(b"CGDisplayCopyDisplayMode\0") else {
            return Vec::new();
        };
        let Ok(mode_pixel_w): Result<
            libloading::Symbol<unsafe extern "C" fn(CGDisplayModeRef) -> usize>,
            _,
        > = lib.get(b"CGDisplayModeGetPixelWidth\0") else {
            return Vec::new();
        };
        let Ok(mode_pixel_h): Result<
            libloading::Symbol<unsafe extern "C" fn(CGDisplayModeRef) -> usize>,
            _,
        > = lib.get(b"CGDisplayModeGetPixelHeight\0") else {
            return Vec::new();
        };
        let Ok(mode_refresh): Result<
            libloading::Symbol<unsafe extern "C" fn(CGDisplayModeRef) -> f64>,
            _,
        > = lib.get(b"CGDisplayModeGetRefreshRate\0") else {
            return Vec::new();
        };
        let Ok(mode_release): Result<
            libloading::Symbol<unsafe extern "C" fn(CGDisplayModeRef)>,
            _,
        > = lib.get(b"CGDisplayModeRelease\0") else {
            return Vec::new();
        };

        let mut ids = [0u32; 16];
        let mut count = 0u32;
        if get_active(ids.len() as u32, ids.as_mut_ptr(), &mut count) != 0 || count == 0 {
            return Vec::new();
        }
        let main_id = main_id_fn();
        let mut out = Vec::with_capacity(count as usize);
        for &id in &ids[..(count as usize).min(ids.len())] {
            let bounds = bounds_fn(id);
            let mode = copy_mode_fn(id);
            let (width, height, refresh_hz) = if !mode.is_null() {
                let pw = mode_pixel_w(mode) as u32;
                let ph = mode_pixel_h(mode) as u32;
                let hz = mode_refresh(mode);
                mode_release(mode);
                // Keep width/height in logical points matching `CGDisplayBounds` origin so
                // multi-monitor Retina layouts never mix point origins with 2x pixel widths.
                let logical_w = bounds.size.width.round().max(0.0) as u32;
                let logical_h = bounds.size.height.round().max(0.0) as u32;
                (
                    if logical_w > 0 { logical_w } else { pw },
                    if logical_h > 0 { logical_h } else { ph },
                    (hz > 1.0).then_some(hz),
                )
            } else {
                (
                    bounds.size.width.round().max(0.0) as u32,
                    bounds.size.height.round().max(0.0) as u32,
                    None,
                )
            };
            out.push(MacDisplayGeometry {
                x: bounds.origin.x.round() as i32,
                y: bounds.origin.y.round() as i32,
                width,
                height,
                refresh_hz,
                is_main: id == main_id,
            });
        }
        out
    }
}

/// Discovers available displays/monitors on the current system.
pub fn discover_capture_displays(caps: &CaptureCapabilities) -> Vec<CaptureDisplay> {
    let mut displays = Vec::new();

    if let Some(hyprctl) = &caps.hyprctl
        && let Ok(out) = Command::new(hyprctl).args(["monitors", "-j"]).output()
        && out.status.success()
    {
        displays = parse_hyprctl_monitors_json(&String::from_utf8_lossy(&out.stdout));
    }

    if displays.is_empty()
        && let Ok(wlr_randr) = which::which("wlr-randr")
        && let Ok(out) = Command::new(wlr_randr).arg("--json").output()
        && out.status.success()
    {
        displays = parse_wlr_randr_json(&String::from_utf8_lossy(&out.stdout));
    }

    if displays.is_empty()
        && let Ok(swaymsg) = which::which("swaymsg")
        && let Ok(out) = Command::new(swaymsg).args(["-t", "get_outputs"]).output()
        && out.status.success()
    {
        displays = parse_swaymsg_outputs_json(&String::from_utf8_lossy(&out.stdout));
    }

    if displays.is_empty()
        && let Some(gsr) = &caps.gpu_screen_recorder
        && let Ok(out) = Command::new(gsr).arg("--list-monitors").output()
        && out.status.success()
    {
        displays = parse_gsr_monitors(&String::from_utf8_lossy(&out.stdout));
    }

    if displays.is_empty()
        && let Some(xrandr) = &caps.xrandr
        && let Ok(out) = Command::new(xrandr).arg("--query").output()
        && out.status.success()
    {
        displays = parse_xrandr_monitors(&String::from_utf8_lossy(&out.stdout));
    }

    #[cfg(target_os = "macos")]
    if displays.is_empty()
        && let Some(ffmpeg) = &caps.ffmpeg
        && let Ok(out) = Command::new(ffmpeg)
            .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
            .output()
    {
        let cg_geoms = query_macos_display_geometries();
        let stderr = String::from_utf8_lossy(&out.stderr);
        for line in stderr.lines() {
            if line.contains("Capture screen")
                && let Some((idx_str, name_str)) = parse_avfoundation_device_line(line)
            {
                let name = name_str.to_string();
                let screen_ordinal = name
                    .split("Capture screen")
                    .nth(1)
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|tok| tok.parse::<usize>().ok())
                    .unwrap_or(displays.len());
                let geom = cg_geoms.get(screen_ordinal).copied();
                displays.push(CaptureDisplay {
                    id: idx_str.to_string(),
                    name,
                    width: geom.map(|g| g.width).unwrap_or(0),
                    height: geom.map(|g| g.height).unwrap_or(0),
                    x: geom.map(|g| g.x).unwrap_or(0),
                    y: geom.map(|g| g.y).unwrap_or(0),
                    refresh_hz: geom.and_then(|g| g.refresh_hz).or(Some(60.0)),
                    is_primary: geom.map(|g| g.is_main).unwrap_or_else(|| displays.is_empty()),
                    supports_hdr: false,
                });
            }
        }
    }

    if displays.is_empty() {
        displays.push(CaptureDisplay {
            id: "focused".into(),
            name: "Primary / Focused Display".into(),
            width: 1920,
            height: 1080,
            x: 0,
            y: 0,
            refresh_hz: Some(60.0),
            is_primary: true,
            supports_hdr: false,
        });
    }

    // Also include Wayland Desktop Portal option when gpu-screen-recorder is present
    if caps.gpu_screen_recorder.is_some()
        && !displays.iter().any(|d| d.id == "portal")
    {
        displays.push(CaptureDisplay {
            id: "portal".into(),
            name: "Desktop Portal (Window / Monitor Picker)".into(),
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            refresh_hz: None,
            is_primary: false,
            supports_hdr: false,
        });
    }

    displays
}

/// Parses `gpu-screen-recorder --list-application-audio`: one application name per line.
pub fn parse_gsr_application_audio(raw: &str) -> Vec<String> {
    let mut apps: Vec<String> = Vec::new();
    for name in raw.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !apps.iter().any(|app| app.eq_ignore_ascii_case(name)) {
            apps.push(name.to_string());
        }
    }
    apps.sort_by_key(|app| app.to_lowercase());
    apps
}

/// Applications currently playing sound, for excluding their audio from a GPU Screen
/// Recorder capture. Empty without GPU Screen Recorder.
pub fn discover_audio_apps(caps: &CaptureCapabilities) -> Vec<String> {
    let Some(gsr) = &caps.gpu_screen_recorder else {
        return Vec::new();
    };
    Command::new(gsr)
        .arg("--list-application-audio")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| parse_gsr_application_audio(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

/// Discovers PulseAudio/PipeWire audio sources on Linux or AVFoundation audio devices on macOS.
pub fn discover_audio_devices(caps: &CaptureCapabilities) -> Vec<CaptureAudioDevice> {
    #[cfg(target_os = "macos")]
    {
        if let Some(ffmpeg) = &caps.ffmpeg
            && let Ok(out) = Command::new(ffmpeg)
                .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
                .output()
        {
            let text = String::from_utf8_lossy(&out.stderr);
            let devices = parse_avfoundation_audio_devices(&text);
            if !devices.is_empty() {
                return devices;
            }
        }
    }
    if let Some(pactl) = &caps.pactl
        && let Ok(out) = Command::new(pactl)
            .args(["list", "short", "sources"])
            .output()
        && out.status.success()
    {
        return parse_pactl_sources(&String::from_utf8_lossy(&out.stdout));
    }
    Vec::new()
}

pub fn parse_avfoundation_audio_devices(stderr: &str) -> Vec<CaptureAudioDevice> {
    let mut in_audio = false;
    let mut out = Vec::new();
    for line in stderr.lines() {
        if line.contains("AVFoundation audio devices:") {
            in_audio = true;
            continue;
        }
        if line.contains("AVFoundation video devices:") {
            in_audio = false;
            continue;
        }
        if !in_audio {
            continue;
        }
        if let Some((id, label)) = parse_avfoundation_device_line(line)
            && !label.is_empty()
        {
            let lower = label.to_ascii_lowercase();
            let is_monitor = lower.contains("blackhole")
                || lower.contains("loopback")
                || lower.contains("soundflower")
                || lower.contains("system")
                || lower.contains("monitor");
            out.push(CaptureAudioDevice {
                id: id.to_string(),
                label: label.to_string(),
                is_monitor,
            });
        }
    }
    out
}

/// Parses an FFmpeg AVFoundation device listing line like
/// `[AVFoundation indev @ 0x...] [1] USB Audio [2ch]` by skipping the leading log prefix
/// and scanning forward for the first `[<digits>]` token so brackets inside device names
/// are preserved intact.
fn parse_avfoundation_device_line(line: &str) -> Option<(&str, &str)> {
    let after_prefix = if line.trim_start().starts_with('[') {
        let first_close = line.find(']')?;
        &line[first_close + 1..]
    } else {
        line
    };
    let mut rest = after_prefix;
    while let Some(open) = rest.find('[') {
        let after_open = &rest[open + 1..];
        let close = after_open.find(']')?;
        let token = after_open[..close].trim();
        if !token.is_empty() && token.chars().all(|c| c.is_ascii_digit()) {
            let label = after_open[close + 1..].trim();
            return Some((token, label));
        }
        rest = &after_open[close + 1..];
    }
    None
}

/// Launches the interactive Wayland crosshair region picker (`slurp`).
/// Lets the user drag out a region with `slurp`; `aspect` (width, height) forces the
/// selection to that aspect ratio (`slurp -a w:h`).
pub fn pick_region_interactive(
    caps: &CaptureCapabilities,
    aspect: Option<(u32, u32)>,
) -> Result<CaptureRegion, CaptureError> {
    let slurp = caps
        .slurp
        .as_deref()
        .ok_or(CaptureError::RegionPickerUnavailable)?;
    let mut cmd = Command::new(slurp);
    cmd.args(["-f", "%x %y %w %h"]);
    if let Some((w, h)) = aspect {
        cmd.arg("-a").arg(format!("{w}:{h}"));
    }
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(CaptureError::Cancelled);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_slurp_region(&stdout).ok_or(CaptureError::Cancelled)
}

#[cfg(target_os = "macos")]
fn macos_screencapture_display_arg(display: &CaptureDisplay) -> Option<String> {
    // AVFoundation lists screens as `Capture screen 0`, `Capture screen 1`, ... while its
    // device index `display.id` may be offset by cameras (e.g. webcam=0, screen 0=1).
    // `screencapture -D` expects a 1-based display ordinal (1, 2, ...).
    if let Some(rest) = display.name.split("Capture screen").nth(1)
        && let Some(tok) = rest.split_whitespace().next()
        && let Ok(screen_num) = tok.parse::<u32>()
    {
        return Some((screen_num + 1).to_string());
    }
    None
}

/// Captures a single PNG preview frame of the selected display or region.
pub fn capture_preview_png(
    caps: &CaptureCapabilities,
    display: &CaptureDisplay,
    region: Option<CaptureRegion>,
) -> Result<Vec<u8>, CaptureError> {
    #[cfg(target_os = "macos")]
    {
        let tmp = tempfile::Builder::new()
            .prefix("amc_cap_prev_")
            .suffix(".png")
            .tempfile()?;
        let mut cmd = Command::new("screencapture");
        cmd.args(["-x", "-t", "png"]);
        if let Some(r) = region.filter(|r| r.is_valid()) {
            let n = r.normalized();
            cmd.args(["-R", &format!("{},{},{},{}", n.x, n.y, n.width, n.height)]);
        } else if let Some(d_arg) = macos_screencapture_display_arg(display) {
            cmd.args(["-D", &d_arg]);
        }
        cmd.arg(tmp.path());
        if let Ok(out) = cmd.output()
            && out.status.success()
            && let Ok(bytes) = std::fs::read(tmp.path())
            && !bytes.is_empty()
        {
            return Ok(bytes);
        }
    }

    if caps.is_wayland
        && let Some(grim) = &caps.grim
    {
        let mut cmd = Command::new(grim);
        if let Some(r) = region.filter(|r| r.is_valid()) {
            cmd.args(["-g", &r.wl_geometry()]);
        } else if !display.id.is_empty()
            && display.id != "focused"
            && display.id != "portal"
        {
            cmd.args(["-o", &display.id]);
        }
        cmd.args(["-s", "0.5", "-t", "png", "-"]);
        let out = cmd.output()?;
        if out.status.success() && !out.stdout.is_empty() {
            return Ok(out.stdout);
        }
    }

    if caps.ffmpeg_x11grab
        && let Some(ffmpeg) = &caps.ffmpeg
        && let Some(x11) = &caps.x11_display
    {
        let (x, y, w, h) = if let Some(r) = region.filter(|r| r.is_valid()) {
            let n = r.normalized();
            (n.x.max(0), n.y.max(0), n.width, n.height)
        } else {
            (
                display.x.max(0),
                display.y.max(0),
                display.width.max(640),
                display.height.max(360),
            )
        };
        let out = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "x11grab",
                "-video_size",
                &format!("{w}x{h}"),
                "-i",
                &format!("{x11}+{x},{y}"),
                "-vframes",
                "1",
                "-vf",
                "scale=960:-2",
                "-f",
                "image2pipe",
                "-vcodec",
                "png",
                "pipe:1",
            ])
            .output()?;
        if out.status.success() && !out.stdout.is_empty() {
            return Ok(out.stdout);
        }
    }

    Err(CaptureError::PreviewUnavailable)
}

/// Captures a full-resolution PNG screenshot to `output_path`.
pub fn take_screenshot_to_file(
    caps: &CaptureCapabilities,
    display: &CaptureDisplay,
    region: Option<CaptureRegion>,
    output_path: &Path,
) -> Result<PathBuf, CaptureError> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("screencapture");
        cmd.args(["-x", "-t", "png"]);
        if let Some(r) = region.filter(|r| r.is_valid()) {
            let n = r.normalized();
            cmd.args(["-R", &format!("{},{},{},{}", n.x, n.y, n.width, n.height)]);
        } else if let Some(d_arg) = macos_screencapture_display_arg(display) {
            cmd.args(["-D", &d_arg]);
        }
        cmd.arg(output_path);
        if let Ok(out) = cmd.output()
            && out.status.success()
            && output_path.is_file()
        {
            return Ok(output_path.to_path_buf());
        }
    }

    let mut grim_err: Option<String> = None;
    if caps.is_wayland
        && let Some(grim) = &caps.grim
    {
        let mut cmd = Command::new(grim);
        if let Some(r) = region.filter(|r| r.is_valid()) {
            cmd.args(["-g", &r.wl_geometry()]);
        } else if !display.id.is_empty()
            && display.id != "focused"
            && display.id != "portal"
        {
            cmd.args(["-o", &display.id]);
        }
        cmd.arg(output_path);
        let out = cmd.output()?;
        if out.status.success() && output_path.is_file() {
            return Ok(output_path.to_path_buf());
        }
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !(caps.ffmpeg.is_some() && caps.x11_display.is_some() && caps.ffmpeg_x11grab) {
            return Err(CaptureError::ProcessFailed(msg));
        }
        grim_err = Some(msg);
    }

    // Full-resolution X11 fallback via FFmpeg x11grab (do not downscale like capture_preview_png).
    let mut x11_err: Option<String> = None;
    if caps.ffmpeg_x11grab
        && let (Some(ffmpeg), Some(x11)) = (&caps.ffmpeg, &caps.x11_display)
    {
        let (x, y, w, h) = if let Some(r) = region.filter(|r| r.is_valid()) {
            let n = r.normalized();
            (n.x.max(0), n.y.max(0), n.width, n.height)
        } else {
            (
                display.x.max(0),
                display.y.max(0),
                display.width.max(320),
                display.height.max(240),
            )
        };
        let out = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "x11grab",
                "-video_size",
                &format!("{w}x{h}"),
                "-i",
                &format!("{x11}+{x},{y}"),
                "-vframes",
                "1",
            ])
            .arg(output_path)
            .output()?;
        if out.status.success() && output_path.is_file() {
            return Ok(output_path.to_path_buf());
        }
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !msg.is_empty() {
            x11_err = Some(msg);
        }
    }

    if let Some(err) = grim_err.or(x11_err) {
        return Err(CaptureError::ProcessFailed(err));
    }
    Err(CaptureError::PreviewUnavailable)
}

#[derive(Debug, Clone)]
pub struct CaptureCompleted {
    pub output_path: PathBuf,
    pub duration_secs: f64,
    pub size_bytes: u64,
}

/// Live running screen recording subprocess with graceful `SIGINT` container finalization,
/// background stderr draining (prevents pipe buffer deadlock on long captures), and
/// `GrowingRecordingRegistry` tracking for crash recovery.
pub struct ScreenCaptureSession {
    child: Child,
    stderr_handle: Option<std::thread::JoinHandle<String>>,
    output_path: PathBuf,
    started_at: Instant,
    stopped: bool,
}

impl ScreenCaptureSession {
    pub fn start(
        caps: &CaptureCapabilities,
        request: &CaptureRequest,
    ) -> Result<Self, CaptureError> {
        if let Some(parent) = request.output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        let (program, args): (&Path, Vec<String>) = match request.backend {
            CaptureBackend::GpuScreenRecorder => (
                caps.gpu_screen_recorder
                    .as_deref()
                    .ok_or(CaptureError::NoBackendAvailable)?,
                request.build_gsr_args(),
            ),
            CaptureBackend::WlScreenrec => (
                caps.wl_screenrec
                    .as_deref()
                    .ok_or(CaptureError::NoBackendAvailable)?,
                request.build_wl_screenrec_args(),
            ),
            CaptureBackend::WfRecorder => (
                caps.wf_recorder
                    .as_deref()
                    .ok_or(CaptureError::NoBackendAvailable)?,
                request.build_wf_recorder_args(),
            ),
            CaptureBackend::FfmpegX11Grab => {
                let ffmpeg = caps
                    .ffmpeg
                    .as_deref()
                    .ok_or(CaptureError::NoBackendAvailable)?;
                let disp = caps.x11_display.as_deref().unwrap_or(":0");
                (ffmpeg, request.build_x11grab_args(disp))
            }
            CaptureBackend::FfmpegAvFoundation => (
                caps.ffmpeg
                    .as_deref()
                    .ok_or(CaptureError::NoBackendAvailable)?,
                request.build_avfoundation_args(),
            ),
        };

        let mut child = Command::new(program)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;

        let stderr = child.stderr.take();
        let stderr_handle = std::thread::spawn(move || {
            const MAX_STDERR_BYTES: usize = 16 * 1024;
            let mut ring: Vec<u8> = Vec::with_capacity(4096);
            if let Some(mut err) = stderr {
                let mut chunk = [0u8; 2048];
                while let Ok(n) = err.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    ring.extend_from_slice(&chunk[..n]);
                    if ring.len() > MAX_STDERR_BYTES {
                        let drop_n = ring.len() - MAX_STDERR_BYTES;
                        ring.drain(..drop_n);
                    }
                }
            }
            String::from_utf8_lossy(&ring).into_owned()
        });

        crate::system::GrowingRecordingRegistry::update_default(|reg| {
            reg.register(request.output_path.clone());
        });

        Ok(Self {
            child,
            stderr_handle: Some(stderr_handle),
            output_path: request.output_path.clone(),
            started_at: Instant::now(),
            stopped: false,
        })
    }

    pub fn output_path(&self) -> &Path {
        &self.output_path
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64()
    }

    pub fn output_size_bytes(&self) -> u64 {
        std::fs::metadata(&self.output_path)
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// Returns `Ok(true)` if still recording, `Ok(false)` if the recorder exited on its own.
    pub fn is_running(&mut self) -> Result<bool, CaptureError> {
        Ok(self.child.try_wait()?.is_none())
    }

    fn clear_registry(&self) {
        crate::system::GrowingRecordingRegistry::update_default(|reg| {
            reg.clear(&self.output_path);
        });
    }

    /// Gracefully stops the recording (`SIGINT` on Unix so the container header/trailer
    /// is properly finalized) and returns the finished capture metadata.
    pub fn stop(mut self) -> Result<CaptureCompleted, CaptureError> {
        let elapsed = self.elapsed_secs();

        if self.child.try_wait()?.is_none() {
            #[cfg(unix)]
            {
                let pid = self.child.id();
                if pid > 0 && pid <= i32::MAX as u32 {
                    unsafe extern "C" {
                        fn kill(pid: i32, sig: i32) -> i32;
                    }
                    const SIGINT: i32 = 2;
                    unsafe {
                        let _ = kill(pid as i32, SIGINT);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = self.child.kill();
            }

            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if self.child.try_wait()?.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if self.child.try_wait()?.is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
        self.stopped = true;
        self.clear_registry();

        let stderr_buf = self
            .stderr_handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        let size_bytes = std::fs::metadata(&self.output_path)
            .map(|m| m.len())
            .unwrap_or(0);

        if size_bytes == 0 {
            let _ = std::fs::remove_file(&self.output_path);
            let detail = stderr_buf.trim();
            let msg = if detail.is_empty() {
                "Recording exited without producing a video file.".to_string()
            } else {
                detail
                    .lines()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            return Err(CaptureError::ProcessFailed(msg));
        }

        Ok(CaptureCompleted {
            output_path: self.output_path.clone(),
            duration_secs: elapsed,
            size_bytes,
        })
    }
}

impl Drop for ScreenCaptureSession {
    fn drop(&mut self) {
        if !self.stopped {
            if self.child.try_wait().ok().flatten().is_none() {
                #[cfg(unix)]
                {
                    let pid = self.child.id();
                    if pid > 0 && pid <= i32::MAX as u32 {
                        unsafe extern "C" {
                            fn kill(pid: i32, sig: i32) -> i32;
                        }
                        const SIGINT: i32 = 2;
                        unsafe {
                            let _ = kill(pid as i32, SIGINT);
                        }
                        let deadline = Instant::now() + Duration::from_millis(1500);
                        while Instant::now() < deadline {
                            if self.child.try_wait().ok().flatten().is_some() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(40));
                        }
                    }
                }
                if self.child.try_wait().ok().flatten().is_none() {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                }
            }
            self.clear_registry();
            let _ = self.stderr_handle.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gsr_application_audio_list() {
        let apps = parse_gsr_application_audio("firefox\n\nSpotify\nFirefox\n  mpv \n");
        assert_eq!(apps, vec!["firefox", "mpv", "Spotify"]);
    }

    #[test]
    fn capture_meter_reads_stereo_peaks_and_picks_a_recorder() {
        let pcm: Vec<u8> = [0.5f32, -0.1, -1.0, 0.05, 0.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let levels = CaptureAudioLevels::from_stereo_f32le(&pcm);
        assert!(levels.left_db.abs() < 1e-4, "{levels:?}");
        assert!((levels.right_db - -20.0).abs() < 1e-3, "{levels:?}");
        assert_eq!(CaptureAudioLevels::from_stereo_f32le(&[]), CaptureAudioLevels::SILENCE);

        let mut caps = CaptureCapabilities::default();
        assert!(capture_meter_command(&caps, CaptureMeterSource::Microphone, None).is_none());
        caps.parec = Some(PathBuf::from("/usr/bin/parec"));
        let (program, args) =
            capture_meter_command(&caps, CaptureMeterSource::SystemAudio, None).unwrap();
        assert_eq!(program, PathBuf::from("/usr/bin/parec"));
        assert!(args.contains(&"--device=@DEFAULT_MONITOR@".to_string()));
        assert!(args.contains(&"--format=float32le".to_string()));
        let (_, args) =
            capture_meter_command(&caps, CaptureMeterSource::Microphone, Some("alsa_input.usb"))
                .unwrap();
        assert!(args.contains(&"--device=alsa_input.usb".to_string()));

        // FFmpeg's PulseAudio input stands in without parec.
        caps.parec = None;
        caps.ffmpeg = Some(PathBuf::from("/usr/bin/ffmpeg"));
        caps.ffmpeg_pulse = true;
        let (program, args) =
            capture_meter_command(&caps, CaptureMeterSource::Microphone, None).unwrap();
        assert_eq!(program, PathBuf::from("/usr/bin/ffmpeg"));
        let input = args.iter().position(|a| a == "-i").unwrap();
        assert_eq!(args[input + 1], "@DEFAULT_SOURCE@");
    }

    #[test]
    fn parses_hyprctl_monitors_gsr_pactl_and_slurp() {
        let hypr_json = r#"[
            {"name":"DP-1","description":"LG UltraGear 27","width":2560,"height":1440,"x":0,"y":0,"refreshRate":144.0,"focused":true},
            {"name":"HDMI-A-1","description":"BenQ","width":1920,"height":1080,"x":2560,"y":0,"refreshRate":60.0,"focused":false}
        ]"#;
        let mons = parse_hyprctl_monitors_json(hypr_json);
        assert_eq!(mons.len(), 2);
        assert_eq!(mons[0].id, "DP-1");
        assert_eq!(mons[0].width, 2560);
        assert!(mons[0].is_primary);
        assert_eq!(mons[1].x, 2560);

        let gsr_mons = parse_gsr_monitors("DP-1|2560x1440\nHDMI-A-1|1920x1080\n");
        assert_eq!(gsr_mons.len(), 2);
        assert_eq!(gsr_mons[0].height, 1440);

        let pactl = "1478\talsa_output.hdmi-stereo.monitor\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED\n1480\talsa_input.usb-mic\tPipeWire\ts16le 1ch 48000Hz\tIDLE\n";
        let devs = parse_pactl_sources(pactl);
        assert_eq!(devs.len(), 2);
        assert!(devs[0].is_monitor);
        assert!(!devs[1].is_monitor);

        let reg = parse_slurp_region("120 80 1920 1080\n").unwrap();
        assert_eq!(reg.gsr_geometry(), "1920x1080+120+80");
        assert_eq!(reg.wl_geometry(), "120,80 1920x1080");

        let xrandr = "Screen 0: minimum 320 x 200\nDP-1 connected primary 2560x1440+0+0 (normal)\n   2560x1440     143.91*+  59.95\nHDMI-1 connected 1920x1080+2560+0 (normal)\n   1920x1080     60.00*+\n";
        let xmons = parse_xrandr_monitors(xrandr);
        assert_eq!(xmons.len(), 2);
        assert_eq!(xmons[0].id, "DP-1");
        assert!(xmons[0].is_primary);
        assert_eq!(xmons[0].width, 2560);
        assert!((xmons[0].refresh_hz.unwrap() - 143.91).abs() < 0.05);
        assert_eq!(xmons[1].x, 2560);

        let wlr_json = r#"[
            {"name":"DP-2","description":"Dell U2723QE","enabled":true,"position":{"x":0,"y":0},"modes":[{"width":3840,"height":2160,"refresh":59.997,"current":true}]},
            {"name":"HDMI-A-2","enabled":false,"modes":[]}
        ]"#;
        let wlr_mons = parse_wlr_randr_json(wlr_json);
        assert_eq!(wlr_mons.len(), 1);
        assert_eq!(wlr_mons[0].id, "DP-2");
        assert_eq!(wlr_mons[0].width, 3840);
        assert!((wlr_mons[0].refresh_hz.unwrap() - 59.997).abs() < 0.01);

        let sway_json = r#"[
            {"name":"eDP-1","model":"Built-in","active":true,"focused":true,"rect":{"x":0,"y":0,"width":1920,"height":1200},"current_mode":{"width":2880,"height":1800,"refresh":120000}}
        ]"#;
        let sway_mons = parse_swaymsg_outputs_json(sway_json);
        assert_eq!(sway_mons.len(), 1);
        assert_eq!(sway_mons[0].width, 2880);
        assert!((sway_mons[0].refresh_hz.unwrap() - 120.0).abs() < 0.01);
        assert!(sway_mons[0].is_primary);

        // AVFoundation device names containing `[...]` must not hijack the device index
        let avf_stderr = "\
[AVFoundation indev @ 0x7f8] AVFoundation video devices:\n\
[AVFoundation indev @ 0x7f8] [2] Capture screen 0 [Built-in]\n\
[AVFoundation indev @ 0x7f8] AVFoundation audio devices:\n\
[AVFoundation indev @ 0x7f8] [0] BlackHole 2ch [Virtual]\n\
[AVFoundation indev @ 0x7f8] [1] USB Audio [2ch]\n";
        let (vid_id, vid_name) =
            parse_avfoundation_device_line("[AVFoundation indev @ 0x7f8] [2] Capture screen 0 [Built-in]")
                .unwrap();
        assert_eq!(vid_id, "2");
        assert_eq!(vid_name, "Capture screen 0 [Built-in]");
        let avf_audio = parse_avfoundation_audio_devices(avf_stderr);
        assert_eq!(avf_audio.len(), 2);
        assert_eq!(avf_audio[0].id, "0");
        assert_eq!(avf_audio[0].label, "BlackHole 2ch [Virtual]");
        assert!(avf_audio[0].is_monitor);
        assert_eq!(avf_audio[1].id, "1");
        assert_eq!(avf_audio[1].label, "USB Audio [2ch]");
    }
}

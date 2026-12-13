//! Dynamic runtime FFI bridge to `libmpv` using `MPV_RENDER_API_TYPE_SW`.
//!
//! Why dynamic loading (`libloading`) + `MPV_RENDER_API_TYPE_SW` for Stage 1?
//! - Compiles cleanly on Linux & macOS with zero `bindgen`/`clang` build requirements.
//! - Degrades gracefully if `libmpv` isn't installed on a user's system.
//! - Renders frames directly into GPUI's scene graph (allowing native GPUI overlays:
//!   timecode HUD, trim handles, crop guides, audio meters).
//! - Stage 2 will add zero-copy GPU surface interop (DMA-BUF/Vulkan on Linux,
//!   `IOSurface`/`CVPixelBuffer` on macOS) behind this same `MpvPlayer` abstraction.

use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use thiserror::Error;

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

const MPV_FORMAT_STRING: c_int = 1;
const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

#[derive(Debug, Error)]
pub enum MpvError {
    #[error("libmpv shared library not found ({0})")]
    LibraryNotFound(String),
    #[error("Missing libmpv symbol: {0}")]
    MissingSymbol(String),
    #[error("mpv_create() returned null")]
    CreateFailed,
    #[error("libmpv call failed ({code}): {context}")]
    MpvApi { code: i32, context: String },
    #[error("Invalid path or string containing interior NUL")]
    InvalidCString,
}

#[derive(Debug, Clone)]
pub struct MpvState {
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub speed: f64,
    pub reverse: bool,
    pub loaded_path: Option<String>,
    /// `true` once libmpv has delivered `MPV_EVENT_FILE_LOADED` for the most recent `load_file`.
    pub file_loaded: bool,
}

impl Default for MpvState {
    fn default() -> Self {
        Self {
            position: 0.0,
            duration: 0.0,
            paused: true,
            speed: 1.0,
            reverse: false,
            loaded_path: None,
            file_loaded: false,
        }
    }
}

/// Decoded RGBA8 video frame ready for upload into GPUI (`image::RgbaImage` / `RenderImage`).
#[derive(Debug, Clone)]
pub struct MpvFrame {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    _error: c_int,
    _reply_userdata: u64,
    _data: *mut c_void,
}

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_FILE_LOADED: c_int = 8;

#[derive(Clone)]
struct MpvVtable {
    _lib: Arc<Library>,
    library_path: String,
    mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    mpv_initialize: unsafe extern "C" fn(*mut MpvHandle) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(*mut MpvHandle),
    mpv_set_option_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    mpv_command: unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int,
    mpv_get_property:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_set_property:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_set_property_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    mpv_wait_event: unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent,
    mpv_error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    mpv_render_context_create: unsafe extern "C" fn(
        *mut *mut MpvRenderContext,
        *mut MpvHandle,
        *mut MpvRenderParam,
    ) -> c_int,
    mpv_render_context_update: unsafe extern "C" fn(*mut MpvRenderContext) -> u64,
    mpv_render_context_render:
        unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int,
    mpv_render_context_free: unsafe extern "C" fn(*mut MpvRenderContext),
}

/// Builds the ordered list of `libmpv` dynamic library candidates to try:
/// 1. Explicit `AMC_LIBMPV_PATH` override
/// 2. Bundled shared libraries next to the running executable (`lib/`, `../lib/`, `../Frameworks/`)
/// 3. System library search paths
pub fn libmpv_candidate_paths(exe_dir: Option<&Path>, env_override: Option<&str>) -> Vec<String> {
    let mut candidates = Vec::new();

    if let Some(explicit) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        candidates.push(explicit.to_string());
    }

    if let Some(dir) = exe_dir {
        let bundled: &[std::path::PathBuf] = if cfg!(target_os = "macos") {
            &[
                dir.join("../Frameworks/libmpv.2.dylib"),
                dir.join("../Frameworks/libmpv.dylib"),
                dir.join("lib/libmpv.2.dylib"),
                dir.join("libmpv.2.dylib"),
            ]
        } else {
            &[
                dir.join("lib/libmpv.so.2"),
                dir.join("lib/libmpv.so"),
                dir.join("../lib/libmpv.so.2"),
                dir.join("../lib/libmpv.so"),
                dir.join("libmpv.so.2"),
            ]
        };
        for path in bundled {
            if path.is_file() {
                candidates.push(path.to_string_lossy().into_owned());
            }
        }
    }

    let system: &[&str] = if cfg!(target_os = "macos") {
        &[
            "libmpv.2.dylib",
            "libmpv.dylib",
            "/opt/homebrew/lib/libmpv.2.dylib",
            "/usr/local/lib/libmpv.2.dylib",
        ]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    };
    candidates.extend(system.iter().map(|s| (*s).to_string()));
    candidates
}

impl MpvVtable {
    fn load() -> Result<Self, MpvError> {
        static CACHED: std::sync::OnceLock<Result<MpvVtable, String>> = std::sync::OnceLock::new();
        let res = CACHED.get_or_init(|| Self::load_uncached().map_err(|e| e.to_string()));
        res.clone().map_err(MpvError::LibraryNotFound)
    }

    fn load_uncached() -> Result<Self, MpvError> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let env_override = std::env::var("AMC_LIBMPV_PATH").ok();
        let candidates = libmpv_candidate_paths(exe_dir.as_deref(), env_override.as_deref());

        let mut last_err = String::new();
        let mut loaded = None;
        for name in &candidates {
            match unsafe { Library::new(name) } {
                Ok(lib) => {
                    loaded = Some((Arc::new(lib), name.clone()));
                    break;
                }
                Err(e) => {
                    last_err = format!("{name}: {e}");
                }
            }
        }
        let (lib, library_path) = loaded.ok_or(MpvError::LibraryNotFound(last_err))?;

        macro_rules! sym {
            ($name:ident, $ty:ty) => {{
                let s: libloading::Symbol<'_, $ty> = unsafe {
                    lib.get(concat!(stringify!($name), "\0").as_bytes())
                        .map_err(|_| MpvError::MissingSymbol(stringify!($name).into()))?
                };
                *s
            }};
        }

        Ok(Self {
            mpv_create: sym!(mpv_create, unsafe extern "C" fn() -> *mut MpvHandle),
            mpv_initialize: sym!(mpv_initialize, unsafe extern "C" fn(*mut MpvHandle) -> c_int),
            mpv_terminate_destroy: sym!(
                mpv_terminate_destroy,
                unsafe extern "C" fn(*mut MpvHandle)
            ),
            mpv_set_option_string: sym!(
                mpv_set_option_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_command: sym!(
                mpv_command,
                unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int
            ),
            mpv_get_property: sym!(
                mpv_get_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_set_property: sym!(
                mpv_set_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_set_property_string: sym!(
                mpv_set_property_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_wait_event: sym!(
                mpv_wait_event,
                unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent
            ),
            mpv_error_string: sym!(
                mpv_error_string,
                unsafe extern "C" fn(c_int) -> *const c_char
            ),
            mpv_render_context_create: sym!(
                mpv_render_context_create,
                unsafe extern "C" fn(
                    *mut *mut MpvRenderContext,
                    *mut MpvHandle,
                    *mut MpvRenderParam,
                ) -> c_int
            ),
            mpv_render_context_update: sym!(
                mpv_render_context_update,
                unsafe extern "C" fn(*mut MpvRenderContext) -> u64
            ),
            mpv_render_context_render: sym!(
                mpv_render_context_render,
                unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int
            ),
            mpv_render_context_free: sym!(
                mpv_render_context_free,
                unsafe extern "C" fn(*mut MpvRenderContext)
            ),
            _lib: lib,
            library_path,
        })
    }

    fn err_str(&self, code: c_int) -> String {
        unsafe {
            let p = (self.mpv_error_string)(code);
            if p.is_null() {
                format!("error {code}")
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }
}

pub struct MpvPlayer {
    vt: MpvVtable,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    loaded_path: Option<String>,
    reverse: bool,
    file_loaded: std::sync::atomic::AtomicBool,
}

// `MpvPlayer` owns its private mpv core and is synchronized externally via `Mutex` when shared.
unsafe impl Send for MpvPlayer {}

impl MpvPlayer {
    pub fn new() -> Result<Self, MpvError> {
        ensure_c_numeric_locale();
        let vt = MpvVtable::load()?;
        let handle = unsafe { (vt.mpv_create)() };
        if handle.is_null() {
            return Err(MpvError::CreateFailed);
        }

        let player = Self {
            vt,
            handle,
            render_ctx: ptr::null_mut(),
            loaded_path: None,
            reverse: false,
            file_loaded: std::sync::atomic::AtomicBool::new(false),
        };

        // Configure headless libmpv VO so all video frames route through mpv_render_context.
        for (k, v) in [
            ("vo", "libmpv"),
            ("hwdec", "no"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("pause", "yes"),
            ("osd-level", "0"),
            ("sws-fast", "yes"),
            ("terminal", "no"),
        ] {
            let _ = player.set_option_str(k, v);
        }

        let rc = unsafe { (player.vt.mpv_initialize)(player.handle) };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("mpv_initialize: {}", player.vt.err_str(rc)),
            });
        }

        let mut player = player;
        let sw_api = CString::new("sw").unwrap();
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: sw_api.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
        let rc = unsafe {
            (player.vt.mpv_render_context_create)(
                &mut render_ctx,
                player.handle,
                params.as_mut_ptr(),
            )
        };
        if rc < 0 || render_ctx.is_null() {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("mpv_render_context_create: {}", player.vt.err_str(rc)),
            });
        }
        player.render_ctx = render_ctx;
        Ok(player)
    }

    /// Returns the path or SONAME of the loaded `libmpv` shared library.
    pub fn library_path(&self) -> &str {
        &self.vt.library_path
    }

    fn set_option_str(&self, name: &str, val: &str) -> Result<(), MpvError> {
        let c_name = CString::new(name).map_err(|_| MpvError::InvalidCString)?;
        let c_val = CString::new(val).map_err(|_| MpvError::InvalidCString)?;
        let rc = unsafe {
            (self.vt.mpv_set_option_string)(self.handle, c_name.as_ptr(), c_val.as_ptr())
        };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("set_option({name}={val}): {}", self.vt.err_str(rc)),
            });
        }
        Ok(())
    }

    fn command(&self, args: &[&str]) -> Result<(), MpvError> {
        let c_strings: Result<Vec<CString>, _> = args.iter().map(|s| CString::new(*s)).collect();
        let c_strings = c_strings.map_err(|_| MpvError::InvalidCString)?;
        let mut ptrs: Vec<*const c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let rc = unsafe { (self.vt.mpv_command)(self.handle, ptrs.as_ptr()) };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("command({:?}): {}", args, self.vt.err_str(rc)),
            });
        }
        Ok(())
    }

    pub fn load_file(&mut self, path: &Path) -> Result<(), MpvError> {
        self.load_file_at(path, None)
    }

    /// Loads `path` into libmpv, optionally starting playback at `start_secs` without a race
    /// against asynchronous file open.
    pub fn load_file_at(&mut self, path: &Path, start_secs: Option<f64>) -> Result<(), MpvError> {
        let s = path.to_string_lossy().into_owned();
        let _ = self.set_ab_loop(None, None);
        let _ = self.set_speed(1.0);
        let _ = self.set_reverse(false);
        let _ = self.set_property_str("aid", "auto");
        let _ = self.set_property_str("sid", "no");
        let _ = self.set_property_str("vf", "");
        let _ = self.set_property_str("af", "");
        let _ = self.set_property_str("audio-delay", "0");
        let _ = self.set_property_str("volume-gain", "0");
        let _ = self.set_property_str("video-rotate", "0");
        let _ = self.set_property_str("deinterlace", "no");
        let _ = self.set_property_str("tone-mapping", "auto");
        let _ = self.set_property_str("brightness", "0");
        let _ = self.set_property_str("contrast", "0");
        let _ = self.set_property_str("saturation", "0");
        let _ = self.set_property_str("gamma", "0");
        match start_secs.filter(|t| t.is_finite() && *t > 0.0005) {
            Some(t) => {
                let _ = self.set_property_str("start", &format!("{t:.3}"));
            }
            None => {
                let _ = self.set_property_str("start", "none");
            }
        }
        self.file_loaded
            .store(false, std::sync::atomic::Ordering::Release);
        self.command(&["loadfile", &s, "replace"])?;
        self.loaded_path = Some(s);
        self.set_paused(false)?;
        self.drain_events();
        Ok(())
    }

    /// Non-blocking drain of libmpv's internal event queue to prevent queue overflow.
    pub fn drain_events(&self) {
        for _ in 0..64 {
            let ev = unsafe { (self.vt.mpv_wait_event)(self.handle, 0.0) };
            if ev.is_null() {
                break;
            }
            let event_id = unsafe { (*ev).event_id };
            if event_id == MPV_EVENT_NONE {
                break;
            }
            if event_id == MPV_EVENT_FILE_LOADED {
                self.file_loaded
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
    }

    pub fn set_property_str(&self, name: &str, val: &str) -> Result<(), MpvError> {
        let c_name = CString::new(name).map_err(|_| MpvError::InvalidCString)?;
        let c_val = CString::new(val).map_err(|_| MpvError::InvalidCString)?;
        let rc = unsafe {
            (self.vt.mpv_set_property_string)(self.handle, c_name.as_ptr(), c_val.as_ptr())
        };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("set_property({name}={val}): {}", self.vt.err_str(rc)),
            });
        }
        Ok(())
    }

    pub fn set_speed(&self, speed: f64) -> Result<(), MpvError> {
        let c_name = CString::new("speed").unwrap();
        let mut val: c_double = speed.clamp(0.1, 16.0);
        let rc = unsafe {
            (self.vt.mpv_set_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut val as *mut c_double as *mut c_void,
            )
        };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: self.vt.err_str(rc),
            });
        }
        Ok(())
    }

    pub fn set_reverse(&mut self, reverse: bool) -> Result<(), MpvError> {
        let dir = if reverse { "backward" } else { "forward" };
        self.set_property_str("play-direction", dir)?;
        self.reverse = reverse;
        Ok(())
    }

    /// JKL shuttle control:
    /// - `L` (+1): start forward 1x, or double speed up to 8x (or slow down if reversing)
    /// - `K` (0): pause and reset speed to 1x forward
    /// - `J` (-1): start reverse 1x, or double reverse speed up to 8x (or slow down if forward)
    pub fn shuttle_jkl(&mut self, dir: i8) -> Result<(), MpvError> {
        let _ = MPV_FORMAT_STRING;
        if dir == 0 {
            self.set_paused(true)?;
            let _ = self.set_speed(1.0);
            let _ = self.set_reverse(false);
            return Ok(());
        }
        let current_speed = self.get_double_prop("speed").unwrap_or(1.0);
        let paused = self.is_paused();
        let want_reverse = dir < 0;

        if paused {
            self.set_reverse(want_reverse)?;
            self.set_speed(1.0)?;
            self.set_paused(false)?;
        } else if self.reverse != want_reverse {
            // Pressing the opposite direction while fast-shuttling slows down first before reversing.
            if current_speed > 1.25 {
                let slower = (current_speed * 0.5).max(1.0);
                self.set_speed(slower)?;
            } else {
                self.set_reverse(want_reverse)?;
                self.set_speed(1.0)?;
            }
        } else {
            let next_speed = (current_speed * 2.0).min(8.0);
            self.set_speed(next_speed)?;
        }
        Ok(())
    }

    pub fn frame_step(&self) -> Result<(), MpvError> {
        self.command(&["frame-step"])
    }

    pub fn frame_back_step(&self) -> Result<(), MpvError> {
        self.command(&["frame-back-step"])
    }

    pub fn set_ab_loop(&self, start: Option<f64>, end: Option<f64>) -> Result<(), MpvError> {
        match start {
            Some(s) => self.set_property_str("ab-loop-a", &format!("{s:.3}"))?,
            None => self.set_property_str("ab-loop-a", "no")?,
        }
        match end {
            Some(e) => self.set_property_str("ab-loop-b", &format!("{e:.3}"))?,
            None => self.set_property_str("ab-loop-b", "no")?,
        }
        Ok(())
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), MpvError> {
        self.set_property_str("mute", if muted { "yes" } else { "no" })
    }

    pub fn set_volume(&self, volume_pct: f64) -> Result<(), MpvError> {
        let clamped = volume_pct.clamp(0.0, 150.0);
        self.set_property_str("volume", &format!("{clamped:.1}"))
    }

    /// Sets libmpv's native decibel `volume-gain` property (`-30.0..=24.0 dB`) so export gain
    /// preview works accurately above 0 dB without hitting the 150% `volume` ceiling.
    pub fn set_volume_gain(&self, gain_db: f64) -> Result<(), MpvError> {
        let clamped = if gain_db.is_finite() {
            gain_db.clamp(-30.0, 24.0)
        } else {
            0.0
        };
        self.set_property_str("volume-gain", &format!("{clamped:.2}"))
    }

    /// Switches the active audio track (`None` = auto, `Some(0)` = disable audio, `Some(n)` = 1-based track `n`).
    pub fn set_audio_track(&self, track_id: Option<usize>) -> Result<(), MpvError> {
        match track_id {
            None => self.set_property_str("aid", "auto"),
            Some(0) => self.set_property_str("aid", "no"),
            Some(n) => self.set_property_str("aid", &n.to_string()),
        }
    }

    /// Switches the active subtitle track (`None` or `Some(0)` = disable subtitles, `Some(n)` = 1-based track `n`).
    pub fn set_subtitle_track(&self, track_id: Option<usize>) -> Result<(), MpvError> {
        match track_id {
            None | Some(0) => self.set_property_str("sid", "no"),
            Some(n) => self.set_property_str("sid", &n.to_string()),
        }
    }

    /// Pushes live `MediaAdjustments` (rotation, flips, deinterlace, speed, HDR tonemap, 3D LUT,
    /// color EQ, audio offset, audio gain) into libmpv so users can preview edits in real time.
    /// Uses libmpv's `volume-gain` exclusively (never stacking `af=volume` on top of `volume-gain`).
    pub fn apply_media_adjustments(&self, adj: &amc_core::MediaAdjustments) {
        let rot = adj.rotation.degrees().to_string();
        let _ = self.set_property_str("video-rotate", &rot);
        let _ = self.set_property_str("deinterlace", if adj.deinterlace { "yes" } else { "no" });
        if adj.speed.is_finite() && adj.speed >= 0.1 && adj.speed <= 8.0 {
            let _ = self.set_speed(adj.speed);
        }

        let mut vf_parts: Vec<String> = Vec::new();
        if adj.flip_horizontal {
            vf_parts.push("hflip".to_string());
        }
        if adj.flip_vertical {
            vf_parts.push("vflip".to_string());
        }
        if let Some(lut) = adj
            .lut_path
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty() && p.is_file())
        {
            let escaped = amc_core::adjustments::escape_ffmpeg_filter_path(&lut.to_string_lossy());
            vf_parts.push(format!("lavfi=[lut3d=file='{escaped}']"));
        }
        let _ = self.set_property_str("vf", &vf_parts.join(","));

        // Live HDR-to-SDR tonemapping and Color EQ preview in libmpv
        let _ = self.set_property_str("tone-mapping", adj.hdr_tonemap.mpv_value());
        let mpv_brightness = (adj.brightness.clamp(-1.0, 1.0) * 100.0).round() as i32;
        let mpv_contrast = ((adj.contrast.clamp(0.0, 2.0) - 1.0) * 100.0).round() as i32;
        let mpv_saturation =
            ((adj.saturation.clamp(0.0, 3.0) - 1.0) * 100.0).clamp(-100.0, 100.0).round() as i32;
        let mpv_gamma =
            ((adj.gamma.clamp(0.1, 4.0) - 1.0) * 50.0).clamp(-100.0, 100.0).round() as i32;
        let _ = self.set_property_str("brightness", &mpv_brightness.to_string());
        let _ = self.set_property_str("contrast", &mpv_contrast.to_string());
        let _ = self.set_property_str("saturation", &mpv_saturation.to_string());
        let _ = self.set_property_str("gamma", &mpv_gamma.to_string());

        let delay_secs = (adj.audio_offset_ms as f64) / 1000.0;
        let _ = self.set_property_str("audio-delay", &format!("{delay_secs:.3}"));

        // Always clear `af` and drive export gain via `volume-gain` so it never double-stacks.
        let _ = self.set_property_str("af", "");
        let _ = self.set_volume_gain(adj.audio_gain_db);
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), MpvError> {
        let c_name = CString::new("pause").unwrap();
        let mut flag: c_int = if paused { 1 } else { 0 };
        let rc = unsafe {
            (self.vt.mpv_set_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut flag as *mut c_int as *mut c_void,
            )
        };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: self.vt.err_str(rc),
            });
        }
        Ok(())
    }

    /// Stops playback and unloads the active media file handle inside libmpv.
    pub fn stop(&self) -> Result<(), MpvError> {
        self.file_loaded
            .store(false, std::sync::atomic::Ordering::Release);
        self.command(&["stop"])
    }

    pub fn is_paused(&self) -> bool {
        let c_name = CString::new("pause").unwrap();
        let mut flag: c_int = 1;
        let rc = unsafe {
            (self.vt.mpv_get_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut flag as *mut c_int as *mut c_void,
            )
        };
        if rc < 0 { true } else { flag != 0 }
    }

    pub fn toggle_pause(&self) -> Result<bool, MpvError> {
        let next = !self.is_paused();
        self.set_paused(next)?;
        Ok(next)
    }

    pub fn seek_relative(&self, seconds: f64) -> Result<(), MpvError> {
        let arg = format!("{seconds:.3}");
        self.command(&["seek", &arg, "relative"])
    }

    pub fn seek_absolute(&self, seconds: f64) -> Result<(), MpvError> {
        let clamped = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        let arg = format!("{clamped:.3}");
        self.command(&["seek", &arg, "absolute+exact"])
    }

    pub fn get_double_prop(&self, name: &str) -> Option<f64> {
        let c_name = CString::new(name).ok()?;
        let mut val: c_double = 0.0;
        let rc = unsafe {
            (self.vt.mpv_get_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut val as *mut c_double as *mut c_void,
            )
        };
        if rc == 0 && val.is_finite() {
            Some(val)
        } else {
            None
        }
    }

    pub fn state(&self) -> MpvState {
        self.drain_events();
        MpvState {
            position: self.get_double_prop("time-pos").unwrap_or(0.0),
            duration: self.get_double_prop("duration").unwrap_or(0.0),
            paused: self.is_paused(),
            speed: self.get_double_prop("speed").unwrap_or(1.0),
            reverse: self.reverse,
            loaded_path: self.loaded_path.clone(),
            file_loaded: self.file_loaded.load(std::sync::atomic::Ordering::Acquire),
        }
    }

    /// Returns `true` if `libmpv` has a fresh video frame queued.
    pub fn has_frame_update(&self) -> bool {
        if self.render_ctx.is_null() {
            return false;
        }
        self.drain_events();
        let flags = unsafe { (self.vt.mpv_render_context_update)(self.render_ctx) };
        (flags & 1) != 0
    }

    /// Renders the current video frame into an RGBA8 buffer (`width * height * 4`).
    pub fn render_rgba(&self, width: u32, height: u32) -> Result<MpvFrame, MpvError> {
        // Clamp dimensions to safe bounds so `c_int` casts and buffer size multiplications cannot overflow.
        let width = width.clamp(2, 16_384);
        let height = height.clamp(2, 16_384);
        let mut size_arr: [c_int; 2] = [width as c_int, height as c_int];
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| MpvError::MpvApi {
                code: -1,
                context: "render_rgba pixel count overflow".to_string(),
            })?;
        let mut stride: usize = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| MpvError::MpvApi {
                code: -1,
                context: "render_rgba stride overflow".to_string(),
            })?;
        // libmpv requires `MPV_RENDER_PARAM_SW_POINTER` to be at least pixel-aligned (4 bytes for `rgb0`).
        // Allocate a `Vec<u32>` so alignment is guaranteed >= 4 bytes.
        let mut aligned_pixels = vec![0u32; pixel_count];
        let format = CString::new("rgb0").unwrap();

        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_SIZE,
                data: size_arr.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_FORMAT,
                data: format.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_STRIDE,
                data: &mut stride as *mut usize as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_POINTER,
                data: aligned_pixels.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let rc = unsafe { (self.vt.mpv_render_context_render)(self.render_ctx, params.as_mut_ptr()) };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("mpv_render_context_render: {}", self.vt.err_str(rc)),
            });
        }

        // Convert to tightly packed RGBA8 and set alpha=255 (`rgb0` leaves the 4th byte undefined).
        let mut rgba = Vec::with_capacity(pixel_count * 4);
        for px in aligned_pixels {
            let [r, g, b, _] = px.to_ne_bytes();
            rgba.extend_from_slice(&[r, g, b, 255]);
        }

        Ok(MpvFrame {
            width,
            height,
            rgba,
        })
    }
}

/// Ensures `LC_NUMERIC` is set to `"C"` once per process as mandated by `libmpv` before `mpv_create()`.
fn ensure_c_numeric_locale() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            unsafe extern "C" {
                fn setlocale(category: c_int, locale: *const c_char) -> *const c_char;
            }
            #[cfg(target_os = "linux")]
            const LC_NUMERIC: c_int = 1;
            #[cfg(target_os = "macos")]
            const LC_NUMERIC: c_int = 4;
            unsafe {
                let _ = setlocale(LC_NUMERIC, c"C".as_ptr());
            }
        });
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        unsafe {
            if !self.render_ctx.is_null() {
                (self.vt.mpv_render_context_free)(self.render_ctx);
                self.render_ctx = ptr::null_mut();
            }
            if !self.handle.is_null() {
                (self.vt.mpv_terminate_destroy)(self.handle);
                self.handle = ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use std::process::Command;

    #[test]
    fn prefers_env_override_and_bundled_libmpv_before_system() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = if cfg!(target_os = "macos") {
            dir.path().join("lib/libmpv.2.dylib")
        } else {
            dir.path().join("lib/libmpv.so.2")
        };
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, b"").unwrap();

        let candidates = libmpv_candidate_paths(Some(dir.path()), Some("/custom/libmpv.so.2"));
        assert_eq!(candidates[0], "/custom/libmpv.so.2");
        assert_eq!(candidates[1], bundled.to_string_lossy());
        assert!(candidates.len() >= 3);
    }

    #[test]
    fn mpv_software_render_produces_non_black_frame() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else { return };
        let Ok(mut player) = MpvPlayer::new() else {
            return; // Skip if libmpv not available
        };

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("bars.mp4");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25:duration=2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        player.load_file(&src).unwrap();

        // Wait briefly for libmpv to decode the first frame
        let mut rendered = None;
        for _ in 0..40 {
            if player.has_frame_update() {
                let frame = player.render_rgba(320, 180).unwrap();
                let has_color = frame
                    .rgba
                    .as_chunks::<4>().0.iter()
                    .any(|p| p[0] > 16 || p[1] > 16 || p[2] > 16);
                if has_color {
                    rendered = Some(frame);
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        let frame = rendered.expect("libmpv should decode and render a visible RGBA frame");
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 180);
    }
}

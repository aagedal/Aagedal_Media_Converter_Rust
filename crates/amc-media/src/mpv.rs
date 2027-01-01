//! Dynamic runtime FFI bridge to `libmpv` using offscreen GPU rendering (`MPV_RENDER_API_TYPE_OPENGL`
//! via CGL on macOS for zero-copy VideoToolbox hardware decoding and native GPU HDR tone-mapping)
//! with automatic fallback to `MPV_RENDER_API_TYPE_SW` (`hwdec=auto-copy`).
//!
//! Why dynamic loading (`libloading`) + offscreen FBO readback?
//! - Compiles cleanly on Linux & macOS with zero `bindgen`/`clang` build requirements.
//! - Degrades gracefully if `libmpv` isn't installed on a user's system.
//! - Renders frames directly into GPUI's scene graph (allowing native GPUI overlays:
//!   timecode HUD, trim handles, crop guides, audio meters).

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
#[cfg(target_os = "macos")]
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
#[cfg(target_os = "macos")]
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
#[cfg(target_os = "macos")]
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
#[cfg(target_os = "macos")]
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

#[cfg(target_os = "macos")]
#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    get_proc_address_ctx: *mut c_void,
    // API 1.x had a 3rd `const char *extra_exts` field (ignored by API 2.0); initializing it
    // to NULL prevents stack OOB reads if a legacy unversioned `libmpv.dylib` is ever encountered.
    extra_exts: *const c_char,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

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
    /// `false` while mpv has no playhead yet (it reports none until the first frame after a
    /// load), so `position` is only a placeholder 0.
    pub position_known: bool,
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
            position_known: false,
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
    error: c_int,
    reply_userdata: u64,
    _data: *mut c_void,
}

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_COMMAND_REPLY: c_int = 5;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_SEEK: c_int = 20;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;

#[derive(Clone)]
struct MpvVtable {
    _lib: Arc<Library>,
    library_path: String,
    mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    mpv_initialize: unsafe extern "C" fn(*mut MpvHandle) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(*mut MpvHandle),
    #[cfg(target_os = "macos")]
    mpv_set_option:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_set_option_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    mpv_command: unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int,
    mpv_command_async: unsafe extern "C" fn(*mut MpvHandle, u64, *const *const c_char) -> c_int,
    mpv_get_property:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_get_property_string: unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char,
    mpv_set_property:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_set_property_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    mpv_free: unsafe extern "C" fn(*mut c_void),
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
/// 2. Bundled shared libraries next to the running executable (`../Frameworks/`, `lib/`, workspace `packaging/`)
/// 3. User Application Support / data directory (`lib/libmpv.2.dylib`)
/// 4. System library search paths
pub fn libmpv_candidate_paths(exe_dir: Option<&Path>, env_override: Option<&str>) -> Vec<String> {
    let mut candidates = Vec::new();
    let mut push_unique = |val: String| {
        if !candidates.contains(&val) {
            candidates.push(val);
        }
    };

    if let Some(explicit) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        push_unique(explicit.to_string());
    }

    if let Some(dir) = exe_dir {
        let mut bundled: Vec<std::path::PathBuf> = if cfg!(target_os = "macos") {
            vec![
                dir.join("../Frameworks/libmpv.2.dylib"),
                dir.join("../Frameworks/libmpv.dylib"),
                dir.join("lib/libmpv.2.dylib"),
                dir.join("libmpv.2.dylib"),
            ]
        } else {
            vec![
                dir.join("lib/libmpv.so.2"),
                dir.join("lib/libmpv.so"),
                dir.join("../lib/libmpv.so.2"),
                dir.join("../lib/libmpv.so"),
                dir.join("libmpv.so.2"),
            ]
        };
        for ancestor in dir.ancestors().skip(1).take(6) {
            if cfg!(target_os = "macos") {
                bundled.push(ancestor.join("packaging/macos/dist/lib/libmpv.2.dylib"));
            } else {
                let arch = std::env::consts::ARCH;
                bundled.push(
                    ancestor.join(format!("packaging/linux/media-build/dist/{arch}/lib/libmpv.so.2")),
                );
            }
        }
        for path in bundled {
            if path.is_file() {
                push_unique(path.to_string_lossy().into_owned());
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(cwd) = std::env::current_dir() {
            let local = cwd.join("packaging/macos/dist/lib/libmpv.2.dylib");
            if local.is_file() {
                push_unique(local.to_string_lossy().into_owned());
            }
        }
        if let Some(proj) = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        {
            let app_lib = proj.data_local_dir().join("lib/libmpv.2.dylib");
            if app_lib.is_file() {
                push_unique(app_lib.to_string_lossy().into_owned());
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
    for s in system {
        push_unique((*s).to_string());
    }
    candidates
}

/// Probes whether `libmpv` can be dynamically loaded at runtime and returns the resolved library
/// path/SONAME if successful.
pub fn probe_libmpv_library_path() -> Result<String, String> {
    MpvVtable::load()
        .map(|vt| vt.library_path)
        .map_err(|e| e.to_string())
}

impl MpvVtable {
    fn load() -> Result<Self, MpvError> {
        static CACHED: std::sync::OnceLock<std::sync::Mutex<Option<MpvVtable>>> =
            std::sync::OnceLock::new();
        let mutex = CACHED.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(guard) = mutex.lock()
            && let Some(vt) = guard.as_ref()
        {
            return Ok(vt.clone());
        }
        let vt = Self::load_uncached()?;
        if let Ok(mut guard) = mutex.lock() {
            *guard = Some(vt.clone());
        }
        Ok(vt)
    }

    fn load_uncached() -> Result<Self, MpvError> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let env_override = std::env::var("AMC_LIBMPV_PATH").ok();
        let candidates = libmpv_candidate_paths(exe_dir.as_deref(), env_override.as_deref());

        let mut existing_file_err: Option<String> = None;
        let mut last_err = String::new();
        let mut loaded = None;
        for name in &candidates {
            match unsafe { Library::new(name) } {
                Ok(lib) => {
                    // Verify libmpv client API major version == 2 before accepting an unversioned
                    // `libmpv.dylib` / `libmpv.so` symlink to avoid ABI mismatches with API 1.x.
                    let api_ver = unsafe {
                        lib.get::<unsafe extern "C" fn() -> std::os::raw::c_ulong>(
                            b"mpv_client_api_version\0",
                        )
                        .ok()
                        .map(|f| f())
                    };
                    if let Some(ver) = api_ver {
                        let major = (ver >> 16) as u32;
                        if major != 2 {
                            last_err = format!(
                                "{name}: unsupported libmpv API version {major}.{} (expected 2.x)",
                                ver & 0xFFFF
                            );
                            continue;
                        }
                    }
                    loaded = Some((Arc::new(lib), name.clone()));
                    break;
                }
                Err(e) => {
                    let msg = format!("{name}: {e}");
                    if existing_file_err.is_none() && Path::new(name).is_file() {
                        existing_file_err = Some(msg.clone());
                    }
                    last_err = msg;
                }
            }
        }
        let (lib, library_path) = loaded.ok_or_else(|| {
            if let Some(err) = existing_file_err {
                MpvError::LibraryNotFound(err)
            } else if cfg!(target_os = "macos") {
                MpvError::LibraryNotFound(format!(
                    "Run packaging/macos/build-libmpv-from-mpvkit.sh or set AMC_LIBMPV_PATH ({last_err})"
                ))
            } else {
                MpvError::LibraryNotFound(last_err)
            }
        })?;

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
            #[cfg(target_os = "macos")]
            mpv_set_option: sym!(
                mpv_set_option,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_set_option_string: sym!(
                mpv_set_option_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_command: sym!(
                mpv_command,
                unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int
            ),
            mpv_command_async: sym!(
                mpv_command_async,
                unsafe extern "C" fn(*mut MpvHandle, u64, *const *const c_char) -> c_int
            ),
            mpv_get_property: sym!(
                mpv_get_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_get_property_string: sym!(
                mpv_get_property_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char
            ),
            mpv_set_property: sym!(
                mpv_set_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_set_property_string: sym!(
                mpv_set_property_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_free: sym!(mpv_free, unsafe extern "C" fn(*mut c_void)),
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

#[cfg(target_os = "macos")]
mod macos_gl {
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;
    use std::sync::Mutex;

    const RTLD_LAZY: c_int = 0x1;
    const RTLD_LOCAL: c_int = 0x4;

    const CGL_PFA_ACCELERATED: u32 = 73;
    const CGL_PFA_ALLOW_OFFLINE_RENDERERS: u32 = 96;
    const CGL_PFA_OPENGL_PROFILE: u32 = 99;
    const CGL_OGL_VERSION_3_2_CORE: u32 = 0x3200;

    pub const GL_TEXTURE_2D: u32 = 0x0DE1;
    pub const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
    pub const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
    pub const GL_TEXTURE_WRAP_S: u32 = 0x2802;
    pub const GL_TEXTURE_WRAP_T: u32 = 0x2803;
    pub const GL_LINEAR: i32 = 0x2601;
    pub const GL_CLAMP_TO_EDGE: i32 = 0x812F;
    pub const GL_FRAMEBUFFER: u32 = 0x8D40;
    pub const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
    pub const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
    pub const GL_RGBA8: i32 = 0x8058;
    pub const GL_RGBA: u32 = 0x1908;
    pub const GL_BGRA: u32 = 0x80E1;
    pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
    pub const GL_UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
    pub const GL_PACK_ALIGNMENT: u32 = 0x0D05;
    pub const GL_PACK_ROW_LENGTH: u32 = 0x0D02;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    pub unsafe extern "C" fn get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
        if ctx.is_null() || name.is_null() {
            return ptr::null_mut();
        }
        unsafe { dlsym(ctx, name) }
    }

    struct GlFboState {
        fbo: u32,
        tex: u32,
        width: u32,
        height: u32,
    }

    pub struct MacGlOffscreen {
        dl_handle: *mut c_void,
        cgl_ctx: *mut c_void,
        cgl_set_current: unsafe extern "C" fn(*mut c_void) -> i32,
        cgl_destroy_context: unsafe extern "C" fn(*mut c_void) -> i32,
        gl_gen_framebuffers: unsafe extern "C" fn(i32, *mut u32),
        gl_delete_framebuffers: unsafe extern "C" fn(i32, *const u32),
        gl_bind_framebuffer: unsafe extern "C" fn(u32, u32),
        gl_framebuffer_texture_2d: unsafe extern "C" fn(u32, u32, u32, u32, i32),
        gl_check_framebuffer_status: unsafe extern "C" fn(u32) -> u32,
        gl_gen_textures: unsafe extern "C" fn(i32, *mut u32),
        gl_delete_textures: unsafe extern "C" fn(i32, *const u32),
        gl_bind_texture: unsafe extern "C" fn(u32, u32),
        gl_tex_parameter_i: unsafe extern "C" fn(u32, u32, i32),
        gl_tex_image_2d:
            unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
        gl_pixel_store_i: unsafe extern "C" fn(u32, i32),
        gl_read_pixels: unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void),
        fbo_state: Mutex<GlFboState>,
    }

    // Protected by the owning `MpvPlayer` (which is itself `Send` and externally synchronized)
    // and CGL context is explicitly made current only for the duration of each guarded call.
    unsafe impl Send for MacGlOffscreen {}

    pub struct CglCurrentGuard<'a> {
        gl: &'a MacGlOffscreen,
    }

    impl Drop for CglCurrentGuard<'_> {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.gl.cgl_set_current)(ptr::null_mut());
            }
        }
    }

    impl MacGlOffscreen {
        pub fn new() -> Option<Self> {
            let dl_handle = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/OpenGL.framework/OpenGL".as_ptr(),
                    RTLD_LAZY | RTLD_LOCAL,
                )
            };
            if dl_handle.is_null() {
                return None;
            }

            macro_rules! load_fn {
                ($sym:expr, $ty:ty) => {{
                    let ptr = unsafe { dlsym(dl_handle, $sym.as_ptr()) };
                    if ptr.is_null() {
                        unsafe {
                            dlclose(dl_handle);
                        }
                        return None;
                    }
                    unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) }
                }};
            }

            let cgl_choose_pf = load_fn!(
                c"CGLChoosePixelFormat",
                unsafe extern "C" fn(*const u32, *mut *mut c_void, *mut i32) -> i32
            );
            let cgl_destroy_pf = load_fn!(
                c"CGLDestroyPixelFormat",
                unsafe extern "C" fn(*mut c_void) -> i32
            );
            let cgl_create_ctx = load_fn!(
                c"CGLCreateContext",
                unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32
            );
            let cgl_destroy_context = load_fn!(
                c"CGLDestroyContext",
                unsafe extern "C" fn(*mut c_void) -> i32
            );
            let cgl_set_current = load_fn!(
                c"CGLSetCurrentContext",
                unsafe extern "C" fn(*mut c_void) -> i32
            );

            let gl_gen_framebuffers =
                load_fn!(c"glGenFramebuffers", unsafe extern "C" fn(i32, *mut u32));
            let gl_delete_framebuffers = load_fn!(
                c"glDeleteFramebuffers",
                unsafe extern "C" fn(i32, *const u32)
            );
            let gl_bind_framebuffer =
                load_fn!(c"glBindFramebuffer", unsafe extern "C" fn(u32, u32));
            let gl_framebuffer_texture_2d = load_fn!(
                c"glFramebufferTexture2D",
                unsafe extern "C" fn(u32, u32, u32, u32, i32)
            );
            let gl_check_framebuffer_status =
                load_fn!(c"glCheckFramebufferStatus", unsafe extern "C" fn(u32) -> u32);
            let gl_gen_textures = load_fn!(c"glGenTextures", unsafe extern "C" fn(i32, *mut u32));
            let gl_delete_textures =
                load_fn!(c"glDeleteTextures", unsafe extern "C" fn(i32, *const u32));
            let gl_bind_texture = load_fn!(c"glBindTexture", unsafe extern "C" fn(u32, u32));
            let gl_tex_parameter_i =
                load_fn!(c"glTexParameteri", unsafe extern "C" fn(u32, u32, i32));
            let gl_tex_image_2d = load_fn!(
                c"glTexImage2D",
                unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void)
            );
            let gl_pixel_store_i = load_fn!(c"glPixelStorei", unsafe extern "C" fn(u32, i32));
            let gl_read_pixels = load_fn!(
                c"glReadPixels",
                unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void)
            );

            let attribs_accel: [u32; 5] = [
                CGL_PFA_OPENGL_PROFILE,
                CGL_OGL_VERSION_3_2_CORE,
                CGL_PFA_ACCELERATED,
                CGL_PFA_ALLOW_OFFLINE_RENDERERS,
                0,
            ];
            let attribs_fallback: [u32; 4] = [
                CGL_PFA_OPENGL_PROFILE,
                CGL_OGL_VERSION_3_2_CORE,
                CGL_PFA_ALLOW_OFFLINE_RENDERERS,
                0,
            ];

            let mut pf: *mut c_void = ptr::null_mut();
            let mut npix: i32 = 0;
            let mut err = unsafe { cgl_choose_pf(attribs_accel.as_ptr(), &mut pf, &mut npix) };
            if err != 0 || pf.is_null() {
                pf = ptr::null_mut();
                npix = 0;
                err = unsafe { cgl_choose_pf(attribs_fallback.as_ptr(), &mut pf, &mut npix) };
            }
            if err != 0 || pf.is_null() {
                unsafe {
                    dlclose(dl_handle);
                }
                return None;
            }

            let mut cgl_ctx: *mut c_void = ptr::null_mut();
            let ctx_err = unsafe { cgl_create_ctx(pf, ptr::null_mut(), &mut cgl_ctx) };
            unsafe {
                let _ = cgl_destroy_pf(pf);
            }
            if ctx_err != 0 || cgl_ctx.is_null() {
                unsafe {
                    dlclose(dl_handle);
                }
                return None;
            }

            Some(Self {
                dl_handle,
                cgl_ctx,
                cgl_set_current,
                cgl_destroy_context,
                gl_gen_framebuffers,
                gl_delete_framebuffers,
                gl_bind_framebuffer,
                gl_framebuffer_texture_2d,
                gl_check_framebuffer_status,
                gl_gen_textures,
                gl_delete_textures,
                gl_bind_texture,
                gl_tex_parameter_i,
                gl_tex_image_2d,
                gl_pixel_store_i,
                gl_read_pixels,
                fbo_state: Mutex::new(GlFboState {
                    fbo: 0,
                    tex: 0,
                    width: 0,
                    height: 0,
                }),
            })
        }

        pub fn proc_address_ctx(&self) -> *mut c_void {
            self.dl_handle
        }

        pub fn make_current(&self) -> Option<CglCurrentGuard<'_>> {
            let err = unsafe { (self.cgl_set_current)(self.cgl_ctx) };
            if err == 0 {
                Some(CglCurrentGuard { gl: self })
            } else {
                None
            }
        }

        /// Ensures an offscreen `GL_RGBA8` FBO of `(width, height)` exists (requires current GL context).
        pub fn ensure_fbo(&self, width: u32, height: u32) -> Option<u32> {
            let mut st = self.fbo_state.lock().ok()?;
            if st.fbo != 0 && st.width == width && st.height == height {
                return Some(st.fbo);
            }
            unsafe {
                // Invalidate cached dimensions before mutating texture storage so a subsequent
                // `ensure_fbo(prev_w, prev_h)` call cannot return an incomplete or mismatched FBO.
                st.width = 0;
                st.height = 0;
                if st.fbo == 0 {
                    (self.gl_gen_framebuffers)(1, &mut st.fbo);
                }
                if st.tex == 0 {
                    (self.gl_gen_textures)(1, &mut st.tex);
                }
                (self.gl_bind_texture)(GL_TEXTURE_2D, st.tex);
                (self.gl_tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                (self.gl_tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                (self.gl_tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                (self.gl_tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                (self.gl_tex_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA8,
                    width as i32,
                    height as i32,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    ptr::null(),
                );
                (self.gl_bind_framebuffer)(GL_FRAMEBUFFER, st.fbo);
                (self.gl_framebuffer_texture_2d)(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    st.tex,
                    0,
                );
                let status = (self.gl_check_framebuffer_status)(GL_FRAMEBUFFER);
                (self.gl_bind_framebuffer)(GL_FRAMEBUFFER, 0);
                (self.gl_bind_texture)(GL_TEXTURE_2D, 0);
                if status != GL_FRAMEBUFFER_COMPLETE {
                    return None;
                }
                st.width = width;
                st.height = height;
                Some(st.fbo)
            }
        }

        /// Reads pixels out of `fbo` into `dst` (requires current GL context).
        pub fn read_fbo(
            &self,
            fbo: u32,
            width: u32,
            height: u32,
            gl_format: u32,
            gl_type: u32,
            dst: &mut [u8],
        ) {
            unsafe {
                (self.gl_bind_framebuffer)(GL_FRAMEBUFFER, fbo);
                (self.gl_pixel_store_i)(GL_PACK_ALIGNMENT, 4);
                (self.gl_pixel_store_i)(GL_PACK_ROW_LENGTH, 0);
                (self.gl_read_pixels)(
                    0,
                    0,
                    width as i32,
                    height as i32,
                    gl_format,
                    gl_type,
                    dst.as_mut_ptr() as *mut c_void,
                );
                (self.gl_bind_framebuffer)(GL_FRAMEBUFFER, 0);
            }
        }

        /// Deletes GL objects while the context is still current.
        pub fn destroy_fbo_current(&self) {
            if let Ok(mut st) = self.fbo_state.lock() {
                unsafe {
                    if st.fbo != 0 {
                        (self.gl_delete_framebuffers)(1, &st.fbo);
                        st.fbo = 0;
                    }
                    if st.tex != 0 {
                        (self.gl_delete_textures)(1, &st.tex);
                        st.tex = 0;
                    }
                }
                st.width = 0;
                st.height = 0;
            }
        }
    }

    impl Drop for MacGlOffscreen {
        fn drop(&mut self) {
            unsafe {
                if !self.cgl_ctx.is_null() {
                    if (self.cgl_set_current)(self.cgl_ctx) == 0 {
                        self.destroy_fbo_current();
                        let _ = (self.cgl_set_current)(ptr::null_mut());
                    }
                    let _ = (self.cgl_destroy_context)(self.cgl_ctx);
                    self.cgl_ctx = ptr::null_mut();
                }
                if !self.dl_handle.is_null() {
                    let _ = dlclose(self.dl_handle);
                    self.dl_handle = ptr::null_mut();
                }
            }
        }
    }
}

pub struct MpvPlayer {
    vt: MpvVtable,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    #[cfg(target_os = "macos")]
    gl_offscreen: Option<macos_gl::MacGlOffscreen>,
    native_metal: bool,
    native_layer_keepalive: Option<Box<dyn std::any::Any + Send>>,
    loaded_path: Option<String>,
    reverse: bool,
    file_loaded: std::sync::atomic::AtomicBool,
    seeking: std::sync::atomic::AtomicBool,
    seek_seq: std::sync::atomic::AtomicU64,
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

        #[cfg(target_os = "macos")]
        let gl_candidate = macos_gl::MacGlOffscreen::new();
        #[cfg(target_os = "macos")]
        let prefer_gpu = gl_candidate.is_some();
        #[cfg(not(target_os = "macos"))]
        let prefer_gpu = false;

        let mut player = Self {
            vt,
            handle,
            render_ctx: ptr::null_mut(),
            #[cfg(target_os = "macos")]
            gl_offscreen: None,
            native_metal: false,
            native_layer_keepalive: None,
            loaded_path: None,
            reverse: false,
            file_loaded: std::sync::atomic::AtomicBool::new(false),
            seeking: std::sync::atomic::AtomicBool::new(false),
            seek_seq: std::sync::atomic::AtomicU64::new(0),
        };

        #[cfg(target_os = "macos")]
        let hwdec_opt = if prefer_gpu {
            "videotoolbox,videotoolbox-copy,auto-copy"
        } else {
            "videotoolbox-copy,auto-copy"
        };
        #[cfg(not(target_os = "macos"))]
        let hwdec_opt = if prefer_gpu {
            "auto,auto-copy"
        } else {
            "auto-copy"
        };

        // Configure headless libmpv VO so all video frames route through mpv_render_context.
        // On macOS with CGL OpenGL, use zero-copy VideoToolbox hardware decoding (with
        // videotoolbox-copy fallback for 10-bit/ProRes formats) + GPU HDR tone-mapping.
        for (k, v) in [
            ("vo", "libmpv"),
            ("hwdec", hwdec_opt),
            ("hwdec-codecs", "all"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("pause", "yes"),
            ("osd-level", "0"),
            ("terminal", "no"),
            ("hr-seek", "yes"),
            ("hr-seek-framedrop", "yes"),
            ("vd-lavc-threads", "0"),
            ("demuxer-max-back-bytes", "67108864"),
            ("demuxer-max-bytes", "134217728"),
            ("video-timing-offset", "0"),
        ] {
            let _ = player.set_option_str(k, v);
        }

        if prefer_gpu {
            // Accurate SDR tone-mapping for PQ/HLG/Dolby Vision HDR media rendered into GPUI's sRGB surface,
            // paired with fast GPU bilinear scaling for responsive 4K scrubbing.
            for (k, v) in [
                ("tone-mapping", "auto"),
                ("hdr-compute-peak", "no"),
                ("gamut-mapping-mode", "auto"),
                ("target-prim", "bt.709"),
                ("target-trc", "srgb"),
                ("target-peak", "203"),
                ("scale", "bilinear"),
                ("cscale", "bilinear"),
                ("dscale", "bilinear"),
                ("dither-depth", "no"),
                ("correct-downscaling", "no"),
                ("deband", "no"),
            ] {
                let _ = player.set_option_str(k, v);
            }
        } else {
            for (k, v) in [
                ("sws-fast", "yes"),
                ("sws-scaler", "fast-bilinear"),
                ("sws-allow-zimg", "no"),
            ] {
                let _ = player.set_option_str(k, v);
            }
        }

        let rc = unsafe { (player.vt.mpv_initialize)(player.handle) };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("mpv_initialize: {}", player.vt.err_str(rc)),
            });
        }

        // Try hardware-accelerated OpenGL render context on macOS first; fall back to SW if unavailable.
        #[cfg(target_os = "macos")]
        if let Some(gl) = gl_candidate {
            let created_gl = {
                let _guard = gl.make_current();
                if _guard.is_some() {
                    let gl_api = CString::new("opengl").unwrap();
                    let mut init_params = MpvOpenGlInitParams {
                        get_proc_address: macos_gl::get_proc_address,
                        get_proc_address_ctx: gl.proc_address_ctx(),
                        extra_exts: ptr::null(),
                    };
                    let mut params = [
                        MpvRenderParam {
                            param_type: MPV_RENDER_PARAM_API_TYPE,
                            data: gl_api.as_ptr() as *mut c_void,
                        },
                        MpvRenderParam {
                            param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                            data: &mut init_params as *mut MpvOpenGlInitParams as *mut c_void,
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
                    if rc >= 0 && !render_ctx.is_null() {
                        Some(render_ctx)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(render_ctx) = created_gl {
                player.render_ctx = render_ctx;
                player.gl_offscreen = Some(gl);
                return Ok(player);
            }
            // Fall back to copy-back hwdec if OpenGL context creation failed.
            let _ = player.set_property_str("hwdec", "auto-copy");
            let _ = player.set_property_str("sws-fast", "yes");
        }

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

    /// Creates a native macOS Vulkan/MoltenVK + `libplacebo` (`vo=gpu-next`) player rendering
    /// directly into the supplied `CAMetalLayer` pointer (`wid`) with zero-copy VideoToolbox
    /// hardware decoding (`videotoolbox-pl`) and native macOS EDR HDR (`target-colorspace-hint=yes`).
    ///
    /// `keepalive` is dropped strictly **after** `mpv_terminate_destroy` completes so the
    /// `CAMetalLayer` can never be released while MoltenVK is still presenting into it.
    ///
    /// # Safety
    /// `metal_layer_ptr` must be a valid, non-null Objective-C `CAMetalLayer *` pointer that
    /// remains alive (typically via `keepalive`) until after `MpvPlayer` is dropped and
    /// `mpv_terminate_destroy` returns.
    #[cfg(target_os = "macos")]
    pub unsafe fn new_with_metal_layer(
        metal_layer_ptr: usize,
        keepalive: Option<Box<dyn std::any::Any + Send>>,
    ) -> Result<Self, MpvError> {
        if metal_layer_ptr == 0 {
            return Err(MpvError::MpvApi {
                code: -1,
                context: "CAMetalLayer pointer is null".to_string(),
            });
        }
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
            gl_offscreen: None,
            native_metal: true,
            native_layer_keepalive: keepalive,
            loaded_path: None,
            reverse: false,
            file_loaded: std::sync::atomic::AtomicBool::new(false),
            seeking: std::sync::atomic::AtomicBool::new(false),
            seek_seq: std::sync::atomic::AtomicU64::new(0),
        };

        let mut wid: i64 = metal_layer_ptr as i64;
        let rc = unsafe {
            (player.vt.mpv_set_option)(
                player.handle,
                c"wid".as_ptr(),
                MPV_FORMAT_INT64,
                &mut wid as *mut i64 as *mut c_void,
            )
        };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("set_option(wid): {}", player.vt.err_str(rc)),
            });
        }

        for (k, v) in [
            ("vo", "gpu-next"),
            ("gpu-api", "vulkan"),
            ("gpu-context", "moltenvk"),
            ("hwdec", "videotoolbox,videotoolbox-copy,auto-copy"),
            ("hwdec-codecs", "all"),
            // Pass the source video's native HDR colorspace & dynamic mastering metadata
            // directly to MoltenVK's CAMetalLayer so macOS activates true EDR/XDR HDR
            // instead of tone-mapping down to an SDR target.
            ("target-colorspace-hint", "yes"),
            ("target-colorspace-hint-mode", "source-dynamic"),
            ("target-colorspace-hint-strict", "no"),
            ("target-peak", "auto"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("pause", "yes"),
            ("osd-level", "0"),
            ("terminal", "no"),
            ("hr-seek", "yes"),
            ("hr-seek-framedrop", "yes"),
            ("vd-lavc-threads", "0"),
            ("demuxer-max-back-bytes", "67108864"),
            ("demuxer-max-bytes", "134217728"),
        ] {
            let _ = player.set_option_str(k, v);
        }

        let rc = unsafe { (player.vt.mpv_initialize)(player.handle) };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("mpv_initialize(moltenvk): {}", player.vt.err_str(rc)),
            });
        }

        Ok(player)
    }

    /// Returns `true` when rendering directly to a native `CAMetalLayer` via `vo=gpu-next` + MoltenVK.
    pub fn is_native_metal(&self) -> bool {
        self.native_metal
    }

    /// Updates mpv's MoltenVK surface size hint when the backing `CAMetalLayer` resizes.
    pub fn set_native_surface_size(&self, width: u32, height: u32) {
        if !self.native_metal || width < 2 || height < 2 {
            return;
        }
        let _ = self.set_property_str("moltenvk-surface-size", &format!("{width}x{height}"));
    }

    /// Returns `true` when GPU-accelerated rendering (native Metal/MoltenVK or offscreen OpenGL) is active.
    pub fn is_gpu_accelerated(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.native_metal || self.gl_offscreen.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.native_metal
        }
    }

    /// Returns `true` while libmpv has an asynchronous seek in flight.
    pub fn is_seeking(&self) -> bool {
        self.seeking.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Reads a string property from libmpv (e.g. `"hwdec-current"` or `"video-params/primaries"`).
    pub fn get_property_string(&self, name: &str) -> Option<String> {
        let c_name = CString::new(name).ok()?;
        let ptr = unsafe { (self.vt.mpv_get_property_string)(self.handle, c_name.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        let val = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { (self.vt.mpv_free)(ptr as *mut c_void) };
        Some(val)
    }

    /// Returns the currently active hardware decoder (e.g. `"videotoolbox"` or `"videotoolbox-copy"`), if any.
    pub fn hwdec_current(&self) -> Option<String> {
        self.get_property_string("hwdec-current")
            .filter(|s| !s.is_empty() && s != "no")
    }

    /// Returns a compact diagnostic summary of active VO, hwdec, and input/output colorimetry.
    pub fn debug_video_color_state(&self) -> String {
        let g = |k: &str| {
            self.get_property_string(k)
                .unwrap_or_else(|| "-".to_string())
        };
        format!(
            "vo={} hwdec={} in=({}/{}/peak={}) out=({}/{}/peak={}) hint=({}/{}/strict={}) target=({}/{}/peak={})",
            g("current-vo"),
            g("hwdec-current"),
            g("video-params/primaries"),
            g("video-params/gamma"),
            g("video-params/sig-peak"),
            g("video-out-params/primaries"),
            g("video-out-params/gamma"),
            g("video-out-params/sig-peak"),
            g("target-colorspace-hint"),
            g("target-colorspace-hint-mode"),
            g("target-colorspace-hint-strict"),
            g("target-prim"),
            g("target-trc"),
            g("target-peak"),
        )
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

    fn command_async(&self, reply_userdata: u64, args: &[&str]) -> Result<(), MpvError> {
        let c_strings: Result<Vec<CString>, _> = args.iter().map(|s| CString::new(*s)).collect();
        let c_strings = c_strings.map_err(|_| MpvError::InvalidCString)?;
        let mut ptrs: Vec<*const c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let rc = unsafe { (self.vt.mpv_command_async)(self.handle, reply_userdata, ptrs.as_ptr()) };
        if rc < 0 {
            return Err(MpvError::MpvApi {
                code: rc,
                context: format!("command_async({:?}): {}", args, self.vt.err_str(rc)),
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
        self.load_media_at(path, start_secs, None, None)
    }

    /// Loads `path` (or an `mf://` image sequence URL) into libmpv, optionally configuring
    /// image-sequence frame rate (`mf-fps`) and an external linked audio file (`audio-file`),
    /// and starts playback immediately.
    pub fn load_media_at(
        &mut self,
        path: &Path,
        start_secs: Option<f64>,
        mf_fps: Option<f64>,
        external_audio: Option<&Path>,
    ) -> Result<(), MpvError> {
        self.load_media_at_paused(path, start_secs, mf_fps, external_audio, false)
    }

    /// Loads `path` (or an `mf://` image sequence URL) into libmpv, optionally starting paused
    /// on the initial frame (`start_paused = true`) without playing audio/video first.
    pub fn load_media_at_paused(
        &mut self,
        path: &Path,
        start_secs: Option<f64>,
        mf_fps: Option<f64>,
        external_audio: Option<&Path>,
        start_paused: bool,
    ) -> Result<(), MpvError> {
        let s = path.to_string_lossy().into_owned();
        let _ = self.set_ab_loop(None, None);
        let _ = self.set_property_str("loop-file", "no");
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
        if self.native_metal {
            let _ = self.set_property_str("target-colorspace-hint", "yes");
        }
        let _ = self.set_property_str("brightness", "0");
        let _ = self.set_property_str("contrast", "0");
        let _ = self.set_property_str("saturation", "0");
        let _ = self.set_property_str("gamma", "0");
        if let Some(fps) = mf_fps.filter(|f| f.is_finite() && *f > 0.0) {
            let _ = self.set_property_str("mf-fps", &format!("{fps:.6}"));
        }
        // Clear `audio-files` first, then append a single literal path via `change-list` so paths
        // containing `:` (Unix) or `;` (Windows) are never split as path-list delimiters.
        let _ = self.set_property_str("audio-files", "");
        if let Some(audio_path) = external_audio.filter(|p| !p.as_os_str().is_empty()) {
            let audio_str = audio_path.to_string_lossy();
            let _ = self.command(&["change-list", "audio-files", "append", &audio_str]);
        }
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
        self.seeking
            .store(false, std::sync::atomic::Ordering::Release);
        // Set pause state before `loadfile` so `start_paused = true` never plays a brief burst.
        self.set_paused(start_paused)?;
        self.command(&["loadfile", &s, "replace"])?;
        self.loaded_path = Some(s);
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
            let event_error = unsafe { (*ev).error };
            let reply_userdata = unsafe { (*ev).reply_userdata };
            if event_id == MPV_EVENT_NONE {
                break;
            }
            match event_id {
                MPV_EVENT_COMMAND_REPLY => {
                    let latest = self.seek_seq.load(std::sync::atomic::Ordering::Acquire);
                    if (reply_userdata != 0 && reply_userdata == latest)
                        || (reply_userdata == 0 && event_error < 0)
                    {
                        self.seeking
                            .store(false, std::sync::atomic::Ordering::Release);
                    }
                }
                MPV_EVENT_FILE_LOADED => {
                    self.file_loaded
                        .store(true, std::sync::atomic::Ordering::Release);
                    self.seeking
                        .store(false, std::sync::atomic::Ordering::Release);
                }
                MPV_EVENT_SEEK => {
                    self.seeking
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                MPV_EVENT_PLAYBACK_RESTART | MPV_EVENT_END_FILE => {
                    self.seeking
                        .store(false, std::sync::atomic::Ordering::Release);
                }
                _ => {}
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

    /// Preview loop: with `enabled`, loops `start..end` when either point is set and the whole
    /// file otherwise (Swift `VideoItem.loopPlayback`); without it, plays through. `duration`
    /// (when known) closes a loop that has only an in-point; see [`playback_loop_points`].
    pub fn set_playback_loop(
        &self,
        enabled: bool,
        start: Option<f64>,
        end: Option<f64>,
        duration: Option<f64>,
    ) -> Result<(), MpvError> {
        let points = playback_loop_points(start, end, duration).filter(|_| enabled);
        match points {
            Some((a, b)) => self.set_ab_loop(Some(a), Some(b))?,
            None => self.set_ab_loop(None, None)?,
        }
        let whole_file = enabled && points.is_none();
        self.set_property_str("loop-file", if whole_file { "inf" } else { "no" })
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
            // Use libmpv's length-prefixed `%len%value` syntax so paths containing `]`
            // cannot break out of `lavfi=[...]` or inject mpv filter directives.
            let graph = format!("lut3d=file='{escaped}'");
            vf_parts.push(format!("lavfi=%{}%{graph}", graph.len()));
        }
        let _ = self.set_property_str("vf", &vf_parts.join(","));

        // Live HDR-to-SDR tonemapping and Color EQ preview in libmpv.
        // In native Metal HDR mode, keep HDR passthrough enabled when HdrTonemapMode::Off,
        // and switch to SDR tone-map preview when the user explicitly selects a tonemapper.
        let _ = self.set_property_str("tone-mapping", adj.hdr_tonemap.mpv_value());
        if self.native_metal {
            let hint = if adj.hdr_tonemap.ffmpeg_filter().is_none() {
                "yes"
            } else {
                "no"
            };
            let _ = self.set_property_str("target-colorspace-hint", hint);
        }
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
        self.seeking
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
        if !seconds.is_finite() {
            return Ok(());
        }
        let arg = format!("{seconds:.3}");
        let seq = self
            .seek_seq
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        self.seeking
            .store(true, std::sync::atomic::Ordering::Release);
        let res = self.command_async(seq, &["seek", &arg, "relative"]);
        if res.is_err() {
            self.seeking
                .store(false, std::sync::atomic::Ordering::Release);
        }
        res
    }

    /// Non-blocking exact seek (`absolute+exact`) via `mpv_command_async` so callers never stall the UI thread.
    pub fn seek_absolute(&self, seconds: f64) -> Result<(), MpvError> {
        let clamped = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        let arg = format!("{clamped:.3}");
        let seq = self
            .seek_seq
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        self.seeking
            .store(true, std::sync::atomic::Ordering::Release);
        let res = self.command_async(seq, &["seek", &arg, "absolute+exact"]);
        if res.is_err() {
            self.seeking
                .store(false, std::sync::atomic::Ordering::Release);
        }
        res
    }

    /// Ultra-fast non-blocking keyframe seek (`absolute+keyframes`) for live timeline dragging.
    /// Pair with `seek_absolute` on drag release for an exact final frame.
    pub fn seek_scrub_fast(&self, seconds: f64) -> Result<(), MpvError> {
        let clamped = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        let arg = format!("{clamped:.3}");
        let seq = self
            .seek_seq
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        self.seeking
            .store(true, std::sync::atomic::Ordering::Release);
        let res = self.command_async(seq, &["seek", &arg, "absolute+keyframes"]);
        if res.is_err() {
            self.seeking
                .store(false, std::sync::atomic::Ordering::Release);
        }
        res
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
        let position = self.get_double_prop("time-pos");
        MpvState {
            position: position.unwrap_or(0.0),
            position_known: position.is_some(),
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
        if self.render_ctx.is_null() {
            return Err(MpvError::MpvApi {
                code: -1,
                context: "render_rgba called with null render_ctx (native layer mode)".to_string(),
            });
        }
        #[cfg(target_os = "macos")]
        if let Some(gl) = &self.gl_offscreen {
            return self.render_gl_32bpp(
                gl,
                width,
                height,
                macos_gl::GL_RGBA,
                macos_gl::GL_UNSIGNED_BYTE,
            );
        }
        self.render_sw_32bpp(width, height, c"rgb0")
    }

    /// Renders the current video frame directly into a BGRA8 buffer (`width * height * 4`)
    /// matching GPUI's native `RenderImage` byte order with zero per-pixel channel swapping.
    pub fn render_bgra(&self, width: u32, height: u32) -> Result<MpvFrame, MpvError> {
        if self.render_ctx.is_null() {
            return Err(MpvError::MpvApi {
                code: -1,
                context: "render_bgra called with null render_ctx (native layer mode)".to_string(),
            });
        }
        #[cfg(target_os = "macos")]
        if let Some(gl) = &self.gl_offscreen {
            return self.render_gl_32bpp(
                gl,
                width,
                height,
                macos_gl::GL_BGRA,
                macos_gl::GL_UNSIGNED_INT_8_8_8_8_REV,
            );
        }
        self.render_sw_32bpp(width, height, c"bgr0")
    }

    #[cfg(target_os = "macos")]
    fn render_gl_32bpp(
        &self,
        gl: &macos_gl::MacGlOffscreen,
        width: u32,
        height: u32,
        gl_format: u32,
        gl_type: u32,
    ) -> Result<MpvFrame, MpvError> {
        let width = width.clamp(2, 16_384);
        let height = height.clamp(2, 16_384);
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|p| p.checked_mul(4))
            .ok_or_else(|| MpvError::MpvApi {
                code: -1,
                context: "render_gl_32bpp buffer size overflow".to_string(),
            })?;

        let _gl_guard = gl.make_current().ok_or_else(|| MpvError::MpvApi {
            code: -1,
            context: "CGLSetCurrentContext failed".to_string(),
        })?;
        let fbo = gl.ensure_fbo(width, height).ok_or_else(|| MpvError::MpvApi {
            code: -1,
            context: "Offscreen OpenGL FBO creation failed".to_string(),
        })?;

        let mut fbo_param = MpvOpenGlFbo {
            fbo: fbo as c_int,
            w: width as c_int,
            h: height as c_int,
            internal_format: macos_gl::GL_RGBA8,
        };
        // Keep FLIP_Y = 0 so FBO row 0 (read first by glReadPixels) holds the top scanline of the video.
        let mut flip_y: c_int = 0;
        let mut block_for_target_time: c_int = 0;
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                data: &mut fbo_param as *mut MpvOpenGlFbo as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_FLIP_Y,
                data: &mut flip_y as *mut c_int as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: &mut block_for_target_time as *mut c_int as *mut c_void,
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
                context: format!("mpv_render_context_render(gl): {}", self.vt.err_str(rc)),
            });
        }

        let mut out = vec![0u8; byte_len];
        gl.read_fbo(fbo, width, height, gl_format, gl_type, &mut out);

        Ok(MpvFrame {
            width,
            height,
            rgba: out,
        })
    }

    fn render_sw_32bpp(
        &self,
        width: u32,
        height: u32,
        sw_format: &CStr,
    ) -> Result<MpvFrame, MpvError> {
        // Clamp dimensions to safe bounds so `c_int` casts and buffer size multiplications cannot overflow.
        let width = width.clamp(2, 16_384);
        let height = height.clamp(2, 16_384);
        let mut size_arr: [c_int; 2] = [width as c_int, height as c_int];
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| MpvError::MpvApi {
                code: -1,
                context: "render_sw_32bpp pixel count overflow".to_string(),
            })?;
        let byte_len = pixel_count
            .checked_mul(4)
            .ok_or_else(|| MpvError::MpvApi {
                code: -1,
                context: "render_sw_32bpp byte_len overflow".to_string(),
            })?;
        let mut stride: usize = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| MpvError::MpvApi {
                code: -1,
                context: "render_sw_32bpp stride overflow".to_string(),
            })?;
        // libmpv requires `MPV_RENDER_PARAM_SW_POINTER` to be at least 4-byte aligned.
        // Render directly into `Vec<u8>` when 4-byte aligned (standard for all modern allocators),
        // avoiding a redundant 33+ MiB intermediate `Vec<u32>` copy on 4K frames.
        let mut direct_buf = vec![0u8; byte_len];
        let mut aligned_fallback: Vec<u32> = Vec::new();
        let use_direct = (direct_buf.as_ptr() as usize).is_multiple_of(4);
        let sw_ptr = if use_direct {
            direct_buf.as_mut_ptr() as *mut c_void
        } else {
            aligned_fallback.resize(pixel_count, 0);
            aligned_fallback.as_mut_ptr() as *mut c_void
        };

        let mut block_for_target_time: c_int = 0;
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_SIZE,
                data: size_arr.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_FORMAT,
                data: sw_format.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_STRIDE,
                data: &mut stride as *mut usize as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_POINTER,
                data: sw_ptr,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: &mut block_for_target_time as *mut c_int as *mut c_void,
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

        // Set alpha = 255 in-place (`rgb0`/`bgr0` leave the 4th byte undefined).
        let out = if use_direct {
            for px in direct_buf.as_chunks_mut::<4>().0 {
                px[3] = 0xFF;
            }
            direct_buf
        } else {
            #[cfg(target_endian = "little")]
            const ALPHA_MASK: u32 = 0xFF00_0000;
            #[cfg(target_endian = "big")]
            const ALPHA_MASK: u32 = 0x0000_00FF;
            for px in &mut aligned_fallback {
                *px |= ALPHA_MASK;
            }
            unsafe {
                ptr::copy_nonoverlapping(
                    aligned_fallback.as_ptr() as *const u8,
                    direct_buf.as_mut_ptr(),
                    byte_len,
                );
            }
            direct_buf
        };

        Ok(MpvFrame {
            width,
            height,
            rgba: out,
        })
    }
}

/// Initializes `LC_NUMERIC` to `"C"` as mandated by `libmpv` before `mpv_create()`.
///
/// Call this once during single-threaded process startup (`main()`) before spawning worker or UI
/// threads to avoid calling POSIX `setlocale` concurrently with locale-sensitive C functions.
pub fn init_c_numeric_locale() {
    ensure_c_numeric_locale();
}

/// Ensures `LC_NUMERIC` is `"C"` once per process as mandated by `libmpv` before `mpv_create()`.
/// Queries the current locale first and skips calling mutating `setlocale` when already `"C"`/`"POSIX"`.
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
                let current = setlocale(LC_NUMERIC, ptr::null());
                let already_c = !current.is_null()
                    && matches!(CStr::from_ptr(current).to_bytes(), b"C" | b"POSIX");
                if !already_c {
                    let _ = setlocale(LC_NUMERIC, c"C".as_ptr());
                }
            }
        });
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        unsafe {
            #[cfg(target_os = "macos")]
            if let Some(gl) = self.gl_offscreen.take() {
                if let Some(_guard) = gl.make_current() {
                    if !self.render_ctx.is_null() {
                        (self.vt.mpv_render_context_free)(self.render_ctx);
                        self.render_ctx = ptr::null_mut();
                    }
                    gl.destroy_fbo_current();
                } else if !self.render_ctx.is_null() {
                    // Always free render_ctx BEFORE dropping `gl` (which dlcloses OpenGL)
                    (self.vt.mpv_render_context_free)(self.render_ctx);
                    self.render_ctx = ptr::null_mut();
                }
                drop(gl);
            }
            if !self.render_ctx.is_null() {
                (self.vt.mpv_render_context_free)(self.render_ctx);
                self.render_ctx = ptr::null_mut();
            }
            if !self.handle.is_null() {
                (self.vt.mpv_terminate_destroy)(self.handle);
                self.handle = ptr::null_mut();
            }
            // Drop any retained native CAMetalLayer keepalive strictly AFTER mpv_terminate_destroy
            // so MoltenVK finishes tearing down VkSurfaceKHR before the layer can deallocate.
            self.native_layer_keepalive = None;
        }
    }
}

/// B point for a loop with only an in-point when the duration is unknown. mpv loops back to A
/// at the end of the file when B lies past it.
const LOOP_END_PAST_EOF: f64 = 1.0e9;

/// mpv `ab-loop-a`/`ab-loop-b` for a trim loop, or `None` when untrimmed (loop the whole file).
///
/// mpv turns A-B looping off when either point is `no`, so a missing point is filled in: the
/// start of the file for A, and the duration (or a time past the end) for B. This matches Swift,
/// which loops from the in-point to the end, or from the start to the out-point.
fn playback_loop_points(
    start: Option<f64>,
    end: Option<f64>,
    duration: Option<f64>,
) -> Option<(f64, f64)> {
    let finite = |t: Option<f64>| t.filter(|t| t.is_finite());
    let (start, end) = (finite(start), finite(end));
    if start.is_none() && end.is_none() {
        return None;
    }
    let a = start.unwrap_or(0.0).max(0.0);
    let b = end
        .or(finite(duration).filter(|d| *d > 0.0))
        .unwrap_or(LOOP_END_PAST_EOF);
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use std::process::Command;

    #[test]
    fn one_sided_trim_loops_fill_in_the_missing_point() {
        assert_eq!(playback_loop_points(None, None, Some(10.0)), None);
        assert_eq!(
            playback_loop_points(Some(2.0), Some(5.0), Some(10.0)),
            Some((2.0, 5.0))
        );
        // In-point only: loop to the end of the file.
        assert_eq!(
            playback_loop_points(Some(2.0), None, Some(10.0)),
            Some((2.0, 10.0))
        );
        // Out-point only: loop from the start.
        assert_eq!(
            playback_loop_points(None, Some(5.0), Some(10.0)),
            Some((0.0, 5.0))
        );
        // Unknown duration: B lies past the end, where mpv loops back to A.
        assert_eq!(
            playback_loop_points(Some(2.0), None, None),
            Some((2.0, LOOP_END_PAST_EOF))
        );
        assert_eq!(
            playback_loop_points(Some(2.0), None, Some(0.0)),
            Some((2.0, LOOP_END_PAST_EOF))
        );
        assert_eq!(playback_loop_points(Some(f64::NAN), None, Some(10.0)), None);
    }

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

        // Wait for libmpv to decode the first frame (allow up to 4s under heavy parallel test load)
        let mut rendered = None;
        for _ in 0..160 {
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

    #[test]
    fn mpv_reports_no_playhead_until_a_paused_load_reaches_its_start() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else { return };
        let Ok(mut player) = MpvPlayer::new() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("silent.mp4");
        // Video only, so nothing is played on the speakers.
        let status = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .args(["-i", "testsrc2=s=160x90:r=25:d=4", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        player
            .load_media_at_paused(&src, Some(2.0), None, None, true)
            .unwrap();
        let first = player.state();
        assert!(
            !first.file_loaded && !first.position_known,
            "a load that hasn't finished has no playhead: {first:?}"
        );
        let mut loaded = None;
        for _ in 0..200 {
            let state = player.state();
            if state.position_known {
                // Never a placeholder 0 once mpv reports a playhead.
                assert!((state.position - 2.0).abs() < 0.1, "opens at its start: {state:?}");
            }
            if state.file_loaded && state.position_known {
                loaded = Some(state);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(loaded.is_some(), "mpv should finish loading the clip");
    }

    #[test]
    fn mpv_gpu_orientation_bgra_and_hwdec_verified() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else { return };
        let Ok(mut player) = MpvPlayer::new() else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("split_rb.mp4");
        // Top half pure red (255,0,0), bottom half pure blue (0,0,255)
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=320x90:r=25:d=1",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x90:r=25:d=1",
                "-filter_complex",
                "[0:v][1:v]vstack=inputs=2",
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

        let mut rendered = None;
        for _ in 0..60 {
            if player.has_frame_update() {
                let frame = player.render_bgra(320, 180).unwrap();
                let top_idx = (20 * 320 + 160) * 4;
                let bot_idx = (160 * 320 + 160) * 4;
                let top = &frame.rgba[top_idx..top_idx + 4];
                let bot = &frame.rgba[bot_idx..bot_idx + 4];
                if top[2] > 100 || bot[0] > 100 || top[0] > 100 || bot[2] > 100 {
                    rendered = Some((frame, player.hwdec_current()));
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let (frame, hwdec) = rendered.expect("libmpv should render a colored split frame");
        eprintln!(
            "mpv gpu_accelerated={} hwdec={:?}",
            player.is_gpu_accelerated(),
            hwdec
        );
        #[cfg(target_os = "macos")]
        assert!(
            player.is_gpu_accelerated(),
            "macOS libmpv should use GPU OpenGL offscreen renderer"
        );

        let top_idx = (20 * 320 + 160) * 4;
        let bot_idx = (160 * 320 + 160) * 4;
        let top = &frame.rgba[top_idx..top_idx + 4]; // BGRA
        let bot = &frame.rgba[bot_idx..bot_idx + 4]; // BGRA
        eprintln!("top BGRA={top:?} bot BGRA={bot:?}");
        // Top half must be red (R > 180, B < 50), bottom half must be blue (B > 180, R < 50)
        assert!(
            top[2] > 180 && top[0] < 50 && top[3] == 255,
            "top row should be opaque red in BGRA, got {top:?}"
        );
        assert!(
            bot[0] > 180 && bot[2] < 50 && bot[3] == 255,
            "bottom row should be opaque blue in BGRA, got {bot:?}"
        );
    }

    #[test]
    fn mpv_hdr10_pq_tonemaps_vivid_contrast() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else { return };
        let Ok(mut player) = MpvPlayer::new() else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("hdr10_pq.mkv");
        // Encode a 10-bit HEVC PQ (smpte2084 / bt2020) clip with diffuse white (~203 nits = ~58% PQ = #949494)
        // in the top half and deep shadow (#080808) in the bottom half.
        // Without PQ->sRGB tone-mapping (raw swscale), #949494 stays flat gray (~148);
        // with GPU HDR tone-mapping (target-peak=203, target-trc=srgb), it maps to bright white (>210).
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=#949494:s=320x90:r=24:d=1",
                "-f",
                "lavfi",
                "-i",
                "color=c=#080808:s=320x90:r=24:d=1",
                "-filter_complex",
                "[0:v][1:v]vstack=inputs=2",
                "-c:v",
                "libx265",
                "-pix_fmt",
                "yuv420p10le",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "smpte2084",
                "-colorspace",
                "bt2020nc",
                "-x265-params",
                "log-level=error:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc",
            ])
            .arg(&src)
            .status()
            .unwrap();
        if !status.success() {
            return; // Skip if ffmpeg lacks libx265
        }

        player.load_file(&src).unwrap();
        let mut rendered = None;
        for _ in 0..80 {
            if player.has_frame_update() {
                let frame = player.render_bgra(320, 180).unwrap();
                let top_idx = (20 * 320 + 160) * 4;
                let bot_idx = (160 * 320 + 160) * 4;
                let top = &frame.rgba[top_idx..top_idx + 4];
                let bot = &frame.rgba[bot_idx..bot_idx + 4];
                if top[0] > 30 || top[1] > 30 || top[2] > 30 {
                    rendered = Some((
                        [top[0], top[1], top[2], top[3]],
                        [bot[0], bot[1], bot[2], bot[3]],
                        player.hwdec_current(),
                    ));
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let (top, bot, hwdec) = rendered.expect("libmpv should decode and render HDR10 PQ clip");
        eprintln!("HDR10 PQ (203-nit diffuse white) hwdec={hwdec:?} top BGRA={top:?} bot BGRA={bot:?}");
        // GPU PQ->sRGB tone-mapping lifts 58% PQ (#949494 = 148, ~203 nits) up to ~193 (BT.2390 diffuse white
        // with highlight headroom up to 255), whereas raw untonemapped swscale leaves it flat gray (~148).
        #[cfg(target_os = "macos")]
        assert!(
            top[1] >= 180,
            "203-nit PQ diffuse white should tone-map bright (>=180), not raw gray (~148), got {top:?}"
        );
        assert!(bot[1] < 20, "HDR black should stay deep black, got {bot:?}");
    }
}

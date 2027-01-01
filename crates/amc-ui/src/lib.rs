pub mod analytics_view;
pub mod app_view;
pub mod camera_card_view;
pub mod capture_view;
pub mod design;
pub mod download_view;
pub mod fullscreen_player;
pub mod group_card;
pub mod history_view;
pub mod icons;
mod launcher_entry;
#[cfg(target_os = "macos")]
pub(crate) mod macos_metal;
pub mod merge_view;
pub mod metadata_view;
pub mod mpv_preview;
pub mod player_core;
pub mod queue_card;
pub mod scene_encode_view;
pub mod settings_view;
pub mod transcription_view;
pub mod upload_view;
mod waveform_paint;

pub use app_view::ConverterAppView;

use amc_core::ExportPreset;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;
use std::path::{Path, PathBuf};

pub const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

/// Cached GPUI `RenderImage` of the Aagedal Media Converter app logo.
pub(crate) fn app_icon_render_image() -> Option<std::sync::Arc<RenderImage>> {
    static CACHED: std::sync::OnceLock<Option<std::sync::Arc<RenderImage>>> =
        std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| mpv_preview::png_bytes_to_render_image(APP_ICON_PNG))
        .clone()
}

gpui_kit::actions!(
    amc,
    [
        Quit,
        OpenFiles,
        ImportCameraCard,
        OpenDownloadOverlay,
        OpenSettings,
        StartOrCancelConversion,
        ToggleInspector,
        ToggleMerge,
        UndoQueue,
        RedoQueue,
        SelectAllQueue,
        ShowAbout,
        NewEncodingGroup,
        ValidateDcp,
        ExportSettings,
        ImportSettings,
        ShowMetadata
    ]
);

/// A key context no element uses. Bindings in it never fire; they only give
/// the macOS menu items their shortcut labels. (Compiled everywhere so Linux
/// builds type-check it; only macOS calls it.)
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MENU_LABEL_CONTEXT: &str = "AmcMenuShortcutLabel";

thread_local! {
    /// Keystrokes bound in [`MENU_LABEL_CONTEXT`] by the last menu install.
    static MENU_LABEL_KEYSTROKES: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The GPUI keystroke for an amc shortcut binding (macOS: primary = ⌘).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn menu_keystroke(binding: &amc_core::KeyBinding) -> String {
    let mut out = String::new();
    if binding.alt {
        out.push_str("alt-");
    }
    if binding.shift {
        out.push_str("shift-");
    }
    if binding.primary {
        out.push_str("cmd-");
    }
    out.push_str(&binding.key);
    out
}

/// Installs the app menus (Swift `MainAppCommands`). On macOS the items show
/// the shortcuts chosen in Settings › Shortcuts; call again after they change.
pub(crate) fn install_app_menus(shortcuts: &amc_core::ShortcutMap, cx: &mut App) {
    #[cfg(target_os = "macos")]
    bind_menu_shortcut_labels(shortcuts, cx);
    #[cfg(not(target_os = "macos"))]
    let _ = shortcuts;
    cx.set_menus(app_menus());
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bind_menu_shortcut_labels(shortcuts: &amc_core::ShortcutMap, cx: &mut App) {
    use amc_core::ShortcutCommand as C;
    let Ok(predicate) = KeyBindingContextPredicate::parse(MENU_LABEL_CONTEXT) else {
        return;
    };
    let predicate: std::rc::Rc<KeyBindingContextPredicate> = predicate.into();
    let mut labels: Vec<(String, Box<dyn Action>)> = vec![
        (
            menu_keystroke(&shortcuts.binding_for(C::OpenFiles)),
            Box::new(OpenFiles),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::ImportCameraCard)),
            Box::new(ImportCameraCard),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::OpenQuickUrlOverlay)),
            Box::new(OpenDownloadOverlay),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::ToggleSettings)),
            Box::new(OpenSettings),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::StartOrCancelConversion)),
            Box::new(StartOrCancelConversion),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::ToggleInspector)),
            Box::new(ToggleInspector),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::NewEncodingGroup)),
            Box::new(NewEncodingGroup),
        ),
        (
            menu_keystroke(&shortcuts.binding_for(C::OpenMetadata)),
            Box::new(ShowMetadata),
        ),
    ];
    // Fixed queue shortcuts (not rebindable).
    labels.push(("cmd-z".to_string(), Box::new(UndoQueue)));
    labels.push(("cmd-shift-z".to_string(), Box::new(RedoQueue)));
    labels.push(("cmd-a".to_string(), Box::new(SelectAllQueue)));

    let mut bindings = Vec::new();
    // Hide the previous labels: a later `NoAction` binding with the same
    // keystroke and context disables earlier ones for menu display.
    let previous = MENU_LABEL_KEYSTROKES.with(|k| std::mem::take(&mut *k.borrow_mut()));
    for keystroke in &previous {
        if let Ok(binding) =
            KeyBinding::load(keystroke, Box::new(NoAction), Some(predicate.clone()), false, None, cx)
        {
            bindings.push(binding);
        }
    }
    let mut installed = Vec::new();
    for (keystroke, action) in labels {
        // Only ⌘ shortcuts become menu key equivalents, so AppKit never
        // fires a menu item for a plain key typed into a field.
        if !keystroke.contains("cmd-") {
            continue;
        }
        if let Ok(binding) =
            KeyBinding::load(&keystroke, action, Some(predicate.clone()), false, None, cx)
        {
            bindings.push(binding);
            installed.push(keystroke);
        }
    }
    MENU_LABEL_KEYSTROKES.with(|k| *k.borrow_mut() = installed);
    cx.bind_keys(bindings);
}

fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Aagedal Media Converter".into(),
            items: vec![
                MenuItem::action("About Aagedal Media Converter", ShowAbout),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit Aagedal Media Converter", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Encoding Group", NewEncodingGroup),
                MenuItem::separator(),
                MenuItem::action("Add Files…", OpenFiles),
                MenuItem::action("Import Memory Card…", ImportCameraCard),
                MenuItem::action("Download from URL…", OpenDownloadOverlay),
                MenuItem::separator(),
                MenuItem::action("Validate DCP…", ValidateDcp),
                MenuItem::separator(),
                MenuItem::action("Export Settings…", ExportSettings),
                MenuItem::action("Import Settings…", ImportSettings),
                MenuItem::separator(),
                MenuItem::action("Start / Stop Conversion", StartOrCancelConversion),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::action("Undo Queue Change", UndoQueue),
                MenuItem::action("Redo Queue Change", RedoQueue),
                MenuItem::separator(),
                MenuItem::action("Select All Queue Items", SelectAllQueue),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Toggle Clip Inspector", ToggleInspector),
                MenuItem::action("Merge & Stitching Timeline", ToggleMerge),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![MenuItem::action("Show Metadata", ShowMetadata)],
            disabled: false,
        },
    ]
}

/// Reveals a file or directory in the native OS file manager (Finder / Explorer / xdg-open).
pub(crate) fn reveal_path_on_disk(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        if path.is_dir() {
            let _ = std::process::Command::new("open").arg(path).spawn();
        } else {
            let _ = std::process::Command::new("open")
                .args(["-R", &path.to_string_lossy()])
                .spawn();
        }
    }
    #[cfg(target_os = "windows")]
    {
        if path.is_dir() {
            let _ = std::process::Command::new("explorer").arg(path).spawn();
        } else {
            let _ = std::process::Command::new("explorer")
                .args(["/select,", &path.to_string_lossy()])
                .spawn();
        }
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

/// Command-line launch options forwarded from `amc-app` into the GPUI desktop shell.
#[derive(Debug, Clone, Default)]
pub struct CliLaunchOptions {
    pub initial_files: Vec<PathBuf>,
    pub preset_override: Option<ExportPreset>,
    pub output_dir_override: Option<PathBuf>,
    pub auto_start: bool,
    pub quit_on_complete: bool,
    pub overwrite: bool,
}

pub fn launch_app(initial_files: Vec<PathBuf>) {
    launch_app_with_options(CliLaunchOptions {
        initial_files,
        ..Default::default()
    });
}

pub fn launch_app_with_options(launch_opts: CliLaunchOptions) {
    if !acquire_or_forward_single_instance(&launch_opts) {
        return;
    }
    let app_entity: std::rc::Rc<std::cell::RefCell<Option<Entity<ConverterAppView>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let app_entity_open = app_entity.clone();
    let app_entity_quit = app_entity.clone();
    let app = gpui_kit::application().with_assets(icons::AmcAssets);
    app.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls.iter().filter_map(|u| decode_file_url(u)).collect();
        if paths.is_empty() {
            return;
        }
        // Stored for immediate enqueue if the window is already running (macOS Finder Open With / Dock drop).
        if let Ok(mut pending) = PENDING_OPEN_URLS.lock() {
            pending.extend(paths);
        }
    });
    app.on_reopen(|cx| {
        PENDING_REOPEN.store(true, std::sync::atomic::Ordering::Release);
        cx.activate(true);
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        #[cfg(target_os = "macos")]
        macos_metal::set_macos_application_icon(APP_ICON_PNG);
        Theme::change(ThemeMode::Dark, None, cx);
        design::apply_quiet_theme(cx);

        cx.on_action(move |_: &Quit, cx| {
            if let Some(view) = app_entity_quit.borrow().clone() {
                view.update(cx, |v, cx| v.request_quit(cx));
            } else {
                cx.quit();
            }
        });
        #[cfg(target_os = "macos")]
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None)]);
        install_app_menus(&amc_core::AppSettings::load().shortcuts, cx);

        let make_window_options = |cx: &App| {
            let saved_settings = amc_core::AppSettings::load();
            let bounds = match (saved_settings.window_width, saved_settings.window_height) {
                (Some(w), Some(h)) if w.is_finite() && h.is_finite() && w >= 820.0 && h >= 540.0 => {
                    let sz = size(px(w.min(4096.0)), px(h.min(2560.0)));
                    if let (Some(x), Some(y)) = (saved_settings.window_x, saved_settings.window_y)
                        && x.is_finite()
                        && y.is_finite()
                        && x >= -2000.0
                        && y >= -1000.0
                        && x <= 6000.0
                        && y <= 4000.0
                    {
                        Bounds::new(point(px(x), px(y)), sz)
                    } else {
                        Bounds::centered(None, sz, cx)
                    }
                }
                _ => Bounds::centered(None, size(px(1080.0), px(740.0)), cx),
            };
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Aagedal Media Converter".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.0), px(18.0))),
                }),
                window_min_size: Some(size(px(820.0), px(540.0))),
                ..Default::default()
            }
        };

        let mut cli_opts = launch_opts.clone();
        if let Ok(mut pending) = PENDING_OPEN_URLS.lock() {
            cli_opts.initial_files.extend(pending.drain(..));
        }

        let open_main_window = std::rc::Rc::new({
            let app_entity_win = app_entity_open.clone();
            move |cx: &mut App, initial_opts: CliLaunchOptions| {
                let app_entity_slot = app_entity_win.clone();
                let opts = make_window_options(cx);
                gpui_kit::open_window(opts, cx, move |window, cx| {
                    design::apply_quiet_theme(cx);
                    let view =
                        cx.new(|cx| ConverterAppView::new_with_options(initial_opts, window, cx));
                    *app_entity_slot.borrow_mut() = Some(view.clone());
                    // Honor `confirm_quit_while_encoding` and persist window bounds on close.
                    let weak_close = view.downgrade();
                    let slot_close = app_entity_slot.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        let Some(v) = weak_close.upgrade() else {
                            return true;
                        };
                        let bounds = window.bounds();
                        // Swift `MainWindowCoordinator`: on macOS the close button hides
                        // the window instead, so the queue, groups and running
                        // conversions survive. The Dock icon (or ⌘Tab) brings it back;
                        // quitting still closes it normally.
                        #[cfg(target_os = "macos")]
                        {
                            let _ = &slot_close;
                            v.update(cx, |app, _| app.save_window_bounds(bounds));
                            cx.hide();
                            false
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            let should_block = v.update(cx, |app, cx| {
                                app.save_window_bounds(bounds);
                                app.should_block_window_close(cx)
                            });
                            if !should_block {
                                *slot_close.borrow_mut() = None;
                            }
                            !should_block
                        }
                    });
                    view
                })
                .expect("Failed to open Aagedal Media Converter window");
            }
        });

        open_main_window(cx, cli_opts);

        // On non-macOS platforms, exit cleanly once all windows are closed so the
        // single-instance IPC socket is cleaned up instead of leaving a headless daemon.
        #[cfg(not(target_os = "macos"))]
        cx.on_window_closed(move |cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        // App-scoped IPC & Open-URL poller: keeps working even after closing and reopening windows.
        let ipc_slot = app_entity_open.clone();
        let ipc_open_win = open_main_window.clone();
        cx.spawn(async move |cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(350))
                .await;
            let reopen_requested = PENDING_REOPEN.swap(false, std::sync::atomic::Ordering::AcqRel);
            let incoming_paths: Vec<PathBuf> = PENDING_OPEN_URLS
                .lock()
                .map(|mut g| g.drain(..).collect())
                .unwrap_or_default();
            let incoming_ipc: Vec<CliLaunchOptions> = PENDING_IPC_LAUNCHES
                .lock()
                .map(|mut g| g.drain(..).collect())
                .unwrap_or_default();
            if !reopen_requested && incoming_paths.is_empty() && incoming_ipc.is_empty() {
                continue;
            }
            cx.update(|cx| {
                let current_view = ipc_slot.borrow().clone();
                if let Some(view) = current_view {
                    if !incoming_paths.is_empty() {
                        view.update(cx, |v, cx| v.enqueue_external_paths(incoming_paths, cx));
                    }
                    for ipc_opts in incoming_ipc {
                        view.update(cx, |v, cx| v.apply_forwarded_cli_options(ipc_opts, cx));
                    }
                } else {
                    // Window was closed (macOS): reopen with the first incoming batch and apply the rest.
                    let mut initial = if let Some(first) = incoming_ipc.first() {
                        first.clone()
                    } else {
                        CliLaunchOptions::default()
                    };
                    initial.initial_files.extend(incoming_paths);
                    ipc_open_win(cx, initial);
                    if incoming_ipc.len() > 1
                        && let Some(view) = ipc_slot.borrow().clone()
                    {
                        for ipc_opts in incoming_ipc.into_iter().skip(1) {
                            view.update(cx, |v, cx| v.apply_forwarded_cli_options(ipc_opts, cx));
                        }
                    }
                }
                cx.activate(true);
            });
        })
        .detach();

        let quit_entity = app_entity_open.clone();
        cx.on_app_quit(move |cx| {
            let entity = quit_entity.borrow_mut().take();
            let mut wait_converting = false;
            if let Some(ref view) = entity {
                wait_converting = view.update(cx, |v, cx| {
                    if v.is_converting() {
                        v.cancel_conversion(cx);
                        true
                    } else {
                        false
                    }
                });
                view.update(cx, |v, _| v.clear_launcher_progress_before_quit());
            }
            cleanup_single_instance_socket();
            let exec = cx.background_executor().clone();
            async move {
                if wait_converting {
                    // Brief bounded grace wait so worker watchdogs can SIGTERM/SIGKILL
                    // active child encoders and remove partial outputs before exit.
                    exec.timer(std::time::Duration::from_millis(250)).await;
                }
            }
        })
        .detach();

        cx.activate(true);
    });
}

static PENDING_REOPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PENDING_OPEN_URLS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static PENDING_IPC_LAUNCHES: std::sync::Mutex<Vec<CliLaunchOptions>> =
    std::sync::Mutex::new(Vec::new());

#[derive(Clone, Copy)]
struct CachedStat {
    checked_at: std::time::Instant,
    exists: bool,
    is_file: bool,
    size_bytes: u64,
}

fn stat_cached(path: &Path) -> CachedStat {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    const TTL: std::time::Duration = std::time::Duration::from_secs(3);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedStat>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = std::time::Instant::now();
    if let Ok(map) = cache.lock()
        && let Some(&entry) = map.get(path)
        && now.saturating_duration_since(entry.checked_at) < TTL
    {
        return entry;
    }
    let entry = match std::fs::metadata(path) {
        Ok(m) => CachedStat {
            checked_at: now,
            exists: true,
            is_file: m.is_file(),
            size_bytes: m.len(),
        },
        Err(_) => CachedStat {
            checked_at: now,
            exists: false,
            is_file: false,
            size_bytes: 0,
        },
    };
    if let Ok(mut map) = cache.lock() {
        if map.len() > 512 {
            map.retain(|_, v| now.saturating_duration_since(v.checked_at) < TTL);
            if map.len() > 512 {
                map.clear();
            }
        }
        map.insert(path.to_path_buf(), entry);
    }
    entry
}

/// TTL-cached `path.exists()` for GPUI `render()` hot paths (avoids 60 FPS `stat()` syscalls on SMB/NAS mounts).
pub(crate) fn cached_path_exists(path: &Path) -> bool {
    stat_cached(path).exists
}

/// TTL-cached file size in bytes (only for regular files) for GPUI `render()` hot paths.
pub(crate) fn cached_file_size(path: &Path) -> Option<u64> {
    let st = stat_cached(path);
    (st.exists && st.is_file).then_some(st.size_bytes)
}

static OWNS_SINGLE_INSTANCE_SOCKET: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn cleanup_single_instance_socket() {
    #[cfg(unix)]
    if OWNS_SINGLE_INSTANCE_SOCKET.swap(false, std::sync::atomic::Ordering::AcqRel) {
        let sock = single_instance_socket_path();
        let _ = std::fs::remove_file(sock);
    }
}

/// Returns the path to the local Unix domain socket used for single-instance CLI forwarding.
/// Placed inside a user-private `0o700` directory so the socket is never created in world-writable `/tmp`.
pub fn single_instance_socket_path() -> PathBuf {
    #[cfg(unix)]
    let uid_suffix = {
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        format!("-{}", unsafe { geteuid() })
    };
    #[cfg(not(unix))]
    let uid_suffix = String::new();
    amc_core::AppSettings::config_path()
        .and_then(|p| p.parent().map(|d| d.join("amc-single-instance.sock")))
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join(format!("amc-ipc{uid_suffix}"))
                .join("amc-single-instance.sock")
        })
}

#[cfg(unix)]
fn ensure_private_ipc_dir(sock: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    let Some(parent) = sock.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(parent) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    if meta.uid() != unsafe { geteuid() } {
        return false;
    }
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).is_ok()
}

#[cfg(unix)]
fn acquire_single_instance_lock(sock: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::PermissionsExt as _;
    if !ensure_private_ipc_dir(sock) {
        return None;
    }
    let lock_path = sock.with_extension("lock");
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()
        .and_then(|f| {
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
            f.lock().ok().map(|()| f)
        })
}

/// Verifies that the peer on a Unix domain socket runs under the same effective UID as us.
#[cfg(target_os = "linux")]
fn peer_matches_current_uid(stream: &std::os::unix::net::UnixStream) -> bool {
    use std::os::fd::AsRawFd as _;
    #[repr(C)]
    struct Ucred {
        pid: i32,
        uid: u32,
        gid: u32,
    }
    const SOL_SOCKET: i32 = 1;
    const SO_PEERCRED: i32 = 17;
    unsafe extern "C" {
        fn geteuid() -> u32;
        fn getsockopt(
            sockfd: i32,
            level: i32,
            optname: i32,
            optval: *mut std::ffi::c_void,
            optlen: *mut u32,
        ) -> i32;
    }
    let mut cred = Ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<Ucred>() as u32;
    let rc = unsafe {
        getsockopt(
            stream.as_raw_fd(),
            SOL_SOCKET,
            SO_PEERCRED,
            (&mut cred as *mut Ucred).cast(),
            &mut len,
        )
    };
    rc == 0 && cred.uid == unsafe { geteuid() }
}

#[cfg(target_os = "macos")]
fn peer_matches_current_uid(stream: &std::os::unix::net::UnixStream) -> bool {
    use std::os::fd::AsRawFd as _;
    unsafe extern "C" {
        fn geteuid() -> u32;
        fn getpeereid(sockfd: i32, euid: *mut u32, egid: *mut u32) -> i32;
    }
    let mut euid = u32::MAX;
    let mut egid = u32::MAX;
    let rc = unsafe { getpeereid(stream.as_raw_fd(), &mut euid, &mut egid) };
    rc == 0 && euid == unsafe { geteuid() }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn peer_matches_current_uid(_stream: &std::os::unix::net::UnixStream) -> bool {
    true
}

fn absolutize_cli_path(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(unix)]
fn forward_over_socket(sock: &Path, opts: &CliLaunchOptions) -> bool {
    use std::io::{BufRead as _, Write as _};
    use std::os::unix::net::UnixStream;
    let Ok(mut stream) = UnixStream::connect(sock) else {
        return false;
    };
    if !peer_matches_current_uid(&stream) {
        return false;
    }
    let timeout = Some(std::time::Duration::from_millis(1200));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    let paths: Vec<String> = opts
        .initial_files
        .iter()
        .map(|p| absolutize_cli_path(p).to_string_lossy().into_owned())
        .collect();
    let preset_json = opts
        .preset_override
        .and_then(|p| serde_json::to_value(p).ok());
    let out_dir_str = opts
        .output_dir_override
        .as_ref()
        .map(|p| absolutize_cli_path(p).to_string_lossy().into_owned());
    let payload = serde_json::json!({
        "files": paths,
        "preset_override": preset_json,
        "output_dir_override": out_dir_str,
        "auto_start": opts.auto_start,
        "quit_on_complete": opts.quit_on_complete,
        "overwrite": opts.overwrite,
    });
    if writeln!(stream, "{payload}").is_ok() && stream.flush().is_ok() {
        let mut reader = std::io::BufReader::new(stream);
        let mut ack = String::new();
        if reader.read_line(&mut ack).is_ok() && ack.trim() == "ok" {
            return true;
        }
    }
    false
}

/// Attempts to forward CLI launch options (files + preset/output/auto-start/quit flags) to an
/// already running GUI instance over Unix IPC. Returns `true` if accepted.
pub fn try_forward_to_running_instance(opts: &CliLaunchOptions) -> bool {
    #[cfg(unix)]
    {
        let sock = single_instance_socket_path();
        let Some(_lock) = acquire_single_instance_lock(&sock) else {
            return false;
        };
        forward_over_socket(&sock, opts)
    }
    #[cfg(not(unix))]
    {
        let _ = opts;
        false
    }
}

/// Atomically coordinates single-instance startup under the shared lockfile:
/// - If an existing same-UID instance is listening, forwards `opts` and returns `false` (caller should exit).
/// - Otherwise binds the listener socket, spawns the accept thread, and returns `true` (caller owns the GUI).
fn acquire_or_forward_single_instance(opts: &CliLaunchOptions) -> bool {
    #[cfg(unix)]
    {
        use std::io::{BufRead as _, Read as _, Write as _};
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::net::UnixListener;
        const MAX_IPC_LINE_BYTES: u64 = 4 * 1024 * 1024;
        let sock = single_instance_socket_path();
        let Some(_lock_file) = acquire_single_instance_lock(&sock) else {
            // Refused to use an untrusted IPC directory (e.g. symlink or foreign owner);
            // still launch the app without binding a shared socket.
            return true;
        };

        if forward_over_socket(&sock, opts) {
            return false;
        }

        let listener = match UnixListener::bind(&sock) {
            Ok(l) => Some(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                if forward_over_socket(&sock, opts) {
                    return false;
                }
                let _ = std::fs::remove_file(&sock);
                UnixListener::bind(&sock).ok()
            }
            Err(_) => None,
        };
        if let Some(listener) = listener {
            let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
            OWNS_SINGLE_INSTANCE_SOCKET.store(true, std::sync::atomic::Ordering::Release);
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    if !peer_matches_current_uid(&stream) {
                        continue;
                    }
                    // Handle each peer on a short-lived worker thread so a stalled or probing
                    // client can never block the listener accept loop.
                    std::thread::spawn(move || {
                        let timeout = Some(std::time::Duration::from_millis(800));
                        let _ = stream.set_read_timeout(timeout);
                        let _ = stream.set_write_timeout(timeout);
                        let mut reply_stream = stream.try_clone().ok();
                        let mut line = String::new();
                        let mut limited =
                            std::io::BufReader::new(stream.take(MAX_IPC_LINE_BYTES + 1));
                        let read_ok = limited.read_line(&mut line).is_ok()
                            && (line.len() as u64) <= MAX_IPC_LINE_BYTES;
                        if read_ok
                            && let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim())
                        {
                            let initial_files: Vec<PathBuf> = val
                                .get("files")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|v| v.as_str())
                                        .filter(|s| !s.trim().is_empty())
                                        .map(PathBuf::from)
                                        .collect()
                                })
                                .unwrap_or_default();
                            let preset_override: Option<ExportPreset> = val
                                .get("preset_override")
                                .and_then(|v| serde_json::from_value(v.clone()).ok());
                            let output_dir_override: Option<PathBuf> = val
                                .get("output_dir_override")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .map(PathBuf::from);
                            let auto_start = val
                                .get("auto_start")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let quit_on_complete = val
                                .get("quit_on_complete")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let overwrite = val
                                .get("overwrite")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let opts = CliLaunchOptions {
                                initial_files,
                                preset_override,
                                output_dir_override,
                                auto_start,
                                quit_on_complete,
                                overwrite,
                            };
                            if let Ok(mut pending) = PENDING_IPC_LAUNCHES.lock() {
                                pending.push(opts);
                            }
                            if let Some(ref mut rs) = reply_stream {
                                let _ = rs.write_all(b"ok\n");
                                let _ = rs.flush();
                            }
                        } else if let Some(ref mut rs) = reply_stream {
                            let _ = rs.write_all(b"err\n");
                            let _ = rs.flush();
                        }
                    });
                }
            });
        }
        true
    }
    #[cfg(not(unix))]
    {
        let _ = opts;
        true
    }
}

fn decode_file_url(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
        let mut bytes = Vec::with_capacity(path_part.len());
        let raw_bytes = path_part.as_bytes();
        let mut i = 0;
        while i < raw_bytes.len() {
            if raw_bytes[i] == b'%'
                && i + 2 < raw_bytes.len()
                && let Ok(hex) = std::str::from_utf8(&raw_bytes[i + 1..i + 3])
                && let Ok(val) = u8::from_str_radix(hex, 16)
            {
                bytes.push(val);
                i += 3;
                continue;
            }
            bytes.push(raw_bytes[i]);
            i += 1;
        }
        let decoded = String::from_utf8(bytes).ok()?;
        (!decoded.is_empty()).then(|| PathBuf::from(decoded))
    } else if !trimmed.is_empty() && !trimmed.contains("://") {
        Some(PathBuf::from(trimmed))
    } else {
        None
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    use amc_core::{KeyBinding as AmcKeyBinding, ShortcutCommand, ShortcutMap};

    #[::core::prelude::v1::test]
    fn menu_keystrokes_parse_for_every_default_shortcut() {
        assert_eq!(menu_keystroke(&AmcKeyBinding::primary("g")), "cmd-g");
        assert_eq!(
            menu_keystroke(&AmcKeyBinding::new("t", true, true, true)),
            "alt-shift-cmd-t"
        );
        let map = ShortcutMap::default();
        for cmd in ShortcutCommand::ALL {
            let keystroke = menu_keystroke(&map.binding_for(*cmd));
            assert!(
                Keystroke::parse_with_os(&keystroke, OperatingSystem::Mac).is_ok(),
                "{cmd:?}: {keystroke}"
            );
        }
        assert!(KeyBindingContextPredicate::parse(MENU_LABEL_CONTEXT).is_ok());
    }
}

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
#[cfg(target_os = "macos")]
pub(crate) mod macos_metal;
pub mod merge_view;
pub mod metadata_view;
pub mod mpv_preview;
pub mod queue_card;
pub mod settings_view;
pub mod transcription_view;
pub mod upload_view;

pub use app_view::ConverterAppView;

use amc_core::ExportPreset;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;
use std::path::{Path, PathBuf};

gpui_kit::actions!(amc, [Quit]);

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
}

pub fn launch_app(initial_files: Vec<PathBuf>) {
    launch_app_with_options(CliLaunchOptions {
        initial_files,
        ..Default::default()
    });
}

pub fn launch_app_with_options(launch_opts: CliLaunchOptions) {
    start_single_instance_listener();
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
    app.run(move |cx| {
        gpui_kit::init(cx);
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
        cx.set_menus(vec![Menu {
            name: "Aagedal Media Converter".into(),
            items: vec![MenuItem::action("Quit Aagedal Media Converter", Quit)],
            disabled: false,
        }]);

        let bounds = Bounds::centered(None, size(px(1080.0), px(740.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Aagedal Media Converter".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(18.0))),
            }),
            window_min_size: Some(size(px(820.0), px(540.0))),
            ..Default::default()
        };

        let mut cli_opts = launch_opts.clone();
        if let Ok(mut pending) = PENDING_OPEN_URLS.lock() {
            cli_opts.initial_files.extend(pending.drain(..));
        }

        let app_entity_win = app_entity_open.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            design::apply_quiet_theme(cx);
            let view = cx.new(|cx| ConverterAppView::new_with_options(cli_opts, window, cx));
            *app_entity_win.borrow_mut() = Some(view.clone());
            // Poll for macOS Finder "Open With" / Dock drops arriving while the window is open.
            let weak_view = view.downgrade();
            cx.spawn(async move |cx| loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(350))
                    .await;
                let incoming: Vec<PathBuf> = PENDING_OPEN_URLS
                    .lock()
                    .map(|mut g| g.drain(..).collect())
                    .unwrap_or_default();
                if !incoming.is_empty()
                    && weak_view
                        .update(cx, |v, cx| v.enqueue_external_paths(incoming, cx))
                        .is_err()
                {
                    break;
                }
            })
            .detach();
            view
        })
        .expect("Failed to open Aagedal Media Converter window");

        cx.activate(true);
    });
}

static PENDING_OPEN_URLS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Returns the path to the local Unix domain socket used for single-instance CLI forwarding.
pub fn single_instance_socket_path() -> PathBuf {
    amc_core::AppSettings::config_path()
        .and_then(|p| p.parent().map(|d| d.join("amc-single-instance.sock")))
        .unwrap_or_else(|| std::env::temp_dir().join("amc-single-instance.sock"))
}

/// Attempts to forward CLI-opened file paths to an already running GUI instance over Unix IPC.
/// Returns `true` if the running instance accepted the paths.
pub fn try_forward_to_running_instance(opts: &CliLaunchOptions) -> bool {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::net::UnixStream;
        let sock = single_instance_socket_path();
        if let Ok(mut stream) = UnixStream::connect(&sock) {
            let paths: Vec<String> = opts
                .initial_files
                .iter()
                .map(|p| {
                    std::fs::canonicalize(p)
                        .unwrap_or_else(|_| p.clone())
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            let payload = serde_json::json!({ "files": paths });
            if writeln!(stream, "{payload}").is_ok() && stream.flush().is_ok() {
                return true;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = opts;
    false
}

fn start_single_instance_listener() {
    #[cfg(unix)]
    {
        use std::io::BufRead as _;
        use std::os::unix::net::{UnixListener, UnixStream};
        let sock = single_instance_socket_path();
        if let Some(parent) = sock.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // If a stale socket file exists with no active listener, remove it before binding.
        if sock.exists() && UnixStream::connect(&sock).is_err() {
            let _ = std::fs::remove_file(&sock);
        }
        if let Ok(listener) = UnixListener::bind(&sock) {
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let reader = std::io::BufReader::new(stream);
                    for line in reader.lines().map_while(Result::ok) {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line)
                            && let Some(arr) = val.get("files").and_then(|v| v.as_array())
                        {
                            let paths: Vec<PathBuf> = arr
                                .iter()
                                .filter_map(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .map(PathBuf::from)
                                .collect();
                            if !paths.is_empty()
                                && let Ok(mut pending) = PENDING_OPEN_URLS.lock()
                            {
                                pending.extend(paths);
                            }
                        }
                    }
                }
            });
        }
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

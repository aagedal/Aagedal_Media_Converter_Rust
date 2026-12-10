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
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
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
    gpui_kit::application()
        .with_assets(icons::AmcAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            design::apply_quiet_theme(cx);

            cx.on_action(|_: &Quit, cx| {
                cx.quit();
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

            let cli_opts = launch_opts.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                design::apply_quiet_theme(cx);
                cx.new(|cx| ConverterAppView::new_with_options(cli_opts, window, cx))
            })
            .expect("Failed to open Aagedal Media Converter window");

            cx.activate(true);
        });
}

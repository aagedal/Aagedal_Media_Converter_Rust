pub mod analytics_view;
pub mod app_view;
pub mod camera_card_view;
pub mod capture_view;
pub mod download_view;
pub mod fullscreen_player;
pub mod group_card;
pub mod history_view;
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
use std::path::PathBuf;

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
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            let bounds = Bounds::centered(None, size(px(1240.0), px(780.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Aagedal Media Converter 5.0".into()),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(860.0), px(560.0))),
                ..Default::default()
            };

            let cli_opts = launch_opts.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ConverterAppView::new_with_options(cli_opts, window, cx))
            })
            .expect("Failed to open Aagedal Media Converter window");

            cx.activate(true);
        });
}

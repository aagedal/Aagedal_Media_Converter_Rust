use amc_core::{
    AppSettings, CommandExtras, ExportPreset, FfmpegCommandBuilder, PresetOptions, TrimPlan,
    resolve_output_path_with_processing,
};
use amc_media::{
    CancelFlag, MediaBinaries, apply_post_encode_mxf_processing_with_mca_defaults,
    is_supported_media_file, probe_with_native_fallback, run_conversion,
};
use amc_ui::CliLaunchOptions;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};
use tracing_subscriber::EnvFilter;

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    Version,
    Launch(LaunchArgs),
}

#[derive(Debug, Default, PartialEq, Eq)]
struct LaunchArgs {
    files: Vec<PathBuf>,
    preset: Option<ExportPreset>,
    output_dir: Option<PathBuf>,
    auto_start: bool,
    quit_on_complete: bool,
    headless: bool,
    overwrite: bool,
    log_level: Option<String>,
}

fn parse_preset_name(raw: &str, options: &PresetOptions) -> Option<ExportPreset> {
    amc_core::parse_preset_name(raw, options)
}

fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = OsString>,
{
    let loaded_options = AppSettings::load().preset_options;
    parse_cli_args_with_options(args, &loaded_options)
}

fn parse_cli_args_with_options<I>(args: I, options: &PresetOptions) -> Result<CliAction, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut iter = args.into_iter().peekable();
    let mut out = LaunchArgs::default();
    let mut positional_only = false;

    while let Some(arg) = iter.next() {
        if positional_only {
            out.files.push(PathBuf::from(arg));
            continue;
        }
        let Some(s) = arg.to_str() else {
            out.files.push(PathBuf::from(arg));
            continue;
        };
        match s {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--auto-start" => out.auto_start = true,
            "--quit-on-complete" => out.quit_on_complete = true,
            "--headless" => out.headless = true,
            "--overwrite" => out.overwrite = true,
            "--" => positional_only = true,
            // Ignore macOS LaunchServices process serial number (`-psn_0_*`) and Cocoa defaults
            // flags (`-NS*`, `-Apple*`) passed automatically when launched as a `.app` bundle.
            other if other.starts_with("-psn_") => {}
            other if other.starts_with("-NS") || other.starts_with("-Apple") => {
                if let Some(next) = iter.peek()
                    && next.to_str().is_some_and(|v| !v.starts_with('-'))
                {
                    let _ = iter.next();
                }
            }
            "-p" | "--preset" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --preset".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --preset".to_string())?;
                let preset = parse_preset_name(&val, options)
                    .ok_or_else(|| format!("Unknown preset '{val}'. Run --help to list presets."))?;
                out.preset = Some(preset);
            }
            "-o" | "--output-dir" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --output-dir".to_string())?;
                if val.is_empty()
                    || val
                        .to_str()
                        .is_some_and(|s| s.trim().is_empty() || s.starts_with('-'))
                {
                    return Err(format!(
                        "Invalid value '{}' for --output-dir (use --output-dir=<DIR> for paths starting with '-')",
                        val.to_string_lossy()
                    ));
                }
                out.output_dir = Some(PathBuf::from(val));
            }
            "--log-level" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --log-level".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --log-level".to_string())?;
                out.log_level = Some(validate_log_level(&val)?);
            }
            other if other.starts_with("--preset=") || other.starts_with("-p=") => {
                let val = other.split_once('=').map(|(_, v)| v).unwrap_or("");
                let preset = parse_preset_name(val, options)
                    .ok_or_else(|| format!("Unknown preset '{val}'. Run --help to list presets."))?;
                out.preset = Some(preset);
            }
            other if other.starts_with("--output-dir=") || other.starts_with("-o=") => {
                let val = other.split_once('=').map(|(_, v)| v).unwrap_or("");
                if val.trim().is_empty() {
                    return Err("Empty path for --output-dir".to_string());
                }
                out.output_dir = Some(PathBuf::from(val));
            }
            other if other.starts_with("--log-level=") => {
                let val = &other["--log-level=".len()..];
                out.log_level = Some(validate_log_level(val)?);
            }
            other if other.starts_with('-') => {
                return Err(format!(
                    "Unknown option '{other}'. Use --help for usage or -- before filenames starting with '-'."
                ));
            }
            _ => out.files.push(PathBuf::from(arg)),
        }
    }

    if out.quit_on_complete && !out.auto_start {
        return Err("--quit-on-complete requires --auto-start".to_string());
    }

    Ok(CliAction::Launch(out))
}

fn validate_log_level(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "Invalid --log-level ''. Expected error, warn, info, debug, trace, or a tracing filter directive."
                .to_string(),
        );
    }
    let is_compound = trimmed.contains('=') || trimmed.contains(',') || trimmed.contains('[');
    if !is_compound {
        let lower = trimmed.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "off" | "error" | "warn" | "info" | "debug" | "trace"
        ) {
            return Ok(lower);
        }
        return Err(format!(
            "Invalid --log-level '{raw}'. Expected error, warn, info, debug, trace, or a tracing filter directive (e.g. amc_media=debug,info)."
        ));
    }
    if EnvFilter::try_new(trimmed).is_err() {
        return Err(format!(
            "Invalid --log-level '{raw}'. Expected error, warn, info, debug, trace, or a valid tracing filter directive."
        ));
    }
    Ok(trimmed.to_string())
}

fn print_help() {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "Aagedal Media Converter {} (Rust + GPUI)\n\n\
         USAGE:\n\
         \taagedal-media-converter [OPTIONS] [--] [FILES_OR_FOLDERS...]\n\n\
         OPTIONS:\n\
         \t-p, --preset <NAME>      Select initial export preset (e.g. h264, h265, av1, prores, streamcopy)\n\
         \t-o, --output-dir <DIR>   Override output directory for this session\n\
         \t    --auto-start         Immediately start converting queued CLI files on launch\n\
         \t    --quit-on-complete   Exit automatically after an --auto-start batch finishes\n\
         \t    --headless           Convert input files directly without opening a GUI window\n\
         \t    --overwrite          Overwrite existing outputs in --headless mode\n\
         \t    --log-level <LEVEL>  Set tracing filter level (error, warn, info, debug, trace)\n\
         \t-V, --version            Print version and exit\n\
         \t-h, --help               Print this help text and exit\n\n\
         PRESETS:",
        env!("CARGO_PKG_VERSION")
    );
    let loaded = AppSettings::load().preset_options;
    for &p in ExportPreset::ALL {
        if writeln!(
            out,
            "\t{:<20} {}",
            format!("{p:?}").to_ascii_lowercase(),
            p.resolved_display_name(&loaded)
        )
        .is_err()
        {
            break;
        }
    }
}

fn collect_headless_inputs(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for p in paths {
        if p.is_file() {
            files.push(p.clone());
        } else if p.is_dir()
            && let Ok(entries) = std::fs::read_dir(p)
        {
            let mut sub: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|c| c.is_file() && is_supported_media_file(c))
                .collect();
            sub.sort();
            files.extend(sub);
        }
    }
    files
}

fn run_headless_batch(launch: LaunchArgs) -> i32 {
    let settings = AppSettings::load();
    let binaries = MediaBinaries::discover_from_settings(&settings);
    let Some(ffmpeg) = binaries.ffmpeg.as_deref() else {
        eprintln!("Error: ffmpeg binary not found. Install FFmpeg or configure its path in Settings.");
        return 1;
    };
    let inputs = collect_headless_inputs(&launch.files);
    if inputs.is_empty() {
        eprintln!("Error: --headless requires at least one supported input file or folder.");
        return 2;
    }
    let preset = launch.preset.unwrap_or(settings.default_preset);
    let options = settings.preset_options.clone();
    let out_dir = launch.output_dir.unwrap_or_else(|| settings.output_dir.clone());
    if let Err(err) = std::fs::create_dir_all(&out_dir) {
        eprintln!("Error: failed to create output directory '{}': {err}", out_dir.display());
        return 1;
    }
    let overwrite = launch.overwrite || settings.overwrite_existing;
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    let mut failed = 0usize;

    for (idx, input) in inputs.iter().enumerate() {
        let meta = probe_with_native_fallback(binaries.ffprobe.as_deref(), input);
        let dims = meta
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.oriented_dimensions());
        let dur = meta.as_ref().and_then(|m| m.duration);
        let output = resolve_output_path_with_processing(
            input,
            &out_dir,
            preset,
            &options,
            &settings.filename_template,
            None,
            None,
            None,
            None,
            &settings.filename_processing,
            overwrite,
        );
        let cmd = match FfmpegCommandBuilder::build_with_extras(
            input,
            &output,
            preset,
            &options,
            &TrimPlan::default(),
            &CommandExtras {
                keep_subtitles: settings.keep_subtitles,
                source_metadata: meta.as_ref(),
                source_subtitle_codecs: meta
                    .as_ref()
                    .map(|m| {
                        m.subtitle_streams
                            .iter()
                            .filter_map(|s| s.codec.clone())
                            .collect()
                    })
                    .unwrap_or_default(),
                source_fps: meta
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|f| f.as_f64()),
                ..Default::default()
            },
            dims,
            dur,
        ) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("[{}/{}] FAILED {}: {err}", idx + 1, inputs.len(), input.display());
                failed += 1;
                continue;
            }
        };
        eprintln!(
            "[{}/{}] Converting {} -> {}",
            idx + 1,
            inputs.len(),
            input.display(),
            output.display()
        );
        match run_conversion(ffmpeg, &cmd, cancel.clone(), |_| {}) {
            Ok(()) => {
                let mut final_out = output;
                if let Ok(mxf_res) = apply_post_encode_mxf_processing_with_mca_defaults(
                    Some(ffmpeg),
                    binaries.bmxtranswrap.as_deref(),
                    preset,
                    &options,
                    &final_out,
                    meta.as_ref(),
                    None,
                    Some(&settings.avc_intra_mca_defaults),
                    None,
                    None,
                    cancel.clone(),
                    |_| {},
                ) {
                    final_out = mxf_res.output_path;
                }
                println!("{}", final_out.display());
            }
            Err(err) => {
                eprintln!("[{}/{}] FAILED {}: {err}", idx + 1, inputs.len(), input.display());
                failed += 1;
            }
        }
    }
    if failed > 0 { 1 } else { 0 }
}

fn main() {
    let action = match parse_cli_args(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("Error: {err}");
            std::process::exit(2);
        }
    };

    match action {
        CliAction::Help => print_help(),
        CliAction::Version => println!("aagedal-media-converter {}", env!("CARGO_PKG_VERSION")),
        CliAction::Launch(launch) => {
            let filter = match launch.log_level.as_deref() {
                Some(lvl) => EnvFilter::new(lvl),
                None => EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
            };
            tracing_subscriber::fmt().with_env_filter(filter).init();

            if launch.headless {
                let code = run_headless_batch(launch);
                std::process::exit(code);
            }

            amc_ui::launch_app_with_options(CliLaunchOptions {
                initial_files: launch.files,
                preset_override: launch.preset,
                output_dir_override: launch.output_dir,
                auto_start: launch.auto_start,
                quit_on_complete: launch.quit_on_complete,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_help_version_and_launch_flags() {
        assert_eq!(parse_cli_args(os(&["--help"])).unwrap(), CliAction::Help);
        assert_eq!(parse_cli_args(os(&["-V"])).unwrap(), CliAction::Version);

        let parsed = parse_cli_args(os(&[
            "--preset",
            "hevc",
            "-o",
            "/tmp/out",
            "--auto-start",
            "--quit-on-complete",
            "--log-level=debug",
            "--",
            "-weird.mp4",
            "clip.mov",
        ]))
        .unwrap();
        assert_eq!(
            parsed,
            CliAction::Launch(LaunchArgs {
                files: vec![PathBuf::from("-weird.mp4"), PathBuf::from("clip.mov")],
                preset: Some(ExportPreset::H265),
                output_dir: Some(PathBuf::from("/tmp/out")),
                auto_start: true,
                quit_on_complete: true,
                headless: false,
                overwrite: false,
                log_level: Some("debug".into()),
            })
        );

        // macOS LaunchServices `-psn_*` and `-NS*` flags must be accepted silently,
        // alongside `--headless` and `--overwrite`.
        let mac_parsed = parse_cli_args(os(&[
            "-psn_0_123456",
            "-NSDocumentRevisionsDebugMode",
            "YES",
            "--headless",
            "--overwrite",
            "input.mov",
        ]))
        .unwrap();
        assert_eq!(
            mac_parsed,
            CliAction::Launch(LaunchArgs {
                files: vec![PathBuf::from("input.mov")],
                preset: None,
                output_dir: None,
                auto_start: false,
                quit_on_complete: false,
                headless: true,
                overwrite: true,
                log_level: None,
            })
        );
    }

    #[test]
    fn rejects_unknown_flag_and_unknown_preset() {
        assert!(parse_cli_args(os(&["--unknown-flag"])).is_err());
        assert!(parse_cli_args(os(&["--preset=not-a-preset"])).is_err());
        assert!(parse_cli_args(os(&["-o", "--auto-start"])).is_err());
        assert!(parse_cli_args(os(&["-o", ""])).is_err());
        assert!(parse_cli_args(os(&["--log-level", "verbose"])).is_err());
        assert!(parse_cli_args(os(&["--quit-on-complete"])).is_err());
        assert!(parse_cli_args(os(&["--log-level=amc_media=debug,info"])).is_ok());
    }
}

use amc_core::{AppSettings, ExportPreset, PresetOptions};
use amc_ui::CliLaunchOptions;
use std::ffi::OsString;
use std::path::PathBuf;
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
            "--" => positional_only = true,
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
         \t    --log-level <LEVEL>  Set tracing filter level (error, warn, info, debug, trace)\n\
         \t-V, --version            Print version and exit\n\
         \t-h, --help               Print this help text and exit\n\n\
         PRESETS:",
        env!("CARGO_PKG_VERSION")
    );
    let defaults = PresetOptions::default();
    for &p in ExportPreset::ALL {
        if writeln!(
            out,
            "\t{:<20} {}",
            format!("{p:?}").to_ascii_lowercase(),
            p.resolved_display_name(&defaults)
        )
        .is_err()
        {
            break;
        }
    }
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
                log_level: Some("debug".into()),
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

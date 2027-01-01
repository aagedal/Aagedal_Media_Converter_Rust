use amc_core::{
    AppSettings, EncodeOutcome, ExportPreset, ImageSequenceImport, PresetOptions,
    QualityMetricTarget, SceneCodec, SceneEncodeConfig, SceneEncodePreset, TrimPlan,
    detect_image_sequence, format_bytes, resolve_output_path_with_processing,
};
use amc_media::{
    CancelFlag, CompletedOutputLedger, ConversionExecTools, ConversionJob, ConversionJobError,
    MediaBinaries, PowerAssertionGuard, SceneEncodeEvent, StandaloneHistoryRecord,
    build_dcp_config, build_imf_config, check_conversion_preflight, execute_conversion_job,
    is_supported_media_file, probe_with_native_fallback, record_standalone_encode_outcome,
    run_rclone_upload_with_sidecars, run_scene_encode, write_metadata_sidecar_if_enabled,
};
use amc_ui::CliLaunchOptions;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Default, PartialEq)]
struct LaunchArgs {
    files: Vec<PathBuf>,
    preset: Option<ExportPreset>,
    output_dir: Option<PathBuf>,
    auto_start: bool,
    quit_on_complete: bool,
    headless: bool,
    overwrite: bool,
    log_level: Option<String>,
    scene_optimize: bool,
    scene_preset: Option<SceneEncodePreset>,
    scene_codec: Option<SceneCodec>,
    vmaf_target: Option<f64>,
    ssim2_target: Option<f64>,
    film_grain: Option<u8>,
}

#[derive(Debug, PartialEq)]
enum CliAction {
    Help,
    Version,
    Launch(LaunchArgs),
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
        // On Unix, match `--output-dir=<DIR>` and `-o=<DIR>` on raw OsStr bytes before `.to_str()`
        // so non-UTF-8 output directories work identically to `--output-dir <DIR>`.
        #[cfg(unix)]
        if arg.to_str().is_none() {
            use std::os::unix::ffi::OsStrExt as _;
            let bytes = arg.as_bytes();
            if let Some(rest) = bytes
                .strip_prefix(b"--output-dir=")
                .or_else(|| bytes.strip_prefix(b"-o="))
            {
                if rest.is_empty() {
                    return Err("Empty path for --output-dir".to_string());
                }
                out.output_dir = Some(PathBuf::from(std::ffi::OsStr::from_bytes(rest)));
                continue;
            }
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
            "--scene-optimize" => out.scene_optimize = true,
            "--scene-preset" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --scene-preset".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --scene-preset".to_string())?;
                out.scene_preset = Some(parse_scene_preset(&val)?);
                out.scene_optimize = true;
            }
            "--scene-codec" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --scene-codec".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --scene-codec".to_string())?;
                out.scene_codec = Some(parse_scene_codec(&val)?);
                out.scene_optimize = true;
            }
            "--vmaf-target" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --vmaf-target".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --vmaf-target".to_string())?;
                let score = val
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && (50.0..=99.5).contains(v))
                    .ok_or_else(|| format!("Invalid --vmaf-target '{val}' (expected 50..99.5)"))?;
                out.vmaf_target = Some(score);
                out.scene_optimize = true;
            }
            "--ssim2-target" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --ssim2-target".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --ssim2-target".to_string())?;
                let score = val
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && (20.0..=95.0).contains(v))
                    .ok_or_else(|| format!("Invalid --ssim2-target '{val}' (expected 20..95)"))?;
                out.ssim2_target = Some(score);
                out.scene_optimize = true;
            }
            "--film-grain" => {
                let raw_val = iter
                    .next()
                    .ok_or_else(|| "Missing value for --film-grain".to_string())?;
                let val = raw_val
                    .into_string()
                    .map_err(|_| "Invalid non-UTF-8 value for --film-grain".to_string())?;
                let g = val
                    .parse::<u8>()
                    .ok()
                    .filter(|&v| v <= 50)
                    .ok_or_else(|| format!("Invalid --film-grain '{val}' (expected 0..50)"))?;
                out.film_grain = Some(g);
                out.scene_optimize = true;
            }
            "--" => positional_only = true,
            // Ignore macOS LaunchServices process serial number (`-psn_0_*`) and known Cocoa
            // defaults key-value flags (`-NSDocumentRevisionsDebugMode`, `-AppleLanguages`, etc.)
            // without blindly swallowing arbitrary next filename tokens on unknown `-NS*` flags.
            other if other.starts_with("-psn_") => {}
            other
                if matches!(
                    other,
                    "-NSDocumentRevisionsDebugMode"
                        | "-AppleLanguages"
                        | "-AppleLocale"
                        | "-AppleTextDirection"
                ) =>
            {
                if let Some(next) = iter.peek()
                    && next.to_str().is_some_and(|v| !v.starts_with('-'))
                {
                    let _ = iter.next();
                }
            }
            #[cfg(target_os = "macos")]
            other if other.starts_with("-NS") || other.starts_with("-Apple") => {}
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
            other if other.starts_with("--scene-preset=") => {
                let val = &other["--scene-preset=".len()..];
                out.scene_preset = Some(parse_scene_preset(val)?);
                out.scene_optimize = true;
            }
            other if other.starts_with("--scene-codec=") => {
                let val = &other["--scene-codec=".len()..];
                out.scene_codec = Some(parse_scene_codec(val)?);
                out.scene_optimize = true;
            }
            other if other.starts_with("--vmaf-target=") => {
                let val = &other["--vmaf-target=".len()..];
                let score = val
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && (50.0..=99.5).contains(v))
                    .ok_or_else(|| format!("Invalid --vmaf-target '{val}' (expected 50..99.5)"))?;
                out.vmaf_target = Some(score);
                out.scene_optimize = true;
            }
            other if other.starts_with("--ssim2-target=") => {
                let val = &other["--ssim2-target=".len()..];
                let score = val
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && (20.0..=95.0).contains(v))
                    .ok_or_else(|| format!("Invalid --ssim2-target '{val}' (expected 20..95)"))?;
                out.ssim2_target = Some(score);
                out.scene_optimize = true;
            }
            other if other.starts_with("--film-grain=") => {
                let val = &other["--film-grain=".len()..];
                let g = val
                    .parse::<u8>()
                    .ok()
                    .filter(|&v| v <= 50)
                    .ok_or_else(|| format!("Invalid --film-grain '{val}' (expected 0..50)"))?;
                out.film_grain = Some(g);
                out.scene_optimize = true;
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

fn parse_scene_preset(raw: &str) -> Result<SceneEncodePreset, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "archival" => Ok(SceneEncodePreset::Archival),
        "balanced" | "balanced_library" => Ok(SceneEncodePreset::BalancedLibrary),
        "compact" => Ok(SceneEncodePreset::Compact),
        "hevc" | "x265" => Ok(SceneEncodePreset::HevcBalanced),
        "h264" | "x264" => Ok(SceneEncodePreset::H264Compatible),
        other => Err(format!(
            "Unknown --scene-preset '{other}' (expected archival, balanced, compact, hevc, or h264)"
        )),
    }
}

fn parse_scene_codec(raw: &str) -> Result<SceneCodec, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "svtav1" | "av1" => Ok(SceneCodec::SvtAv1),
        "x265" | "hevc" | "h265" => Ok(SceneCodec::X265),
        "x264" | "h264" | "avc" => Ok(SceneCodec::X264),
        other => Err(format!(
            "Unknown --scene-codec '{other}' (expected svtav1, x265, or x264)"
        )),
    }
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
         \t    --scene-optimize     Use per-scene VMAF/SSIMULACRA2 quality-targeted encoding (with --headless)\n\
         \t    --scene-preset <P>   Scene Optimizer preset: archival, balanced, compact, hevc, h264\n\
         \t    --scene-codec <C>    Scene Optimizer codec override: svtav1, x265, x264\n\
         \t    --vmaf-target <N>    Per-scene VMAF quality floor (50..99.5)\n\
         \t    --ssim2-target <N>   Per-scene SSIMULACRA2 quality floor (20..95)\n\
         \t    --film-grain <N>     SVT-AV1 film-grain synthesis on final pass (0..50)\n\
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

fn is_image_sequence_ext(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "tif"
                    | "tiff"
                    | "webp"
                    | "exr"
                    | "dpx"
                    | "bmp"
                    | "tga"
                    | "sgi"
                    | "jxl"
                    | "jp2"
                    | "j2k"
                    | "j2c"
            )
        })
}

fn collect_headless_inputs(
    paths: &[PathBuf],
) -> (Vec<(PathBuf, Option<ImageSequenceImport>)>, Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut missing = Vec::new();
    let mut claimed_patterns: std::collections::HashSet<PathBuf> =
        std::collections::HashSet::new();
    for p in paths {
        if p.is_file() {
            if is_image_sequence_ext(p)
                && let Some(seq) = detect_image_sequence(p)
                && seq.frame_count >= 2
            {
                if claimed_patterns.insert(seq.pattern_path.clone()) {
                    files.push((p.clone(), Some(seq)));
                }
                continue;
            }
            files.push((p.clone(), None));
        } else if p.is_dir()
            && let Ok(entries) = std::fs::read_dir(p)
        {
            let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            sub.sort();
            for c in &sub {
                if !c.is_file() {
                    continue;
                }
                if is_image_sequence_ext(c)
                    && let Some(seq) = detect_image_sequence(c)
                    && seq.frame_count >= 2
                {
                    if claimed_patterns.insert(seq.pattern_path.clone()) {
                        files.push((c.clone(), Some(seq)));
                    }
                    continue;
                }
                if is_supported_media_file(c) {
                    files.push((c.clone(), None));
                }
            }
        } else {
            missing.push(p.clone());
        }
    }
    (files, missing)
}

#[allow(clippy::too_many_arguments)]
fn record_headless_output(
    settings: &AppSettings,
    input: &std::path::Path,
    output: &std::path::Path,
    preset: ExportPreset,
    options: &PresetOptions,
    meta: Option<&amc_core::MediaMetadata>,
    duration_secs: Option<f64>,
    elapsed_secs: f64,
) {
    let preset_display = preset.resolved_display_name(options);
    write_metadata_sidecar_if_enabled(
        settings.post_conversion.generate_metadata_sidecar,
        settings.post_conversion.sidecar_format,
        input,
        output,
        &preset_display,
        meta,
        None,
    );
    record_standalone_encode_outcome(StandaloneHistoryRecord {
        input_path: input,
        output_path: Some(output),
        preset_name: &preset_display,
        outcome: EncodeOutcome::Succeeded,
        media_duration_secs: duration_secs,
        encode_duration_secs: elapsed_secs,
        error_message: None,
        record_history: settings.post_conversion.record_encode_history,
        history_retention_days: settings.history_retention_days,
    });
}

#[allow(clippy::too_many_arguments)]
fn record_headless_failure(
    settings: &AppSettings,
    input: &std::path::Path,
    preset: ExportPreset,
    options: &PresetOptions,
    duration_secs: Option<f64>,
    elapsed_secs: f64,
    error_message: String,
    cancelled: bool,
) {
    let preset_display = preset.resolved_display_name(options);
    record_standalone_encode_outcome(StandaloneHistoryRecord {
        input_path: input,
        output_path: None,
        preset_name: &preset_display,
        outcome: if cancelled {
            EncodeOutcome::Cancelled
        } else {
            EncodeOutcome::Failed
        },
        media_duration_secs: duration_secs,
        encode_duration_secs: elapsed_secs,
        error_message: Some(error_message),
        record_history: settings.post_conversion.record_encode_history,
        history_retention_days: settings.history_retention_days,
    });
}

#[cfg(unix)]
static HEADLESS_SIGNAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
unsafe extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}

#[cfg(unix)]
extern "C" fn handle_headless_sigint(sig: i32) {
    // First signal triggers graceful cancellation; restore SIG_DFL immediately so a second
    // Ctrl-C / SIGTERM force-terminates promptly if a subprocess or I/O call is stalled.
    HEADLESS_SIGNAL.store(sig, std::sync::atomic::Ordering::SeqCst);
    const SIG_DFL: usize = 0;
    unsafe {
        signal(sig, SIG_DFL);
    }
}

#[cfg(unix)]
fn install_headless_sigint_handler(cancel: CancelFlag) {
    HEADLESS_SIGNAL.store(0, std::sync::atomic::Ordering::SeqCst);
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    let handler_ptr = handle_headless_sigint as *const () as usize;
    unsafe {
        signal(SIGINT, handler_ptr);
        signal(SIGTERM, handler_ptr);
    }
    std::thread::spawn(move || {
        while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
            if HEADLESS_SIGNAL.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
}

fn headless_signal_exit_code() -> Option<i32> {
    #[cfg(unix)]
    {
        let sig = HEADLESS_SIGNAL.load(std::sync::atomic::Ordering::SeqCst);
        if sig > 0 {
            return Some(128 + sig);
        }
    }
    None
}

fn run_headless_scene_batch(launch: LaunchArgs) -> i32 {
    let settings = AppSettings::load();
    let binaries = MediaBinaries::discover_from_settings(&settings);
    let (inputs, missing_paths) = collect_headless_inputs(&launch.files);
    for m in &missing_paths {
        eprintln!("Error: input path not found or unreadable: {}", m.display());
    }
    if inputs.is_empty() {
        eprintln!("Error: --headless --scene-optimize requires at least one input file or folder.");
        return 2;
    }

    let mut cfg = SceneEncodeConfig::from_preset(
        launch
            .scene_preset
            .unwrap_or(SceneEncodePreset::BalancedLibrary),
    );
    if let Some(c) = launch.scene_codec {
        cfg.codec = c;
        cfg.probe_preset = c.default_probe_preset().into();
        cfg.final_preset = c.default_final_preset().into();
        cfg.reference_crf = c.default_reference_crf();
    }
    match (launch.vmaf_target, launch.ssim2_target) {
        (Some(v), Some(s)) => {
            cfg.metric = QualityMetricTarget::Dual {
                vmaf_target: v,
                ssimulacra2_target: s,
            };
        }
        (Some(v), None) => cfg.metric = QualityMetricTarget::Vmaf { target: v },
        (None, Some(s)) => cfg.metric = QualityMetricTarget::Ssimulacra2 { target: s },
        (None, None) => {}
    }
    if let Some(g) = launch.film_grain {
        cfg.film_grain = g;
    }

    let out_dir = launch
        .output_dir
        .clone()
        .or_else(|| Some(settings.output_dir.clone()));
    if let Some(ref d) = out_dir
        && let Err(err) = std::fs::create_dir_all(d)
    {
        eprintln!("Error: failed to create output directory '{}': {err}", d.display());
        return 1;
    }
    let overwrite = launch.overwrite || settings.overwrite_existing;
    let _power_guard = settings
        .post_conversion
        .prevent_sleep_during_conversion
        .then(|| PowerAssertionGuard::acquire("Headless Scene Optimizer batch"));
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    install_headless_sigint_handler(Arc::clone(&cancel));

    let mut failed = missing_paths.len();
    for (idx, (input, _)) in inputs.iter().enumerate() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            failed += 1;
            break;
        }
        let out_path = cfg.resolve_output_path(input, out_dir.as_deref());
        if out_path.exists() && !overwrite {
            eprintln!(
                "[{}/{}] SKIP {} (exists: {}; pass --overwrite to replace)",
                idx + 1,
                inputs.len(),
                input.display(),
                out_path.display()
            );
            continue;
        }
        eprintln!(
            "[{}/{}] Scene-optimizing {} ({}, {})…",
            idx + 1,
            inputs.len(),
            input.display(),
            cfg.codec.short_label(),
            cfg.metric.label()
        );
        match run_scene_encode(
            &binaries,
            input,
            &out_path,
            &cfg,
            Arc::clone(&cancel),
            |ev| {
                if let SceneEncodeEvent::ScenesPlanned {
                    scenes,
                    resumed_count,
                    workers,
                } = ev
                {
                    eprintln!(
                        "  Planned {} scenes ({resumed_count} resumed, {workers} workers)",
                        scenes.len()
                    );
                }
            },
        ) {
            Ok(outcome) => {
                let st = &outcome.stats;
                eprintln!(
                    "  Done: {} -> {} ({:+.1}% vs source, {:+.1}% vs flat CRF {}, CRF {}-{}, {} dips rescued)",
                    format_bytes(st.source_bytes),
                    format_bytes(st.output_bytes),
                    -st.size_reduction_vs_source_pct,
                    -st.saved_pct_vs_constant_crf,
                    st.reference_crf,
                    st.crf_min_used,
                    st.crf_max_used,
                    st.scenes_rescued_from_dip,
                );
                CompletedOutputLedger::update_default(|ledger| {
                    ledger.mark_completed(&outcome.output_path);
                });
                println!("{}", outcome.output_path.display());
            }
            Err(err) => {
                eprintln!(
                    "[{}/{}] FAILED {}: {err}",
                    idx + 1,
                    inputs.len(),
                    input.display()
                );
                failed += 1;
            }
        }
    }
    if let Some(sig_code) = headless_signal_exit_code() {
        return sig_code;
    }
    if failed > 0 { 1 } else { 0 }
}

fn run_headless_batch(launch: LaunchArgs) -> i32 {
    if launch.scene_optimize {
        return run_headless_scene_batch(launch);
    }
    let mut settings = AppSettings::load();
    // Upload secrets live in the desktop keyring; only auto-upload needs them.
    if settings.rclone.auto_upload_converted {
        for (profile, err) in amc_media::hydrate_upload_secrets(&mut settings.rclone) {
            eprintln!("Warning: upload profile {profile}: couldn't read its secret from the keyring: {err}");
        }
    }
    let binaries = MediaBinaries::discover_from_settings(&settings);
    let Some(ffmpeg) = binaries.ffmpeg.as_deref() else {
        eprintln!("Error: ffmpeg binary not found. Install FFmpeg or configure its path in Settings.");
        return 1;
    };
    let (inputs, missing_paths) = collect_headless_inputs(&launch.files);
    for m in &missing_paths {
        eprintln!("Error: input path not found or unreadable: {}", m.display());
    }
    if inputs.is_empty() {
        eprintln!("Error: --headless requires at least one supported input file or folder.");
        return 2;
    }
    let preset = launch.preset.unwrap_or(settings.default_preset);
    let options = settings.preset_options.clone();
    let out_dir_override = launch.output_dir.clone();
    if let Some(ref d) = out_dir_override
        && let Err(err) = std::fs::create_dir_all(d)
    {
        eprintln!("Error: failed to create output directory '{}': {err}", d.display());
        return 1;
    }
    let overwrite = launch.overwrite || settings.overwrite_existing;
    let mut preflight_cache: std::collections::HashMap<ExportPreset, Result<(), String>> =
        std::collections::HashMap::new();
    let _power_guard = settings
        .post_conversion
        .prevent_sleep_during_conversion
        .then(|| PowerAssertionGuard::acquire("Headless batch media conversion"));
    let effective_template = settings.effective_filename_template();
    let effective_processing = settings.effective_filename_processing();
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    install_headless_sigint_handler(Arc::clone(&cancel));
    let mut failed = missing_paths.len();

    for (idx, (input, image_seq)) in inputs.iter().enumerate() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!("Interrupted; stopping remaining headless conversions.");
            failed += 1;
            break;
        }
        let started_at = std::time::Instant::now();
        let meta = probe_with_native_fallback(binaries.ffprobe.as_deref(), input);
        let dims = meta
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.oriented_dimensions());
        let dur = meta
            .as_ref()
            .and_then(|m| m.duration)
            .or_else(|| image_seq.as_ref().map(|s| s.estimated_duration()));
        let has_audio = meta.as_ref().map(|m| m.has_audio()).unwrap_or(true);
        let is_audio_only = meta
            .as_ref()
            .is_some_and(|m| m.video_streams.is_empty() && !m.audio_streams.is_empty());
        let effective_preset = if launch.preset.is_none()
            && is_audio_only
            && settings.default_waveform_video_enabled
            && preset != ExportPreset::Av2
        {
            ExportPreset::WaveformVideo
        } else {
            preset
        };
        let preflight_res = preflight_cache
            .entry(effective_preset)
            .or_insert_with(|| check_conversion_preflight(effective_preset, &options, &binaries));
        if let Err(err) = preflight_res {
            eprintln!("Preflight error for {:?}: {err}", effective_preset);
            failed += 1;
            continue;
        }
        let target_dir = out_dir_override
            .clone()
            .unwrap_or_else(|| settings.resolved_output_dir_for(input, effective_preset));
        if let Err(err) = std::fs::create_dir_all(&target_dir) {
            eprintln!(
                "[{}/{}] FAILED {}: failed to create '{}': {err}",
                idx + 1,
                inputs.len(),
                input.display(),
                target_dir.display()
            );
            failed += 1;
            continue;
        }
        let mut default_meta_edits = amc_core::MetadataEdits {
            timecode_mode: settings.default_timecode_mode,
            ..Default::default()
        };
        if settings.default_timecode_mode == amc_core::TimecodeMode::Manual {
            let tc = settings.default_manual_timecode.trim();
            if !tc.is_empty() {
                default_meta_edits.timecode_override = Some(tc.to_string());
            }
        }
        let meta_edits_opt = (!default_meta_edits.is_empty()).then_some(default_meta_edits);
        let audio_routing_opt = (effective_preset == ExportPreset::VideoLoop
            && settings.videoloop_mute_by_default)
            .then(|| amc_core::AudioRoutingConfig {
                mute_all: true,
                ..Default::default()
            });
        let source_fps = meta
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|f| f.as_f64());
        let fps_label = source_fps.map(|f| {
            if (f - f.round()).abs() < 0.01 {
                format!("{}fps", f.round() as u32)
            } else {
                format!("{f:.2}fps")
            }
        });
        let output = resolve_output_path_with_processing(
            input,
            &target_dir,
            effective_preset,
            &options,
            effective_template,
            None,
            None,
            fps_label.as_deref(),
            Some((idx + 1) as u64),
            &effective_processing,
            overwrite,
        );
        let display_target = amc_media::effective_output_target(effective_preset, &output);
        eprintln!(
            "[{}/{}] Converting {} -> {}",
            idx + 1,
            inputs.len(),
            input.display(),
            display_target.display()
        );

        let exec_tools = ConversionExecTools {
            ffmpeg: ffmpeg.to_path_buf(),
            avmenc: binaries.avmenc.clone(),
            bmxtranswrap: binaries.bmxtranswrap.clone(),
            mca_defaults: Some(settings.avc_intra_mca_defaults.clone()),
        };
        let job = ConversionJob {
            input_path: input.clone(),
            output_path: output.clone(),
            preset: effective_preset,
            options: options.clone(),
            trim: TrimPlan::default(),
            crop: None,
            adjustments: None,
            audio_routing: audio_routing_opt,
            subtitle_routing: None,
            loudness: options.loudness.clone(),
            metadata_edits: meta_edits_opt,
            comment: None,
            subtitle: None,
            image_sequence: image_seq.clone(),
            keep_subtitles: settings.keep_subtitles,
            source_metadata: meta.clone(),
            source_url: None,
            dims,
            duration: dur,
            has_audio,
            audio_waveform_av2: is_audio_only && settings.default_waveform_video_enabled,
            waveform_background_image: None,
            dcp_config: (effective_preset == ExportPreset::Dcp).then(|| {
                build_dcp_config(&options, &settings.package_metadata, None, input)
            }),
            imf_config: (effective_preset == ExportPreset::Imf).then(|| {
                build_imf_config(&options, &settings.package_metadata, None, input)
            }),
            recursive_generations: None,
        };
        let result: Result<PathBuf, String> = match execute_conversion_job(&job, &exec_tools, cancel.clone(), |_| {}) {
            Ok(outcome) => {
                for w in outcome.warnings {
                    eprintln!("Warning: {w}");
                }
                Ok(outcome.output_path)
            }
            Err(ConversionJobError::Cancelled) => Err("Conversion cancelled".into()),
            Err(ConversionJobError::Failed(msg)) => Err(msg),
        };

        match result {
            Ok(final_out) => {
                record_headless_output(
                    &settings,
                    input,
                    &final_out,
                    effective_preset,
                    &options,
                    meta.as_ref(),
                    dur,
                    started_at.elapsed().as_secs_f64(),
                );
                if settings.rclone.auto_upload_converted
                    && (settings.rclone.active_profile().is_some()
                        || !settings.rclone.remote_name.trim().is_empty())
                    && let Some(rclone_bin) = binaries.rclone.as_deref()
                    && let Err(err) = run_rclone_upload_with_sidecars(
                        rclone_bin,
                        &final_out,
                        &settings.rclone,
                        cancel.clone(),
                        |_| {},
                    )
                {
                    eprintln!("Error: post-conversion upload failed for {}: {err}", final_out.display());
                    failed += 1;
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    continue;
                }
                println!("{}", final_out.display());
            }
            Err(err) => {
                let was_cancelled = cancel.load(std::sync::atomic::Ordering::Relaxed);
                record_headless_failure(
                    &settings,
                    input,
                    effective_preset,
                    &options,
                    dur,
                    started_at.elapsed().as_secs_f64(),
                    err.clone(),
                    was_cancelled,
                );
                eprintln!("[{}/{}] FAILED {}: {err}", idx + 1, inputs.len(), input.display());
                failed += 1;
            }
        }
    }
    if let Some(sig_code) = headless_signal_exit_code() {
        return sig_code;
    }
    if failed > 0 { 1 } else { 0 }
}

fn main() {
    // Set LC_NUMERIC="C" during single-threaded startup as required by libmpv before any
    // UI or worker threads are spawned.
    amc_media::init_c_numeric_locale();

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
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .init();

            if launch.headless {
                let code = run_headless_batch(launch);
                std::process::exit(code);
            }

            let cli_opts = CliLaunchOptions {
                initial_files: launch.files,
                preset_override: launch.preset,
                output_dir_override: launch.output_dir,
                auto_start: launch.auto_start,
                quit_on_complete: launch.quit_on_complete,
                overwrite: launch.overwrite,
            };
            // `launch_app_with_options` atomically forwards to a running instance (and returns
            // immediately) or binds the single-instance socket under a shared lockfile.
            amc_ui::launch_app_with_options(cli_opts);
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
                scene_optimize: false,
                scene_preset: None,
                scene_codec: None,
                vmaf_target: None,
                ssim2_target: None,
                film_grain: None,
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
                scene_optimize: false,
                scene_preset: None,
                scene_codec: None,
                vmaf_target: None,
                ssim2_target: None,
                film_grain: None,
            })
        );

        let scene_parsed = parse_cli_args(os(&[
            "--headless",
            "--scene-preset=archival",
            "--scene-codec",
            "svtav1",
            "--vmaf-target=95.5",
            "--film-grain",
            "8",
            "movie.mkv",
        ]))
        .unwrap();
        assert_eq!(
            scene_parsed,
            CliAction::Launch(LaunchArgs {
                files: vec![PathBuf::from("movie.mkv")],
                preset: None,
                output_dir: None,
                auto_start: false,
                quit_on_complete: false,
                headless: true,
                overwrite: false,
                log_level: None,
                scene_optimize: true,
                scene_preset: Some(SceneEncodePreset::Archival),
                scene_codec: Some(SceneCodec::SvtAv1),
                vmaf_target: Some(95.5),
                ssim2_target: None,
                film_grain: Some(8),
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

    #[test]
    fn collect_headless_inputs_deduplicates_globbed_image_sequence_frames() {
        let dir = std::env::temp_dir().join(format!(
            "amc-app-seq-dedup-test-{}-{}",
            std::process::id(),
            amc_core::now_utc_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("shot_0001.png");
        let f2 = dir.join("shot_0002.png");
        let f3 = dir.join("shot_0003.png");
        std::fs::write(&f1, b"1").unwrap();
        std::fs::write(&f2, b"2").unwrap();
        std::fs::write(&f3, b"3").unwrap();

        let (collected, missing) =
            collect_headless_inputs(&[f1.clone(), f2, f3, dir.clone()]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(missing.is_empty());
        assert_eq!(collected.len(), 1, "expected 1 deduplicated sequence, got {collected:?}");
        assert_eq!(collected[0].0, f1);
        assert_eq!(collected[0].1.as_ref().map(|s| s.frame_count), Some(3));
    }
}

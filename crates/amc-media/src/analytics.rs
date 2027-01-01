use crate::converter::CancelFlag;
use amc_core::{
    AudioPeakReport, AudioPhaseReport, AudioTruePeakResult, PhaseScopeAccumulator, BitrateAnalysisReport, LoudnessConfig,
    LoudnessMeasurement, QualityFrameSample, SilenceInterval, TrimPlan, VideoEventReport, VideoQualityMetrics,
    downsample_quality_frames, escape_ffmpeg_filter_path, parse_audio_peak_output,
    parse_audio_phase_output, parse_ebur128_timeline_stderr, parse_loudness_readings,
    AudioLevelSample, downsample_audio_levels,
    parse_loudnorm_json, parse_psnr_details_stderr, parse_psnr_stats_file,
    parse_silencedetect_stderr,
    parse_ssim_stats_file, parse_ssim_stderr, parse_ssimulacra2_score, parse_video_events_stderr,
    parse_vmaf_json_frames, parse_vmaf_stderr, parse_xpsnr_stderr, summarize_ssimulacra2_scores,
};
use amc_core::{
    QualityComparison, QualitySourceRange, QualityTiming, VmafModel, quality_timing_warnings,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::thread;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AnalyticsError {
    #[error("Failed to start ffmpeg: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Analysis cancelled")]
    Cancelled,
    #[error("FFmpeg analysis failed (exit {code:?}): {stderr}")]
    FfmpegFailed { code: Option<i32>, stderr: String },
    #[error("Could not parse loudness statistics from FFmpeg output (file may have no audio stream)")]
    NoLoudnessData,
    #[error("Could not parse video quality metrics from FFmpeg output")]
    NoQualityData,
    #[error("Could not parse bitrate packet data from ffprobe output")]
    NoBitrateData,
    #[error("Could not parse audio peak/RMS statistics from FFmpeg output")]
    NoAudioPeakData,
    #[error("Could not parse audio phase correlation from FFmpeg output (file may be mono or have no audio)")]
    NoAudioPhaseData,
}

/// Audio track / channel-group target for EBU R128 loudness analysis (SwiftUI parity).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LoudnessAudioSelector {
    /// Default primary audio stream (`[0:a]`).
    #[default]
    Default,
    /// Specific audio stream index (`[0:a:<idx>]`).
    StreamIndex(usize),
    /// Two mono streams merged as a stereo pair (`[0:a:<a>][0:a:<b>]amerge=inputs=2`).
    MonoPair(usize, usize),
    /// Six mono streams merged into a 5.1 surround group.
    Surround51([usize; 6]),
}

impl LoudnessAudioSelector {
    fn build_input_prefix(&self) -> (String, String) {
        match self {
            Self::Default => (String::new(), "[0:a]".to_string()),
            Self::StreamIndex(idx) => (String::new(), format!("[0:a:{idx}]")),
            Self::MonoPair(a, b) => (
                format!("[0:a:{a}][0:a:{b}]amerge=inputs=2[sel];"),
                "[sel]".to_string(),
            ),
            Self::Surround51(idxs) => {
                let inputs: String = idxs.iter().map(|i| format!("[0:a:{i}]")).collect();
                (
                    format!("{inputs}amerge=inputs=6[sel];"),
                    "[sel]".to_string(),
                )
            }
        }
    }

    /// FFmpeg arguments that run `chain` on the selected audio. The default stream keeps the
    /// plain `-af` path (FFmpeg's own audio stream choice); other targets use a filter graph.
    fn audio_filter_args(&self, chain: &str) -> Vec<String> {
        if matches!(self, Self::Default) {
            return vec!["-af".into(), chain.to_string()];
        }
        let (prefix, label) = self.build_input_prefix();
        vec![
            "-filter_complex".into(),
            format!("{prefix}{label}{chain}[aout]"),
            "-map".into(),
            "[aout]".into(),
        ]
    }

    /// Whether the target exists for audio streams with these channel counts (audio-relative
    /// order). Pairs and 5.1 groups need distinct mono streams, as in Swift
    /// `LoudnessPresentation.isValid(for:)`.
    pub fn is_valid_for(&self, channels: &[Option<u32>]) -> bool {
        let is_mono = |i: &usize| channels.get(*i).copied().flatten() == Some(1);
        let distinct = |ids: &[usize]| {
            let mut sorted = ids.to_vec();
            sorted.sort_unstable();
            sorted.windows(2).all(|w| w[0] != w[1])
        };
        match self {
            Self::Default => !channels.is_empty(),
            Self::StreamIndex(i) => *i < channels.len(),
            Self::MonoPair(a, b) => distinct(&[*a, *b]) && is_mono(a) && is_mono(b),
            Self::Surround51(ids) => distinct(ids) && ids.iter().all(is_mono),
        }
    }

    /// Suggested analyses for "Add Analysis", in Swift `LoudnessPresentation.presets(for:)`
    /// order: every track, consecutive mono pairs, then each group of six mono tracks as 5.1
    /// in L R C LFE Ls Rs order and in the alternative L R C Ls Rs LFE file order.
    pub fn presets(channels: &[Option<u32>]) -> Vec<Self> {
        let mut presets: Vec<Self> = (0..channels.len()).map(Self::StreamIndex).collect();
        let mono: Vec<usize> = (0..channels.len()).filter(|&i| channels[i] == Some(1)).collect();
        presets.extend(mono.as_chunks::<2>().0.iter().map(|[l, r]| Self::MonoPair(*l, *r)));
        for g in mono.as_chunks::<6>().0 {
            presets.push(Self::Surround51(*g));
            presets.push(Self::Surround51([g[0], g[1], g[2], g[5], g[3], g[4]]));
        }
        presets
    }

    /// Short description, e.g. "A2", "A1 + A2" or "5.1 (A1, A2, A3, A4, A5, A6)" (1-based).
    pub fn short_label(&self) -> String {
        match self {
            Self::Default => "Default audio".to_string(),
            Self::StreamIndex(i) => format!("A{}", i + 1),
            Self::MonoPair(a, b) => format!("A{} + A{}", a + 1, b + 1),
            Self::Surround51(ids) => format!(
                "5.1 ({})",
                ids.iter().map(|i| format!("A{}", i + 1)).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

/// Checks whether the given FFmpeg binary supports a named filter (e.g. `libvmaf`, `loudnorm`),
/// caching the probed filter list per FFmpeg binary path.
pub fn ffmpeg_supports_filter(ffmpeg_path: &Path, filter_name: &str) -> bool {
    static FILTER_CACHE: OnceLock<Mutex<HashMap<PathBuf, std::collections::HashSet<String>>>> =
        OnceLock::new();
    let cache = FILTER_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = ffmpeg_path.to_path_buf();
    if let Some(set) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return set.contains(filter_name);
    }

    let Ok(out) = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-filters"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let set: std::collections::HashSet<String> = text
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1).map(str::to_string))
        .collect();
    let supported = set.contains(filter_name);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, set);
    supported
}

fn run_ffmpeg_stderr_capture(
    ffmpeg_path: &Path,
    args: &[String],
    cancel: CancelFlag,
) -> Result<String, AnalyticsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }

    let mut child = Command::new(ffmpeg_path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }

    if !status.success() {
        let tail: String = stderr_text
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(AnalyticsError::FfmpegFailed {
            code: status.code(),
            stderr: tail,
        });
    }

    Ok(stderr_text)
}

/// Runs Pass-1 EBU R128 loudness analysis via FFmpeg `loudnorm=print_format=json`.
pub fn analyze_loudness(
    ffmpeg_path: &Path,
    input: &Path,
    config: &LoudnessConfig,
    trim: Option<&TrimPlan>,
    cancel: CancelFlag,
) -> Result<LoudnessMeasurement, AnalyticsError> {
    analyze_loudness_with_selector(
        ffmpeg_path,
        input,
        config,
        trim,
        &LoudnessAudioSelector::Default,
        cancel,
    )
}

/// Runs Pass-1 EBU R128 loudness analysis targeting a specific stream, mono pair, or 5.1 mono group.
pub fn analyze_loudness_with_selector(
    ffmpeg_path: &Path,
    input: &Path,
    config: &LoudnessConfig,
    trim: Option<&TrimPlan>,
    selector: &LoudnessAudioSelector,
    cancel: CancelFlag,
) -> Result<LoudnessMeasurement, AnalyticsError> {
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into()];

    if let Some(t) = trim
        && let Some(start) = t.start
        && start > 0.0005
    {
        args.push("-ss".into());
        args.push(format!("{start:.3}"));
    }

    args.push("-i".into());
    args.push(input.to_string_lossy().into_owned());

    if let Some(t) = trim
        && let Some(end) = t.end
        && end > 0.0005
    {
        let dur = (end - t.start.unwrap_or(0.0)).max(0.05);
        args.push("-t".into());
        args.push(format!("{dur:.3}"));
    }

    let (sel_prefix, sel_label) = selector.build_input_prefix();
    let use_ebur128 = ffmpeg_supports_filter(ffmpeg_path, "ebur128");
    let stderr = if use_ebur128 {
        let mut fc_args = args.clone();
        let graph = format!(
            // `peak=true` makes ebur128 pass 100 ms frames, so astats with reset=1 reports the
            // sample peak and RMS of each 100 ms window (Swift "Audio levels over time").
            "{sel_prefix}{sel_label}asplit=2[ln][eb];[ln]{}[o1];[eb]ebur128=peak=true,{LEVELS_FILTER}[o2]",
            config.to_measure_filter()
        );
        fc_args.extend([
            "-vn".into(),
            "-sn".into(),
            "-dn".into(),
            "-filter_complex".into(),
            graph,
            "-map".into(),
            "[o1]".into(),
            "-map".into(),
            "[o2]".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ]);
        match run_ffmpeg_stderr_capture(ffmpeg_path, &fc_args, cancel.clone()) {
            Ok(out) => out,
            Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
            Err(_) => {
                let graph = format!("{sel_prefix}{sel_label}{}[o1]", config.to_measure_filter());
                args.extend([
                    "-vn".into(),
                    "-sn".into(),
                    "-dn".into(),
                    "-filter_complex".into(),
                    graph,
                    "-map".into(),
                    "[o1]".into(),
                    "-f".into(),
                    "null".into(),
                    "-".into(),
                ]);
                run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel)?
            }
        }
    } else {
        let graph = format!("{sel_prefix}{sel_label}{}[o1]", config.to_measure_filter());
        args.extend([
            "-vn".into(),
            "-sn".into(),
            "-dn".into(),
            "-filter_complex".into(),
            graph,
            "-map".into(),
            "[o1]".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ]);
        run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel)?
    };

    let mut measured = parse_loudnorm_json(&stderr).ok_or(AnalyticsError::NoLoudnessData)?;
    if use_ebur128 {
        measured.timeline = parse_ebur128_timeline_stderr(&stderr);
        measured.readings = parse_loudness_readings(&stderr);
        let levels: Vec<AudioLevelSample> = measured
            .readings
            .iter()
            .map(|r| AudioLevelSample { time_secs: r.seconds, peak_dbfs: r.peak_dbfs, rms_dbfs: r.rms_dbfs })
            .collect();
        measured.levels = downsample_audio_levels(&levels, LEVEL_CHART_POINTS);
    }
    Ok(measured)
}

/// Per-window sample peak and RMS, printed to the log for `parse_astats_level_log`.
const LEVELS_FILTER: &str = "astats=metadata=1:reset=1:measure_perchannel=none:\
measure_overall=Peak_level+RMS_level,ametadata=print";

/// Level samples kept for the chart (Swift keeps extremes of up to 750 buckets).
const LEVEL_CHART_POINTS: usize = 480;

/// Detects silent intervals using FFmpeg's `silencedetect` audio filter.
pub fn detect_silence(
    ffmpeg_path: &Path,
    input: &Path,
    noise_db: f64,
    min_duration_secs: f64,
    cancel: CancelFlag,
) -> Result<Vec<SilenceInterval>, AnalyticsError> {
    detect_silence_with_selector(
        ffmpeg_path,
        input,
        noise_db,
        min_duration_secs,
        &LoudnessAudioSelector::Default,
        cancel,
    )
}

/// Silence detection on a specific audio stream, mono pair, or 5.1 mono group
/// (Swift `SilenceAnalysisView` "Analyze" picker). A multichannel target is silent only
/// when every channel is.
pub fn detect_silence_with_selector(
    ffmpeg_path: &Path,
    input: &Path,
    noise_db: f64,
    min_duration_secs: f64,
    selector: &LoudnessAudioSelector,
    cancel: CancelFlag,
) -> Result<Vec<SilenceInterval>, AnalyticsError> {
    let noise_db = noise_db.clamp(-90.0, -5.0);
    let min_dur = min_duration_secs.clamp(0.05, 60.0);
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
    ];
    args.extend(selector.audio_filter_args(&format!(
        "silencedetect=noise={noise_db:.1}dB:d={min_dur:.2}"
    )));
    args.extend(["-f".into(), "null".into(), "-".into()]);

    let stderr = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel)?;
    Ok(parse_silencedetect_stderr(&stderr))
}

/// Measures PSNR, SSIM, XPSNR (when supported by FFmpeg), and (optionally) VMAF between a
/// `reference` (source) video and a `distorted` (encoded output) video in a single FFmpeg pass,
/// automatically scaling `distorted` to match `reference` dimensions via `scale2ref`.
pub fn measure_video_quality(
    ffmpeg_path: &Path,
    reference: &Path,
    distorted: &Path,
    include_vmaf: bool,
    cancel: CancelFlag,
) -> Result<VideoQualityMetrics, AnalyticsError> {
    measure_video_quality_extended(ffmpeg_path, None, reference, distorted, include_vmaf, false, 30, cancel)
}

/// Explicit per-metric selection for quality measurement (mirrors Swift `AnalyticsSettingsSnapshot`).
#[derive(Debug, Clone, PartialEq)]
pub struct QualityMetricsSelection {
    pub psnr: bool,
    pub xpsnr: bool,
    pub ssim: bool,
    pub vmaf: bool,
    pub ssimulacra2: bool,
    pub ssimulacra2_max_frames: usize,
    /// When `true`, scales distorted to reference resolution (compare at source res);
    /// when `false`, scales reference to distorted resolution (compare at encoded res).
    pub compare_at_source_res: bool,
    /// Requested libvmaf model. Falls back along `VmafModel::fallback_chain` when the FFmpeg
    /// build's libvmaf lacks it.
    pub vmaf_model: VmafModel,
    /// Source interval the distorted file was encoded from (the encode's trim). `None`
    /// compares both files from their first frame.
    pub source_range: Option<QualitySourceRange>,
}

impl Default for QualityMetricsSelection {
    fn default() -> Self {
        Self {
            psnr: true,
            xpsnr: true,
            ssim: true,
            vmaf: false,
            ssimulacra2: false,
            ssimulacra2_max_frames: 30,
            compare_at_source_res: true,
            vmaf_model: VmafModel::default(),
            source_range: None,
        }
    }
}

impl QualityMetricsSelection {
    /// Builds a selection from `PostConversionSettings::auto_analytics_metrics` keys.
    pub fn from_metric_keys(keys: &[String], ssimulacra2_max_frames: usize) -> Self {
        let has = |k: &str| keys.iter().any(|m| m.eq_ignore_ascii_case(k));
        let sel = Self {
            psnr: has("psnr"),
            xpsnr: has("xpsnr"),
            ssim: has("ssim"),
            vmaf: has("vmaf"),
            ssimulacra2: has("ssimulacra2"),
            ssimulacra2_max_frames: ssimulacra2_max_frames.clamp(1, 240),
            compare_at_source_res: true,
            vmaf_model: VmafModel::default(),
            source_range: None,
        };
        if !sel.psnr && !sel.xpsnr && !sel.ssim && !sel.vmaf && !sel.ssimulacra2 {
            Self::default()
        } else {
            sel
        }
    }
}

/// Extended quality measurement supporting PSNR, SSIM, XPSNR, VMAF, and optional sampled
/// SSIMULACRA2 scoring via `ssimulacra2_rs` (ported from Swift `AnalyticsService.swift`).
#[allow(clippy::too_many_arguments)]
pub fn measure_video_quality_extended(
    ffmpeg_path: &Path,
    ssimulacra2_path: Option<&Path>,
    reference: &Path,
    distorted: &Path,
    include_vmaf: bool,
    include_ssimulacra2: bool,
    ssimulacra2_max_frames: usize,
    cancel: CancelFlag,
) -> Result<VideoQualityMetrics, AnalyticsError> {
    measure_video_quality_with_selection(
        ffmpeg_path,
        ssimulacra2_path,
        reference,
        distorted,
        QualityMetricsSelection {
            psnr: true,
            xpsnr: true,
            ssim: true,
            vmaf: include_vmaf,
            ssimulacra2: include_ssimulacra2,
            ssimulacra2_max_frames,
            ..Default::default()
        },
        cancel,
    )
}

/// Checks whether the FFmpeg build's libvmaf can load a built-in model, by scoring two
/// 640×360 frames against themselves. Cached per FFmpeg binary and model.
pub fn ffmpeg_supports_vmaf_model(ffmpeg_path: &Path, model: VmafModel) -> bool {
    static MODEL_CACHE: OnceLock<Mutex<HashMap<(PathBuf, VmafModel), bool>>> = OnceLock::new();
    let cache = MODEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (ffmpeg_path.to_path_buf(), model);
    if let Some(ok) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return *ok;
    }
    // Smaller frames make libvmaf's v1 SpEED features fail (or crash) regardless of the model.
    let ok = Command::new(ffmpeg_path)
        .args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=25:d=0.08,format=yuv420p",
            "-lavfi",
        ])
        .arg(format!("split[a][b];[a][b]libvmaf=model=version={}", model.version()))
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, ok);
    ok
}

/// Picks the first model in `requested.fallback_chain()` the FFmpeg build can load.
pub fn resolve_vmaf_model(ffmpeg_path: &Path, requested: VmafModel) -> Option<VmafModel> {
    requested
        .fallback_chain()
        .into_iter()
        .find(|m| ffmpeg_supports_vmaf_model(ffmpeg_path, *m))
}

/// Builds the libvmaf filter options. v1 models get CAMBI's encoded bit depth, escaped so
/// it survives the filter-graph parser and stays inside the `model` option.
fn vmaf_filter_spec(model: VmafModel, encoded_bit_depth: Option<u32>, log_path: Option<&Path>) -> String {
    let mut model_opt = format!("model=version={}", model.version());
    if model.uses_v1_features()
        && let Some(depth) = encoded_bit_depth.filter(|d| (8..=16).contains(d))
    {
        model_opt.push_str(&format!("\\\\:cambi.enc_bitdepth={depth}"));
    }
    let mut opts = vec![model_opt];
    if let Some(p) = log_path {
        opts.push("log_fmt=json".to_string());
        opts.push(format!(
            "log_path='{}'",
            escape_ffmpeg_filter_path(&p.to_string_lossy())
        ));
    }
    format!("libvmaf={}", opts.join(":"))
}

/// Appends one comparison chain: scale one side to the other, then fan out to `filters`.
/// Each filter receives `[distorted][reference]`.
fn push_quality_chain(
    parts: &mut Vec<String>,
    d_in: &str,
    r_in: &str,
    tag: &str,
    filters: &[String],
    compare_at_source_res: bool,
) {
    let (d, r) = if compare_at_source_res {
        parts.push(format!("{r_in}split=2[{tag}rs][{tag}rc]"));
        parts.push(format!("{d_in}[{tag}rs]scale=rw:rh:flags=bicubic[{tag}ds]"));
        (format!("[{tag}ds]"), format!("[{tag}rc]"))
    } else {
        parts.push(format!("{d_in}split=2[{tag}dc][{tag}dr]"));
        parts.push(format!("{r_in}[{tag}dr]scale=rw:rh:flags=bicubic[{tag}rs]"));
        (format!("[{tag}dc]"), format!("[{tag}rs]"))
    };
    if filters.len() == 1 {
        parts.push(format!("{d}{r}{}", filters[0]));
        return;
    }
    let n = filters.len();
    let d_outs: String = (1..=n).map(|i| format!("[{tag}d{i}]")).collect();
    let r_outs: String = (1..=n).map(|i| format!("[{tag}r{i}]")).collect();
    parts.push(format!("{d}split={n}{d_outs}"));
    parts.push(format!("{r}split={n}{r_outs}"));
    for (idx, f) in filters.iter().enumerate() {
        parts.push(format!("[{tag}d{i}][{tag}r{i}]{f}", i = idx + 1));
    }
}

/// Builds the single-pass comparison graph. Input 0 is the distorted (encoded) file, input 1
/// the reference (source). `native` filters (PSNR/SSIM/XPSNR) compare native pixel formats;
/// a v1 VMAF filter gets its own chain with both inputs promoted to 10-bit before scaling
/// (Swift `buildVMAFArguments`), while a v0.6.x VMAF filter shares the native chain.
fn build_quality_filter_graph(
    native: &[String],
    vmaf: Option<(&str, bool)>,
    compare_at_source_res: bool,
) -> Option<String> {
    let mut shared: Vec<String> = native.to_vec();
    let mut vmaf_ten_bit = None;
    match vmaf {
        Some((spec, true)) => vmaf_ten_bit = Some(spec.to_string()),
        Some((spec, false)) => shared.push(spec.to_string()),
        None => {}
    }
    if shared.is_empty() && vmaf_ten_bit.is_none() {
        return None;
    }
    let mut parts = vec![
        "[0:v]settb=AVTB,setpts=PTS-STARTPTS[dist_raw]".to_string(),
        "[1:v]settb=AVTB,setpts=PTS-STARTPTS[ref_raw]".to_string(),
    ];
    match (shared.is_empty(), vmaf_ten_bit) {
        (false, None) => {
            push_quality_chain(&mut parts, "[dist_raw]", "[ref_raw]", "n", &shared, compare_at_source_res);
        }
        (true, Some(spec)) => {
            parts.push("[dist_raw]format=yuv420p10le[dist_v]".to_string());
            parts.push("[ref_raw]format=yuv420p10le[ref_v]".to_string());
            push_quality_chain(&mut parts, "[dist_v]", "[ref_v]", "v", &[spec], compare_at_source_res);
        }
        (false, Some(spec)) => {
            parts.push("[dist_raw]split=2[dist_n][dist_vr]".to_string());
            parts.push("[ref_raw]split=2[ref_n][ref_vr]".to_string());
            parts.push("[dist_vr]format=yuv420p10le[dist_v]".to_string());
            parts.push("[ref_vr]format=yuv420p10le[ref_v]".to_string());
            push_quality_chain(&mut parts, "[dist_n]", "[ref_n]", "n", &shared, compare_at_source_res);
            push_quality_chain(&mut parts, "[dist_v]", "[ref_v]", "v", &[spec], compare_at_source_res);
        }
        (true, None) => unreachable!(),
    }
    Some(parts.join(";"))
}

fn probe_quality_timing(path: &Path) -> (Option<QualityTiming>, Option<(u32, u32)>, Option<u32>) {
    let Ok(meta) = amc_metadata::probe_path(path) else {
        return (None, None, None);
    };
    let video = meta.video_tracks.first();
    let timing = QualityTiming {
        duration: video
            .and_then(|v| v.duration_secs)
            .or(meta.duration_secs)
            .filter(|d| d.is_finite() && *d > 0.0),
        frame_rate: video
            .and_then(|v| v.frame_rate)
            .filter(|f| f.is_finite() && *f > 0.0),
        frame_count: None,
    };
    let dims = video.and_then(|v| Some((v.width?, v.height?)));
    (Some(timing), dims, video.and_then(|v| v.bit_depth))
}

/// Measures only the metrics enabled in `selection`, respecting user toggles for PSNR, XPSNR,
/// SSIM, VMAF, and SSIMULACRA2. The reference is trimmed to `selection.source_range`, an
/// unavailable VMAF model falls back to one the build has, and a failing VMAF branch is
/// dropped (with a warning) instead of failing the other metrics.
pub fn measure_video_quality_with_selection(
    ffmpeg_path: &Path,
    ssimulacra2_path: Option<&Path>,
    reference: &Path,
    distorted: &Path,
    selection: QualityMetricsSelection,
    cancel: CancelFlag,
) -> Result<VideoQualityMetrics, AnalyticsError> {
    let source_range = selection
        .source_range
        .filter(|r| r.is_valid())
        .unwrap_or_default();
    let (source_timing, source_dims, _) = probe_quality_timing(reference);
    let (encoded_timing, encoded_dims, encoded_bit_depth) = probe_quality_timing(distorted);
    let mut warnings = quality_timing_warnings(
        source_timing.as_ref(),
        encoded_timing.as_ref(),
        &source_range,
    );

    let mut vmaf_model = None;
    if selection.vmaf && ffmpeg_supports_filter(ffmpeg_path, "libvmaf") {
        vmaf_model = resolve_vmaf_model(ffmpeg_path, selection.vmaf_model);
        match vmaf_model {
            Some(m) if m != selection.vmaf_model => warnings.push(format!(
                "{} isn't available in this FFmpeg build; used {} instead.",
                selection.vmaf_model.display_name(),
                m.display_name()
            )),
            Some(_) => {}
            None => warnings.push(format!(
                "VMAF skipped: this FFmpeg build's libvmaf can't load {} or a fallback model.",
                selection.vmaf_model.display_name()
            )),
        }
    }
    let use_xpsnr = selection.xpsnr && ffmpeg_supports_filter(ffmpeg_path, "xpsnr");

    let stats_dir = tempfile::tempdir().ok();
    let psnr_stats_path = stats_dir.as_ref().map(|d| d.path().join("psnr.log"));
    let ssim_stats_path = stats_dir.as_ref().map(|d| d.path().join("ssim.log"));
    let vmaf_json_path = stats_dir.as_ref().map(|d| d.path().join("vmaf.json"));

    let mut native: Vec<String> = Vec::new();
    if selection.ssim {
        if let Some(p) = &ssim_stats_path {
            native.push(format!(
                "ssim=stats_file='{}'",
                escape_ffmpeg_filter_path(&p.to_string_lossy())
            ));
        } else {
            native.push("ssim".to_string());
        }
    }
    if selection.psnr {
        if let Some(p) = &psnr_stats_path {
            native.push(format!(
                "psnr=stats_file='{}'",
                escape_ffmpeg_filter_path(&p.to_string_lossy())
            ));
        } else {
            native.push("psnr".to_string());
        }
    }
    if use_xpsnr {
        native.push("xpsnr".to_string());
    }
    let vmaf_spec = vmaf_model.map(|m| {
        (
            vmaf_filter_spec(m, encoded_bit_depth, vmaf_json_path.as_deref()),
            m.uses_v1_features(),
        )
    });

    let mut metrics = VideoQualityMetrics::default();
    let mut vmaf_error: Option<AnalyticsError> = None;

    let run_graph = |graph: String| -> Result<String, AnalyticsError> {
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-i".into(),
            distorted.to_string_lossy().into_owned(),
        ];
        args.extend(source_range.input_args());
        args.extend([
            "-i".into(),
            reference.to_string_lossy().into_owned(),
            "-lavfi".into(),
            graph,
            "-f".into(),
            "null".into(),
            "-".into(),
        ]);
        run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel.clone())
    };

    let mut stderr = None;
    if let Some(graph) = build_quality_filter_graph(
        &native,
        vmaf_spec.as_ref().map(|(s, ten)| (s.as_str(), *ten)),
        selection.compare_at_source_res,
    ) {
        match run_graph(graph) {
            Ok(out) => stderr = Some(out),
            Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
            Err(err) if vmaf_model.is_some() => {
                // Keep the other metrics: retry once without the VMAF branch.
                warnings.push(format!("VMAF failed and was skipped: {err}"));
                vmaf_model = None;
                vmaf_error = Some(err);
                if let Some(graph) =
                    build_quality_filter_graph(&native, None, selection.compare_at_source_res)
                {
                    stderr = Some(run_graph(graph)?);
                }
            }
            Err(err) => return Err(err),
        }
    }

    if let Some(stderr) = stderr {
        if selection.psnr {
            let psnr = parse_psnr_details_stderr(&stderr);
            metrics.psnr_avg = psnr.avg;
            metrics.psnr_y = psnr.y;
            metrics.psnr_u = psnr.u;
            metrics.psnr_v = psnr.v;
            metrics.psnr_min = psnr.min;
            metrics.psnr_max = psnr.max;
        }
        metrics.ssim_all = if selection.ssim {
            parse_ssim_stderr(&stderr)
        } else {
            None
        };
        metrics.vmaf = if vmaf_model.is_some() {
            parse_vmaf_stderr(&stderr)
        } else {
            None
        };
        metrics.xpsnr = if use_xpsnr {
            parse_xpsnr_stderr(&stderr)
        } else {
            None
        };

        // Parse per-frame quality timelines for Quality Inspection chart. Metric filters emit
        // one result per distorted frame, so frame indices follow the encoded frame rate.
        let frame_fps = encoded_timing
            .and_then(|t| t.frame_rate)
            .or(source_timing.and_then(|t| t.frame_rate));
        let mut by_frame: std::collections::BTreeMap<usize, QualityFrameSample> =
            std::collections::BTreeMap::new();
        let mut insert = |idx: usize, apply: &dyn Fn(&mut QualityFrameSample)| {
            let entry = by_frame.entry(idx).or_insert(QualityFrameSample {
                frame_index: idx,
                time_secs: frame_fps.map(|fps| idx as f64 / fps),
                psnr: None,
                ssim: None,
                vmaf: None,
                ssimulacra2: None,
            });
            apply(entry);
        };
        if selection.psnr
            && let Some(p) = &psnr_stats_path
            && let Ok(txt) = std::fs::read_to_string(p)
        {
            for (idx, val) in parse_psnr_stats_file(&txt) {
                insert(idx, &|e| e.psnr = Some(val));
            }
        }
        if selection.ssim
            && let Some(p) = &ssim_stats_path
            && let Ok(txt) = std::fs::read_to_string(p)
        {
            for (idx, val) in parse_ssim_stats_file(&txt) {
                insert(idx, &|e| e.ssim = Some(val));
            }
        }
        if vmaf_model.is_some()
            && let Some(p) = &vmaf_json_path
            && let Ok(txt) = std::fs::read_to_string(p)
        {
            for (idx, val) in parse_vmaf_json_frames(&txt) {
                insert(idx, &|e| e.vmaf = Some(val));
            }
        }
        if !by_frame.is_empty() {
            let raw_samples: Vec<QualityFrameSample> = by_frame.into_values().collect();
            metrics.frame_samples = downsample_quality_frames(&raw_samples, 240);
        }
    }

    if selection.ssimulacra2 && let Some(s2_bin) = ssimulacra2_path {
        match measure_ssimulacra2_frames_in_range(
            ffmpeg_path,
            s2_bin,
            reference,
            distorted,
            selection.ssimulacra2_max_frames.clamp(1, 240),
            &source_range,
            cancel,
        ) {
            Ok(scores) => {
                if let Some((mean, min, p5, max)) = summarize_ssimulacra2_scores(&scores) {
                    metrics.ssimulacra2 = Some(mean);
                    metrics.ssimulacra2_min = Some(min);
                    metrics.ssimulacra2_p5 = Some(p5);
                    metrics.ssimulacra2_max = Some(max);
                    metrics.ssimulacra2_frames = Some(scores.len());
                    if metrics.frame_samples.is_empty() {
                        let dur = encoded_timing
                            .and_then(|t| t.duration)
                            .or(source_range.duration())
                            .or(source_timing
                                .and_then(|t| t.duration)
                                .map(|d| (d - source_range.start).max(0.0)))
                            .filter(|d| d.is_finite() && *d > 0.0);
                        let n = scores.len().max(1);
                        metrics.frame_samples = scores
                            .iter()
                            .enumerate()
                            .map(|(i, &s)| QualityFrameSample {
                                frame_index: i,
                                time_secs: dur.map(|d| d * (i as f64) / (n as f64)),
                                psnr: None,
                                ssim: None,
                                vmaf: None,
                                ssimulacra2: Some(s),
                            })
                            .collect();
                    } else {
                        // Overlay sampled SSIMULACRA2 scores across existing timeline buckets
                        let m = metrics.frame_samples.len();
                        let n = scores.len();
                        for (i, &s) in scores.iter().enumerate() {
                            let target = ((i as f64 / n.max(1) as f64) * m as f64)
                                .floor()
                                .min((m - 1) as f64) as usize;
                            metrics.frame_samples[target].ssimulacra2 = Some(s);
                        }
                    }
                }
            }
            Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
            Err(_err) => {
                // Non-fatal: partial metrics from PSNR/SSIM/VMAF/XPSNR are still preserved.
            }
        }
    }

    if !metrics.has_any() {
        return Err(vmaf_error.unwrap_or(AnalyticsError::NoQualityData));
    }

    let dims = if selection.compare_at_source_res {
        source_dims
    } else {
        encoded_dims
    };
    metrics.comparison = Some(QualityComparison {
        compare_at_source_res: selection.compare_at_source_res,
        width: dims.map(|d| d.0),
        height: dims.map(|d| d.1),
        source_range,
        vmaf_model: vmaf_model.filter(|_| metrics.vmaf.is_some()),
        source_timing,
        encoded_timing,
        warnings,
    });

    Ok(metrics)
}

/// Extracts up to `max_frames` synchronized PNG pairs from `reference` and `distorted`
/// and computes per-frame SSIMULACRA2 scores using `ssimulacra2_rs`.
pub fn measure_ssimulacra2_frames(
    ffmpeg_path: &Path,
    ssimulacra2_path: &Path,
    reference: &Path,
    distorted: &Path,
    max_frames: usize,
    cancel: CancelFlag,
) -> Result<Vec<f64>, AnalyticsError> {
    measure_ssimulacra2_frames_in_range(
        ffmpeg_path,
        ssimulacra2_path,
        reference,
        distorted,
        max_frames,
        &QualitySourceRange::default(),
        cancel,
    )
}

/// [`measure_ssimulacra2_frames`] with the reference trimmed to `source_range`.
fn measure_ssimulacra2_frames_in_range(
    ffmpeg_path: &Path,
    ssimulacra2_path: &Path,
    reference: &Path,
    distorted: &Path,
    max_frames: usize,
    source_range: &QualitySourceRange,
    cancel: CancelFlag,
) -> Result<Vec<f64>, AnalyticsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }
    let dir = tempfile::tempdir()?;
    let ref_pattern = dir.path().join("ref_%04d.png");
    let dist_pattern = dir.path().join("dist_%04d.png");

    // Distribute sampled frames evenly across the compared duration (fallback to 1 fps if unknown).
    let compared_duration = source_range.duration().or_else(|| {
        amc_metadata::probe_path(reference)
            .ok()
            .and_then(|m| m.duration_secs)
            .map(|d| (d - source_range.start).max(0.0))
    });
    let sample_fps_expr = compared_duration
        .filter(|&d| d.is_finite() && d > max_frames as f64)
        .map(|d| format!("{max_frames}/{d:.3}"))
        .unwrap_or_else(|| "1".to_string());
    let graph = format!(
        "[0:v]setpts=PTS-STARTPTS,fps={sample_fps_expr}[dist_raw];\
         [1:v]setpts=PTS-STARTPTS,fps={sample_fps_expr},split=2[ref_scale][ref_out];\
         [dist_raw][ref_scale]scale=rw:rh:flags=bicubic[dist_s]"
    );
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        distorted.to_string_lossy().into_owned(),
    ];
    args.extend(source_range.input_args());
    args.extend([
        "-i".into(),
        reference.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "[ref_out]".into(),
        "-frames:v".into(),
        max_frames.to_string(),
        ref_pattern.to_string_lossy().into_owned(),
        "-map".into(),
        "[dist_s]".into(),
        "-frames:v".into(),
        max_frames.to_string(),
        dist_pattern.to_string_lossy().into_owned(),
    ]);
    let _ = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel.clone())?;

    let mut scores = Vec::new();
    let mut use_image_subcommand = true;
    for idx in 1..=max_frames {
        if cancel.load(Ordering::Relaxed) {
            return Err(AnalyticsError::Cancelled);
        }
        let r_path = dir.path().join(format!("ref_{idx:04}.png"));
        let d_path = dir.path().join(format!("dist_{idx:04}.png"));
        if !r_path.exists() || !d_path.exists() {
            break;
        }
        let r_str = r_path.to_string_lossy().into_owned();
        let d_str = d_path.to_string_lossy().into_owned();
        let primary_args = if use_image_subcommand {
            vec!["image".into(), r_str.clone(), d_str.clone()]
        } else {
            vec![r_str.clone(), d_str.clone()]
        };
        match run_command_stdout_and_stderr_capture(ssimulacra2_path, &primary_args, cancel.clone())
        {
            Ok((stdout, stderr)) => {
                if let Some(score) = parse_ssimulacra2_score(&stdout)
                    .or_else(|| parse_ssimulacra2_score(&stderr))
                {
                    scores.push(score);
                }
            }
            Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
            Err(_) if use_image_subcommand => {
                // Some builds accept positional `ssimulacra2_rs <ref> <dist>` without `image` subcommand;
                // remember this so subsequent frames don't fail and retry on every frame.
                let fallback_args = vec![r_str, d_str];
                match run_command_stdout_and_stderr_capture(
                    ssimulacra2_path,
                    &fallback_args,
                    cancel.clone(),
                ) {
                    Ok((stdout, stderr)) => {
                        use_image_subcommand = false;
                        if let Some(score) = parse_ssimulacra2_score(&stdout)
                            .or_else(|| parse_ssimulacra2_score(&stderr))
                        {
                            scores.push(score);
                        }
                    }
                    Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
                    Err(_) => {}
                }
            }
            Err(_) => {}
        }
    }

    if scores.is_empty() {
        return Err(AnalyticsError::NoQualityData);
    }
    Ok(scores)
}

fn run_command_stdout_and_stderr_capture(
    binary: &Path,
    args: &[String],
    cancel: CancelFlag,
) -> Result<(String, String), AnalyticsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }

    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_string(&mut buf);
        }
        buf
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stdout_text = stdout_handle.join().unwrap_or_default();
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }

    if !status.success() {
        let tail: String = stderr_text
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(AnalyticsError::FfmpegFailed {
            code: status.code(),
            stderr: tail,
        });
    }

    Ok((stdout_text, stderr_text))
}

/// Runs video packet-level bitrate & GOP analysis via `ffprobe -show_packets`
/// (ported from Swift `BitrateAnalysisService.swift`).
pub fn analyze_bitrate(
    ffprobe_path: &Path,
    input: &Path,
    bucket_secs: f64,
    cancel: CancelFlag,
) -> Result<BitrateAnalysisReport, AnalyticsError> {
    // `V` skips attached pictures such as cover art (Swift `BitrateStreamKind.mapSpecifier`).
    analyze_bitrate_stream(ffprobe_path, input, "V:0", bucket_secs, cancel)
}

/// Runs packet-level bitrate analysis for an arbitrary ffprobe stream selector (e.g. `"V:0"` or `"a:0"`),
/// streaming CSV packets line-by-line instead of buffering multi-hundred-MB JSON DOMs. The report keeps
/// compact packet records so the averaging window can change later without rescanning.
pub fn analyze_bitrate_stream(
    ffprobe_path: &Path,
    input: &Path,
    stream_selector: &str,
    bucket_secs: f64,
    cancel: CancelFlag,
) -> Result<BitrateAnalysisReport, AnalyticsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }
    // Zero or a negative window picks the automatic window for the stream's duration.
    let bucket_dur = if bucket_secs > 0.0 { bucket_secs.clamp(0.1, 60.0) } else { 0.0 };
    let args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-select_streams".into(),
        stream_selector.into(),
        "-show_packets".into(),
        "-show_entries".into(),
        "packet=pts_time,dts_time,duration_time,size,flags".into(),
        "-of".into(),
        "csv=p=0".into(),
        input.to_string_lossy().into_owned(),
    ];
    let mut child = Command::new(ffprobe_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });
    let (finished_flag, watchdog) =
        crate::converter::spawn_cancel_watchdog(child.id(), std::sync::Arc::clone(&cancel));

    let mut packets: Vec<amc_core::BitratePacket> = Vec::new();
    let mut end_t: Option<f64> = None;

    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            let Ok(line) = line else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split(',');
            let pts_s = parts.next().unwrap_or("");
            let dts_s = parts.next().unwrap_or("");
            let duration_s = parts.next().unwrap_or("");
            let size_s = parts.next().unwrap_or("");
            let flags_s = parts.next().unwrap_or("");
            let Some(t) = pts_s
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .or_else(|| dts_s.parse::<f64>().ok().filter(|v| v.is_finite()))
            else {
                continue;
            };
            let Some(sz) = size_s.parse::<u64>().ok() else {
                continue;
            };
            let is_key = flags_s.contains('K');
            if let Some(d) = duration_s.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0) {
                end_t = Some(end_t.map_or(t + d, |e: f64| e.max(t + d)));
            }
            packets.push(amc_core::BitratePacket { secs: t, bytes: sz, keyframe: is_key });
        }
    }

    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }
    if !status.success() {
        return Err(AnalyticsError::FfmpegFailed {
            code: status.code(),
            stderr: stderr_text.trim().to_string(),
        });
    }
    BitrateAnalysisReport::from_packets(packets, end_t, bucket_dur)
        .ok_or(AnalyticsError::NoBitrateData)
}

/// Runs windowed audio peak & RMS analysis via FFmpeg `astats` + `ametadata`
/// (ported from Swift `AudioPeakAnalysisService.swift`).
pub fn analyze_audio_peaks(
    ffmpeg_path: &Path,
    input: &Path,
    clip_threshold_dbfs: f64,
    cancel: CancelFlag,
) -> Result<AudioPeakReport, AnalyticsError> {
    analyze_audio_peaks_with_selector(
        ffmpeg_path,
        input,
        clip_threshold_dbfs,
        &LoudnessAudioSelector::Default,
        cancel,
    )
}

/// Peak & RMS analysis on a specific audio stream, mono pair, or 5.1 mono group
/// (Swift `AudioPeakAnalysisView` "Analyze" picker).
pub fn analyze_audio_peaks_with_selector(
    ffmpeg_path: &Path,
    input: &Path,
    clip_threshold_dbfs: f64,
    selector: &LoudnessAudioSelector,
    cancel: CancelFlag,
) -> Result<AudioPeakReport, AnalyticsError> {
    analyze_audio_peaks_with_options(ffmpeg_path, input, clip_threshold_dbfs, selector, None, cancel)
}

/// Source samples per peak window.
const PEAK_WINDOW_SAMPLES: u32 = 12_000;

/// Peak & RMS analysis that can add estimated true peaks (Swift "Estimated true peak" marker
/// mode): a second pass oversamples 4× with libswresample (filter 64, cutoff 0.97, zero context
/// at the start edge) and reports per-channel dBTP and the windows at or above
/// `true_peak_threshold_dbtp`. Not a certified BS.1770 meter.
pub fn analyze_audio_peaks_with_options(
    ffmpeg_path: &Path,
    input: &Path,
    clip_threshold_dbfs: f64,
    selector: &LoudnessAudioSelector,
    true_peak_threshold_dbtp: Option<f64>,
    cancel: CancelFlag,
) -> Result<AudioPeakReport, AnalyticsError> {
    let run = |chain: &str, threshold: f64, cancel: CancelFlag| {
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-vn".into(),
            "-sn".into(),
            "-dn".into(),
        ];
        args.extend(selector.audio_filter_args(chain));
        args.extend(["-f".into(), "null".into(), "-".into()]);
        let (stdout, _stderr) = run_command_stdout_and_stderr_capture(ffmpeg_path, &args, cancel)?;
        parse_audio_peak_output(&stdout, threshold).ok_or(AnalyticsError::NoAudioPeakData)
    };
    let mut report = run(
        // p=0: the last window keeps its real length instead of zero padding.
        &format!("asetnsamples=n={PEAK_WINDOW_SAMPLES}:p=0,astats=metadata=1:reset=1,ametadata=print:file=-"),
        clip_threshold_dbfs,
        cancel.clone(),
    )?;
    if let Some(threshold) = true_peak_threshold_dbtp {
        let rate = report.sample_rate.unwrap_or(48_000);
        if rate > 192_000 {
            return Err(AnalyticsError::FfmpegFailed {
                code: None,
                stderr: "True-peak markers support source rates up to 192 kHz.".into(),
            });
        }
        let osr = rate * 4;
        // Like Swift: drop the 64-sample edge context at both ends (×4 after oversampling) and
        // keep file time, so the windows line up with the sample-peak pass even when the audio
        // starts after 0 s.
        let end_trim = report
            .source_samples
            .map(|n| format!(":end_sample={}", (n + 64) * 4))
            .unwrap_or_default();
        let chain = format!(
            "adelay=64S:all=1,apad=pad_len=64,\
             aresample=osr={osr}:osf=dbl:resampler=swr:filter_size=64:phase_shift=10:linear_interp=0:cutoff=0.97,\
             atrim=start_sample=256{end_trim},asettb=1/sr,asetpts=PTS-256,\
             asetnsamples=n={}:p=0,astats=metadata=1:reset=1,ametadata=print:file=-",
            PEAK_WINDOW_SAMPLES * 4
        );
        let oversampled = run(&chain, threshold, cancel)?;
        report.true_peak = Some(AudioTruePeakResult::from_oversampled(&oversampled, threshold, osr));
    }
    Ok(report)
}

/// Runs stereo phase correlation analysis via FFmpeg `aphasemeter` + `ametadata`,
/// and measures real mono fold-down attenuation (`mono_rms - stereo_rms` in dB) when stereo.
pub fn analyze_audio_phase(
    ffmpeg_path: &Path,
    input: &Path,
    warn_threshold: f64,
    cancel: CancelFlag,
) -> Result<AudioPhaseReport, AnalyticsError> {
    analyze_audio_phase_with_selector(
        ffmpeg_path,
        input,
        warn_threshold,
        &LoudnessAudioSelector::Default,
        cancel,
    )
}

/// Phase correlation on a specific stereo stream or a pair of mono streams
/// (Swift `AudioPhaseAnalysisView` "Analyze" picker).
pub fn analyze_audio_phase_with_selector(
    ffmpeg_path: &Path,
    input: &Path,
    warn_threshold: f64,
    selector: &LoudnessAudioSelector,
    cancel: CancelFlag,
) -> Result<AudioPhaseReport, AnalyticsError> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
    ];
    args.extend(selector.audio_filter_args(
        "asetnsamples=n=12000,aphasemeter=video=0,ametadata=print:file=-",
    ));
    args.extend(["-f".into(), "null".into(), "-".into()]);
    let (stdout, _stderr) = run_command_stdout_and_stderr_capture(ffmpeg_path, &args, cancel.clone())?;
    let mut report =
        parse_audio_phase_output(&stdout, warn_threshold).ok_or(AnalyticsError::NoAudioPhaseData)?;

    // One pass over the decoded stereo samples: the whole-source mid/side scope and the
    // measured mono fold-down change (Swift `AudioPhaseSampleCollector`).
    if !cancel.load(Ordering::Relaxed) {
        match accumulate_phase_scope(ffmpeg_path, input, selector, cancel) {
            Ok((mut acc, sample_rate)) if acc.sample_count() > 0 => {
                if let Some(db) = acc.mono_folddown_db() {
                    report.mono_folddown_db = Some(db);
                    report.mono_folddown_measured = true;
                }
                report.scope = Some(acc.scope());
                if let Some(rate) = sample_rate {
                    report.windows = Some(acc.finish_windows(rate));
                }
            }
            Ok(_) => {}
            Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
            Err(_) => {}
        }
    }

    Ok(report)
}

/// Streams the selected program as interleaved f32 stereo from FFmpeg's stdout into a
/// [`PhaseScopeAccumulator`], without buffering the decoded audio. Also returns the
/// program's native sample rate (from FFmpeg's output stream line), which the windows use.
fn accumulate_phase_scope(
    ffmpeg_path: &Path,
    input: &Path,
    selector: &LoudnessAudioSelector,
    cancel: CancelFlag,
) -> Result<(PhaseScopeAccumulator, Option<u32>), AnalyticsError> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-nostats".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
    ];
    args.extend(selector.audio_filter_args("aformat=sample_fmts=flt:channel_layouts=stereo"));
    args.extend(["-c:a".into(), "pcm_f32le".into(), "-f".into(), "f32le".into(), "pipe:1".into()]);
    let mut child = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().ok_or(AnalyticsError::NoAudioPhaseData)?;
    let stderr_reader = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        })
    });
    let mut acc = PhaseScopeAccumulator::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut pending = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AnalyticsError::Cancelled);
        }
        let n = stdout.read(&mut buf[pending..])?;
        if n == 0 {
            break;
        }
        let filled = pending + n;
        let used = acc.push_f32le_stereo(&buf[..filled]);
        buf.copy_within(used..filled, 0);
        pending = filled - used;
    }
    let status = child.wait()?;
    let stderr = stderr_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    if !status.success() {
        return Err(AnalyticsError::FfmpegFailed { code: status.code(), stderr: "Phase scope pass failed.".into() });
    }
    Ok((acc, output_audio_sample_rate(&stderr)))
}

/// The sample rate of FFmpeg's first output audio stream, e.g. `48000` from
/// `Stream #0:0: Audio: pcm_f32le, 48000 Hz, stereo, flt, 3072 kb/s` under `Output #0`.
fn output_audio_sample_rate(stderr: &str) -> Option<u32> {
    let output = &stderr[stderr.find("Output #0")?..];
    output.lines().filter(|l| l.contains("Audio:")).find_map(|line| {
        line.split(',').find_map(|part| {
            part.trim()
                .strip_suffix(" Hz")
                .and_then(|n| n.trim().parse::<u32>().ok())
                .filter(|&n| n > 0)
        })
    })
}

/// Detects black frames, freeze frames, and scene cuts in a single FFmpeg pass
/// (ported from Swift `VideoEventAnalysisService.swift`).
pub fn detect_video_events(
    ffmpeg_path: &Path,
    input: &Path,
    black_min_duration: f64,
    freeze_min_duration: f64,
    scene_threshold: f64,
    cancel: CancelFlag,
) -> Result<VideoEventReport, AnalyticsError> {
    detect_video_events_with_options(
        ffmpeg_path,
        input,
        black_min_duration,
        0.98,
        0.10,
        freeze_min_duration,
        scene_threshold,
        cancel,
    )
}

/// Detects black frames (with configurable `pic_th` and `pix_th`), freeze frames, and scene cuts.
#[allow(clippy::too_many_arguments)]
pub fn detect_video_events_with_options(
    ffmpeg_path: &Path,
    input: &Path,
    black_min_duration: f64,
    picture_black_ratio: f64,
    pixel_threshold: f64,
    freeze_min_duration: f64,
    scene_threshold: f64,
    cancel: CancelFlag,
) -> Result<VideoEventReport, AnalyticsError> {
    detect_video_events_with_thumbnails(
        ffmpeg_path,
        input,
        black_min_duration,
        picture_black_ratio,
        pixel_threshold,
        freeze_min_duration,
        scene_threshold,
        false,
        cancel,
    )
}

/// Reads `cut_00001.jpg`, `cut_00002.jpg`, … in order until one is missing.
fn read_scene_cut_thumbnails(dir: &Path) -> Vec<Vec<u8>> {
    (1..)
        .map_while(|n| std::fs::read(dir.join(format!("cut_{n:05}.jpg"))).ok())
        .collect()
}

/// Scene-cut thumbnail box; the list shows them at 80×45, so this is 2×.
const SCENE_THUMB_W: u32 = 160;
const SCENE_THUMB_H: u32 = 90;

/// Video event detection that can also write a thumbnail per scene cut in the same pass
/// (Swift `VideoEventAnalysisService.sceneCutFilterGraph`). The opening frame is interleaved in
/// so the JPEG muxer always gets a frame; it is dropped afterwards. Thumbnails are kept only if
/// their count matches the detected cuts.
#[allow(clippy::too_many_arguments)]
pub fn detect_video_events_with_thumbnails(
    ffmpeg_path: &Path,
    input: &Path,
    black_min_duration: f64,
    picture_black_ratio: f64,
    pixel_threshold: f64,
    freeze_min_duration: f64,
    scene_threshold: f64,
    thumbnails: bool,
    cancel: CancelFlag,
) -> Result<VideoEventReport, AnalyticsError> {
    let b_dur = black_min_duration.clamp(0.05, 60.0);
    let pic_th = picture_black_ratio.clamp(0.50, 1.0);
    let pix_th = pixel_threshold.clamp(0.01, 0.50);
    let f_dur = freeze_min_duration.clamp(0.1, 60.0);
    let sc_thresh = scene_threshold.clamp(1.0, 100.0);
    let vf = format!(
        "blackdetect=d={b_dur:.2}:pic_th={pic_th:.2}:pix_th={pix_th:.2},freezedetect=n=-60dB:d={f_dur:.2},scdet=t={sc_thresh:.1}"
    );
    let thumb_dir = if thumbnails {
        let dir = std::env::temp_dir()
            .join("amc-scene-cut-thumbnails")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).ok().map(|_| dir)
    } else {
        None
    };
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
    ];
    if let Some(dir) = &thumb_dir {
        args.extend([
            "-filter_complex".into(),
            format!(
                "[0:V:0]{vf},split=3[det][first][marked];\
                 [first]trim=end_frame=1[opening];\
                 [marked]metadata=mode=select:key=lavfi.scd.time[selected];\
                 [opening][selected]interleave=nb_inputs=2,\
                 scale=w='trunc(iw*sar/2)*2':h=ih,setsar=1,\
                 scale=w={SCENE_THUMB_W}:h={SCENE_THUMB_H}:force_original_aspect_ratio=decrease:force_divisible_by=2[thumbs]"
            ),
            "-map".into(),
            "[det]".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
            "-map".into(),
            "[thumbs]".into(),
            "-fps_mode".into(),
            "passthrough".into(),
            "-q:v".into(),
            "4".into(),
            "-f".into(),
            "image2".into(),
            dir.join("cut_%05d.jpg").to_string_lossy().into_owned(),
        ]);
    } else {
        args.extend([
            "-map".into(),
            "0:V:0".into(),
            "-an".into(),
            "-sn".into(),
            "-dn".into(),
            "-vf".into(),
            vf,
            "-f".into(),
            "null".into(),
            "-".into(),
        ]);
    }
    let result = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel);
    let thumbs = thumb_dir.as_deref().map(read_scene_cut_thumbnails).unwrap_or_default();
    if let Some(dir) = &thumb_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    let stderr = result?;
    let mut report = parse_video_events_stderr(&stderr);
    let cuts = report
        .events
        .iter()
        .filter(|e| e.kind == amc_core::VideoEventKind::SceneCut)
        .count();
    // Image 1 is the opening frame; one image per cut follows.
    if thumbs.len() == cuts + 1 {
        report.scene_cut_thumbnails = thumbs.into_iter().skip(1).collect();
    }
    report.minimum_duration = b_dur;
    report.picture_black_ratio = pic_th;
    report.pixel_threshold = pix_th;
    report.scene_threshold = sc_thresh;
    // Timecode display and EDL export use the source's rate and start timecode.
    if let Ok(meta) = amc_metadata::probe_path(input) {
        report.frame_rate = meta
            .video_tracks
            .first()
            .and_then(|v| v.frame_rate)
            .filter(|f| f.is_finite() && *f > 0.0);
        report.start_timecode = meta.start_timecode;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::converter::run_conversion;
    use amc_core::{ExportPreset, FfmpegCommandBuilder, LoudnessTarget, PresetOptions};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn analyzes_loudness_two_pass_normalizes_detects_silence_and_measures_quality() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mp4");

        // Create a 3-second test video with 1s tone + 1s silence + 1s tone
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:duration=1",
                "-filter_complex",
                "[1:a][2:a][3:a]concat=n=3:v=0:a=1[aout]",
                "-map",
                "0:v",
                "-map",
                "[aout]",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        // 1. Measure loudness (Pass 1)
        let loud_cfg = LoudnessConfig::for_target(LoudnessTarget::EbuR128);
        let cancel = Arc::new(AtomicBool::new(false));
        let measured = analyze_loudness(&ffmpeg, &src, &loud_cfg, None, cancel.clone()).unwrap();
        assert!(measured.is_usable_for_two_pass());
        if ffmpeg_supports_filter(&ffmpeg, "ebur128") {
            assert!(
                !measured.timeline.is_empty(),
                "expected EBU R128 loudness timeline samples"
            );
        }

        // 2. Encode with 2-pass loudness normalization
        let norm_out = dir.path().join("normalized.mp4");
        let cmd = FfmpegCommandBuilder::build_with_loudness(
            &src,
            &norm_out,
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            None,
            None,
            Some(&loud_cfg),
            Some(&measured),
            Some((320, 180)),
            Some(3.0),
        )
        .unwrap();
        run_conversion(&ffmpeg, &cmd, cancel.clone(), |_| {}).unwrap();
        assert!(norm_out.exists());

        // Re-measure normalized output to verify loudness moved near -23 LUFS
        let after = analyze_loudness(&ffmpeg, &norm_out, &loud_cfg, None, cancel.clone()).unwrap();
        assert!(
            (after.input_i - -23.0).abs() < 3.0,
            "expected normalized loudness near -23 LUFS, got {}",
            after.input_i
        );

        // 3. Detect silence (should detect the ~1s silent gap around 1.0..2.0s)
        let silences = detect_silence(&ffmpeg, &src, -40.0, 0.5, cancel.clone()).unwrap();
        assert!(
            !silences.is_empty(),
            "expected at least one silence interval"
        );
        assert!(
            silences.iter().any(|s| s.start >= 0.7 && s.start <= 1.3),
            "expected silence near 1.0s, got {silences:?}"
        );

        // 4. Video quality metrics (PSNR + SSIM + XPSNR) between src and norm_out
        let quality =
            measure_video_quality(&ffmpeg, &src, &norm_out, false, cancel.clone()).unwrap();
        assert!(quality.psnr_avg.unwrap_or(0.0) > 25.0);
        assert!(quality.ssim_all.unwrap_or(0.0) > 0.90);
        assert!(
            !quality.frame_samples.is_empty(),
            "expected per-frame quality timeline samples"
        );
        assert!(quality.frame_samples.iter().any(|s| s.psnr.is_some()));
        assert!(quality.frame_samples.iter().any(|s| s.ssim.is_some()));
        if ffmpeg_supports_filter(&ffmpeg, "xpsnr") {
            assert!(quality.xpsnr.unwrap_or(0.0) > 25.0);
        }

        // Regression test: scale=rw:rh must compare distorted vs reference, NOT distorted vs itself!
        let red_clip = dir.path().join("red.mp4");
        let blue_clip = dir.path().join("blue.mp4");
        for (color, dst) in [("red", &red_clip), ("blue", &blue_clip)] {
            let st = Command::new(&ffmpeg)
                .args([
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c={color}:s=64x64:d=0.5:r=12"),
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(dst)
                .status()
                .unwrap();
            assert!(st.success());
        }
        let diff_q = measure_video_quality(&ffmpeg, &red_clip, &blue_clip, false, cancel.clone())
            .unwrap();
        let diff_psnr = diff_q.psnr_avg.expect("expected finite PSNR for red vs blue");
        let diff_ssim = diff_q.ssim_all.expect("expected finite SSIM for red vs blue");
        assert!(
            diff_psnr.is_finite() && diff_psnr < 20.0,
            "red vs blue PSNR must be finite and low (not inf self-compare), got {diff_psnr}"
        );
        assert!(
            diff_ssim < 0.85,
            "red vs blue SSIM must be low (not 1.0 self-compare), got {diff_ssim}"
        );

        // 5. Bitrate, audio peak, stereo phase, and video event analysis
        if let Some(ffprobe) = bins.ffprobe {
            let br = analyze_bitrate(&ffprobe, &src, 1.0, cancel.clone()).unwrap();
            assert!(br.total_packets > 0);
            assert!(br.average_bps > 0);
            assert_eq!(br.packets.len(), br.total_packets);
            assert_eq!(br.buckets.len(), br.duration_secs.ceil() as usize);
            let mut half = br.clone();
            half.set_window(0.5);
            assert_eq!(half.buckets.len(), (br.duration_secs / 0.5).ceil() as usize);
        }
        let peaks = analyze_audio_peaks(&ffmpeg, &src, -0.5, cancel.clone()).unwrap();
        assert!(!peaks.samples.is_empty());
        let phase = analyze_audio_phase(&ffmpeg, &src, 0.0, cancel.clone()).unwrap();
        assert!(phase.sample_count > 0);
        assert!(phase.average_phase > 0.5);
        let events = detect_video_events(&ffmpeg, &src, 0.2, 0.5, 10.0, cancel).unwrap();
        // testsrc2 has moving frames so no error; verify parser completed cleanly
        let _ = events.events.len();
    }

    #[test]
    fn quality_graph_gives_v1_vmaf_its_own_ten_bit_chain() {
        let native = vec!["ssim".to_string(), "psnr".to_string()];
        // Legacy VMAF shares the native chain.
        let g = build_quality_filter_graph(&native, Some(("libvmaf=model=version=vmaf_v0.6.1", false)), true)
            .unwrap();
        assert!(!g.contains("yuv420p10le"), "{g}");
        assert!(g.contains("[nds]split=3"), "{g}");
        assert!(g.contains("[nd3][nr3]libvmaf=model=version=vmaf_v0.6.1"), "{g}");

        // v1 VMAF: both inputs promoted to 10-bit before scaling, native metrics untouched.
        let g = build_quality_filter_graph(&native, Some(("libvmaf=X", true)), false).unwrap();
        assert!(g.contains("[dist_raw]split=2[dist_n][dist_vr]"), "{g}");
        assert!(g.contains("[dist_vr]format=yuv420p10le[dist_v]"), "{g}");
        assert!(g.contains("[ref_vr]format=yuv420p10le[ref_v]"), "{g}");
        assert!(g.contains("[ref_v][vdr]scale=rw:rh:flags=bicubic[vrs]"), "{g}");
        assert!(g.contains("[vdc][vrs]libvmaf=X"), "{g}");
        assert!(g.contains("[nd2][nr2]psnr"), "{g}");

        // VMAF only.
        let g = build_quality_filter_graph(&[], Some(("libvmaf=X", true)), true).unwrap();
        assert!(!g.contains("[dist_n]"), "{g}");
        assert!(g.ends_with("[vds][vrc]libvmaf=X"), "{g}");

        assert!(build_quality_filter_graph(&[], None, true).is_none());
    }

    #[test]
    fn estimated_true_peaks_exceed_sample_peaks_on_intersample_overs() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("fs4.wav");
        // A sine at fs/4 with a 45° phase offset: samples land at ±0.707 of the waveform peak,
        // so the true peak is about 3 dB over the sample peak.
        let ok = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                "aevalsrc=0.9*sin(2*PI*12000*t+PI/4):s=48000:d=1", "-c:a", "pcm_f32le",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let report = analyze_audio_peaks_with_options(
            &ffmpeg, &src, -1.0, &LoudnessAudioSelector::Default, Some(-1.0), cancel,
        )
        .unwrap();
        assert_eq!(report.sample_rate, Some(48_000));
        assert_eq!(report.channels.len(), 1);
        let tp = report.true_peak.clone().expect("true-peak pass ran");
        assert_eq!(tp.measurement_sample_rate, 192_000);
        assert!(report.max_peak_dbfs < -3.0, "sample peak {}", report.max_peak_dbfs);
        assert!(tp.max_dbtp > report.max_peak_dbfs + 2.0, "true peak {} vs {}", tp.max_dbtp, report.max_peak_dbfs);
        assert!(report.clipped_intervals.is_empty(), "no sample peak reaches -1 dBFS");
        assert!(!tp.intervals.is_empty(), "the true peak (about -0.9 dBTP) reaches -1 dBTP");
        assert!((report.duration_secs.unwrap() - 1.0).abs() < 1e-6, "unpadded last window");
        assert_eq!(tp.window_source_samples, Some(PEAK_WINDOW_SAMPLES as usize));
        assert_eq!(tp.channel_intervals.len(), 1, "one merged run on channel 1");
        assert!((tp.channel_intervals[0].end_secs - 1.0).abs() < 1e-3);

        let json = amc_core::audio_peak_report_json(
            &report, amc_core::AnalysisPresentation::Track(0), 6.0, "fs4.wav", 0,
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schemaVersion"], 3);
        assert_eq!(v["result"]["truePeaks"]["sourceSampleRate"], 48_000);
    }

    #[test]
    fn true_peak_windows_keep_file_time_when_audio_starts_late() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("delayed.mov");
        // Video from 0 s, a loud 3 s tone from 1 s.
        let ok = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=black:s=64x64:r=25:d=4",
                "-itsoffset", "1.0", "-f", "lavfi", "-i", "sine=f=1000:sample_rate=48000:duration=3",
                "-map", "0:v", "-map", "1:a", "-af", "volume=6", "-c:v", "mpeg4", "-c:a", "pcm_s16le",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        if !ok {
            return; // no mpeg4 encoder in this FFmpeg build
        }
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let report = analyze_audio_peaks_with_options(
            &ffmpeg, &src, -6.0, &LoudnessAudioSelector::Default, Some(-6.0), cancel,
        )
        .unwrap();
        let sample_run = report.channel_intervals.first().expect("sample-peak run").clone();
        let tp = report.true_peak.clone().expect("true-peak pass ran");
        let tp_run = tp.channel_intervals.first().expect("true-peak run");
        assert!((sample_run.start_secs - 1.0).abs() < 1e-3, "sample run {sample_run:?}");
        assert!((tp_run.start_secs - sample_run.start_secs).abs() < 1e-3, "true-peak run {tp_run:?}");
        assert!((tp_run.end_secs - sample_run.end_secs).abs() < 1e-3, "no padded tail: {tp_run:?}");
    }

    #[test]
    fn loudness_reports_sample_peak_and_rms_over_time() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tone_then_silence.wav");
        // One second of a half-scale sine, then one second of silence.
        let ok = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                "aevalsrc=if(lt(t\\,1)\\,0.5*sin(2*PI*1000*t)\\,0):s=48000:d=2", "-c:a", "pcm_f32le",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let m = analyze_loudness(&ffmpeg, &src, &LoudnessConfig::default(), None, cancel).unwrap();
        if m.timeline.is_empty() {
            return; // FFmpeg without ebur128: no per-window readings.
        }
        assert_eq!(m.levels.len(), 20, "one reading per 100 ms");
        let tone = &m.levels[3];
        let peak = tone.peak_dbfs.expect("tone peak");
        let rms = tone.rms_dbfs.expect("tone RMS");
        assert!((peak + 6.02).abs() < 0.2, "peak {peak}");
        assert!((rms + 9.03).abs() < 0.2, "rms {rms}");
        let quiet = &m.levels[15];
        assert!((quiet.time_secs - 1.5).abs() < 1e-6);
        assert_eq!(quiet.peak_dbfs, None);
        assert_eq!(quiet.rms_dbfs, None);

        assert_eq!(m.readings.len(), 20);
        assert!(m.readings[5].momentary_lufs.is_some(), "tone is above the gate");
        assert_eq!(m.readings[19].momentary_lufs, None, "silence is below the gate");
        let json = amc_core::loudness_report_json(
            &[(amc_core::AnalysisPresentation::Track(0), &m)], "tone_then_silence.wav", 0,
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["results"][0]["samples"].as_array().unwrap().len(), 20);
    }

    #[test]
    fn reads_output_sample_rate_from_ffmpeg_stream_lines() {
        let stderr = "Input #0, wav, from 'a.wav':\n  Stream #0:0: Audio: pcm_s24le, 96000 Hz, stereo\n\
                      Output #0, f32le, to 'pipe:1':\n  Stream #0:0: Audio: pcm_f32le, 44100 Hz, stereo, flt, 2822 kb/s\n";
        assert_eq!(output_audio_sample_rate(stderr), Some(44_100));
        assert_eq!(output_audio_sample_rate("no streams"), None);
    }

    #[test]
    fn phase_scope_separates_matching_and_inverted_channels() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        for (name, right, expect_folddown) in [("same.wav", "0.5*sin(2*PI*440*t)", 0.0), ("inverted.wav", "-0.5*sin(2*PI*440*t)", f64::NEG_INFINITY)] {
            let src = dir.path().join(name);
            let expr = format!("aevalsrc=0.5*sin(2*PI*440*t)|{right}:s=48000:d=1");
            let ok = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &expr, "-c:a", "pcm_f32le"])
                .arg(&src)
                .status()
                .unwrap()
                .success();
            assert!(ok);
            let report = analyze_audio_phase_with_selector(
                &ffmpeg, &src, 0.0, &LoudnessAudioSelector::Default, cancel.clone(),
            )
            .unwrap();
            let windows = report.windows.clone().expect("windows for the JSON export");
            assert_eq!(windows.sample_rate, 48_000);
            assert_eq!(windows.windows.len(), 10, "{name}: ten 100 ms windows");
            assert!(amc_core::audio_phase_report_json(
                &report, amc_core::AnalysisPresentation::Track(0), name, 0,
            )
            .is_ok());
            let scope = report.scope.expect("sample pass ran");
            assert_eq!(scope.bins.iter().sum::<u64>(), 48_000, "{name}: every sample binned");
            assert_eq!(scope.clipped_samples, 0);
            let centre_column: u64 = (0..33).map(|row| scope.bins[row * 33 + 16]).sum();
            let centre_row: u64 = scope.bins[16 * 33..17 * 33].iter().sum();
            if expect_folddown == 0.0 {
                assert_eq!(centre_column, 48_000, "matching channels form a vertical line");
                assert!(report.mono_folddown_db.unwrap().abs() < 1e-6);
            } else {
                assert_eq!(centre_row, 48_000, "opposite polarity forms a horizontal line");
                assert!(report.mono_folddown_measured);
                assert!(report.mono_folddown_db.unwrap() < -60.0 || report.mono_folddown_db == Some(f64::NEG_INFINITY));
            }
        }
    }

    #[test]
    fn scene_cuts_get_one_thumbnail_each() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cuts.mkv");
        // Black, white, gray for one second each: two hard cuts.
        let ok = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=black:s=320x180:r=25:d=1",
                "-f", "lavfi", "-i", "color=c=white:s=320x180:r=25:d=1",
                "-f", "lavfi", "-i", "color=c=gray:s=320x180:r=25:d=1",
                "-filter_complex", "[0][1][2]concat=n=3:v=1:a=0",
                "-c:v", "ffv1",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let report = detect_video_events_with_thumbnails(
            &ffmpeg, &src, 0.5, 0.98, 0.10, 2.0, 10.0, true, cancel.clone(),
        )
        .unwrap();
        let cuts = report
            .events
            .iter()
            .filter(|e| e.kind == amc_core::VideoEventKind::SceneCut)
            .count();
        assert_eq!(cuts, 2, "events: {:?}", report.events);
        assert_eq!(report.scene_cut_thumbnails.len(), 2);
        assert!(report.scene_cut_thumbnails.iter().all(|jpg| jpg.starts_with(&[0xFF, 0xD8])));

        let plain = detect_video_events_with_options(&ffmpeg, &src, 0.5, 0.98, 0.10, 2.0, 10.0, cancel)
            .unwrap();
        assert!(plain.scene_cut_thumbnails.is_empty());
        assert_eq!(plain.events.len(), report.events.len());
    }

    #[test]
    fn audio_selector_validates_tracks_and_builds_filter_args() {
        let channels = [Some(2), Some(1), Some(1), None];
        assert!(LoudnessAudioSelector::Default.is_valid_for(&channels));
        assert!(!LoudnessAudioSelector::Default.is_valid_for(&[]));
        assert!(LoudnessAudioSelector::StreamIndex(3).is_valid_for(&channels));
        assert!(!LoudnessAudioSelector::StreamIndex(4).is_valid_for(&channels));
        assert!(LoudnessAudioSelector::MonoPair(1, 2).is_valid_for(&channels));
        assert!(!LoudnessAudioSelector::MonoPair(1, 1).is_valid_for(&channels), "distinct tracks");
        assert!(!LoudnessAudioSelector::MonoPair(0, 1).is_valid_for(&channels), "stereo is not mono");
        assert!(!LoudnessAudioSelector::Surround51([1, 2, 1, 2, 1, 2]).is_valid_for(&channels));
        let six_mono = [Some(1); 6];
        assert!(LoudnessAudioSelector::Surround51([0, 1, 2, 3, 4, 5]).is_valid_for(&six_mono));

        assert_eq!(
            LoudnessAudioSelector::Default.audio_filter_args("silencedetect"),
            vec!["-af".to_string(), "silencedetect".to_string()]
        );
        assert_eq!(
            LoudnessAudioSelector::StreamIndex(2).audio_filter_args("astats"),
            vec!["-filter_complex", "[0:a:2]astats[aout]", "-map", "[aout]"]
        );
        assert_eq!(
            LoudnessAudioSelector::MonoPair(0, 3).audio_filter_args("aphasemeter"),
            vec![
                "-filter_complex",
                "[0:a:0][0:a:3]amerge=inputs=2[sel];[sel]aphasemeter[aout]",
                "-map",
                "[aout]"
            ]
        );
        assert_eq!(LoudnessAudioSelector::MonoPair(0, 3).short_label(), "A1 + A4");

        let mut channels = vec![Some(2)];
        channels.extend([Some(1); 7]);
        let presets = LoudnessAudioSelector::presets(&channels);
        assert_eq!(presets.len(), 8 + 3 + 2);
        assert_eq!(presets[0], LoudnessAudioSelector::StreamIndex(0));
        assert_eq!(presets[8], LoudnessAudioSelector::MonoPair(1, 2));
        assert_eq!(presets[10], LoudnessAudioSelector::MonoPair(5, 6));
        assert_eq!(presets[11], LoudnessAudioSelector::Surround51([1, 2, 3, 4, 5, 6]));
        assert_eq!(presets[12], LoudnessAudioSelector::Surround51([1, 2, 3, 6, 4, 5]));
    }

    #[test]
    fn audio_analyses_read_the_selected_track_or_pair() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("mono3.mov");
        // A1: tone for 3 s; A2: silent; A3: the same tone as A1.
        let ok = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "sine=f=440:d=3",
                "-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono:d=3",
                "-f", "lavfi", "-i", "sine=f=440:d=3",
                "-map", "0", "-map", "1", "-map", "2", "-t", "3", "-c:a", "pcm_s16le",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));

        let tone = detect_silence_with_selector(
            &ffmpeg, &src, -50.0, 0.5, &LoudnessAudioSelector::StreamIndex(0), cancel.clone(),
        )
        .unwrap();
        assert!(tone.is_empty(), "A1 has no silence: {tone:?}");
        let silent = detect_silence_with_selector(
            &ffmpeg, &src, -50.0, 0.5, &LoudnessAudioSelector::StreamIndex(1), cancel.clone(),
        )
        .unwrap();
        assert!(!silent.is_empty(), "A2 is silent");

        let peaks = analyze_audio_peaks_with_selector(
            &ffmpeg, &src, -0.5, &LoudnessAudioSelector::StreamIndex(1), cancel.clone(),
        );
        assert!(peaks.map_or(true, |p| p.max_peak_dbfs < -80.0), "A2 peaks stay silent");

        // Identical mono tracks as a pair are fully correlated.
        let phase = analyze_audio_phase_with_selector(
            &ffmpeg, &src, 0.0, &LoudnessAudioSelector::MonoPair(0, 2), cancel,
        )
        .unwrap();
        assert!(phase.average_phase > 0.95, "identical pair correlates: {}", phase.average_phase);
    }

    #[test]
    fn vmaf_spec_escapes_cambi_bit_depth_inside_model_option() {
        let spec = vmaf_filter_spec(VmafModel::V1_0_16, Some(10), None);
        assert_eq!(spec, "libvmaf=model=version=vmaf_v1.0.16_3d0h\\\\:cambi.enc_bitdepth=10");
        // Legacy models and out-of-range depths get no CAMBI option.
        assert_eq!(vmaf_filter_spec(VmafModel::V0_6_1, Some(10), None), "libvmaf=model=version=vmaf_v0.6.1");
        assert_eq!(
            vmaf_filter_spec(VmafModel::V1_0_16Phone, Some(32), None),
            "libvmaf=model=version=vmaf_v1.0.16_5d0h"
        );
    }

    #[test]
    fn trimmed_encode_is_compared_against_matching_source_frames() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mkv");
        let enc = dir.path().join("enc.mkv");
        let ok = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                "testsrc2=size=640x360:rate=25:duration=4", "-c:v", "ffv1",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        // Encode seconds 1.0–3.0 of the source (the "trim").
        let ok = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-ss", "1", "-t", "2", "-i"])
            .arg(&src)
            .args(["-c:v", "ffv1"])
            .arg(&enc)
            .status()
            .unwrap()
            .success();
        assert!(ok);

        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let base = QualityMetricsSelection {
            psnr: true,
            xpsnr: false,
            ssim: false,
            vmaf: false,
            ssimulacra2: false,
            ..Default::default()
        };
        let untrimmed =
            measure_video_quality_with_selection(&ffmpeg, None, &src, &enc, base.clone(), cancel.clone())
                .unwrap();
        let trimmed = measure_video_quality_with_selection(
            &ffmpeg,
            None,
            &src,
            &enc,
            QualityMetricsSelection {
                source_range: QualitySourceRange::from_trim(Some(1.0), Some(3.0)),
                ..base
            },
            cancel.clone(),
        )
        .unwrap();
        let wrong = untrimmed.psnr_avg.unwrap();
        let right = trimmed.psnr_avg.unwrap();
        assert!(right.is_infinite() || right > 60.0, "trimmed lossless compare should match, got {right}");
        assert!(wrong < 30.0, "untrimmed compare should be misaligned, got {wrong}");
        let cmp = trimmed.comparison.unwrap();
        assert_eq!(cmp.source_range.start, 1.0);
        assert_eq!(cmp.source_range.end, Some(3.0));
        // Untrimmed: source (4 s) vs encode (2 s) durations differ.
        let warnings = untrimmed.comparison.unwrap().warnings;
        assert!(warnings.iter().any(|w| w.contains("encoded duration differ")), "{warnings:?}");

        if ffmpeg_supports_filter(&ffmpeg, "libvmaf") {
            let with_vmaf = measure_video_quality_with_selection(
                &ffmpeg,
                None,
                &src,
                &enc,
                QualityMetricsSelection {
                    vmaf: true,
                    vmaf_model: VmafModel::V1_0_16,
                    source_range: QualitySourceRange::from_trim(Some(1.0), Some(3.0)),
                    ..base
                },
                cancel,
            )
            .unwrap();
            assert!(with_vmaf.psnr_avg.is_some());
            let vmaf = with_vmaf.vmaf.expect("VMAF score");
            assert!(vmaf > 90.0, "lossless trimmed VMAF should be high, got {vmaf}");
            assert!(with_vmaf.frame_samples.iter().any(|s| s.vmaf.is_some()));
            assert!(with_vmaf.comparison.unwrap().vmaf_model.is_some());
        }
    }
}

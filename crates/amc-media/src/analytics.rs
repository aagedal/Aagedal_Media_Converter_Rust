use crate::converter::CancelFlag;
use amc_core::{
    AudioPeakReport, AudioPhaseReport, BitrateAnalysisReport, LoudnessConfig, LoudnessMeasurement,
    QualityFrameSample, SilenceInterval, TrimPlan, VideoEventReport, VideoQualityMetrics,
    downsample_quality_frames, escape_ffmpeg_filter_path, parse_audio_peak_output,
    parse_audio_phase_output, parse_ebur128_timeline_stderr,
    parse_loudnorm_json, parse_psnr_details_stderr, parse_psnr_stats_file,
    parse_silencedetect_stderr,
    parse_ssim_stats_file, parse_ssim_stderr, parse_ssimulacra2_score, parse_video_events_stderr,
    parse_vmaf_json_frames, parse_vmaf_stderr, parse_xpsnr_stderr, summarize_ssimulacra2_scores,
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
            "{sel_prefix}{sel_label}asplit=2[ln][eb];[ln]{}[o1];[eb]ebur128=peak=true[o2]",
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
    }
    Ok(measured)
}

/// Detects silent intervals using FFmpeg's `silencedetect` audio filter.
pub fn detect_silence(
    ffmpeg_path: &Path,
    input: &Path,
    noise_db: f64,
    min_duration_secs: f64,
    cancel: CancelFlag,
) -> Result<Vec<SilenceInterval>, AnalyticsError> {
    let noise_db = noise_db.clamp(-90.0, -5.0);
    let min_dur = min_duration_secs.clamp(0.05, 60.0);
    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-af".into(),
        format!("silencedetect=noise={noise_db:.1}dB:d={min_dur:.2}"),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Optional libvmaf model version string (e.g. `"vmaf_v0.6.1"`, `"vmaf_4k_v0.6.1"`).
    pub vmaf_model: Option<String>,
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
            vmaf_model: None,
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
            ssimulacra2_max_frames: ssimulacra2_max_frames.clamp(1, 120),
            compare_at_source_res: true,
            vmaf_model: None,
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

/// Measures only the metrics enabled in `selection`, respecting user toggles for PSNR, XPSNR,
/// SSIM, VMAF, and SSIMULACRA2.
pub fn measure_video_quality_with_selection(
    ffmpeg_path: &Path,
    ssimulacra2_path: Option<&Path>,
    reference: &Path,
    distorted: &Path,
    selection: QualityMetricsSelection,
    cancel: CancelFlag,
) -> Result<VideoQualityMetrics, AnalyticsError> {
    let use_vmaf = selection.vmaf && ffmpeg_supports_filter(ffmpeg_path, "libvmaf");
    let use_xpsnr = selection.xpsnr && ffmpeg_supports_filter(ffmpeg_path, "xpsnr");

    let stats_dir = tempfile::tempdir().ok();
    let psnr_stats_path = stats_dir.as_ref().map(|d| d.path().join("psnr.log"));
    let ssim_stats_path = stats_dir.as_ref().map(|d| d.path().join("ssim.log"));
    let vmaf_json_path = stats_dir.as_ref().map(|d| d.path().join("vmaf.json"));

    let mut branches: Vec<String> = Vec::new();
    if selection.ssim {
        if let Some(p) = &ssim_stats_path {
            branches.push(format!(
                "ssim=stats_file={}",
                escape_ffmpeg_filter_path(&p.to_string_lossy())
            ));
        } else {
            branches.push("ssim".to_string());
        }
    }
    if selection.psnr {
        if let Some(p) = &psnr_stats_path {
            branches.push(format!(
                "psnr=stats_file={}",
                escape_ffmpeg_filter_path(&p.to_string_lossy())
            ));
        } else {
            branches.push("psnr".to_string());
        }
    }
    if use_xpsnr {
        branches.push("xpsnr".to_string());
    }
    if use_vmaf {
        let model_opt = selection
            .vmaf_model
            .as_deref()
            .map(str::trim)
            .filter(|m| {
                !m.is_empty()
                    && *m != "auto"
                    && *m != "default"
                    && m.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            });
        let mut opts: Vec<String> = Vec::new();
        if let Some(m) = model_opt {
            opts.push(format!("model=version={m}"));
        }
        if let Some(p) = &vmaf_json_path {
            opts.push("log_fmt=json".to_string());
            opts.push(format!(
                "log_path={}",
                escape_ffmpeg_filter_path(&p.to_string_lossy())
            ));
        }
        if opts.is_empty() {
            branches.push("libvmaf".to_string());
        } else {
            branches.push(format!("libvmaf={}", opts.join(":")));
        }
    }

    let mut metrics = VideoQualityMetrics::default();

    if !branches.is_empty() {
        let count = branches.len();
        let (scale_stage, d_in, r_in) = if selection.compare_at_source_res {
            (
                "[ref_raw]split=2[ref_scale][ref_cmp];[dist_raw][ref_scale]scale=rw:rh:flags=bicubic[dist_s]",
                "[dist_s]",
                "[ref_cmp]",
            )
        } else {
            (
                "[dist_raw]split=2[dist_scale][dist_cmp];[ref_raw][dist_scale]scale=rw:rh:flags=bicubic[ref_s]",
                "[dist_cmp]",
                "[ref_s]",
            )
        };
        let graph = if count == 1 {
            let f = &branches[0];
            format!(
                "[0:v]settb=AVTB,setpts=PTS-STARTPTS[dist_raw];\
                 [1:v]settb=AVTB,setpts=PTS-STARTPTS[ref_raw];\
                 {scale_stage};\
                 {d_in}{r_in}{f}"
            )
        } else {
            let d_outs: String = (1..=count).map(|i| format!("[d{i}]")).collect();
            let r_outs: String = (1..=count).map(|i| format!("[r{i}]")).collect();
            let filters: String = branches
                .iter()
                .enumerate()
                .map(|(idx, f)| format!("[d{}][r{}]{f}", idx + 1, idx + 1))
                .collect::<Vec<_>>()
                .join(";");
            format!(
                "[0:v]settb=AVTB,setpts=PTS-STARTPTS[dist_raw];\
                 [1:v]settb=AVTB,setpts=PTS-STARTPTS[ref_raw];\
                 {scale_stage};\
                 {d_in}split={count}{d_outs};\
                 {r_in}split={count}{r_outs};\
                 {filters}"
            )
        };

        let args: Vec<String> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-i".into(),
            distorted.to_string_lossy().into_owned(),
            "-i".into(),
            reference.to_string_lossy().into_owned(),
            "-lavfi".into(),
            graph,
            "-f".into(),
            "null".into(),
            "-".into(),
        ];

        let stderr = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel.clone())?;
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
        metrics.vmaf = if use_vmaf {
            parse_vmaf_stderr(&stderr)
        } else {
            None
        };
        metrics.xpsnr = if use_xpsnr {
            parse_xpsnr_stderr(&stderr)
        } else {
            None
        };

        // Parse per-frame quality timelines for Quality Inspection chart
        let ref_fps = amc_metadata::probe_path(reference)
            .ok()
            .and_then(|m| m.video_tracks.first().and_then(|v| v.frame_rate))
            .filter(|fps| fps.is_finite() && *fps > 0.0);
        let mut by_frame: std::collections::BTreeMap<usize, QualityFrameSample> =
            std::collections::BTreeMap::new();
        if let Some(p) = &psnr_stats_path
            && let Ok(txt) = std::fs::read_to_string(p)
        {
            for (idx, val) in parse_psnr_stats_file(&txt) {
                let entry = by_frame.entry(idx).or_insert(QualityFrameSample {
                    frame_index: idx,
                    time_secs: ref_fps.map(|fps| idx as f64 / fps),
                    psnr: None,
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                });
                entry.psnr = Some(val);
            }
        }
        if let Some(p) = &ssim_stats_path
            && let Ok(txt) = std::fs::read_to_string(p)
        {
            for (idx, val) in parse_ssim_stats_file(&txt) {
                let entry = by_frame.entry(idx).or_insert(QualityFrameSample {
                    frame_index: idx,
                    time_secs: ref_fps.map(|fps| idx as f64 / fps),
                    psnr: None,
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                });
                entry.ssim = Some(val);
            }
        }
        if let Some(p) = &vmaf_json_path
            && let Ok(txt) = std::fs::read_to_string(p)
        {
            for (idx, val) in parse_vmaf_json_frames(&txt) {
                let entry = by_frame.entry(idx).or_insert(QualityFrameSample {
                    frame_index: idx,
                    time_secs: ref_fps.map(|fps| idx as f64 / fps),
                    psnr: None,
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                });
                entry.vmaf = Some(val);
            }
        }
        if !by_frame.is_empty() {
            let raw_samples: Vec<QualityFrameSample> = by_frame.into_values().collect();
            metrics.frame_samples = downsample_quality_frames(&raw_samples, 240);
        }
    }

    if selection.ssimulacra2 && let Some(s2_bin) = ssimulacra2_path {
        match measure_ssimulacra2_frames(
            ffmpeg_path,
            s2_bin,
            reference,
            distorted,
            selection.ssimulacra2_max_frames.clamp(1, 120),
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
                        let dur = amc_metadata::probe_path(reference)
                            .ok()
                            .and_then(|m| m.duration_secs)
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
        return Err(AnalyticsError::NoQualityData);
    }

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
    if cancel.load(Ordering::Relaxed) {
        return Err(AnalyticsError::Cancelled);
    }
    let dir = tempfile::tempdir()?;
    let ref_pattern = dir.path().join("ref_%04d.png");
    let dist_pattern = dir.path().join("dist_%04d.png");

    // Distribute sampled frames evenly across the full clip duration (fallback to 1 fps if unknown).
    let sample_fps_expr = amc_metadata::probe_path(reference)
        .ok()
        .and_then(|m| m.duration_secs)
        .filter(|&d| d.is_finite() && d > max_frames as f64)
        .map(|d| format!("{max_frames}/{d:.3}"))
        .unwrap_or_else(|| "1".to_string());
    let graph = format!(
        "[0:v]setpts=PTS-STARTPTS,fps={sample_fps_expr}[dist_raw];\
         [1:v]setpts=PTS-STARTPTS,fps={sample_fps_expr},split=2[ref_scale][ref_out];\
         [dist_raw][ref_scale]scale=rw:rh:flags=bicubic[dist_s]"
    );
    let args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        distorted.to_string_lossy().into_owned(),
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
    ];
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
    analyze_bitrate_stream(ffprobe_path, input, "v:0", bucket_secs, cancel)
}

/// Runs packet-level bitrate analysis for an arbitrary ffprobe stream selector (e.g. `"v:0"` or `"a:0"`),
/// streaming CSV packets line-by-line in O(buckets) RAM instead of buffering multi-hundred-MB JSON DOMs.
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
    let bucket_dur = bucket_secs.clamp(0.1, 60.0);
    let args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-select_streams".into(),
        stream_selector.into(),
        "-show_packets".into(),
        "-show_entries".into(),
        "packet=pts_time,dts_time,size,flags".into(),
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

    let mut packet_entries: Vec<(f64, u64, bool)> = Vec::new();
    let mut min_t = f64::INFINITY;
    let mut max_t = f64::NEG_INFINITY;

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
            if t < min_t {
                min_t = t;
            }
            if t > max_t {
                max_t = t;
            }
            packet_entries.push((t, sz, is_key));
        }
    }

    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
    }
    let status = child.wait()?;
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
    if packet_entries.is_empty() || !min_t.is_finite() {
        return Err(AnalyticsError::NoBitrateData);
    }

    let origin = min_t;
    let span = (max_t - origin).max(bucket_dur);
    let num_buckets = ((span / bucket_dur).ceil() as usize).clamp(1, 20_000);
    let effective_bucket_dur = (span / num_buckets as f64).max(bucket_dur);
    let mut bucket_bytes = vec![0u64; num_buckets];
    let mut bucket_keys = vec![0u32; num_buckets];
    let mut keyframe_times: Vec<f64> = Vec::new();
    let mut total_bytes = 0u64;

    for &(t, sz, is_key) in &packet_entries {
        total_bytes = total_bytes.saturating_add(sz);
        let rel = (t - origin).max(0.0);
        let idx = ((rel / effective_bucket_dur).floor() as usize).min(num_buckets - 1);
        bucket_bytes[idx] = bucket_bytes[idx].saturating_add(sz);
        if is_key {
            bucket_keys[idx] += 1;
            keyframe_times.push(t);
        }
    }

    let buckets: Vec<amc_core::BitrateBucket> = bucket_bytes
        .iter()
        .enumerate()
        .map(|(i, &bytes)| {
            let start_secs = i as f64 * effective_bucket_dur;
            let bps = ((bytes as f64 * 8.0) / effective_bucket_dur).round() as u64;
            amc_core::BitrateBucket {
                start_secs,
                duration_secs: effective_bucket_dur,
                bitrate_bps: bps,
                keyframe_count: bucket_keys[i],
            }
        })
        .collect();

    let average_bps = ((total_bytes as f64 * 8.0) / span).round() as u64;
    let min_bps = buckets
        .iter()
        .map(|b| b.bitrate_bps)
        .filter(|&b| b > 0)
        .min()
        .unwrap_or(0);
    let max_bps = buckets.iter().map(|b| b.bitrate_bps).max().unwrap_or(0);
    let average_gop_secs = if keyframe_times.len() >= 2 {
        let mut diffs = 0.0f64;
        let mut count = 0usize;
        for pair in keyframe_times.windows(2) {
            let d = pair[1] - pair[0];
            if d > 0.0 {
                diffs += d;
                count += 1;
            }
        }
        (count > 0).then(|| diffs / count as f64)
    } else {
        None
    };

    Ok(BitrateAnalysisReport {
        duration_secs: span,
        average_bps,
        min_bps,
        max_bps,
        total_packets: packet_entries.len(),
        total_keyframes: keyframe_times.len(),
        average_gop_secs,
        buckets,
    })
}

/// Runs windowed audio peak & RMS analysis via FFmpeg `astats` + `ametadata`
/// (ported from Swift `AudioPeakAnalysisService.swift`).
pub fn analyze_audio_peaks(
    ffmpeg_path: &Path,
    input: &Path,
    clip_threshold_dbfs: f64,
    cancel: CancelFlag,
) -> Result<AudioPeakReport, AnalyticsError> {
    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-af".into(),
        "asetnsamples=n=12000,astats=metadata=1:reset=1,ametadata=print:file=-".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];
    let (stdout, _stderr) = run_command_stdout_and_stderr_capture(ffmpeg_path, &args, cancel)?;
    parse_audio_peak_output(&stdout, clip_threshold_dbfs).ok_or(AnalyticsError::NoAudioPeakData)
}

/// Runs stereo phase correlation analysis via FFmpeg `aphasemeter` + `ametadata`,
/// and measures real mono fold-down attenuation (`mono_rms - stereo_rms` in dB) when stereo.
pub fn analyze_audio_phase(
    ffmpeg_path: &Path,
    input: &Path,
    warn_threshold: f64,
    cancel: CancelFlag,
) -> Result<AudioPhaseReport, AnalyticsError> {
    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-af".into(),
        "asetnsamples=n=12000,aphasemeter=video=0,ametadata=print:file=-".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];
    let (stdout, _stderr) = run_command_stdout_and_stderr_capture(ffmpeg_path, &args, cancel.clone())?;
    let mut report =
        parse_audio_phase_output(&stdout, warn_threshold).ok_or(AnalyticsError::NoAudioPhaseData)?;

    // Measure actual mono fold-down level change by comparing stereo integrated volume vs
    // equal-gain L+R mono fold-down (`pan=mono|c0=0.5*c0+0.5*c1`) via `volumedetect`.
    if !cancel.load(Ordering::Relaxed) {
        let fold_args: Vec<String> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-vn".into(),
            "-sn".into(),
            "-dn".into(),
            "-filter_complex".into(),
            "[0:a]asplit=2[st][mo];[st]volumedetect[o1];[mo]pan=mono|c0=0.5*c0+0.5*c1,volumedetect[o2]"
                .into(),
            "-map".into(),
            "[o1]".into(),
            "-map".into(),
            "[o2]".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ];
        match run_ffmpeg_stderr_capture(ffmpeg_path, &fold_args, cancel) {
            Ok(fold_stderr) => {
                let means: Vec<f64> = fold_stderr
                    .lines()
                    .filter_map(|line| {
                        let rest = line.split("mean_volume:").nth(1)?;
                        let num = rest.split_whitespace().next()?;
                        num.parse::<f64>().ok().filter(|v| v.is_finite())
                    })
                    .collect();
                if means.len() >= 2 {
                    report.mono_folddown_db = Some(means[1] - means[0]);
                    report.mono_folddown_measured = true;
                }
            }
            Err(AnalyticsError::Cancelled) => return Err(AnalyticsError::Cancelled),
            Err(_) => {}
        }
    }

    Ok(report)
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
    let b_dur = black_min_duration.clamp(0.05, 60.0);
    let pic_th = picture_black_ratio.clamp(0.50, 1.0);
    let pix_th = pixel_threshold.clamp(0.01, 0.50);
    let f_dur = freeze_min_duration.clamp(0.1, 60.0);
    let sc_thresh = scene_threshold.clamp(1.0, 100.0);
    let vf = format!(
        "blackdetect=d={b_dur:.2}:pic_th={pic_th:.2}:pix_th={pix_th:.2},freezedetect=n=-60dB:d={f_dur:.2},scdet=t={sc_thresh:.1}"
    );
    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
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
    ];
    let stderr = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel)?;
    let mut report = parse_video_events_stderr(&stderr);
    report.minimum_duration = b_dur;
    report.picture_black_ratio = pic_th;
    report.pixel_threshold = pix_th;
    report.scene_threshold = sc_thresh;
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
}

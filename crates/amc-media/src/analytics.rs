use crate::converter::CancelFlag;
use amc_core::{
    LoudnessConfig, LoudnessMeasurement, SilenceInterval, TrimPlan, VideoQualityMetrics,
    parse_loudnorm_json, parse_psnr_stderr, parse_silencedetect_stderr, parse_ssim_stderr,
    parse_vmaf_stderr,
};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
}

/// Checks whether the given FFmpeg binary supports a named filter (e.g. `libvmaf`, `loudnorm`).
pub fn ffmpeg_supports_filter(ffmpeg_path: &Path, filter_name: &str) -> bool {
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
    text.lines().any(|line| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|name| name == filter_name)
    })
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

    let child_id = child.id();
    let cancel_watch = Arc::clone(&cancel);
    let finished = Arc::new(AtomicBool::new(false));
    let finished_watch = Arc::clone(&finished);

    let watchdog = thread::spawn(move || {
        while !finished_watch.load(Ordering::Relaxed) {
            if cancel_watch.load(Ordering::Relaxed) {
                terminate_pid(child_id);
                break;
            }
            thread::sleep(std::time::Duration::from_millis(60));
        }
    });

    let status = child.wait()?;
    finished.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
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

    args.extend([
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-af".into(),
        config.to_measure_filter(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);

    let stderr = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel)?;
    parse_loudnorm_json(&stderr).ok_or(AnalyticsError::NoLoudnessData)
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

/// Measures PSNR, SSIM, and (optionally) VMAF between a `reference` (source) video and a
/// `distorted` (encoded output) video in a single FFmpeg pass, automatically scaling
/// `distorted` to match `reference` dimensions via `scale2ref`.
pub fn measure_video_quality(
    ffmpeg_path: &Path,
    reference: &Path,
    distorted: &Path,
    include_vmaf: bool,
    cancel: CancelFlag,
) -> Result<VideoQualityMetrics, AnalyticsError> {
    let use_vmaf = include_vmaf && ffmpeg_supports_filter(ffmpeg_path, "libvmaf");
    let graph = if use_vmaf {
        "[0:v]setpts=PTS-STARTPTS[dist_raw];\
         [1:v]setpts=PTS-STARTPTS[ref_raw];\
         [dist_raw][ref_raw]scale2ref=flags=bicubic[dist_s][ref_s];\
         [dist_s]split=3[d1][d2][d3];\
         [ref_s]split=3[r1][r2][r3];\
         [d1][r1]ssim;[d2][r2]psnr;[d3][r3]libvmaf"
    } else {
        "[0:v]setpts=PTS-STARTPTS[dist_raw];\
         [1:v]setpts=PTS-STARTPTS[ref_raw];\
         [dist_raw][ref_raw]scale2ref=flags=bicubic[dist_s][ref_s];\
         [dist_s]split=2[d1][d2];\
         [ref_s]split=2[r1][r2];\
         [d1][r1]ssim;[d2][r2]psnr"
    };

    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        distorted.to_string_lossy().into_owned(),
        "-i".into(),
        reference.to_string_lossy().into_owned(),
        "-lavfi".into(),
        graph.into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];

    let stderr = run_ffmpeg_stderr_capture(ffmpeg_path, &args, cancel)?;
    let metrics = VideoQualityMetrics {
        psnr_avg: parse_psnr_stderr(&stderr),
        ssim_all: parse_ssim_stderr(&stderr),
        vmaf: if use_vmaf {
            parse_vmaf_stderr(&stderr)
        } else {
            None
        },
    };

    if metrics.psnr_avg.is_none() && metrics.ssim_all.is_none() && metrics.vmaf.is_none() {
        return Err(AnalyticsError::NoQualityData);
    }

    Ok(metrics)
}

#[cfg(unix)]
fn terminate_pid(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    unsafe {
        let _ = kill(pid as i32, SIGTERM);
    }
}

#[cfg(not(unix))]
fn terminate_pid(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::converter::run_conversion;
    use amc_core::{ExportPreset, FfmpegCommandBuilder, LoudnessTarget, PresetOptions};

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

        // 4. Video quality metrics (PSNR + SSIM) between src and norm_out
        let quality =
            measure_video_quality(&ffmpeg, &src, &norm_out, false, cancel.clone()).unwrap();
        assert!(quality.psnr_avg.unwrap_or(0.0) > 25.0);
        assert!(quality.ssim_all.unwrap_or(0.0) > 0.90);
    }
}

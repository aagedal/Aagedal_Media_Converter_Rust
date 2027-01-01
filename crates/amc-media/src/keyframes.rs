use amc_core::{KeyframeIndex, parse_keyframe_timestamps};
use std::path::Path;
use std::process::{Command, Stdio};
use thiserror::Error;

/// Cache version of keyframe indices: `v1` counts from the container start time.
const KEYFRAME_CACHE_VERSION: &str = "v1";

#[derive(Debug, Error)]
pub enum KeyframeProbeError {
    #[error("Failed to spawn ffprobe for keyframes: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("ffprobe keyframe scan failed (exit {code:?}): {stderr}")]
    Failed { code: Option<i32>, stderr: String },
}

/// Fast packet-level I-frame / keyframe timestamp scan via `ffprobe -show_entries packet=pts_time,flags`.
/// Reads container packet indices without decoding video frames, keeping only packets marked with keyframe flag `K`.
///
/// Times count from the container's start time, like trims, the preview and `-ss` before
/// `-i`, so an MTS or broadcast TS whose timestamps start past zero snaps where it cuts.
pub fn probe_keyframes(
    ffprobe_path: &Path,
    input: &Path,
) -> Result<KeyframeIndex, KeyframeProbeError> {
    if let Some(cached) = crate::system::read_preview_cache_bytes("keyframes", input, KEYFRAME_CACHE_VERSION, "json")
        && let Ok(index) = serde_json::from_slice::<KeyframeIndex>(&cached)
    {
        return Ok(index);
    }

    let output = Command::new(ffprobe_path)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time,flags",
            "-of",
            "csv=p=0",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() {
        return Err(KeyframeProbeError::Failed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut index = parse_keyframe_timestamps(&stdout);

    // Fallback: some containers (e.g. raw streams or AVI) may omit packet pts_time and only populate dts_time.
    if index.is_empty() {
        let fallback = Command::new(ffprobe_path)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "packet=dts_time,flags",
                "-of",
                "csv=p=0",
            ])
            .arg(input)
            .stdin(Stdio::null())
            .output()?;
        if fallback.status.success() {
            index = parse_keyframe_timestamps(&String::from_utf8_lossy(&fallback.stdout));
        }
    }

    if !index.is_empty() {
        index = rebase_keyframes(index, probe_container_start_time(ffprobe_path, input));
    }

    if !index.is_empty()
        && let Ok(bytes) = serde_json::to_vec(&index)
    {
        crate::system::write_preview_cache_bytes("keyframes", input, KEYFRAME_CACHE_VERSION, "json", &bytes);
    }

    Ok(index)
}

/// The container start time (`format=start_time`) in seconds; 0 when unknown.
fn probe_container_start_time(ffprobe_path: &Path, input: &Path) -> f64 {
    Command::new(ffprobe_path)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=start_time",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map_or(0.0, |out| parse_start_time(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_start_time(stdout: &str) -> f64 {
    stdout
        .lines()
        .find_map(|line| line.trim().parse::<f64>().ok())
        .filter(|t| t.is_finite())
        .unwrap_or(0.0)
}

/// Shifts raw packet times so they count from the container start time. The container
/// start is the earliest stream's, so a video stream that starts later keeps its delay
/// (Swift's asset-timeline times); times a hair before the start land on zero.
fn rebase_keyframes(index: KeyframeIndex, start_time: f64) -> KeyframeIndex {
    if start_time == 0.0 {
        return index;
    }
    KeyframeIndex::from_unsorted(
        index
            .timestamps
            .into_iter()
            .map(|t| t - start_time)
            .map(|t| if t < 0.0 && t > -0.001 { 0.0 } else { t })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;

    #[test]
    fn rebases_keyframes_to_the_container_start() {
        assert_eq!(parse_start_time("1.480000\n"), 1.48);
        assert_eq!(parse_start_time("N/A\n"), 0.0);
        assert_eq!(parse_start_time(""), 0.0);

        let raw = KeyframeIndex::from_unsorted(vec![1.4799999, 2.48, 3.48]);
        let rebased = rebase_keyframes(raw.clone(), 1.48);
        assert_eq!(rebased.len(), 3);
        assert_eq!(rebased.timestamps[0], 0.0);
        assert!((rebased.timestamps[1] - 1.0).abs() < 1e-9);
        assert!((rebased.timestamps[2] - 2.0).abs() < 1e-9);
        assert_eq!(rebase_keyframes(raw.clone(), 0.0), raw);
    }

    #[test]
    fn probes_keyframes_from_the_start_of_an_offset_transport_stream() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("offset.ts");
        // MPEG-TS timestamps start past zero (mux delay plus the offset), like camera MTS.
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=3:size=160x90:rate=25",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-keyint_min",
                "25",
                "-sc_threshold",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-output_ts_offset",
                "1.48",
                "-f",
                "mpegts",
            ])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(probe_container_start_time(&ffprobe, &clip) > 1.0);

        let idx = probe_keyframes(&ffprobe, &clip).unwrap();
        assert!(idx.len() >= 3, "{:?}", idx.timestamps);
        assert!(idx.timestamps[0].abs() < 0.05, "{:?}", idx.timestamps);
        assert!((idx.timestamps[1] - 1.0).abs() < 0.05, "{:?}", idx.timestamps);
    }

    #[test]
    fn probes_real_video_keyframes_with_fixed_gop() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("gop_test.mp4");
        // 3 seconds at 25 fps with a forced keyframe every 25 frames (1.0s GOP) -> 3 keyframes (0.0, 1.0, 2.0)
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=3:size=160x90:rate=25",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-keyint_min",
                "25",
                "-sc_threshold",
                "0",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(status.success());

        let idx = probe_keyframes(&ffprobe, &clip).unwrap();
        assert!(
            idx.len() >= 3,
            "Expected at least 3 keyframes at 1s GOP, got {:?}",
            idx.timestamps
        );
        assert!((idx.timestamps[0] - 0.0).abs() < 0.05);
        assert!((idx.timestamps[1] - 1.0).abs() < 0.05);
    }
}

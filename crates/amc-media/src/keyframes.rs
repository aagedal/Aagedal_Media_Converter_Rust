use amc_core::{KeyframeIndex, parse_keyframe_timestamps};
use std::path::Path;
use std::process::{Command, Stdio};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum KeyframeProbeError {
    #[error("Failed to spawn ffprobe for keyframes: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("ffprobe keyframe scan failed (exit {code:?}): {stderr}")]
    Failed { code: Option<i32>, stderr: String },
}

/// Fast packet-level I-frame / keyframe timestamp scan via `ffprobe -show_entries packet=pts_time,flags`.
/// Reads container packet indices without decoding video frames, keeping only packets marked with keyframe flag `K`.
pub fn probe_keyframes(
    ffprobe_path: &Path,
    input: &Path,
) -> Result<KeyframeIndex, KeyframeProbeError> {
    if let Some(cached) = crate::system::read_preview_cache_bytes("keyframes", input, "v0", "json")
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

    if !index.is_empty()
        && let Ok(bytes) = serde_json::to_vec(&index)
    {
        crate::system::write_preview_cache_bytes("keyframes", input, "v0", "json", &bytes);
    }

    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;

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

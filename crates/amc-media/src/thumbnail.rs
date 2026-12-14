use std::path::Path;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ThumbnailError {
    #[error("Failed to run ffmpeg for thumbnail: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Thumbnail extraction returned empty output")]
    EmptyOutput,
}

/// Extracts a single PNG thumbnail scaled to fit within `max_width x max_height`.
pub fn extract_thumbnail_png(
    ffmpeg_path: &Path,
    input: &Path,
    duration_secs: Option<f64>,
    max_width: u32,
    max_height: u32,
) -> Result<Vec<u8>, ThumbnailError> {
    let max_width = max_width.max(1);
    let max_height = max_height.max(1);
    let seek = duration_secs
        .filter(|d| d.is_finite() && *d > 1.5)
        .map(|d| (d * 0.15).min(10.0))
        .unwrap_or(0.0);

    let cache_params = format!("{max_width}x{max_height}@{seek:.1}");
    if let Some(cached) =
        crate::system::read_preview_cache_bytes("thumb", input, &cache_params, "png")
        && cached.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Ok(cached);
    }

    let scale_filter = format!(
        "scale={max_width}:{max_height}:force_original_aspect_ratio=decrease:flags=fast_bilinear"
    );

    let run_once = |seek_secs: f64| -> Result<Vec<u8>, ThumbnailError> {
        let mut cmd = Command::new(ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if seek_secs > 0.05 {
            cmd.args(["-ss", &format!("{seek_secs:.3}")]);
        }
        cmd.arg("-i")
            .arg(input)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &scale_filter,
                "-f",
                "image2pipe",
                "-vcodec",
                "png",
                "pipe:1",
            ])
            .stdin(std::process::Stdio::null());
        let output = cmd.output()?;
        if !output.status.success() || !output.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Ok(Vec::new());
        }
        Ok(output.stdout)
    };

    let bytes = run_once(seek)?;
    if !bytes.is_empty() {
        crate::system::write_preview_cache_bytes("thumb", input, &cache_params, "png", &bytes);
        return Ok(bytes);
    }

    // Fallback to frame 0 if seeking failed (e.g., single-frame video or inaccurate duration metadata).
    if seek > 0.05 {
        let fallback = run_once(0.0)?;
        if !fallback.is_empty() {
            crate::system::write_preview_cache_bytes(
                "thumb",
                input,
                &cache_params,
                "png",
                &fallback,
            );
            return Ok(fallback);
        }
    }

    Err(ThumbnailError::EmptyOutput)
}

/// Extracts a single paused-frame PNG at an exact `timestamp_secs` for inline preview inspection
/// (e.g. clicking a black frame, scene cut, silence interval, or quality worst-frame in Analytics).
pub fn extract_frame_png_at(
    ffmpeg_path: &Path,
    input: &Path,
    timestamp_secs: f64,
    max_width: u32,
    max_height: u32,
) -> Result<Vec<u8>, ThumbnailError> {
    let max_width = max_width.max(1);
    let max_height = max_height.max(1);
    let ts = if timestamp_secs.is_finite() && timestamp_secs > 0.0 {
        timestamp_secs
    } else {
        0.0
    };
    let scale_filter = format!(
        "scale={max_width}:{max_height}:force_original_aspect_ratio=decrease:flags=fast_bilinear"
    );
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if ts > 0.005 {
        cmd.args(["-ss", &format!("{ts:.3}")]);
    }
    cmd.arg("-i")
        .arg(input)
        .args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-vf",
            &scale_filter,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::null());
    let output = cmd.output()?;
    if output.status.success() && output.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(output.stdout);
    }
    Err(ThumbnailError::EmptyOutput)
}

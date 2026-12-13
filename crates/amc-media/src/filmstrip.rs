use std::path::Path;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FilmstripError {
    #[error("Failed to run ffmpeg for filmstrip: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Filmstrip extraction returned empty output")]
    EmptyOutput,
}

/// Generates a single horizontal tiled PNG filmstrip (`frame_count` frames, each `tile_w x tile_h`)
/// in one fast FFmpeg invocation for rendering behind the interactive trim timeline.
pub fn extract_filmstrip_png(
    ffmpeg_path: &Path,
    input: &Path,
    duration_secs: Option<f64>,
    frame_count: u32,
    tile_w: u32,
    tile_h: u32,
) -> Result<Vec<u8>, FilmstripError> {
    let count = frame_count.clamp(2, 16);
    let dur = duration_secs.filter(|d| d.is_finite() && *d > 0.2).unwrap_or(5.0);

    let cache_params = format!("{count}x{tile_w}x{tile_h}@{dur:.1}");
    if let Some(cached) =
        crate::system::read_preview_cache_bytes("filmstrip", input, &cache_params, "png")
        && cached.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Ok(cached);
    }

    // Rational `fps={count}/{dur}` spans the full timeline even for multi-hour clips.
    let vf = format!(
        "fps={count}/{dur:.3},scale={tile_w}:{tile_h}:force_original_aspect_ratio=increase:flags=fast_bilinear,crop={tile_w}:{tile_h},tile={count}x1"
    );

    let output = Command::new(ffmpeg_path)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-skip_frame",
            "nokey",
            "-i",
        ])
        .arg(input)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &vf,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::null())
        .output()?;

    if output.status.success() && output.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        crate::system::write_preview_cache_bytes(
            "filmstrip",
            input,
            &cache_params,
            "png",
            &output.stdout,
        );
        return Ok(output.stdout);
    }

    // Fallback without `-skip_frame nokey` for short clips with few keyframes
    let fallback = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(input)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &vf,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::null())
        .output()?;

    if !fallback.status.success() || !fallback.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(FilmstripError::EmptyOutput);
    }
    crate::system::write_preview_cache_bytes(
        "filmstrip",
        input,
        &cache_params,
        "png",
        &fallback.stdout,
    );
    Ok(fallback.stdout)
}

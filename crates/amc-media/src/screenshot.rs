use amc_core::{
    AudioFrequencyAnalyzer, AudioMeterTrack, AudioSpectrumTrack, CropRect, FrequencyDistribution,
    MediaAdjustments,
    SPECTRUM_BANDS, ScreenshotFormat, ScreenshotSettings, generate_frame_screenshot_path,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ScreenshotError {
    #[error("Failed to spawn ffmpeg: {0}")]
    Io(#[from] std::io::Error),
    #[error("FFmpeg frame capture failed: {0}")]
    CaptureFailed(String),
    #[error("Audio meter extraction returned no audio")]
    NoAudio,
}

/// Captures a full-resolution still image at `timestamp_secs` using FFmpeg,
/// honoring active crop and picture adjustments and choosing the configured bit-depth format.
#[allow(clippy::too_many_arguments)]
pub fn capture_frame_screenshot(
    ffmpeg_path: &Path,
    input: &Path,
    timestamp_secs: f64,
    source_dimensions: Option<(u32, u32)>,
    crop: Option<&CropRect>,
    adjustments: Option<&MediaAdjustments>,
    bit_depth: u8,
    has_alpha: bool,
    settings: &ScreenshotSettings,
    output_dir: &Path,
) -> Result<PathBuf, ScreenshotError> {
    fs::create_dir_all(output_dir)?;

    let preferred_format = settings.resolve_format(bit_depth, has_alpha);
    let mut vf_parts: Vec<String> = Vec::new();
    if let Some(adj) = adjustments
        && adj.deinterlace
    {
        vf_parts.push("bwdif=mode=send_frame:parity=auto:deint=interlaced".into());
    }
    if let Some(c) = crop
        && let Some(filter) = c.to_ffmpeg_filter(source_dimensions)
    {
        vf_parts.push(filter);
    }
    if let Some(adj) = adjustments {
        // Apply still-frame visual adjustments (rotation, flip, HDR tonemap, 3D LUT, Color EQ)
        if let Some(rot) = adj.rotation.ffmpeg_filter() {
            vf_parts.push(rot.into());
        }
        if adj.flip_horizontal {
            vf_parts.push("hflip".into());
        }
        if adj.flip_vertical {
            vf_parts.push("vflip".into());
        }
        vf_parts.extend(adj.color_video_filters());
    }

    let run_with_format = |fmt: ScreenshotFormat| -> Result<PathBuf, ScreenshotError> {
        let out_path = generate_frame_screenshot_path(output_dir, input, timestamp_secs, fmt);
        let mut cmd = Command::new(ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
        let ts = if timestamp_secs.is_finite() {
            timestamp_secs.max(0.0)
        } else {
            0.0
        };
        if ts > 0.001 {
            cmd.args(["-ss", &format!("{ts:.3}")]);
        }
        cmd.arg("-i").arg(input);
        if !vf_parts.is_empty() {
            cmd.args(["-vf", &vf_parts.join(",")]);
        }
        cmd.args(["-frames:v", "1"]);
        cmd.args(fmt.ffmpeg_encoder_args());
        cmd.arg(&out_path);
        cmd.stdin(Stdio::null());

        let out = cmd.output()?;
        if !out.status.success() || !out_path.is_file() {
            let _ = std::fs::remove_file(&out_path);
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(ScreenshotError::CaptureFailed(if err.is_empty() {
                format!("ffmpeg exited with {}", out.status)
            } else {
                err
            }));
        }
        Ok(out_path)
    };

    match run_with_format(preferred_format) {
        Ok(path) => Ok(path),
        Err(ScreenshotError::CaptureFailed(msg)) if preferred_format != ScreenshotFormat::Png => {
            let lower = msg.to_ascii_lowercase();
            let encoder_missing = lower.contains("unknown encoder")
                || lower.contains("encoder")
                || lower.contains("not found")
                || lower.contains("unsupported")
                || lower.contains("invalid argument");
            if encoder_missing {
                // Gracefully fall back to PNG if an optional encoder (e.g. libjxl / libaom-av1) is missing.
                run_with_format(ScreenshotFormat::Png)
            } else {
                Err(ScreenshotError::CaptureFailed(msg))
            }
        }
        Err(e) => Err(e),
    }
}

/// Builds an FFmpeg `pan` filter that maps the first `channels` source channels 1:1
/// without downmixing (`-ac` would downmix or allow channel-count drift when metadata lies).
/// Missing source channels stay silent (Swift 4.8 `SourceAudioMeterDecoder`).
pub fn build_pinned_channel_pan_filter(channels: u32) -> String {
    let ch = channels.clamp(1, 8);
    let mappings: Vec<String> = (0..ch).map(|i| format!("c{i}=c{i}")).collect();
    format!("pan={ch}c|{}", mappings.join("|"))
}

/// Extracts a lightweight stereo 50ms-bucketed dBFS RMS/Peak track for playhead-synchronized
/// live VU metering in `MpvPreviewView` and `FullscreenPlayerView`.
/// Uses `aresample=async=1:first_pts=0` to keep delayed audio tracks aligned with video.
pub fn extract_audio_meter_track(
    ffmpeg_path: &Path,
    input: &Path,
    bucket_ms: u32,
) -> Result<AudioMeterTrack, ScreenshotError> {
    extract_audio_meter_track_with_channels(ffmpeg_path, input, None, bucket_ms)
}

/// Extracts a stereo dBFS meter track with optional explicit source-channel pinning:
/// when `source_channels` is `Some(n)` with `n >= 2`, pins `c0`/`c1` via `pan=2c|c0=c0|c1=c1`
/// so multi-channel surround files (5.1/8ch) meter their true L/R channels rather than downmixing.
pub fn extract_audio_meter_track_with_channels(
    ffmpeg_path: &Path,
    input: &Path,
    source_channels: Option<u32>,
    bucket_ms: u32,
) -> Result<AudioMeterTrack, ScreenshotError> {
    extract_audio_meter_track_for_stream(ffmpeg_path, input, None, source_channels, bucket_ms)
}

/// Extracts a multi-channel (1–8 ch) dBFS audio meter track from a specific 0-based audio stream (`0:a:{idx}`).
/// When `source_channels` is provided, pins channels 1:1 via `pan={n}c|c0=c0|...` so mono, stereo,
/// 4ch, 5.1 (6ch), and 7.1 (8ch) files meter every real channel without downmixing.
pub fn extract_audio_meter_track_for_stream(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    source_channels: Option<u32>,
    bucket_ms: u32,
) -> Result<AudioMeterTrack, ScreenshotError> {
    const SAMPLE_RATE: u32 = 8000;
    let channels = source_channels.unwrap_or(2).clamp(1, 8);
    let af = match source_channels {
        Some(n) if n >= 1 => format!(
            "{},aresample={SAMPLE_RATE}:async=1:first_pts=0",
            build_pinned_channel_pan_filter(channels)
        ),
        _ => format!("aresample={SAMPLE_RATE}:async=1:first_pts=0"),
    };
    let ac_str = channels.to_string();
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-threads",
        "1",
        "-i",
    ])
    .arg(input);
    if let Some(idx) = audio_stream_index {
        cmd.args(["-map", &format!("0:a:{idx}")]);
    }
    let mut child = cmd
        .args([
            "-vn",
            "-sn",
            "-dn",
            "-t",
            "14400", // Cap at 4 hours
            "-af",
            &af,
            "-ac",
            &ac_str,
            "-ar",
            &SAMPLE_RATE.to_string(),
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    let mut stdout = child.stdout.take().ok_or(ScreenshotError::NoAudio)?;
    let track_res = AudioMeterTrack::from_multichannel_s16le_reader(
        &mut stdout,
        channels,
        SAMPLE_RATE,
        bucket_ms,
    );
    drop(stdout);
    let status = child.wait()?;
    let track = track_res?;
    if !status.success() || track.is_empty() {
        return Err(ScreenshotError::NoAudio);
    }
    Ok(track)
}

/// Extracts a 10 Hz (`100 ms`) ITU-R BS.1770-4 K-weighted playback-session LUFS timeline
/// (`Momentary`, `Short-Term`, and gated session `Integrated`) for live player metering,
/// clearly separate from offline whole-program loudness analysis.
pub fn extract_playback_lufs_timeline(
    ffmpeg_path: &Path,
    input: &Path,
    source_channels: Option<u32>,
) -> Result<Vec<amc_core::PlaybackLoudnessSnapshot>, ScreenshotError> {
    extract_playback_lufs_timeline_for_stream(ffmpeg_path, input, None, source_channels)
}

pub fn extract_playback_lufs_timeline_for_stream(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    source_channels: Option<u32>,
) -> Result<Vec<amc_core::PlaybackLoudnessSnapshot>, ScreenshotError> {
    const SAMPLE_RATE: u32 = 48_000;
    let af = match source_channels {
        Some(n) if n >= 2 => format!(
            "{},aresample={SAMPLE_RATE}:async=1:first_pts=0",
            build_pinned_channel_pan_filter(2)
        ),
        _ => format!("aresample={SAMPLE_RATE}:async=1:first_pts=0"),
    };
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-threads",
        "1",
        "-i",
    ])
    .arg(input);
    if let Some(idx) = audio_stream_index {
        cmd.args(["-map", &format!("0:a:{idx}")]);
    }
    let out = cmd
        .args([
            "-vn",
            "-sn",
            "-dn",
            "-t",
            "600", // Cap at 10 minutes to bound memory
            "-af",
            &af,
            "-ac",
            "2",
            "-ar",
            &SAMPLE_RATE.to_string(),
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()?;

    if !out.status.success() || out.stdout.len() < 8 {
        return Err(ScreenshotError::NoAudio);
    }
    let mut samples = Vec::with_capacity(out.stdout.len() / 4);
    for chunk in out.stdout.as_chunks::<4>().0 {
        samples.push(f32::from_le_bytes(*chunk));
    }
    let timeline = amc_core::PlaybackLoudnessMeter::compute_timeline_from_pcm(
        &samples,
        SAMPLE_RATE,
        2,
    );
    if timeline.is_empty() {
        return Err(ScreenshotError::NoAudio);
    }
    Ok(timeline)
}

/// Extracts a logarithmic 24-band FFT audio frequency spectrum timeline (`AudioSpectrumTrack`)
/// by streaming mono `f32le` PCM at 48 kHz from FFmpeg into `AudioFrequencyAnalyzer`
/// (capped at 10 minutes to bound memory on very long master files).
pub fn extract_audio_spectrum_track(
    ffmpeg_path: &Path,
    input: &Path,
    band_count: usize,
    frames_per_sec: f64,
) -> Result<AudioSpectrumTrack, ScreenshotError> {
    extract_audio_spectrum_track_for_stream(
        ffmpeg_path,
        input,
        None,
        band_count,
        frames_per_sec,
        FrequencyDistribution::Logarithmic,
    )
}

/// [`extract_audio_spectrum_track`] for one audio stream, with bands spaced by `distribution`.
pub fn extract_audio_spectrum_track_for_stream(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    band_count: usize,
    frames_per_sec: f64,
    distribution: FrequencyDistribution,
) -> Result<AudioSpectrumTrack, ScreenshotError> {
    let sr = 48_000u32;
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-i",
    ])
    .arg(input);
    if let Some(idx) = audio_stream_index {
        cmd.args(["-map", &format!("0:a:{idx}")]);
    }
    let output = cmd
        .args([
            "-vn",
            "-sn",
            "-dn",
            "-t",
            "600",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() || output.stdout.len() < 4 {
        return Err(ScreenshotError::CaptureFailed(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    let samples: Vec<f32> = output
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect();

    Ok(AudioFrequencyAnalyzer::analyze_pcm_with_distribution(
        &samples,
        sr,
        if band_count == 0 {
            SPECTRUM_BANDS
        } else {
            band_count
        },
        frames_per_sec,
        distribution,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;

    #[test]
    fn captures_still_screenshot_and_extracts_audio_meter_track() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("sample.mp4");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1.5:size=320x240:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1.5",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(status.success());

        let still = capture_frame_screenshot(
            &ffmpeg,
            &clip,
            0.5,
            Some((320, 240)),
            None,
            None,
            8,
            false,
            &ScreenshotSettings::default(),
            dir.path(),
        )
        .unwrap();
        assert!(still.is_file());
        let png = fs::read(&still).unwrap();
        assert!(png.starts_with(b"\x89PNG"));

        let meter = extract_audio_meter_track(&ffmpeg, &clip, 50).unwrap();
        assert!(meter.samples.len() >= 25);
        assert_eq!(meter.channel_count(), 2);
        let sample = meter.sample_at(0.5).unwrap();
        assert!(
            sample.left_peak_db > -30.0 && sample.left_peak_db <= 0.0,
            "unexpected left_peak_db: {}",
            sample.left_peak_db
        );
        assert!(
            sample.right_peak_db > -30.0 && sample.right_peak_db <= 0.0,
            "unexpected right_peak_db: {}",
            sample.right_peak_db
        );

        let meter_mono =
            extract_audio_meter_track_for_stream(&ffmpeg, &clip, Some(0), Some(1), 50).unwrap();
        assert_eq!(meter_mono.channel_count(), 1);
        let meter_6ch =
            extract_audio_meter_track_for_stream(&ffmpeg, &clip, Some(0), Some(6), 50).unwrap();
        assert_eq!(meter_6ch.channel_count(), 6);

        let spectrum = extract_audio_spectrum_track(&ffmpeg, &clip, SPECTRUM_BANDS, 15.0).unwrap();
        assert!(!spectrum.is_empty());
        let bands = spectrum.bands_at(0.5).unwrap();
        assert_eq!(bands.len(), SPECTRUM_BANDS);
        assert!(bands.iter().copied().fold(0.0f32, f32::max) > 0.5);
    }
}

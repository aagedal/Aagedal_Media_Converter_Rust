use crate::converter::{CancelFlag, wait_child_cancellable};
use amc_core::{
    AudioFrequencyAnalyzer, BgraCanvas, FfmpegProgress, NativeWaveformRenderConfig,
    TrimPlan, WaveformAnimationState, extract_ffmpeg_error_reason, render_waveform_frame,
};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::thread;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WaveformError {
    #[error("Failed to run ffmpeg for waveform: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Waveform extraction returned empty output (file may have no audio)")]
    EmptyOutput,
    #[error("Waveform rendering cancelled")]
    Cancelled,
    #[error("FFmpeg waveform encoding failed: {0}")]
    EncodeFailed(String),
}

/// Renders a transparent horizontal audio waveform PNG (`width × height`) in one fast FFmpeg pass
/// for overlaying on the interactive trim timeline.
/// Discards any partial output if FFmpeg exits non-zero or produces truncated PNG bytes (Swift 4.8 `b7f3b4b`).
pub fn extract_waveform_png(
    ffmpeg_path: &Path,
    input: &Path,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, WaveformError> {
    extract_waveform_png_for_channel(ffmpeg_path, input, None, width, height)
}

/// Renders a waveform PNG either from a mono mixdown (`channel = None`) or from a single
/// source channel pinned 1:1 via `pan=mono|c0=c{ch}` so wrong probed channel counts never
/// misalign channel waveforms (Swift 4.8 `5ad2a5f`).
pub fn extract_waveform_png_for_channel(
    ffmpeg_path: &Path,
    input: &Path,
    channel_index: Option<u32>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, WaveformError> {
    let w = width.clamp(120, 2048);
    let h = height.clamp(24, 512);
    let channel_stage = match channel_index {
        Some(ch) => format!("pan=mono|c0=c{ch}"),
        None => "aformat=channel_layouts=mono".to_string(),
    };
    let filter = format!("{channel_stage},showwavespic=s={w}x{h}:colors=0x38bdf8:scale=sqrt");

    let output = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(input)
        .args([
            "-filter_complex",
            &filter,
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.trim().is_empty() {
            return Err(WaveformError::EmptyOutput);
        }
        return Err(WaveformError::EncodeFailed(extract_ffmpeg_error_reason(
            &stderr,
            output.status.code(),
        )));
    }
    if output.stdout.len() < 8 || !output.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(WaveformError::EmptyOutput);
    }
    Ok(output.stdout)
}

/// Renders an audio clip into an animated native waveform video using AMC's pure-Rust BGRA
/// frequency-band visualizer (`Capsules`, `Bars`, `Wire`, `Halo`, `Orb`, `Ridgeline`, `LedMeter`),
/// piping raw BGRA frames directly into FFmpeg muxed with the source audio track.
pub fn render_native_waveform_video<F>(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    config: &NativeWaveformRenderConfig,
    trim: &TrimPlan,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(), WaveformError>
where
    F: FnMut(FfmpegProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(WaveformError::Cancelled);
    }
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    // 1. Decode mono 48kHz f32 PCM audio honoring trim range
    const SAMPLE_RATE: u32 = 48_000;
    let mut pcm_args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-nostdin".to_string(),
    ];
    if let Some(start) = trim.start.filter(|&s| s.is_finite() && s > 0.0) {
        pcm_args.push("-ss".into());
        pcm_args.push(format!("{start:.6}"));
    }
    pcm_args.push("-i".into());
    pcm_args.push(input.to_string_lossy().into_owned());
    if let Some(end) = trim.end.filter(|&e| e.is_finite() && e > 0.0) {
        let start = trim.start.unwrap_or(0.0).max(0.0);
        if end > start {
            pcm_args.push("-t".into());
            pcm_args.push(format!("{:.6}", end - start));
        }
    }
    pcm_args.extend([
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        SAMPLE_RATE.to_string(),
        "-f".into(),
        "f32le".into(),
        "pipe:1".into(),
    ]);

    let mut pcm_child = Command::new(ffmpeg_path)
        .args(&pcm_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pcm_out = pcm_child.stdout.take();
    let pcm_err = pcm_child.stderr.take();
    let pcm_out_handle = thread::spawn(move || {
        let mut raw = Vec::new();
        if let Some(mut r) = pcm_out {
            let _ = r.read_to_end(&mut raw);
        }
        raw
    });
    let pcm_err_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = pcm_err {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let pcm_status = wait_child_cancellable(&mut pcm_child, &cancel)?;
    let pcm_bytes = pcm_out_handle.join().unwrap_or_default();
    let pcm_stderr = pcm_err_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Err(WaveformError::Cancelled);
    }
    if !pcm_status.success() {
        return Err(WaveformError::EncodeFailed(extract_ffmpeg_error_reason(
            &pcm_stderr,
            pcm_status.code(),
        )));
    }
    if pcm_bytes.len() < 4 {
        return Err(WaveformError::EmptyOutput);
    }

    let samples: Vec<f32> = pcm_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c))
        .collect();

    let fps = config.fps.clamp(15, 60);
    let w = (config.width.max(16) & !1).max(16);
    let h = (config.height.max(16) & !1).max(16);
    let duration_secs = samples.len() as f64 / SAMPLE_RATE as f64;
    let total_frames = ((duration_secs * fps as f64).ceil() as usize).max(1);
    let hop = (SAMPLE_RATE / fps) as usize;
    let band_count = 32usize;

    // 2. Spawn FFmpeg encoder reading raw BGRA video from pipe:0 + source audio from input 1
    let mut enc_args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pixel_format".to_string(),
        "bgra".to_string(),
        "-video_size".to_string(),
        format!("{w}x{h}"),
        "-framerate".to_string(),
        fps.to_string(),
        "-i".to_string(),
        "pipe:0".to_string(),
    ];
    if let Some(start) = trim.start.filter(|&s| s.is_finite() && s > 0.0) {
        enc_args.push("-ss".into());
        enc_args.push(format!("{start:.6}"));
    }
    enc_args.push("-i".into());
    enc_args.push(input.to_string_lossy().into_owned());
    if let Some(end) = trim.end.filter(|&e| e.is_finite() && e > 0.0) {
        let start = trim.start.unwrap_or(0.0).max(0.0);
        if end > start {
            enc_args.push("-t".into());
            enc_args.push(format!("{:.6}", end - start));
        }
    }
    enc_args.extend([
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "1:a:0?".into(),
        "-shortest".into(),
    ]);

    if config.transparent_background {
        enc_args.extend([
            "-c:v".into(),
            "prores_ks".into(),
            "-profile:v".into(),
            "4".into(),
            "-pix_fmt".into(),
            "yuva444p10le".into(),
            "-c:a".into(),
            "pcm_s24le".into(),
        ]);
    } else {
        enc_args.extend([
            "-c:v".into(),
            "libx264".into(),
            "-crf".into(),
            "18".into(),
            "-preset".into(),
            "medium".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
            "-movflags".into(),
            "+faststart".into(),
        ]);
    }
    enc_args.push(output.to_string_lossy().into_owned());

    let mut enc_child = Command::new(ffmpeg_path)
        .args(&enc_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut enc_stdin = enc_child.stdin.take();
    let enc_stderr = enc_child.stderr.take();
    let err_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = enc_stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });

    let (wd_finished, wd_handle) =
        crate::converter::spawn_cancel_watchdog(enc_child.id(), std::sync::Arc::clone(&cancel));

    let mut analyzer = AudioFrequencyAnalyzer::new(band_count, 2048, SAMPLE_RATE as f64);
    let mut anim = WaveformAnimationState::new(band_count);
    let mut canvas = BgraCanvas::new(w, h);
    let fft_len = analyzer.fft_size();

    let mut write_err: Option<std::io::Error> = None;
    if let Some(mut stdin) = enc_stdin.take() {
        for frame_idx in 0..total_frames {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let center = frame_idx * hop;
            let start = center.saturating_sub(fft_len / 2);
            let end = (start + fft_len).min(samples.len());
            let slice = if start < end {
                &samples[start..end]
            } else {
                &[]
            };
            let bands = analyzer.process_frame(slice);
            render_waveform_frame(&mut canvas, config, bands, &mut anim);
            if let Err(e) = stdin.write_all(&canvas.data) {
                write_err = Some(e);
                break;
            }
            if frame_idx % 5 == 0 || frame_idx + 1 == total_frames {
                on_progress(FfmpegProgress {
                    fraction: ((frame_idx + 1) as f64 / total_frames as f64).min(0.99),
                    out_time_secs: (frame_idx + 1) as f64 / fps as f64,
                    ..Default::default()
                });
            }
        }
        let _ = stdin.flush();
    }

    wd_finished.store(true, Ordering::Release);
    let _ = wd_handle.join();
    if cancel.load(Ordering::Relaxed) {
        let _ = enc_child.kill();
    }
    let enc_status = wait_child_cancellable(&mut enc_child, &cancel)?;
    let enc_err_text = err_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(output);
        return Err(WaveformError::Cancelled);
    }
    if !enc_status.success() {
        let _ = std::fs::remove_file(output);
        let msg = extract_ffmpeg_error_reason(&enc_err_text, enc_status.code());
        return Err(WaveformError::EncodeFailed(msg));
    }
    if let Some(e) = write_err {
        let _ = std::fs::remove_file(output);
        return Err(WaveformError::Spawn(e));
    }

    on_progress(FfmpegProgress {
        fraction: 1.0,
        finished: true,
        ..Default::default()
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::converter::run_conversion;
    use crate::probe::probe_file;
    use amc_core::{
        ExportPreset, FfmpegCommandBuilder, PresetOptions, Rgb, TrimPlan, WaveformColor,
        WaveformResolution, WaveformStyle,
    };
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn extracts_waveform_png_and_renders_waveform_video() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("tone.wav");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1.5",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&audio)
            .status()
            .unwrap();
        assert!(status.success());

        // 1. Extract timeline waveform PNG
        let png = extract_waveform_png(&ffmpeg, &audio, 640, 64).unwrap();
        assert!(png.starts_with(b"\x89PNG"));

        // 2. Render classic FFmpeg Waveform Video preset to MP4
        let out_mp4 = dir.path().join("tone_waveform.mp4");
        let opts = PresetOptions {
            waveform_resolution: WaveformResolution::Hd720p,
            ..Default::default()
        };
        let cmd = FfmpegCommandBuilder::build(
            &audio,
            &out_mp4,
            ExportPreset::WaveformVideo,
            &opts,
            &TrimPlan::default(),
            Some(1.5),
        )
        .unwrap();
        run_conversion(&ffmpeg, &cmd, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let meta = probe_file(&ffprobe, &out_mp4).unwrap();
        assert_eq!(
            meta.primary_video().unwrap().oriented_dimensions(),
            Some((1280, 720))
        );
        assert!(meta.has_audio());

        // 3. Render native pure-Rust Halo waveform video piped directly into FFmpeg
        let native_mp4 = dir.path().join("tone_halo.mp4");
        let native_cfg = NativeWaveformRenderConfig {
            style: WaveformStyle::Halo,
            width: 320,
            height: 180,
            fps: 24,
            foreground: Rgb::from_waveform_color(WaveformColor::Cyan),
            foreground_gradient_end: Some(Rgb::from_waveform_color(WaveformColor::Magenta)),
            ..Default::default()
        };
        render_native_waveform_video(
            &ffmpeg,
            &audio,
            &native_mp4,
            &native_cfg,
            &TrimPlan::default(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        let native_meta = probe_file(&ffprobe, &native_mp4).unwrap();
        assert_eq!(
            native_meta.primary_video().unwrap().oriented_dimensions(),
            Some((320, 180))
        );
        assert!(native_meta.has_audio());
    }
}

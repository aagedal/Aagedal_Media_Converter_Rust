use crate::converter::{CancelFlag, wait_child_cancellable};
use amc_core::{
    AudioFrequencyAnalyzer, BgraCanvas, FfmpegProgress, NativeWaveformRenderConfig,
    StreamingWaveformEnvelope, TrimPlan, WaveformAnimationState, WaveformEnvelope,
    extract_ffmpeg_error_reason,
    render_waveform_frame_with_background,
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
    extract_waveform_png_for_channel_scaled(ffmpeg_path, input, None, width, height, false, 1.0)
}

/// Renders a waveform PNG with optional logarithmic dB scaling (`scale=log`) and visual height
/// amplification (`gain_scale`, e.g. `1.0`..=`16.0` for quiet waveforms without modifying audio).
pub fn extract_waveform_png_with_scale(
    ffmpeg_path: &Path,
    input: &Path,
    width: u32,
    height: u32,
    log_scale: bool,
    gain_scale: f32,
) -> Result<Vec<u8>, WaveformError> {
    extract_waveform_png_for_channel_scaled(
        ffmpeg_path,
        input,
        None,
        width,
        height,
        log_scale,
        gain_scale,
    )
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
    extract_waveform_png_for_channel_scaled(
        ffmpeg_path,
        input,
        channel_index,
        width,
        height,
        false,
        1.0,
    )
}

pub fn extract_waveform_png_for_channel_scaled(
    ffmpeg_path: &Path,
    input: &Path,
    channel_index: Option<u32>,
    width: u32,
    height: u32,
    log_scale: bool,
    gain_scale: f32,
) -> Result<Vec<u8>, WaveformError> {
    extract_waveform_png_for_stream_scaled(
        ffmpeg_path,
        input,
        None,
        channel_index,
        width,
        height,
        log_scale,
        gain_scale,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn extract_waveform_png_for_stream_scaled(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    channel_index: Option<u32>,
    width: u32,
    height: u32,
    log_scale: bool,
    gain_scale: f32,
) -> Result<Vec<u8>, WaveformError> {
    let w = width.clamp(120, 2048);
    let h = height.clamp(24, 512);
    let channel_stage = match channel_index {
        Some(ch) => format!("pan=mono|c0=c{ch}"),
        None => "aformat=channel_layouts=mono".to_string(),
    };
    let gain_clamped = gain_scale.clamp(0.03, 16.0);
    let gain_stage = if (gain_clamped - 1.0).abs() > 0.01 {
        format!(",volume={gain_clamped:.2}")
    } else {
        String::new()
    };
    // Swift's "linear" amplitude scale is linear (`WaveformAmplitudeScale.linear`), not sqrt.
    let scale_mode = if log_scale { "log" } else { "lin" };
    let input_pad = match audio_stream_index {
        Some(idx) => format!("[0:a:{idx}]"),
        None => String::new(),
    };
    let filter = format!(
        "{input_pad}{channel_stage}{gain_stage},showwavespic=s={w}x{h}:colors=0x38bdf8:scale={scale_mode}"
    );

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

/// Renders a per-channel stacked waveform PNG (`1..=8` channels) for a specific audio stream
/// using FFmpeg's `showwavespic=split_channels=1` and 1:1 channel pinning so mono files draw
/// 1 waveform lane, stereo files draw 2 lanes, and 4ch/5.1/7.1 files draw all real channels.
#[allow(clippy::too_many_arguments)]
pub fn extract_waveform_png_for_stream_channels(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    channels: u32,
    width: u32,
    height: u32,
    log_scale: bool,
    gain_scale: f32,
) -> Result<Vec<u8>, WaveformError> {
    let ch = channels.clamp(1, 8);
    if ch <= 1 {
        return extract_waveform_png_for_stream_scaled(
            ffmpeg_path,
            input,
            audio_stream_index,
            Some(0),
            width,
            height,
            log_scale,
            gain_scale,
        );
    }
    let w = width.clamp(120, 2048);
    let h = height.clamp(32, 512);
    let pan = crate::screenshot::build_pinned_channel_pan_filter(ch);
    let gain_clamped = gain_scale.clamp(0.03, 16.0);
    let gain_stage = if (gain_clamped - 1.0).abs() > 0.01 {
        format!(",volume={gain_clamped:.2}")
    } else {
        String::new()
    };
    // Swift's "linear" amplitude scale is linear (`WaveformAmplitudeScale.linear`), not sqrt.
    let scale_mode = if log_scale { "log" } else { "lin" };
    let input_pad = match audio_stream_index {
        Some(idx) => format!("[0:a:{idx}]"),
        None => String::new(),
    };
    // Subtle studio sky/cyan alternating palette per channel for instant visual channel separation
    const PALETTE: [&str; 8] = [
        "0x38bdf8", "0x22d3ee", "0x60a5fa", "0x34d399", "0x818cf8", "0x2dd4bf", "0x93c5fd",
        "0x67e8f9",
    ];
    let colors = PALETTE[..ch as usize].join("|");
    let filter = format!(
        "{input_pad}{pan}{gain_stage},showwavespic=s={w}x{h}:colors={colors}:scale={scale_mode}:split_channels=1"
    );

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

/// Sample rate of the PCM decoded for waveform envelopes. Full-rate decoding keeps
/// transients that a downsampled decode would filter away.
pub const WAVEFORM_ENVELOPE_SAMPLE_RATE: u32 = 48_000;

fn envelope_cache_params(stream: usize, channel: usize, channels: usize) -> String {
    format!("a{stream}_c{channel}_of{channels}_peaks_v2")
}

/// Decodes one audio stream once and builds a peak and RMS envelope per channel (Swift
/// `NativeWaveformRenderer.generateChannelWaveforms`). `on_progress` receives the envelopes
/// decoded so far, at most every 250 ms, so the waveform can draw in while it decodes.
/// Envelopes are cached per channel in the preview cache; cache failures never fail a decode.
pub fn decode_waveform_envelopes(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    channels: u32,
    duration: f64,
    cancel: &CancelFlag,
    mut on_progress: impl FnMut(Vec<WaveformEnvelope>),
) -> Result<Vec<WaveformEnvelope>, WaveformError> {
    let channels = channels.clamp(1, 64) as usize;
    let stream = audio_stream_index.unwrap_or(0);
    let cached: Vec<WaveformEnvelope> = (0..channels)
        .map_while(|channel| {
            crate::system::read_preview_cache_bytes(
                "waveform_envelope",
                input,
                &envelope_cache_params(stream, channel, channels),
                "bin",
            )
            .and_then(|bytes| WaveformEnvelope::from_cache_bytes(&bytes))
        })
        .collect();
    if cached.len() == channels {
        return Ok(cached);
    }

    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-i"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.push(input.to_string_lossy().into_owned());
    args.extend(["-vn".into(), "-map".into(), format!("0:a:{stream}")]);
    // The interleaved PCM must have exactly `channels` channels, or envelopes mix channels
    // and stretch in time. Wider streams map channels one to one without remixing.
    let mut filters = Vec::new();
    if channels == 1 {
        args.extend(["-ac".into(), "1".into()]);
    } else {
        let mapping: Vec<String> = (0..channels).map(|c| format!("c{c}=c{c}")).collect();
        filters.push(format!("pan={channels}c|{}", mapping.join("|")));
    }
    // Keep delayed tracks and timestamp gaps on the source timeline.
    let rate = WAVEFORM_ENVELOPE_SAMPLE_RATE;
    filters.push(format!("aresample={rate}:async=1:first_pts=0"));
    args.extend([
        "-af".into(),
        filters.join(","),
        "-ar".into(),
        rate.to_string(),
        "-f".into(),
        "f32le".into(),
        "-c:a".into(),
        "pcm_f32le".into(),
        "pipe:1".into(),
    ]);

    let mut child = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stderr = child.stderr.take();
    let stderr_reader = thread::spawn(move || {
        let mut text = String::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.take(64 * 1024).read_to_string(&mut text);
        }
        text
    });
    let mut builder = StreamingWaveformEnvelope::new(
        channels,
        f64::from(rate),
        duration,
        StreamingWaveformEnvelope::DEFAULT_MAX_BINS,
    );
    let mut stdout = child.stdout.take().ok_or(WaveformError::EmptyOutput)?;
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(WaveformError::Cancelled);
        }
        let read = match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err.into());
            }
        };
        builder.append(&buffer[..read]);
        if let Some(partial) = builder.snapshot_if_due() {
            on_progress(partial);
        }
    }
    let status = child.wait()?;
    let stderr = stderr_reader.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Err(WaveformError::Cancelled);
    }
    if !status.success() {
        return Err(if stderr.trim().is_empty() {
            WaveformError::EmptyOutput
        } else {
            WaveformError::EncodeFailed(extract_ffmpeg_error_reason(&stderr, status.code()))
        });
    }
    if builder.frame_count() == 0 {
        return Err(WaveformError::EmptyOutput);
    }
    let envelopes = builder.channel_envelopes();
    for (channel, envelope) in envelopes.iter().enumerate() {
        if let Some(bytes) = envelope.to_cache_bytes() {
            crate::system::write_preview_cache_bytes(
                "waveform_envelope",
                input,
                &envelope_cache_params(stream, channel, channels),
                "bin",
                &bytes,
            );
        }
    }
    Ok(envelopes)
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
    on_progress: F,
) -> Result<(), WaveformError>
where
    F: FnMut(FfmpegProgress),
{
    render_native_waveform_video_with_background(
        ffmpeg_path,
        input,
        output,
        config,
        trim,
        None,
        cancel,
        on_progress,
    )
}

/// Decodes and cover-crops an optional background image (PNG/JPEG/WebP) into a `w x h` BGRA8888 buffer.
fn load_waveform_background_bgra(path: &Path, width: u32, height: u32) -> Option<Vec<u8>> {
    let img = image::open(path).ok()?;
    let resized = img.resize_to_fill(width, height, image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    let mut bgra = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for px in rgba.pixels() {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }
    Some(bgra)
}

/// Normalizes PCM samples in-place so the peak magnitude reaches `0.95` when enabled.
fn normalize_pcm_samples_in_place(samples: &mut [f32]) {
    let peak = samples
        .iter()
        .fold(0.0f32, |acc, &s| if s.is_finite() { acc.max(s.abs()) } else { acc });
    if peak > 1e-5 {
        let gain = (0.95 / peak).clamp(0.1, 64.0);
        for s in samples.iter_mut() {
            if s.is_finite() {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
    }
}

/// Variant of `render_native_waveform_video` supporting an optional custom background image.
#[allow(clippy::too_many_arguments)]
pub fn render_native_waveform_video_with_background<F>(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    config: &NativeWaveformRenderConfig,
    trim: &TrimPlan,
    background_image: Option<&Path>,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(), WaveformError>
where
    F: FnMut(FfmpegProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(WaveformError::Cancelled);
    }
    let existed_before = output.exists();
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

    let mut samples: Vec<f32> = pcm_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c))
        .collect();
    if config.normalize {
        normalize_pcm_samples_in_place(&mut samples);
    }

    let fps = config.fps.clamp(15, 60);
    let w = (config.width.max(16) & !1).max(16);
    let h = (config.height.max(16) & !1).max(16);
    let duration_secs = samples.len() as f64 / SAMPLE_RATE as f64;
    let total_frames = ((duration_secs * fps as f64).ceil() as usize).max(1);
    let hop = (SAMPLE_RATE / fps) as usize;
    let band_count = config.band_count.clamp(8, 128);
    let bg_bgra = if !config.transparent_background {
        background_image.and_then(|p| load_waveform_background_bgra(p, w, h))
    } else {
        None
    };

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
        let ext = output
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase();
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
        ]);
        if matches!(ext.as_str(), "mp4" | "mov" | "m4v") {
            enc_args.extend(["-movflags".into(), "+faststart".into()]);
        }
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

    let mut analyzer = AudioFrequencyAnalyzer::with_distribution(
        band_count,
        2048,
        SAMPLE_RATE as f64,
        config.frequency_distribution,
    );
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
            amc_core::render_waveform_frame_with_background(
                &mut canvas,
                config,
                bands,
                &mut anim,
                bg_bgra.as_deref(),
            );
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
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        return Err(WaveformError::Cancelled);
    }
    if !enc_status.success() {
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        let msg = extract_ffmpeg_error_reason(&enc_err_text, enc_status.code());
        return Err(WaveformError::EncodeFailed(msg));
    }
    if let Some(e) = write_err
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        return Err(WaveformError::Spawn(e));
    }

    on_progress(FfmpegProgress {
        fraction: 1.0,
        finished: true,
        ..Default::default()
    });
    Ok(())
}

/// Renders a native 7-style waveform visualizer directly into an experimental **AV2**
/// (`.mkv` or `.ivf`) video via `BGRA -> ffmpeg (yuv4mpegpipe) | avmenc` + pure-Rust Matroska
/// muxing with Opus/AAC audio (resolving Swift `IMPROVEMENT_PLAN.md` AV2 waveform support).
#[allow(clippy::too_many_arguments)]
pub fn render_native_waveform_av2<F>(
    ffmpeg_path: &Path,
    avmenc_path: &Path,
    input: &Path,
    output: &Path,
    config: &NativeWaveformRenderConfig,
    av2_settings: &amc_core::Av2Settings,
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
    let existed_before = output.exists();

    const SAMPLE_RATE: u32 = 48_000;
    let fps = config.fps.clamp(15, 60);
    let w = (config.width.max(320) / 2) * 2;
    let h = (config.height.max(180) / 2) * 2;
    let band_count = config.band_count.clamp(8, 128);

    // 1. Decode mono f32le PCM for FFT animation frames
    let mut dec_args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
    ];
    if let Some(start) = trim.start.filter(|&s| s.is_finite() && s > 0.0005) {
        dec_args.push("-ss".into());
        dec_args.push(format!("{start:.6}"));
    }
    dec_args.push("-i".into());
    dec_args.push(input.to_string_lossy().into_owned());
    if let Some(end) = trim.end.filter(|&e| e.is_finite() && e > 0.0) {
        let start = trim.start.unwrap_or(0.0).max(0.0);
        if end > start {
            dec_args.push("-t".into());
            dec_args.push(format!("{:.6}", end - start));
        }
    }
    dec_args.extend([
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        SAMPLE_RATE.to_string(),
        "-f".into(),
        "f32le".into(),
        "pipe:1".into(),
    ]);

    let mut dec_child = Command::new(ffmpeg_path)
        .args(&dec_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let dec_stdout = dec_child.stdout.take();
    let dec_stderr = dec_child.stderr.take();
    let dec_out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = dec_stdout {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let dec_err_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut e) = dec_stderr {
            let _ = e.read_to_string(&mut buf);
        }
        buf
    });
    let dec_status = wait_child_cancellable(&mut dec_child, &cancel)?;
    let dec_stdout_bytes = dec_out_handle.join().unwrap_or_default();
    let dec_stderr_text = dec_err_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Err(WaveformError::Cancelled);
    }
    if !dec_status.success() {
        return Err(WaveformError::EncodeFailed(extract_ffmpeg_error_reason(
            &dec_stderr_text,
            dec_status.code(),
        )));
    }
    if dec_stdout_bytes.len() < 4 {
        return Err(WaveformError::EncodeFailed(
            "Input contains no decodable audio samples".into(),
        ));
    }

    let mut samples = Vec::with_capacity(dec_stdout_bytes.len() / 4);
    for chunk in dec_stdout_bytes.as_chunks::<4>().0 {
        samples.push(f32::from_le_bytes(*chunk));
    }
    if config.normalize {
        normalize_pcm_samples_in_place(&mut samples);
    }
    let hop = (SAMPLE_RATE / fps).max(1) as usize;
    let total_frames = samples.len().div_ceil(hop).max(1);

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let scratch = tempfile::tempdir()?;
    let target_ivf = match av2_settings.container {
        amc_core::Av2Container::Ivf => output.to_path_buf(),
        amc_core::Av2Container::Mkv => scratch.path().join("waveform.ivf"),
    };

    let bit_depth = av2_settings.bit_depth.resolve(Some(8));
    let pix_fmt = if bit_depth >= 10 {
        "yuv420p10le"
    } else {
        "yuv420p"
    };

    // 2. Pipe BGRA frames -> ffmpeg (yuv4mpegpipe) -> avmenc
    let ff_args = vec![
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
        "-pix_fmt".to_string(),
        pix_fmt.to_string(),
        "-f".to_string(),
        "yuv4mpegpipe".to_string(),
        "-strict".to_string(),
        "-1".to_string(),
        "pipe:1".to_string(),
    ];
    let avm_args =
        amc_core::build_av2_waveform_avmenc_args(w, h, fps, av2_settings, &target_ivf);

    let mut ff_child = Command::new(ffmpeg_path)
        .args(&ff_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let ff_stdout = ff_child
        .stdout
        .take()
        .ok_or_else(|| WaveformError::EncodeFailed("Failed to capture ffmpeg y4m stdout".into()))?;
    let ff_stderr = ff_child.stderr.take();
    let ff_err_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = ff_stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });

    let mut avm_child = match Command::new(avmenc_path)
        .args(&avm_args)
        .stdin(Stdio::from(ff_stdout))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            let _ = ff_child.kill();
            let _ = ff_child.wait();
            let _ = ff_err_handle.join();
            return Err(WaveformError::Spawn(err));
        }
    };
    let avm_stderr = avm_child.stderr.take();
    let avm_err_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = avm_stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });

    let mut analyzer = AudioFrequencyAnalyzer::with_distribution(
        band_count,
        2048,
        SAMPLE_RATE as f64,
        config.frequency_distribution,
    );
    let mut anim = WaveformAnimationState::new(band_count);
    let mut canvas = BgraCanvas::new(w, h);
    let fft_len = analyzer.fft_size();
    let mut write_err: Option<std::io::Error> = None;

    let (ff_wd_done, ff_wd) =
        crate::converter::spawn_cancel_watchdog(ff_child.id(), std::sync::Arc::clone(&cancel));
    let (avm_wd_done, avm_wd) =
        crate::converter::spawn_cancel_watchdog(avm_child.id(), std::sync::Arc::clone(&cancel));

    if let Some(mut stdin) = ff_child.stdin.take() {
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
            render_waveform_frame_with_background(&mut canvas, config, bands, &mut anim, None);
            if let Err(e) = stdin.write_all(&canvas.data) {
                write_err = Some(e);
                break;
            }
            if frame_idx % 5 == 0 || frame_idx + 1 == total_frames {
                on_progress(FfmpegProgress {
                    fraction: ((frame_idx + 1) as f64 / total_frames as f64) * 0.88,
                    out_time_secs: (frame_idx + 1) as f64 / fps as f64,
                    ..Default::default()
                });
            }
        }
        let _ = stdin.flush();
    }

    ff_wd_done.store(true, Ordering::Release);
    avm_wd_done.store(true, Ordering::Release);
    let _ = ff_wd.join();
    let _ = avm_wd.join();

    if cancel.load(Ordering::Relaxed) {
        let _ = ff_child.kill();
        let _ = avm_child.kill();
    }
    let avm_status_res = wait_child_cancellable(&mut avm_child, &cancel);
    if avm_status_res.as_ref().map(|s| !s.success()).unwrap_or(true) {
        let _ = ff_child.kill();
    }
    let ff_status_res = wait_child_cancellable(&mut ff_child, &cancel);
    let avm_err_text = avm_err_handle.join().unwrap_or_default();
    let ff_err_text = ff_err_handle.join().unwrap_or_default();
    let avm_status = avm_status_res?;
    let ff_status = ff_status_res?;

    if cancel.load(Ordering::Relaxed) {
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        return Err(WaveformError::Cancelled);
    }
    if !avm_status.success() {
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        return Err(WaveformError::EncodeFailed(
            amc_core::extract_avmenc_error_reason(&avm_err_text, avm_status.code()),
        ));
    }
    if !ff_status.success() {
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        return Err(WaveformError::EncodeFailed(extract_ffmpeg_error_reason(
            &ff_err_text,
            ff_status.code(),
        )));
    }
    if let Some(e) = write_err
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        if !existed_before {
            let _ = std::fs::remove_file(output);
        }
        return Err(WaveformError::Spawn(e));
    }

    // 3. Mux AV2 IVF + Opus/AAC audio into Matroska when MKV container is requested
    if av2_settings.container == amc_core::Av2Container::Mkv {
        let audio_bitrate_kbps = match av2_settings.audio_bitrate {
            amc_core::AudioBitrate::K128 => 128,
            amc_core::AudioBitrate::K192 => 192,
            amc_core::AudioBitrate::K256 => 256,
            amc_core::AudioBitrate::K320 => 320,
        };
        let av2_trim = amc_core::Av2TrimPlan {
            start: trim.start.unwrap_or(0.0).max(0.0),
            end: trim.end,
        };
        let audio_tracks = crate::av2::extract_av2_audio_tracks(
            ffmpeg_path,
            input,
            scratch.path(),
            av2_trim,
            av2_settings.audio_codec,
            audio_bitrate_kbps,
            &cancel,
        )
        .map_err(|e| match e {
            crate::av2::Av2RunError::Cancelled => WaveformError::Cancelled,
            other => WaveformError::EncodeFailed(other.to_string()),
        })?;

        let key_indices = amc_core::detect_ivf_keyframe_indices(&target_ivf)
            .unwrap_or_else(|_| vec![0]);
        let video_track = amc_core::MatroskaVideoTrack::av2(w, h, fps, 1, None).with_color(
            amc_core::MatroskaColorMetadata {
                bits_per_channel: Some(bit_depth),
                matrix_coefficients: Some(1),
                transfer_characteristics: Some(1),
                primaries: Some(1),
                range: Some(1),
            },
        );
        if let Err(err) = amc_core::write_matroska_from_ivf(
            output,
            &video_track,
            &target_ivf,
            &key_indices,
            &audio_tracks,
            None,
        ) {
            if !existed_before {
                let _ = std::fs::remove_file(output);
            }
            return Err(WaveformError::EncodeFailed(err.to_string()));
        }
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
    fn decodes_per_channel_envelopes_with_progress() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("stereo.wav");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=0.5*sin(2*PI*440*t)|0.1*sin(2*PI*220*t):d=1.5:s=44100",
                "-c:a",
                "pcm_f32le",
            ])
            .arg(&audio)
            .status()
            .unwrap();
        assert!(status.success());
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let envelopes =
            decode_waveform_envelopes(&ffmpeg, &audio, None, 2, 1.5, &cancel, |_| {}).unwrap();
        assert_eq!(envelopes.len(), 2);
        let left = &envelopes[0];
        assert!((left.duration() - 1.5).abs() < 0.01, "{}", left.duration());
        let peak = left.peak(0.0, 1.5, left.level(1.5));
        assert!((peak.max - 0.5).abs() < 0.01 && (peak.min + 0.5).abs() < 0.01);
        // A sine's RMS is its amplitude over root two.
        let rms = left.rms(0.0, 1.5, left.level(1.5)).unwrap();
        assert!((rms - 0.5 / 2f32.sqrt()).abs() < 0.01, "{rms}");
        let right = envelopes[1].peak(0.0, 1.5, 0);
        assert!((right.max - 0.1).abs() < 0.01);
        // The second decode reads the cache.
        let cached =
            decode_waveform_envelopes(&ffmpeg, &audio, None, 2, 1.5, &cancel, |_| {}).unwrap();
        assert_eq!(cached, envelopes);
        // A cancelled decode stops without output.
        cancel.store(true, Ordering::Relaxed);
        let err = decode_waveform_envelopes(&ffmpeg, &audio, None, 1, 1.5, &cancel, |_| {});
        assert!(matches!(err, Err(WaveformError::Cancelled)));
    }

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

        // 1. Extract timeline waveform PNG (mono + multi-channel split_channels)
        let png = extract_waveform_png(&ffmpeg, &audio, 640, 64).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let png_mono =
            extract_waveform_png_for_stream_channels(&ffmpeg, &audio, Some(0), 1, 640, 48, false, 1.0)
                .unwrap();
        assert!(png_mono.starts_with(b"\x89PNG"));
        let png_6ch =
            extract_waveform_png_for_stream_channels(&ffmpeg, &audio, Some(0), 6, 640, 84, false, 1.0)
                .unwrap();
        assert!(png_6ch.starts_with(b"\x89PNG"));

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

use amc_core::{
    FfmpegCommand, FfmpegProgress, FfmpegProgressParser, StreamCopyEndCut,
    extract_ffmpeg_error_reason,
};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use thiserror::Error;

pub type CancelFlag = Arc<AtomicBool>;

#[derive(Debug, Clone)]
pub enum ConversionEvent {
    Progress(FfmpegProgress),
    Completed,
    Cancelled,
}

#[derive(Debug, Error)]
pub enum ConversionError {
    #[error("Failed to start ffmpeg: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Conversion cancelled")]
    Cancelled,
    #[error("FFmpeg exited with code {code:?}: {stderr}")]
    FfmpegFailed { code: Option<i32>, stderr: String },
}

/// Runs an `FfmpegCommand` synchronously on the caller's worker thread, streaming parsed
/// `-progress pipe:1` updates via `on_progress` and checking `cancel` cooperatively.
pub fn run_conversion<F>(
    ffmpeg_path: &Path,
    command: &FfmpegCommand,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(), ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(ConversionError::Cancelled);
    }

    if let Some(parent) = command.output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let existed_before = command.output_path.exists();
    let is_pattern_or_special = is_ffmpeg_sequence_pattern(&command.output_path)
        || command.output_path.as_os_str() == "-"
        || command.output_path.is_dir();

    let mut child = Command::new(ffmpeg_path)
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    // Drain stderr on a dedicated thread into a bounded tail buffer (64 KiB) so FFmpeg
    // can never deadlock on a full pipe or grow RAM unbounded on long/noisy encodes.
    let stderr_handle = thread::spawn(move || {
        const MAX_STDERR_BYTES: usize = 64 * 1024;
        let mut ring: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
        if let Some(mut err) = stderr {
            let mut chunk = [0u8; 4096];
            loop {
                match err.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        if n >= MAX_STDERR_BYTES {
                            ring.clear();
                            ring.extend(&chunk[n - MAX_STDERR_BYTES..n]);
                        } else {
                            let overflow = (ring.len() + n).saturating_sub(MAX_STDERR_BYTES);
                            if overflow > 0 {
                                ring.drain(..overflow);
                            }
                            ring.extend(&chunk[..n]);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let bytes: Vec<u8> = ring.into_iter().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    });

    // Cancellation watchdog thread sends SIGTERM and escalates to SIGKILL if blocked on stdout.
    let (finished_flag, watchdog) = spawn_cancel_watchdog(child.id(), Arc::clone(&cancel));

    let mut parser =
        FfmpegProgressParser::new(command.effective_duration).with_frame_rate(command.source_fps);
    let mut cancelled_during_run = false;
    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                cancelled_during_run = true;
                let _ = child.kill();
                break;
            }
            let Ok(line) = line else { break };
            if let Some(progress) = parser.push_line(&line) {
                on_progress(progress);
            }
        }
    }

    // Stop watchdog before reaping `child` so `child_id` cannot be recycled and signalled.
    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    let status = wait_child_cancellable(&mut child, &cancel)?;
    if cancel.load(Ordering::Relaxed) && !status.success() {
        cancelled_during_run = true;
    }
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancelled_during_run || (cancel.load(Ordering::Relaxed) && !status.success()) {
        if !existed_before && !is_pattern_or_special {
            let _ = std::fs::remove_file(&command.output_path);
        }
        return Err(ConversionError::Cancelled);
    }

    if !status.success() {
        if !existed_before && !is_pattern_or_special {
            let _ = std::fs::remove_file(&command.output_path);
        }
        let reason = extract_ffmpeg_error_reason(&stderr_text, status.code());
        return Err(ConversionError::FfmpegFailed {
            code: status.code(),
            stderr: reason,
        });
    }

    // Verify FFmpeg actually produced a non-empty output file (Swift `FFMPEGConverter+OutputFiles`).
    if !is_pattern_or_special {
        match std::fs::metadata(&command.output_path) {
            Ok(meta) if meta.is_file() && meta.len() == 0 => {
                if !existed_before {
                    let _ = std::fs::remove_file(&command.output_path);
                }
                return Err(ConversionError::FfmpegFailed {
                    code: status.code(),
                    stderr: format!(
                        "FFmpeg exited cleanly but produced an empty (0-byte) output file: {}",
                        command.output_path.display()
                    ),
                });
            }
            Err(_) => {
                return Err(ConversionError::FfmpegFailed {
                    code: status.code(),
                    stderr: format!(
                        "FFmpeg exited cleanly but the expected output file was not created: {}",
                        command.output_path.display()
                    ),
                });
            }
            _ => {}
        }
    }

    Ok(())
}

/// Returns `true` only if `path`'s filename contains an FFmpeg printf integer sequence specifier
/// such as `%d` or `%04d` (not literal `%` characters like `50%_final.mp4` or `%20`).
fn is_ffmpeg_sequence_pattern(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let bytes = name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'%' {
                i += 2;
                continue;
            }
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b'd' | b'i' | b'u') {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Creates a unique `<stem>_generations` output directory for multi-generation recursive encoding
/// (Swift `FFMPEGConverter.swift` recursive encoding).
pub fn prepare_recursive_generation_dir(
    output_dir: &Path,
    stem: &str,
) -> std::io::Result<std::path::PathBuf> {
    let base_name = format!("{stem}_generations");
    let primary = output_dir.join(&base_name);
    if !primary.exists() {
        std::fs::create_dir_all(&primary)?;
        return Ok(primary);
    }
    for idx in 2..10_000 {
        let candidate = output_dir.join(format!("{base_name}_{idx}"));
        if !candidate.exists() {
            std::fs::create_dir_all(&candidate)?;
            return Ok(candidate);
        }
    }
    std::fs::create_dir_all(&primary)?;
    Ok(primary)
}

/// Returns the generation output path `<dir>/<stem>_gen001.<ext>` (3-digit zero-padded).
pub fn recursive_generation_output_path(
    gen_dir: &Path,
    stem: &str,
    generation: u32,
    ext: &str,
) -> std::path::PathBuf {
    let clean_ext = ext.trim_start_matches('.');
    if clean_ext.is_empty() {
        gen_dir.join(format!("{stem}_gen{generation:03}"))
    } else {
        gen_dir.join(format!("{stem}_gen{generation:03}.{clean_ext}"))
    }
}

/// Inspects video packets around `requested_end` via FFmpeg's `framecrc` muxer to find a clean
/// B-frame-safe end cut point for Stream Copy trims (Swift `StreamCopyEndCut`).
pub fn probe_stream_copy_clean_end_cut(
    ffmpeg_path: &Path,
    input: &Path,
    seek_args: &[String],
    requested_end: f64,
    cancel: &CancelFlag,
) -> StreamCopyEndCut {
    if cancel.load(Ordering::Relaxed) || !requested_end.is_finite() || requested_end <= 0.0 {
        return StreamCopyEndCut::Unknown;
    }
    let args = StreamCopyEndCut::listing_arguments(input, seek_args, requested_end);
    let Ok(mut child) = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return StreamCopyEndCut::Unknown;
    };
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_string(&mut buf);
        }
        buf
    });
    let Ok(status) = wait_child_cancellable(&mut child, cancel) else {
        return StreamCopyEndCut::Unknown;
    };
    let text = reader.join().unwrap_or_default();
    if !status.success() || cancel.load(Ordering::Relaxed) {
        return StreamCopyEndCut::Unknown;
    }
    StreamCopyEndCut::from_listing(&text, requested_end)
}

/// Waits for a spawned child process while polling `cancel` cooperatively without any PID-reuse race.
/// Sends SIGTERM on Unix and escalates to `child.kill()` if the process does not exit promptly.
pub(crate) fn wait_child_cancellable(
    child: &mut std::process::Child,
    cancel: &CancelFlag,
) -> std::io::Result<std::process::ExitStatus> {
    wait_child_cancellable_with_timeout(child, cancel, None).map(|(st, _)| st)
}

/// Same as `wait_child_cancellable`, plus an optional wall-clock timeout.
/// Returns `(ExitStatus, timed_out)`.
pub(crate) fn wait_child_cancellable_with_timeout(
    child: &mut std::process::Child,
    cancel: &CancelFlag,
    timeout: Option<std::time::Duration>,
) -> std::io::Result<(std::process::ExitStatus, bool)> {
    let started = std::time::Instant::now();
    let mut sigterm_sent_at: Option<std::time::Instant> = None;
    let mut timed_out = false;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, timed_out));
        }
        let expired = timeout.is_some_and(|t| started.elapsed() >= t);
        if expired {
            timed_out = true;
        }
        if cancel.load(Ordering::Relaxed) || expired {
            match sigterm_sent_at {
                None => {
                    terminate_pid(child.id());
                    #[cfg(not(unix))]
                    let _ = child.kill();
                    sigterm_sent_at = Some(std::time::Instant::now());
                }
                Some(t) if t.elapsed() >= std::time::Duration::from_millis(800) => {
                    let _ = child.kill();
                }
                _ => {}
            }
        }
        thread::sleep(std::time::Duration::from_millis(40));
    }
}

/// Spawns a cancellation watchdog that sends `SIGTERM` on cancellation and escalates
/// to `SIGKILL` after 800 ms if the child has not exited yet.
/// Always set the returned `AtomicBool` to `true` and `.join()` the thread BEFORE calling `child.wait()`.
pub(crate) fn spawn_cancel_watchdog(
    child_id: u32,
    cancel: CancelFlag,
) -> (Arc<AtomicBool>, thread::JoinHandle<()>) {
    spawn_cancel_watchdog_inner(child_id, cancel, false)
}

/// Process-group variant of `spawn_cancel_watchdog` for children spawned with `setpgid(0, 0)`
/// (e.g. `yt-dlp` spawning helper `ffmpeg` processes) so cancellation signals the entire group.
pub(crate) fn spawn_cancel_watchdog_pgroup(
    child_id: u32,
    cancel: CancelFlag,
) -> (Arc<AtomicBool>, thread::JoinHandle<()>) {
    spawn_cancel_watchdog_inner(child_id, cancel, true)
}

fn spawn_cancel_watchdog_inner(
    child_id: u32,
    cancel: CancelFlag,
    process_group: bool,
) -> (Arc<AtomicBool>, thread::JoinHandle<()>) {
    let finished = Arc::new(AtomicBool::new(false));
    let finished_watch = Arc::clone(&finished);
    let handle = thread::spawn(move || {
        let mut sigterm_sent_at: Option<std::time::Instant> = None;
        while !finished_watch.load(Ordering::Acquire) {
            if cancel.load(Ordering::Relaxed) {
                match sigterm_sent_at {
                    None => {
                        if process_group {
                            terminate_pgroup(child_id);
                        } else {
                            terminate_pid(child_id);
                        }
                        sigterm_sent_at = Some(std::time::Instant::now());
                    }
                    Some(t) if t.elapsed() >= std::time::Duration::from_millis(800) => {
                        if process_group {
                            kill_pgroup(child_id);
                        } else {
                            kill_pid(child_id);
                        }
                        break;
                    }
                    _ => {}
                }
            }
            thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    (finished, handle)
}

#[cfg(unix)]
pub(crate) fn terminate_pgroup(pgid: u32) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    unsafe {
        let _ = kill(-(pgid as i32), SIGTERM);
    }
}

#[cfg(not(unix))]
pub(crate) fn terminate_pgroup(pgid: u32) {
    terminate_pid(pgid);
}

#[cfg(unix)]
pub(crate) fn kill_pgroup(pgid: u32) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGKILL: i32 = 9;
    unsafe {
        let _ = kill(-(pgid as i32), SIGKILL);
    }
}

#[cfg(not(unix))]
pub(crate) fn kill_pgroup(pgid: u32) {
    kill_pid(pgid);
}

#[cfg(unix)]
pub(crate) fn terminate_pid(pid: u32) {
    if pid == 0 || pid > i32::MAX as u32 {
        return;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    unsafe {
        let _ = kill(pid as i32, SIGTERM);
    }
}

#[cfg(not(unix))]
pub(crate) fn terminate_pid(_pid: u32) {}

#[cfg(unix)]
pub(crate) fn kill_pid(pid: u32) {
    if pid == 0 || pid > i32::MAX as u32 {
        return;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGKILL: i32 = 9;
    unsafe {
        let _ = kill(pid as i32, SIGKILL);
    }
}

#[cfg(not(unix))]
pub(crate) fn kill_pid(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::probe::probe_file;
    use crate::thumbnail::extract_thumbnail_png;
    use amc_core::{ExportPreset, FfmpegCommandBuilder, PresetOptions, TrimPlan};

    #[test]
    fn end_to_end_generate_probe_thumbnail_and_convert() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return; // Skip if ffmpeg/ffprobe not installed
        };

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sample.mp4");
        let dst = dir.path().join("sample_h264.mp4");

        // Generate a 2-second test video with color bars + sine tone
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=25:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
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

        // 1. Probe with ffprobe
        let meta = probe_file(&ffprobe, &src).unwrap();
        assert!(meta.has_video());
        assert!(meta.has_audio());
        let v = meta.primary_video().unwrap();
        assert_eq!(v.oriented_dimensions(), Some((640, 360)));
        assert!(meta.duration.unwrap() > 1.5);

        // 2. Extract PNG thumbnail
        let png = extract_thumbnail_png(&ffmpeg, &src, meta.duration, 160, 90).unwrap();
        assert!(png.starts_with(b"\x89PNG"));

        // 3. Convert with H.264 preset + live progress tracking
        let cmd = FfmpegCommandBuilder::build(
            &src,
            &dst,
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            meta.duration,
        )
        .unwrap();

        let mut progress_events = 0usize;
        run_conversion(&ffmpeg, &cmd, Arc::new(AtomicBool::new(false)), |_| {
            progress_events += 1;
        })
        .unwrap();

        assert!(dst.exists());
        assert!(progress_events >= 1);

        // 4. Verify filmstrip extraction + trimmed & cropped conversion
        let strip = crate::filmstrip::extract_filmstrip_png(&ffmpeg, &src, meta.duration, 6, 80, 45)
            .unwrap();
        assert!(strip.starts_with(b"\x89PNG"));

        let dst_cropped = dir.path().join("sample_cropped.mp4");
        let crop = amc_core::CropRect::centered_for_aspect(640, 360, amc_core::CropAspectPreset::Ratio1x1)
            .unwrap();
        let trim = TrimPlan {
            start: Some(0.5),
            end: Some(1.5),
        };
        let cmd_crop = FfmpegCommandBuilder::build_with_crop(
            &src,
            &dst_cropped,
            ExportPreset::H264,
            &PresetOptions::default(),
            &trim,
            Some(&crop),
            Some((640, 360)),
            meta.duration,
        )
        .unwrap();
        run_conversion(&ffmpeg, &cmd_crop, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let out_meta = probe_file(&ffprobe, &dst_cropped).unwrap();
        assert_eq!(out_meta.primary_video().unwrap().oriented_dimensions(), Some((360, 360)));
        assert!(out_meta.duration.unwrap() <= 1.25);

        // 5. Verify multi-track Audio Track Routing (keep track 2 only, mute all, stereo mixdown)
        let multi = dir.path().join("multi_audio.mkv");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:duration=1",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&multi)
            .status()
            .unwrap();
        assert!(status.success());

        let multi_meta = probe_file(&ffprobe, &multi).unwrap();
        assert_eq!(multi_meta.audio_streams.len(), 2);

        // 5a: Mute all
        let mut mute_cfg = amc_core::AudioRoutingConfig::from_streams(&multi_meta.audio_streams);
        mute_cfg.mute_all = true;
        let muted_out = dir.path().join("muted.mp4");
        let cmd_mute = FfmpegCommandBuilder::build_full(
            &multi,
            &muted_out,
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            None,
            Some(&mute_cfg),
            Some((320, 180)),
            multi_meta.duration,
        )
        .unwrap();
        run_conversion(&ffmpeg, &cmd_mute, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        assert_eq!(probe_file(&ffprobe, &muted_out).unwrap().audio_streams.len(), 0);

        // 5b: Mix both tracks down to single stereo track
        let mut mix_cfg = amc_core::AudioRoutingConfig::from_streams(&multi_meta.audio_streams);
        mix_cfg.mixdown_to_stereo = true;
        let mixed_out = dir.path().join("mixed.mp4");
        let cmd_mix = FfmpegCommandBuilder::build_full(
            &multi,
            &mixed_out,
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            None,
            Some(&mix_cfg),
            Some((320, 180)),
            multi_meta.duration,
        )
        .unwrap();
        run_conversion(&ffmpeg, &cmd_mix, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let mixed_meta = probe_file(&ffprobe, &mixed_out).unwrap();
        assert_eq!(mixed_meta.audio_streams.len(), 1);
        assert_eq!(mixed_meta.audio_streams[0].channels, Some(2));

        // 6. Verify Metadata Edits + Timecode Override + Soft-Mux SRT Subtitles
        let srt_path = dir.path().join("sample.srt");
        std::fs::write(
            &srt_path,
            "1\n00:00:00,000 --> 00:00:01,500\nHello from Aagedal Media Converter 5.0\n",
        )
        .unwrap();
        let meta_edits = amc_core::MetadataEdits {
            title: Some("Studio Master".to_string()),
            artist: Some("Truls".to_string()),
            comment: Some("Verified".to_string()),
            timecode_override: Some("01:00:00:00".to_string()),
            ..Default::default()
        };
        let sub = amc_core::SubtitleAttachment::new(srt_path);
        let sub_out = dir.path().join("with_meta_and_sub.mp4");
        let cmd_meta = FfmpegCommandBuilder::build_with_extras(
            &src,
            &sub_out,
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &amc_core::CommandExtras {
                metadata_edits: Some(&meta_edits),
                subtitle: Some(&sub),
                ..Default::default()
            },
            Some((640, 360)),
            meta.duration,
        )
        .unwrap();
        run_conversion(&ffmpeg, &cmd_meta, Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let out_sub_meta = probe_file(&ffprobe, &sub_out).unwrap();
        assert_eq!(out_sub_meta.subtitle_streams.len(), 1);
        assert_eq!(
            out_sub_meta.tags.get("title").map(String::as_str),
            Some("Studio Master")
        );
        assert_eq!(out_sub_meta.timecode.as_deref(), Some("01:00:00:00"));
    }

    #[test]
    fn sequence_pattern_detection_ignores_literal_percent_in_filenames_and_dirs() {
        assert!(is_ffmpeg_sequence_pattern(Path::new("/tmp/frame_%04d.png")));
        assert!(is_ffmpeg_sequence_pattern(Path::new("/tmp/img_%d.jpg")));
        assert!(!is_ffmpeg_sequence_pattern(Path::new("/tmp/Sale_50%_final.mp4")));
        assert!(!is_ffmpeg_sequence_pattern(Path::new("/media/100%/my%20clip.mov")));
        assert!(!is_ffmpeg_sequence_pattern(Path::new("/tmp/100%%done.mp4")));
    }
}

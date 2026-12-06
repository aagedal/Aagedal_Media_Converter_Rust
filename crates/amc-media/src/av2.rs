//! Subprocess runner for experimental AV2 (`avmenc`) encoding via `ffmpeg (y4m) | avmenc (.ivf)`,
//! supporting parallel frame-range chunked encoding, IVF concatenation, and streaming Matroska
//! (`.mkv`) muxing (ported from Swift `FFMPEGConverter+AV2*.swift`).

use crate::converter::{CancelFlag, wait_child_cancellable};
use amc_core::{
    Av2Container, Av2Settings, Av2SourceGeometry, Av2TrimPlan, CropRect, FfmpegProgress,
    MatroskaMetadata, MatroskaVideoTrack, build_av2_command, build_av2_segment_plan,
    concatenate_ivf_segments, extract_avmenc_error_reason, extract_ffmpeg_error_reason,
    write_matroska_from_ivf,
};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::thread;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Av2RunError {
    #[error("avmenc binary not found — install AVM/avmenc or configure its path in Settings → Tools")]
    MissingAvmenc,
    #[error("Invalid AV2 plan: {0}")]
    Plan(String),
    #[error("AV2 conversion cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    ProcessFailed(String),
    #[error("IVF concatenation failed: {0}")]
    Ivf(#[from] amc_core::IvfError),
    #[error("Matroska muxing failed: {0}")]
    Matroska(#[from] amc_core::MatroskaMuxError),
}

/// Runs a single `ffmpeg (y4m) | avmenc (.ivf)` piped encode with cooperative cancellation.
fn run_ffmpeg_to_avmenc_pipe(
    ffmpeg_path: &Path,
    avmenc_path: &Path,
    ffmpeg_args: &[String],
    avmenc_args: &[String],
    cancel: &CancelFlag,
) -> Result<(), Av2RunError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }

    let mut ff_child = Command::new(ffmpeg_path)
        .args(ffmpeg_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let ff_stdout = ff_child
        .stdout
        .take()
        .ok_or_else(|| Av2RunError::ProcessFailed("Failed to capture ffmpeg y4m stdout".into()))?;
    let ff_stderr = ff_child.stderr.take();
    let ff_err_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = ff_stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });

    let mut avm_child = match Command::new(avmenc_path)
        .args(avmenc_args)
        .stdin(Stdio::from(ff_stdout))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = ff_child.kill();
            let _ = ff_child.wait();
            return Err(Av2RunError::Io(e));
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

    let avm_status = wait_child_cancellable(&mut avm_child, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        let _ = ff_child.kill();
    }
    let ff_status = wait_child_cancellable(&mut ff_child, cancel)?;

    let avm_err = avm_err_handle.join().unwrap_or_default();
    let ff_err = ff_err_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }
    if !avm_status.success() {
        return Err(Av2RunError::ProcessFailed(extract_avmenc_error_reason(
            &avm_err,
            avm_status.code(),
        )));
    }
    if !ff_status.success() {
        return Err(Av2RunError::ProcessFailed(extract_ffmpeg_error_reason(
            &ff_err,
            ff_status.code(),
        )));
    }
    Ok(())
}

/// Runs an end-to-end AV2 export (single or parallel chunked `ffmpeg | avmenc`, optional IVF
/// concatenation, and optional pure-Rust Matroska `.mkv` muxing).
#[allow(clippy::too_many_arguments)]
pub fn run_av2_conversion<F>(
    ffmpeg_path: &Path,
    avmenc_path: &Path,
    input: &Path,
    output: &Path,
    geometry: &Av2SourceGeometry,
    trim: Av2TrimPlan,
    crop: Option<&CropRect>,
    settings: &Av2Settings,
    metadata: Option<&MatroskaMetadata>,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(), Av2RunError>
where
    F: FnMut(FfmpegProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let scratch = tempfile::tempdir()?;
    let target_ivf: PathBuf = match settings.container {
        Av2Container::Ivf => output.to_path_buf(),
        Av2Container::Mkv => scratch.path().join("encoded.ivf"),
    };

    let (out_w, out_h, fps_num, fps_den, keyframe_indices) = if let Some(plan) =
        build_av2_segment_plan(input, scratch.path(), geometry, trim, crop, settings)
            .map_err(Av2RunError::Plan)?
    {
        let total = plan.segments.len();
        let mut completed = 0usize;
        let mut seg_paths = Vec::with_capacity(total);

        // Run chunks in parallel batches bounded by segment count
        let results: Vec<Result<PathBuf, Av2RunError>> = thread::scope(|scope| {
            let handles: Vec<_> = plan
                .segments
                .iter()
                .map(|seg| {
                    let cancel_ref = &cancel;
                    scope.spawn(move || {
                        run_ffmpeg_to_avmenc_pipe(
                            ffmpeg_path,
                            avmenc_path,
                            &seg.ffmpeg_args,
                            &seg.avmenc_args,
                            cancel_ref,
                        )?;
                        Ok(seg.output_ivf.clone())
                    })
                })
                .collect();

            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(Av2RunError::ProcessFailed("AV2 worker panicked".into())))
                })
                .collect()
        });

        for res in results {
            let p = res?;
            seg_paths.push(p);
            completed += 1;
            on_progress(FfmpegProgress {
                fraction: (completed as f64 / total as f64) * 0.92,
                ..Default::default()
            });
        }

        let concat = concatenate_ivf_segments(&seg_paths, &target_ivf)?;
        (
            concat.width as u32,
            concat.height as u32,
            concat.fps_numerator,
            concat.fps_denominator,
            concat.keyframe_indices,
        )
    } else {
        let cmd = build_av2_command(input, &target_ivf, geometry, trim, crop, settings)
            .map_err(Av2RunError::Plan)?;
        on_progress(FfmpegProgress {
            fraction: 0.05,
            ..Default::default()
        });
        run_ffmpeg_to_avmenc_pipe(
            ffmpeg_path,
            avmenc_path,
            &cmd.ffmpeg_args,
            &cmd.avmenc_args,
            &cancel,
        )?;
        on_progress(FfmpegProgress {
            fraction: 0.92,
            ..Default::default()
        });
        (
            cmd.output_width,
            cmd.output_height,
            cmd.fps_numerator,
            cmd.fps_denominator,
            vec![0],
        )
    };

    if settings.container == Av2Container::Mkv {
        let video_track = MatroskaVideoTrack::av2(out_w, out_h, fps_num, fps_den, None);
        write_matroska_from_ivf(
            output,
            &video_track,
            &target_ivf,
            &keyframe_indices,
            &[],
            metadata,
        )?;
    }

    on_progress(FfmpegProgress {
        fraction: 1.0,
        finished: true,
        ..Default::default()
    });
    Ok(())
}

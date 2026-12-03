use crate::converter::{CancelFlag, ConversionError, run_conversion};
use amc_core::{FfmpegProgress, MergeMode, MergePlan, MergePlanError, PresetOptions};
use std::io::Write;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MergeError {
    #[error("{0}")]
    Plan(#[from] MergePlanError),
    #[error("Failed to create temporary concat manifest: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Conversion(#[from] ConversionError),
}

/// Executes a `MergePlan` (either lossless concat demuxer stream copy or full
/// filter_complex re-encode with resolution normalization & optional crossfades).
pub fn run_merge<F>(
    ffmpeg_path: &Path,
    plan: &MergePlan,
    options: &PresetOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(), MergeError>
where
    F: FnMut(FfmpegProgress),
{
    match plan.mode {
        MergeMode::StreamCopy => {
            let mut list_file = tempfile::Builder::new()
                .prefix("amc_concat_")
                .suffix(".txt")
                .tempfile()?;
            let content = plan.build_concat_list_content();
            list_file.write_all(content.as_bytes())?;
            list_file.flush()?;

            let cmd = plan.build_stream_copy_command(list_file.path())?;
            run_conversion(ffmpeg_path, &cmd, cancel, on_progress)?;
            Ok(())
        }
        MergeMode::Reencode => {
            let cmd = plan.build_reencode_command(options)?;
            run_conversion(ffmpeg_path, &cmd, cancel, on_progress)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::probe::probe_file;
    use amc_core::{ExportPreset, MergeClip, MergeResolution, MergeTransition, TrimPlan};
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use uuid::Uuid;

    fn generate_clip(ffmpeg: &Path, path: &Path, color_expr: &str, freq: u32, dur: u32) {
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                &format!("{color_expr}=size=320x180:rate=25:duration={dur}"),
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={freq}:duration={dur}"),
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn merges_clips_with_stream_copy_and_reencode_crossfade() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let c1_path = dir.path().join("c1.mp4");
        let c2_path = dir.path().join("c2.mp4");
        generate_clip(&ffmpeg, &c1_path, "testsrc2", 440, 2);
        generate_clip(&ffmpeg, &c2_path, "smptebars", 660, 2);

        let clips = vec![
            MergeClip {
                id: Uuid::new_v4(),
                path: c1_path.clone(),
                trim: TrimPlan::default(),
                source_duration: Some(2.0),
                has_video: true,
                has_audio: true,
                dimensions: Some((320, 180)),
            },
            MergeClip {
                id: Uuid::new_v4(),
                path: c2_path.clone(),
                trim: TrimPlan::default(),
                source_duration: Some(2.0),
                has_video: true,
                has_audio: true,
                dimensions: Some((320, 180)),
            },
        ];

        // 1. Stream Copy merge (~4.0s)
        let copy_out = dir.path().join("merged_copy.mp4");
        let copy_plan = MergePlan {
            clips: clips.clone(),
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: copy_out.clone(),
            preset: ExportPreset::H264,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        run_merge(&ffmpeg, &copy_plan, &PresetOptions::default(), cancel.clone(), |_| {}).unwrap();
        let copy_meta = probe_file(&ffprobe, &copy_out).unwrap();
        assert!(copy_meta.duration.unwrap() >= 3.7);

        // 2. Re-encode merge with 0.5s crossfade (~3.5s) and 720p upscale
        let xfade_out = dir.path().join("merged_xfade.mp4");
        let xfade_plan = MergePlan {
            clips,
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Hd720p,
            transition: MergeTransition::Crossfade05s,
            fps: 25,
            output_path: xfade_out.clone(),
            preset: ExportPreset::H264,
        };
        let mut progress_count = 0usize;
        run_merge(
            &ffmpeg,
            &xfade_plan,
            &PresetOptions::default(),
            cancel,
            |_| progress_count += 1,
        )
        .unwrap();
        assert!(progress_count >= 1);
        let xfade_meta = probe_file(&ffprobe, &xfade_out).unwrap();
        assert_eq!(
            xfade_meta.primary_video().unwrap().oriented_dimensions(),
            Some((1280, 720))
        );
        let dur = xfade_meta.duration.unwrap();
        assert!(
            (dur - 3.5).abs() < 0.35,
            "expected crossfaded duration near 3.5s, got {dur}"
        );
    }
}

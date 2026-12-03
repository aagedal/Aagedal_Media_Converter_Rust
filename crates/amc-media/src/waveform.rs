use std::path::Path;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WaveformError {
    #[error("Failed to run ffmpeg for waveform: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Waveform extraction returned empty output (file may have no audio)")]
    EmptyOutput,
}

/// Renders a transparent horizontal audio waveform PNG (`width × height`) in one fast FFmpeg pass
/// for overlaying on the interactive trim timeline.
pub fn extract_waveform_png(
    ffmpeg_path: &Path,
    input: &Path,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, WaveformError> {
    let w = width.clamp(120, 2048);
    let h = height.clamp(24, 512);
    let filter = format!("aformat=channel_layouts=mono,showwavespic=s={w}x{h}:colors=0x38bdf8:scale=sqrt");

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
        .output()?;

    if output.stdout.is_empty() {
        return Err(WaveformError::EmptyOutput);
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::converter::run_conversion;
    use crate::probe::probe_file;
    use amc_core::{ExportPreset, FfmpegCommandBuilder, PresetOptions, TrimPlan, WaveformResolution};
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

        // 2. Render Waveform Video preset to MP4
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
    }
}

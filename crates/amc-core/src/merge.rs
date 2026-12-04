use crate::command::{FfmpegCommand, TrimPlan};
use crate::preset::{ExportPreset, HardwareAccel, PresetOptions};
use crate::queue::QueueItemId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MergePlanError {
    #[error("At least 2 clips are required to merge")]
    TooFewClips,
    #[error("Crossfade duration ({crossfade:.2}s) must be shorter than every clip (shortest is {shortest:.2}s)")]
    CrossfadeTooLong { crossfade: f64, shortest: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MergeMode {
    #[default]
    Reencode,
    StreamCopy,
}

impl MergeMode {
    pub const ALL: &'static [Self] = &[Self::Reencode, Self::StreamCopy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Reencode => "Re-encode (Normalized)",
            Self::StreamCopy => "Stream Copy (Fast Concat)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MergeResolution {
    #[default]
    MatchFirst,
    Uhd4K,
    Fhd1080p,
    Hd720p,
    Vertical1080p,
}

impl MergeResolution {
    pub const ALL: &'static [Self] = &[
        Self::MatchFirst,
        Self::Uhd4K,
        Self::Fhd1080p,
        Self::Hd720p,
        Self::Vertical1080p,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::MatchFirst => "Match First Clip",
            Self::Uhd4K => "4K (3840×2160)",
            Self::Fhd1080p => "1080p (1920×1080)",
            Self::Hd720p => "720p (1280×720)",
            Self::Vertical1080p => "Vertical (1080×1920)",
        }
    }

    pub fn dimensions(self, first_clip: Option<(u32, u32)>) -> (u32, u32) {
        match self {
            Self::MatchFirst => {
                let (w, h) = first_clip.unwrap_or((1920, 1080));
                // Ensure even dimensions for yuv420p/yuv422p encoders
                ((w / 2).max(1) * 2, (h / 2).max(1) * 2)
            }
            Self::Uhd4K => (3840, 2160),
            Self::Fhd1080p => (1920, 1080),
            Self::Hd720p => (1280, 720),
            Self::Vertical1080p => (1080, 1920),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MergeTransition {
    #[default]
    Cut,
    Crossfade05s,
    Crossfade10s,
    Crossfade15s,
}

impl MergeTransition {
    pub const ALL: &'static [Self] = &[
        Self::Cut,
        Self::Crossfade05s,
        Self::Crossfade10s,
        Self::Crossfade15s,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Hard Cut",
            Self::Crossfade05s => "Crossfade 0.5s",
            Self::Crossfade10s => "Crossfade 1.0s",
            Self::Crossfade15s => "Crossfade 1.5s",
        }
    }

    pub fn duration_secs(self) -> f64 {
        match self {
            Self::Cut => 0.0,
            Self::Crossfade05s => 0.5,
            Self::Crossfade10s => 1.0,
            Self::Crossfade15s => 1.5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MergeClip {
    pub id: QueueItemId,
    pub path: PathBuf,
    pub trim: TrimPlan,
    pub source_duration: Option<f64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub dimensions: Option<(u32, u32)>,
}

impl MergeClip {
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Clip")
            .to_string()
    }

    pub fn effective_duration(&self) -> f64 {
        self.trim
            .effective_duration(self.source_duration)
            .unwrap_or(1.0)
            .max(0.05)
    }
}

#[derive(Debug, Clone)]
pub struct MergePlan {
    pub clips: Vec<MergeClip>,
    pub mode: MergeMode,
    pub resolution: MergeResolution,
    pub transition: MergeTransition,
    pub fps: u32,
    pub output_path: PathBuf,
    pub preset: ExportPreset,
}

impl MergePlan {
    /// Total stitched output duration accounting for trim ranges and crossfade overlaps.
    pub fn total_duration(&self) -> f64 {
        if self.clips.is_empty() {
            return 0.0;
        }
        let raw_sum: f64 = self.clips.iter().map(|c| c.effective_duration()).sum();
        let xfade = if self.mode == MergeMode::Reencode {
            self.transition.duration_secs()
        } else {
            0.0
        };
        let overlap = xfade * (self.clips.len().saturating_sub(1) as f64);
        (raw_sum - overlap).max(0.05)
    }

    /// Generates an FFmpeg concat demuxer manifest (`ffconcat version 1.0`).
    pub fn build_concat_list_content(&self) -> String {
        let mut out = String::from("ffconcat version 1.0\n");
        for clip in &self.clips {
            let escaped = clip
                .path
                .to_string_lossy()
                .replace('\'', "'\\''");
            out.push_str(&format!("file '{escaped}'\n"));
            if let Some(start) = clip.trim.start
                && start > 0.0005
            {
                out.push_str(&format!("inpoint {start:.3}\n"));
            }
            if let Some(end) = clip.trim.end
                && end > 0.0005
            {
                out.push_str(&format!("outpoint {end:.3}\n"));
            }
        }
        out
    }

    /// Builds a lossless concat-demuxer stream copy FFmpeg command.
    pub fn build_stream_copy_command(
        &self,
        concat_list_path: &Path,
    ) -> Result<FfmpegCommand, MergePlanError> {
        if self.clips.len() < 2 {
            return Err(MergePlanError::TooFewClips);
        }

        let args = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            concat_list_path.to_string_lossy().into_owned(),
            "-c".into(),
            "copy".into(),
            "-movflags".into(),
            "+faststart".into(),
            self.output_path.to_string_lossy().into_owned(),
        ];

        Ok(FfmpegCommand {
            args,
            output_path: self.output_path.clone(),
            effective_duration: Some(self.total_duration()),
        })
    }

    /// Builds a full filter_complex re-encoding stitch command supporting mixed resolutions,
    /// framerates, audio layouts, optional per-clip trims, and crossfade transitions.
    pub fn build_reencode_command(
        &self,
        options: &PresetOptions,
    ) -> Result<FfmpegCommand, MergePlanError> {
        if self.clips.len() < 2 {
            return Err(MergePlanError::TooFewClips);
        }

        let xfade = self.transition.duration_secs();
        if xfade > 0.0 {
            let shortest = self
                .clips
                .iter()
                .map(|c| c.effective_duration())
                .fold(f64::INFINITY, f64::min);
            if shortest <= xfade + 0.05 {
                return Err(MergePlanError::CrossfadeTooLong {
                    crossfade: xfade,
                    shortest,
                });
            }
        }

        let any_video = self.clips.iter().any(|c| c.has_video);
        let any_audio = self.clips.iter().any(|c| c.has_audio);
        let (target_w, target_h) = self
            .resolution
            .dimensions(self.clips.iter().find_map(|c| c.dimensions));
        let fps = self.fps.clamp(12, 120);

        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
        ];

        let uses_vaapi = any_video
            && options.hardware_accel == HardwareAccel::Vaapi
            && !matches!(
                self.preset,
                ExportPreset::ProRes | ExportPreset::DnxHr | ExportPreset::Av1
            );
        if uses_vaapi {
            let vaapi_dev = std::env::var("AMC_VAAPI_DEVICE")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/dev/dri/renderD128".to_string());
            args.extend(["-vaapi_device".into(), vaapi_dev]);
        }

        for clip in &self.clips {
            if let Some(start) = clip.trim.start
                && start > 0.0005
            {
                args.push("-ss".into());
                args.push(format!("{start:.3}"));
            }
            if let Some(end) = clip.trim.end
                && end > 0.0005
            {
                let dur = (end - clip.trim.start.unwrap_or(0.0)).max(0.05);
                args.push("-t".into());
                args.push(format!("{dur:.3}"));
            }
            args.push("-i".into());
            args.push(clip.path.to_string_lossy().into_owned());
        }

        let mut filters: Vec<String> = Vec::new();
        let n = self.clips.len();

        // Normalize each input's video & audio streams
        for (idx, clip) in self.clips.iter().enumerate() {
            let dur = clip.effective_duration();
            if any_video {
                if clip.has_video {
                    filters.push(format!(
                        "[{idx}:v]scale={target_w}:{target_h}:force_original_aspect_ratio=decrease,pad={target_w}:{target_h}:(ow-iw)/2:(oh-ih)/2:color=black,fps={fps},format=yuv420p,setsar=1,setpts=PTS-STARTPTS[v{idx}]"
                    ));
                } else {
                    filters.push(format!(
                        "color=c=black:s={target_w}x{target_h}:r={fps}:d={dur:.3},format=yuv420p,setsar=1,setpts=PTS-STARTPTS[v{idx}]"
                    ));
                }
            }
            if any_audio {
                if clip.has_audio {
                    filters.push(format!(
                        "[{idx}:a]aformat=sample_rates=48000:channel_layouts=stereo,asetpts=PTS-STARTPTS[a{idx}]"
                    ));
                } else {
                    filters.push(format!(
                        "anullsrc=r=48000:cl=stereo:d={dur:.3},asetpts=PTS-STARTPTS[a{idx}]"
                    ));
                }
            }
        }

        // Stitch either with concat or chained xfade + acrossfade
        if xfade <= 0.0 {
            let mut concat_inputs = String::new();
            for idx in 0..n {
                if any_video {
                    concat_inputs.push_str(&format!("[v{idx}]"));
                }
                if any_audio {
                    concat_inputs.push_str(&format!("[a{idx}]"));
                }
            }
            let v_flag = if any_video { 1 } else { 0 };
            let a_flag = if any_audio { 1 } else { 0 };
            let mut out_labels = String::new();
            if any_video {
                out_labels.push_str("[vout]");
            }
            if any_audio {
                out_labels.push_str("[aout]");
            }
            filters.push(format!(
                "{concat_inputs}concat=n={n}:v={v_flag}:a={a_flag}{out_labels}"
            ));
        } else {
            if any_video {
                let mut prev_label = "v0".to_string();
                let mut cumulative_dur = self.clips[0].effective_duration();
                for (idx, clip) in self.clips.iter().enumerate().skip(1) {
                    let offset = (cumulative_dur - xfade).max(0.0);
                    let out_label = if idx == n - 1 {
                        "vout".to_string()
                    } else {
                        format!("vx{idx}")
                    };
                    filters.push(format!(
                        "[{prev_label}][v{idx}]xfade=transition=fade:duration={xfade:.3}:offset={offset:.3}[{out_label}]"
                    ));
                    prev_label = out_label;
                    cumulative_dur = offset + clip.effective_duration();
                }
            }
            if any_audio {
                let mut prev_label = "a0".to_string();
                for idx in 1..n {
                    let out_label = if idx == n - 1 {
                        "aout".to_string()
                    } else {
                        format!("ax{idx}")
                    };
                    filters.push(format!(
                        "[{prev_label}][a{idx}]acrossfade=d={xfade:.3}:c1=tri:c2=tri[{out_label}]"
                    ));
                    prev_label = out_label;
                }
            }
        }

        // Optional loudness normalization on merged audio
        let final_audio_label = if any_audio && options.loudness.is_enabled() {
            filters.push(format!(
                "[aout]{}[aout_norm]",
                options.loudness.to_single_pass_filter()
            ));
            "[aout_norm]"
        } else {
            "[aout]"
        };

        let final_video_label = if uses_vaapi {
            let upload = if self.preset == ExportPreset::H265 {
                "format=p010|nv12,hwupload"
            } else {
                "format=nv12,hwupload"
            };
            filters.push(format!("[vout]{upload}[vout_hw]"));
            "[vout_hw]"
        } else {
            "[vout]"
        };

        args.push("-filter_complex".into());
        args.push(filters.join(";"));

        if any_video {
            args.extend(["-map".into(), final_video_label.into()]);
            Self::append_video_codec(&mut args, self.preset, options);
        } else {
            args.push("-vn".into());
        }

        if any_audio {
            args.extend(["-map".into(), final_audio_label.into()]);
            Self::append_audio_codec(&mut args, self.preset, options);
        } else {
            args.push("-an".into());
        }

        let ext = self
            .output_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "mp4" | "mov" | "m4v") {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }

        args.push(self.output_path.to_string_lossy().into_owned());

        Ok(FfmpegCommand {
            args,
            output_path: self.output_path.clone(),
            effective_duration: Some(self.total_duration()),
        })
    }

    fn append_video_codec(args: &mut Vec<String>, preset: ExportPreset, options: &PresetOptions) {
        let crf = options.quality.h264_crf();
        let speed = options.speed.x26x_preset();
        match preset {
            ExportPreset::H265 => {
                match options.hardware_accel {
                    #[cfg(target_os = "macos")]
                    HardwareAccel::VideoToolbox => {
                        args.extend(["-c:v".into(), "hevc_videotoolbox".into(), "-q:v".into(), "65".into()]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend(["-c:v".into(), "hevc_nvenc".into(), "-cq".into(), format!("{}", crf + 3)]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_vaapi".into(),
                            "-qp".into(),
                            format!("{}", options.quality.h265_crf()),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx265".into(),
                            "-crf".into(),
                            format!("{}", crf + 3),
                            "-preset".into(),
                            speed.into(),
                        ]);
                    }
                }
                args.extend(["-tag:v".into(), "hvc1".into()]);
            }
            ExportPreset::ProRes => {
                args.extend([
                    "-c:v".into(),
                    "prores_ks".into(),
                    "-profile:v".into(),
                    options.prores_profile.ks_profile_index().into(),
                    "-pix_fmt".into(),
                    options.prores_profile.pixel_format().into(),
                ]);
            }
            ExportPreset::DnxHr => {
                args.extend([
                    "-c:v".into(),
                    "dnxhd".into(),
                    "-profile:v".into(),
                    options.dnxhr_profile.ffmpeg_profile().into(),
                    "-pix_fmt".into(),
                    options.dnxhr_profile.pixel_format().into(),
                ]);
            }
            ExportPreset::Av1 => {
                args.extend([
                    "-c:v".into(),
                    "libsvtav1".into(),
                    "-crf".into(),
                    format!("{}", options.quality.av1_crf()),
                    "-preset".into(),
                    format!("{}", options.speed.svtav1_preset()),
                ]);
            }
            _ => {
                // Default to H.264
                match options.hardware_accel {
                    #[cfg(target_os = "macos")]
                    HardwareAccel::VideoToolbox => {
                        args.extend(["-c:v".into(), "h264_videotoolbox".into(), "-q:v".into(), "65".into()]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend(["-c:v".into(), "h264_nvenc".into(), "-cq".into(), format!("{crf}")]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "h264_vaapi".into(),
                            "-qp".into(),
                            format!("{crf}"),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx264".into(),
                            "-crf".into(),
                            format!("{crf}"),
                            "-preset".into(),
                            speed.into(),
                        ]);
                    }
                }
                if options.hardware_accel != HardwareAccel::Vaapi {
                    args.extend(["-pix_fmt".into(), "yuv420p".into()]);
                }
            }
        }
    }

    fn append_audio_codec(args: &mut Vec<String>, preset: ExportPreset, options: &PresetOptions) {
        match preset {
            ExportPreset::ProRes | ExportPreset::DnxHr => {
                args.extend(["-c:a".into(), "pcm_s24le".into(), "-ar".into(), "48000".into()]);
            }
            ExportPreset::Av1 => {
                args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), "192k".into()]);
            }
            _ => {
                args.extend([
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    options.audio_bitrate.ffmpeg_value().into(),
                    "-ar".into(),
                    "48000".into(),
                ]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn sample_clip(name: &str, dur: f64) -> MergeClip {
        MergeClip {
            id: Uuid::new_v4(),
            path: PathBuf::from(name),
            trim: TrimPlan::default(),
            source_duration: Some(dur),
            has_video: true,
            has_audio: true,
            dimensions: Some((1920, 1080)),
        }
    }

    #[test]
    fn builds_concat_manifest_with_trims() {
        let mut c1 = sample_clip("/tmp/clip's 1.mp4", 5.0);
        c1.trim = TrimPlan {
            start: Some(1.0),
            end: Some(4.0),
        };
        let c2 = sample_clip("/tmp/clip2.mp4", 3.0);
        let plan = MergePlan {
            clips: vec![c1, c2],
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 30,
            output_path: PathBuf::from("/tmp/out.mp4"),
            preset: ExportPreset::H264,
        };
        let manifest = plan.build_concat_list_content();
        assert!(manifest.contains("file '/tmp/clip'\\''s 1.mp4'"));
        assert!(manifest.contains("inpoint 1.000"));
        assert!(manifest.contains("outpoint 4.000"));
        assert!((plan.total_duration() - 6.0).abs() < 1e-6);
    }

    #[test]
    fn builds_reencode_crossfade_filter_graph_and_duration() {
        let plan = MergePlan {
            clips: vec![sample_clip("a.mp4", 4.0), sample_clip("b.mp4", 3.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Crossfade10s,
            fps: 30,
            output_path: PathBuf::from("/tmp/merged.mp4"),
            preset: ExportPreset::H264,
        };
        // 4 + 3 - 1.0 overlap = 6.0s
        assert!((plan.total_duration() - 6.0).abs() < 1e-6);
        let cmd = plan
            .build_reencode_command(&PresetOptions::default())
            .expect("should build crossfade command");
        let fc_idx = cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
        let fc = &cmd.args[fc_idx + 1];
        assert!(fc.contains("xfade=transition=fade:duration=1.000:offset=3.000"));
        assert!(fc.contains("acrossfade=d=1.000"));
    }

    #[test]
    fn rejects_crossfade_longer_than_clip() {
        let plan = MergePlan {
            clips: vec![sample_clip("a.mp4", 0.8), sample_clip("b.mp4", 3.0)],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Crossfade10s,
            fps: 30,
            output_path: PathBuf::from("/tmp/merged.mp4"),
            preset: ExportPreset::H264,
        };
        assert!(matches!(
            plan.build_reencode_command(&PresetOptions::default()),
            Err(MergePlanError::CrossfadeTooLong { .. })
        ));
    }
}

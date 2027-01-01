//! Matte sidecar for sources with alpha whose export format drops it (Swift
//! `FFMPEGCommandBuilder`, "Matte Sidecar"). A second FFmpeg pass re-reads the source with the
//! main command's inputs, trim and video filters, keeps only the alpha as a black-and-white
//! picture, and encodes it with the main video encoder and settings.

use super::{FfmpegCommand, FfmpegCommandBuilder};
use crate::metadata::pixel_format_has_alpha;
use std::path::{Path, PathBuf};

/// Pins a 16-bit alpha format first: FFmpeg can't negotiate formats for `alphaextract` right
/// after `scale` (the presets' desqueeze and resize), and 16 bits keep 10/12-bit alpha.
pub const MATTE_EXTRACTION_FILTER: &str = "format=yuva444p16le,alphaextract";

/// Encoders that keep alpha when no pixel format is given.
const ALPHA_PRESERVING_DEFAULT_ENCODERS: &[&str] = &[
    "png",
    "apng",
    "tiff",
    "exr",
    "dpx",
    "bmp",
    "targa",
    "sgi",
    "libjxl",
    "libopenjpeg",
    "ffv1",
    "qtrle",
];
const VIDEO_CODEC_KEYS: &[&str] = &["-c:v", "-vcodec", "-codec:v", "-c:v:0", "-codec:v:0"];
const PIXEL_FORMAT_KEYS: &[&str] = &["-pix_fmt", "-pix_fmt:v", "-pix_fmt:v:0"];

/// Value-less options the matte drops (re-added where needed).
const STRIPPED_FLAGS: &[&str] = &["-an", "-sn", "-dn", "-vn", "-shortest"];
/// One-value options for audio, subtitles, data, attachments, mapping or filter graphs, none
/// of which the matte carries.
const STRIPPED_OPTIONS: &[&str] = &[
    "-map",
    "-acodec",
    "-scodec",
    "-dcodec",
    "-ab",
    "-aq",
    "-ar",
    "-ac",
    "-af",
    "-sample_fmt",
    "-channel_layout",
    "-ch_layout",
    "-attach",
    "-filter_complex",
    "-lavfi",
    "-filter_complex_script",
    "-progress",
    "-aframes",
];

fn last_value<'a>(keys: &[&str], args: &'a [String]) -> Option<&'a str> {
    let index = args.iter().rposition(|a| keys.contains(&a.as_str()))?;
    args.get(index + 1).map(String::as_str)
}

/// Where output options start: just past the last `-i <input>`.
fn output_options_start(args: &[String]) -> usize {
    args.iter()
        .rposition(|a| a == "-i")
        .map_or(0, |i| (i + 2).min(args.len()))
}

/// The output options of a full command: everything after the inputs except the output path.
fn output_options(args: &[String]) -> &[String] {
    let start = output_options_start(args);
    &args[start..args.len().saturating_sub(1).max(start)]
}

/// `clip.mp4` → `clip_matte.mp4`, next to the main output.
pub fn matte_sidecar_path(output: &Path) -> PathBuf {
    let stem = output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match output.extension() {
        Some(ext) => format!("{stem}_matte.{}", ext.to_string_lossy()),
        None => format!("{stem}_matte"),
    };
    output.with_file_name(name)
}

/// [`matte_sidecar_path`], numbered so it never replaces an existing file or the source.
pub fn unique_matte_sidecar_path(output: &Path, source: &Path) -> PathBuf {
    let candidate = matte_sidecar_path(output);
    if candidate != source && !candidate.exists() {
        return candidate;
    }
    let stem = candidate
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = candidate
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (1..10_000u32)
        .map(|n| candidate.with_file_name(format!("{stem}_{n}{ext}")))
        .find(|p| p != source && !p.exists())
        .unwrap_or(candidate)
}

/// Whether a finished command's video keeps its alpha channel, or is copied unchanged. Only
/// output options count, so a rawvideo `-pix_fmt bgra` input doesn't.
pub fn output_keeps_alpha(args: &[String]) -> bool {
    let output = output_options(args);
    let codec = last_value(VIDEO_CODEC_KEYS, output).map(str::to_ascii_lowercase);
    if codec.as_deref() == Some("copy") {
        return true;
    }
    if let Some(pixel_format) = last_value(PIXEL_FORMAT_KEYS, output) {
        return pixel_format_has_alpha(pixel_format);
    }
    codec.is_some_and(|c| ALPHA_PRESERVING_DEFAULT_ENCODERS.contains(&c.as_str()))
}

/// The main file's output options cut down to the video encoder settings, so the matte is
/// encoded like the main video: codec, profile, bitrate, pixel format, container options, frame
/// rate and video filters.
pub fn matte_output_options(output_options: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let mut index = 0;
    while index < output_options.len() {
        let option = output_options[index].as_str();
        if STRIPPED_FLAGS.contains(&option) {
            index += 1;
            continue;
        }
        let targets_other_stream = option
            .split(':')
            .skip(1)
            .any(|s| matches!(s, "a" | "s" | "d" | "t"));
        if option.starts_with('-')
            && index + 1 < output_options.len()
            && (STRIPPED_OPTIONS.contains(&option)
                || targets_other_stream
                || option.starts_with("-map_")
                || option.starts_with("-metadata")
                || option.starts_with("-disposition"))
        {
            index += 2;
            continue;
        }
        result.push(output_options[index].clone());
        index += 1;
    }
    result
}

/// The second pass that writes `matte_output` for `main`. `None` when the main video is built
/// by a filter graph, where the matte couldn't be guaranteed to line up.
pub fn matte_sidecar_command(main: &FfmpegCommand, matte_output: &Path) -> Option<FfmpegCommand> {
    let args = &main.args;
    if args.len() < 2 {
        return None;
    }
    let uses_video_graph = args.windows(2).any(|pair| {
        matches!(pair[0].as_str(), "-filter_complex" | "-lavfi")
            && (pair[1].contains("[0:v") || pair[1].contains("[0]") || pair[1].contains("[0:0]"))
    });
    if uses_video_graph || args.iter().any(|a| a == "-filter_complex_script") {
        return None;
    }

    // Globals and inputs, without audio filter graphs whose outputs would be left unconnected.
    // The progress reporter stays: the runner reads it.
    let start = output_options_start(args);
    let mut matte_args = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < start {
        if matches!(args[index].as_str(), "-filter_complex" | "-lavfi") && index + 1 < start {
            index += 2;
            continue;
        }
        matte_args.push(args[index].clone());
        index += 1;
    }

    let mut options = matte_output_options(output_options(args));
    // Before any hardware upload, so the matte is extracted from software frames.
    FfmpegCommandBuilder::append_video_filter(&mut options, MATTE_EXTRACTION_FILTER);
    matte_args.extend(["-map".to_string(), "0:v:0".to_string()]);
    matte_args.extend(options);
    matte_args.extend(["-an", "-sn", "-dn"].map(String::from));
    matte_args.push(matte_output.to_string_lossy().into_owned());
    Some(FfmpegCommand {
        args: matte_args,
        output_path: matte_output.to_path_buf(),
        effective_duration: main.effective_duration,
        source_fps: main.source_fps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::TrimPlan;
    use crate::preset::{ExportPreset, PresetOptions};

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn names_the_matte_next_to_the_export() {
        assert_eq!(
            matte_sidecar_path(Path::new("/out/clip_h264.mp4")),
            Path::new("/out/clip_h264_matte.mp4")
        );
        assert_eq!(
            matte_sidecar_path(Path::new("/out/clip")),
            Path::new("/out/clip_matte")
        );
    }

    #[test]
    fn tells_whether_the_output_keeps_alpha() {
        let h264 = strings(&[
            "-pix_fmt", "bgra", "-i", "in.mov", "-c:v", "libx264", "-pix_fmt", "yuv420p", "out.mp4",
        ]);
        assert!(!output_keeps_alpha(&h264));
        let prores_4444 = strings(&[
            "-i",
            "in.mov",
            "-c:v",
            "prores_ks",
            "-pix_fmt",
            "yuva444p10le",
            "out.mov",
        ]);
        assert!(output_keeps_alpha(&prores_4444));
        assert!(output_keeps_alpha(&strings(&[
            "-i", "in.mov", "-c:v", "png", "out.mov"
        ])));
        assert!(output_keeps_alpha(&strings(&[
            "-i", "in.mov", "-c:v", "copy", "out.mov"
        ])));
    }

    #[test]
    fn matte_pass_reuses_trim_encoder_and_filters_without_audio() {
        let main = FfmpegCommandBuilder::build(
            Path::new("/tmp/clip.mov"),
            Path::new("/tmp/clip_h264.mp4"),
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan {
                start: Some(2.5),
                end: Some(10.0),
            },
            Some(30.0),
        )
        .unwrap();
        let matte = matte_sidecar_command(&main, Path::new("/tmp/clip_h264_matte.mp4")).unwrap();
        let args = &matte.args;
        let has = |a: &str| args.iter().any(|x| x == a);
        let value = |k: &str| {
            args.iter()
                .position(|x| x == k)
                .map(|i| args[i + 1].as_str())
        };

        assert_eq!(value("-ss"), Some("2.500"));
        assert_eq!(value("-t"), Some("7.500"));
        assert_eq!(value("-c:v"), Some("libx264"));
        assert_eq!(value("-pix_fmt"), Some("yuv420p"));
        assert_eq!(value("-map"), Some("0:v:0"));
        assert_eq!(args.iter().filter(|a| *a == "-map").count(), 1);
        assert!(
            value("-vf")
                .unwrap()
                .ends_with(&format!(",{MATTE_EXTRACTION_FILTER}"))
        );
        assert!(value("-vf").unwrap().starts_with("scale="));
        assert!(!has("-c:a") && !has("-b:a") && !has("-map_metadata"));
        assert!(has("-an") && has("-sn") && has("-dn"));
        assert_eq!(
            args.last().map(String::as_str),
            Some("/tmp/clip_h264_matte.mp4")
        );
        assert_eq!(matte.output_path, Path::new("/tmp/clip_h264_matte.mp4"));
        assert_eq!(matte.effective_duration, main.effective_duration);
    }

    #[test]
    fn matte_goes_before_hardware_upload_and_skips_video_graphs() {
        let mut main = FfmpegCommand {
            args: strings(&[
                "-vaapi_device",
                "/dev/dri/renderD128",
                "-i",
                "in.mov",
                "-c:v",
                "h264_vaapi",
                "-vf",
                "scale=1920:1080,format=nv12,hwupload",
                "-c:a",
                "aac",
                "out.mp4",
            ]),
            output_path: PathBuf::from("out.mp4"),
            effective_duration: None,
            source_fps: None,
        };
        let matte = matte_sidecar_command(&main, Path::new("m.mp4")).unwrap();
        let vf = matte.args.iter().position(|a| a == "-vf").unwrap();
        assert_eq!(
            matte.args[vf + 1],
            format!("scale=1920:1080,{MATTE_EXTRACTION_FILTER},format=nv12,hwupload")
        );

        // An audio-only graph is dropped; a video graph means no matte.
        main.args = strings(&[
            "-i",
            "in.mov",
            "-filter_complex",
            "[0:a:0][0:a:1]amerge[aout]",
            "-map",
            "[aout]",
            "-c:v",
            "libx264",
            "out.mp4",
        ]);
        let matte = matte_sidecar_command(&main, Path::new("m.mp4")).unwrap();
        assert!(!matte.args.iter().any(|a| a.contains("amerge")));
        main.args = strings(&[
            "-i",
            "in.mov",
            "-filter_complex",
            "[0:v]split[a][b]",
            "-c:v",
            "libx264",
            "out.mp4",
        ]);
        assert!(matte_sidecar_command(&main, Path::new("m.mp4")).is_none());
    }
}

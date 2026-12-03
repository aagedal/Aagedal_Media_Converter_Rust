use amc_core::{AudioStream, FrameRate, HdrInfo, MediaMetadata, Ratio, SubtitleStream, VideoStream};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("ffprobe binary not found")]
    MissingBinary,
    #[error("Failed to execute ffprobe: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("ffprobe failed (exit {code:?}): {stderr}")]
    NonZeroExit { code: Option<i32>, stderr: String },
    #[error("Failed to parse ffprobe JSON: {0}")]
    ParseJson(#[from] serde_json::Error),
}

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    format_long_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    default: i32,
    #[serde(default)]
    attached_pic: i32,
}

#[derive(Debug, Deserialize)]
struct FfprobeSideData {
    side_data_type: Option<String>,
    rotation: Option<i32>,
    max_content: Option<u32>,
    max_average: Option<u32>,
    dv_profile: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    index: Option<usize>,
    codec_type: Option<String>,
    codec_name: Option<String>,
    codec_long_name: Option<String>,
    profile: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    sample_aspect_ratio: Option<String>,
    display_aspect_ratio: Option<String>,
    r_frame_rate: Option<String>,
    avg_frame_rate: Option<String>,
    bits_per_raw_sample: Option<String>,
    bit_rate: Option<String>,
    duration: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
    color_space: Option<String>,
    color_range: Option<String>,
    field_order: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    channel_layout: Option<String>,
    disposition: Option<FfprobeDisposition>,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)]
    side_data_list: Vec<FfprobeSideData>,
}

pub fn probe_file(ffprobe_path: &Path, input: &Path) -> Result<MediaMetadata, ProbeError> {
    let output = Command::new(ffprobe_path)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(input)
        .output()?;

    if !output.status.success() {
        return Err(ProbeError::NonZeroExit {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    parse_ffprobe_json(&output.stdout)
}

pub fn parse_ffprobe_json(bytes: &[u8]) -> Result<MediaMetadata, ProbeError> {
    let raw: FfprobeOutput = serde_json::from_slice(bytes)?;
    let mut meta = MediaMetadata::default();

    if let Some(fmt) = raw.format {
        meta.format_name = fmt.format_name;
        meta.format_long_name = fmt.format_long_name;
        meta.duration = fmt.duration.and_then(|s| s.parse::<f64>().ok());
        meta.size_bytes = fmt.size.and_then(|s| s.parse::<u64>().ok());
        meta.bit_rate = fmt.bit_rate.and_then(|s| s.parse::<u64>().ok());
        meta.timecode = tag_ci(&fmt.tags, "timecode");
        meta.title = tag_ci(&fmt.tags, "title");
        meta.comment = tag_ci(&fmt.tags, "comment");
    }

    for stream in raw.streams {
        let is_attached_pic = stream
            .disposition
            .as_ref()
            .map(|d| d.attached_pic != 0)
            .unwrap_or(false);

        match stream.codec_type.as_deref() {
            Some("video") if !is_attached_pic => {
                let frame_rate = stream
                    .avg_frame_rate
                    .as_deref()
                    .and_then(FrameRate::parse)
                    .or_else(|| stream.r_frame_rate.as_deref().and_then(FrameRate::parse));

                let mut rotation = tag_ci(&stream.tags, "rotate").and_then(|r| r.parse::<i32>().ok());
                let mut hdr = HdrInfo::default();
                let mut has_hdr_data = false;

                for sd in &stream.side_data_list {
                    if let Some(rot) = sd.rotation {
                        rotation = Some(rot);
                    }
                    if let Some(kind) = sd.side_data_type.as_deref() {
                        if kind.contains("Mastering display") {
                            hdr.mastering_display = Some("Present".to_string());
                            has_hdr_data = true;
                        } else if kind.contains("Content light level") {
                            if let (Some(max_c), Some(max_a)) = (sd.max_content, sd.max_average) {
                                hdr.content_light_level = Some(format!("{max_c}/{max_a} nits"));
                                has_hdr_data = true;
                            }
                        } else if kind.contains("DOVI") || sd.dv_profile.is_some() {
                            hdr.dolby_vision = Some(
                                sd.dv_profile
                                    .map(|p| format!("Profile {p}"))
                                    .unwrap_or_else(|| "Present".to_string()),
                            );
                            has_hdr_data = true;
                        }
                    }
                }

                let is_interlaced = stream.field_order.as_deref().map(|fo| {
                    matches!(fo, "tt" | "bb" | "tb" | "bt")
                });
                let has_alpha = stream
                    .pix_fmt
                    .as_deref()
                    .map(|pf| pf.contains("rgba") || pf.contains("bgra") || pf.contains("yuva") || pf.contains("argb"))
                    .unwrap_or(false);

                if meta.timecode.is_none() {
                    meta.timecode = tag_ci(&stream.tags, "timecode");
                }

                meta.video_streams.push(VideoStream {
                    index: stream.index,
                    codec: stream.codec_name,
                    codec_long_name: stream.codec_long_name,
                    profile: stream.profile,
                    width: stream.width,
                    height: stream.height,
                    pixel_format: stream.pix_fmt,
                    has_alpha,
                    pixel_aspect_ratio: stream.sample_aspect_ratio.as_deref().and_then(Ratio::parse),
                    display_aspect_ratio: stream.display_aspect_ratio.as_deref().and_then(Ratio::parse),
                    frame_rate,
                    bit_depth: stream.bits_per_raw_sample.and_then(|s| s.parse().ok()),
                    bit_rate: stream.bit_rate.and_then(|s| s.parse().ok()),
                    duration: stream.duration.and_then(|s| s.parse().ok()),
                    color_primaries: stream.color_primaries,
                    color_transfer: stream.color_transfer,
                    color_space: stream.color_space,
                    color_range: stream.color_range,
                    field_order: stream.field_order,
                    is_interlaced,
                    rotation,
                    hdr: has_hdr_data.then_some(hdr),
                });
            }
            Some("audio") => {
                meta.audio_streams.push(AudioStream {
                    index: stream.index,
                    language: tag_ci(&stream.tags, "language"),
                    title: tag_ci(&stream.tags, "title"),
                    codec: stream.codec_name,
                    codec_long_name: stream.codec_long_name,
                    sample_rate: stream.sample_rate.and_then(|s| s.parse().ok()),
                    channels: stream.channels,
                    channel_layout: stream.channel_layout,
                    bit_depth: stream.bits_per_raw_sample.and_then(|s| s.parse().ok()),
                    bit_rate: stream.bit_rate.and_then(|s| s.parse().ok()),
                    is_default: stream.disposition.map(|d| d.default != 0).unwrap_or(false),
                });
            }
            Some("subtitle") => {
                meta.subtitle_streams.push(SubtitleStream {
                    index: stream.index,
                    language: tag_ci(&stream.tags, "language"),
                    title: tag_ci(&stream.tags, "title"),
                    codec: stream.codec_name,
                });
            }
            _ => {}
        }
    }

    if meta.duration.is_none() {
        meta.duration = meta
            .video_streams
            .first()
            .and_then(|v| v.duration);
    }

    Ok(meta)
}

fn tag_ci(tags: &HashMap<String, String>, key: &str) -> Option<String> {
    tags.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

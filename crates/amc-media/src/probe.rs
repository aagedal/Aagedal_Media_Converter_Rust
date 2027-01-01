use amc_core::{
    AttachmentStream, AudioStream, C2paStatus, Chapter, DataStream, FrameRate, HdrInfo,
    MediaMetadata, Ratio, SubtitleStream, TimecodeSource, VideoStream,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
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
    #[serde(default)]
    chapters: Vec<FfprobeChapter>,
    #[serde(default)]
    programs: Vec<FfprobeProgram>,
    format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
struct FfprobeProgram {
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeChapter {
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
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
    forced: i32,
    #[serde(default)]
    attached_pic: i32,
    #[serde(default)]
    hearing_impaired: i32,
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
    codec_tag_string: Option<String>,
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
    chroma_location: Option<String>,
    closed_captions: Option<i32>,
}

pub fn probe_file(ffprobe_path: &Path, input: &Path) -> Result<MediaMetadata, ProbeError> {
    // Prefix local file paths with `-i` / `file:`? Pass `-i` explicitly (with `./` for leading `-`
    // relative paths) so filenames starting with `-` can never be parsed as ffprobe flags.
    let safe_arg: std::borrow::Cow<'_, Path> = if input
        .to_str()
        .is_some_and(|s| s.starts_with('-'))
    {
        std::borrow::Cow::Owned(Path::new(".").join(input))
    } else {
        std::borrow::Cow::Borrowed(input)
    };
    let output = Command::new(ffprobe_path)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
            "-show_programs",
            "-i",
        ])
        .arg(safe_arg.as_ref())
        .stdin(std::process::Stdio::null())
        .output()?;

    if !output.status.success() {
        return Err(ProbeError::NonZeroExit {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    let mut meta = parse_ffprobe_json(&output.stdout)?;
    meta.warnings = probe_warnings(&String::from_utf8_lossy(&output.stderr));
    enrich_with_native_metadata(&mut meta, input);
    Ok(meta)
}

/// Distinct problems ffprobe printed while reading a file it could still probe.
fn probe_warnings(stderr: &str) -> Vec<String> {
    const MAX_WARNINGS: usize = 10;
    let mut warnings: Vec<String> = Vec::new();
    for line in stderr.lines() {
        // Drop the `[mov,mp4,… @ 0x…] ` context prefix FFmpeg puts on demuxer messages.
        let line = match line.trim().strip_prefix('[') {
            Some(rest) => rest.split_once("] ").map_or(line.trim(), |(_, msg)| msg),
            None => line.trim(),
        }
        .trim();
        if line.is_empty() || warnings.iter().any(|w| w == line) {
            continue;
        }
        if warnings.len() == MAX_WARNINGS {
            break;
        }
        warnings.push(line.to_string());
    }
    warnings
}

/// File system creation and modification times, in seconds since 1970.
fn file_times(path: &Path) -> (Option<i64>, Option<i64>) {
    let Ok(md) = std::fs::metadata(path) else {
        return (None, None);
    };
    let secs = |t: std::io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
    };
    (secs(md.created()), secs(md.modified()))
}

/// Enriches a `MediaMetadata` struct with pure-Rust native container, C2PA, XMP, EXIF,
/// and Sony NRT camera metadata parsed in-process via `amc-metadata`.
pub fn enrich_with_native_metadata(meta: &mut MediaMetadata, input: &Path) {
    (meta.file_created_secs, meta.file_modified_secs) = file_times(input);
    if let Ok(native) = amc_metadata::probe_path(input) {
        meta.native_format = native.format.map(|f| f.display_name().to_string());
        let is_quicktime = matches!(
            native.format,
            Some(amc_metadata::MediaFormat::Video(
                amc_metadata::VideoFormat::Mp4
                    | amc_metadata::VideoFormat::Mov
                    | amc_metadata::VideoFormat::M4v
            ))
        );
        if is_quicktime && let Some(tc) = native.start_timecode.as_deref() {
            meta.add_timecode(TimecodeSource::TmcdTrack, tc);
        }
        // MXF channel labels: FFmpeg lists the audio tracks in the same order.
        if native.audio_tracks.len() == meta.audio_streams.len() {
            for (stream, track) in meta.audio_streams.iter_mut().zip(&native.audio_tracks) {
                if stream.mca_label.is_none() {
                    stream.mca_label = track.mca_label.clone();
                }
                if stream.mca_soundfield_group.is_none() {
                    stream.mca_soundfield_group = track.mca_soundfield_group.clone();
                }
            }
        }

        if let Some(c2pa) = native.c2pa {
            if !c2pa.manifests.is_empty() {
                meta.c2pa = C2paStatus::Present {
                    detail: c2pa.summary_detail(),
                };
                meta.c2pa_data = Some(c2pa);
            } else {
                meta.c2pa = detect_c2pa_presence(input);
            }
        } else {
            meta.c2pa = detect_c2pa_presence(input);
        }

        if let Some(cam) = native.camera {
            if meta.timecode.is_none() {
                meta.timecode = cam.start_timecode.clone();
            }
            if let Some(tc) = cam.start_timecode.as_deref()
                && cam.make.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("sony"))
            {
                meta.add_timecode(TimecodeSource::SonyNrt, tc);
            }
            meta.camera = Some(cam);
        }
        if meta.timecode.is_none()
            && let Some(tc) = native.start_timecode
        {
            meta.timecode = Some(tc);
        }

        if meta.attachments.is_empty() && !native.attachments.is_empty() {
            for (idx, att) in native.attachments.into_iter().enumerate() {
                meta.attachments.push(AttachmentStream {
                    index: Some(idx),
                    file_name: (!att.file_name.is_empty()).then_some(att.file_name),
                    mime_type: att.mime_type,
                    description: att.description,
                    size_bytes: (att.size_bytes > 0).then_some(att.size_bytes),
                });
            }
        }

        if let Some(xmp) = native.xmp {
            if let Some(tc) = xmp.start_timecode.as_deref() {
                meta.add_timecode(TimecodeSource::XmpDm, tc);
            }
            if let Some(tc) = xmp.alt_timecode.as_deref() {
                meta.add_timecode(TimecodeSource::XmpDmAlt, tc);
            }
            if meta.title.is_none() {
                meta.title = xmp.title.clone();
            }
            if meta.comment.is_none() {
                meta.comment = xmp.description.clone();
            }
            meta.xmp = Some(xmp);
        }

        for (k, v) in native.tags {
            meta.tags.entry(k).or_insert(v);
        }
    } else {
        meta.c2pa = detect_c2pa_presence(input);
    }
}

/// Probes a media file completely in-process using pure Rust (`amc-metadata`) without invoking
/// `ffprobe`. Useful as a fast fallback when `ffprobe` is unavailable or for image/sidecar files.
pub fn probe_file_native(input: &Path) -> Result<MediaMetadata, amc_metadata::MetadataError> {
    let native = amc_metadata::probe_path(input)?;
    let mut meta = MediaMetadata {
        duration: native.duration_secs,
        format_name: native.format.map(|f| f.display_name().to_string()),
        format_long_name: native.format.map(|f| f.display_name().to_string()),
        native_format: native.format.map(|f| f.display_name().to_string()),
        size_bytes: Some(native.file_size),
        bit_rate: native
            .duration_secs
            .filter(|&d| d > 0.0)
            .map(|d| ((native.file_size as f64 * 8.0) / d).round() as u64),
        timecode: native
            .start_timecode
            .or_else(|| {
                native
                    .camera
                    .as_ref()
                    .and_then(|c| c.start_timecode.clone())
            }),
        title: native
            .xmp
            .as_ref()
            .and_then(|x| x.title.clone())
            .or_else(|| native.tags.get("title").cloned()),
        comment: native
            .xmp
            .as_ref()
            .and_then(|x| x.description.clone())
            .or_else(|| {
                native
                    .tags
                    .get("comment")
                    .or_else(|| native.tags.get("bwf.description"))
                    .cloned()
            }),
        tags: native.tags,
        ..Default::default()
    };

    for (idx, v) in native.video_tracks.into_iter().enumerate() {
        let frame_rate = v
            .frame_rate
            .filter(|&fps| fps.is_finite() && fps > 0.0)
            .and_then(|fps| FrameRate::parse(&format!("{fps:.4}")));
        meta.video_streams.push(VideoStream {
            index: Some(idx),
            codec: (!v.codec.is_empty()).then_some(v.codec),
            profile: v.profile,
            width: v.width,
            height: v.height,
            pixel_format: v.pixel_format,
            has_alpha: v.has_alpha.unwrap_or(false),
            bit_depth: v.bit_depth,
            frame_rate,
            duration: v.duration_secs,
            color_primaries: v.color_primaries,
            color_transfer: v.color_transfer,
            color_space: v.color_matrix,
            color_range: v.full_range.map(|full| {
                if full {
                    "pc".to_string()
                } else {
                    "tv".to_string()
                }
            }),
            pixel_aspect_ratio: v
                .pixel_aspect_ratio
                .as_deref()
                .and_then(amc_core::Ratio::parse),
            field_order: v.field_order,
            is_interlaced: v.is_interlaced,
            hdr: (v.mastering_display.is_some() || v.content_light_level.is_some()).then_some(
                amc_core::HdrInfo {
                    mastering_display: v.mastering_display,
                    content_light_level: v.content_light_level,
                    dolby_vision: None,
                },
            ),
            rotation: v.rotation,
            ..Default::default()
        });
    }

    for (idx, a) in native.audio_tracks.into_iter().enumerate() {
        meta.audio_streams.push(AudioStream {
            index: Some(idx),
            language: a.language,
            title: a.title,
            codec: (!a.codec.is_empty()).then_some(a.codec),
            sample_rate: a.sample_rate,
            channels: a.channels,
            channel_layout: a.channel_layout,
            bit_depth: a.bit_depth,
            mca_label: a.mca_label,
            mca_soundfield_group: a.mca_soundfield_group,
            ..Default::default()
        });
    }

    for (idx, s) in native.subtitle_tracks.into_iter().enumerate() {
        meta.subtitle_streams.push(SubtitleStream {
            index: Some(idx),
            language: s.language,
            title: s.title,
            codec: (!s.codec.is_empty()).then_some(s.codec),
            ..Default::default()
        });
    }

    for (idx, att) in native.attachments.into_iter().enumerate() {
        meta.attachments.push(AttachmentStream {
            index: Some(idx),
            file_name: (!att.file_name.is_empty()).then_some(att.file_name),
            mime_type: att.mime_type,
            description: att.description,
            size_bytes: (att.size_bytes > 0).then_some(att.size_bytes),
        });
    }

    if let Some(c2pa) = native.c2pa {
        if !c2pa.manifests.is_empty() {
            meta.c2pa = C2paStatus::Present {
                detail: c2pa.summary_detail(),
            };
            meta.c2pa_data = Some(c2pa);
        } else {
            meta.c2pa = detect_c2pa_presence(input);
        }
    } else {
        meta.c2pa = detect_c2pa_presence(input);
    }

    meta.camera = native.camera;
    meta.xmp = native.xmp;
    Ok(meta)
}

/// Probes a media file with `ffprobe` and enriches `.mxf` containers with broadcast metadata
/// from BBC `mxf2raw` when available.
pub fn probe_file_with_bmx(
    ffprobe_path: &Path,
    mxf2raw_path: Option<&Path>,
    input: &Path,
) -> Result<MediaMetadata, ProbeError> {
    let mut meta = probe_file(ffprobe_path, input)?;
    let is_mxf = input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
    if is_mxf
        && let Some(mxf2raw) = mxf2raw_path
        && let Ok(summary) = crate::bmx::inspect_mxf(mxf2raw, input)
    {
        if let Some(op) = summary.operational_pattern {
            meta.tags.insert("bmx.operational_pattern".to_string(), op);
        }
        if let Some(clip) = summary.clip_name {
            meta.tags.insert("bmx.clip_name".to_string(), clip);
        }
        if let Some(rate) = summary.edit_rate {
            meta.tags.insert("bmx.edit_rate".to_string(), rate);
        }
        if let Some(tc) = summary.start_timecode {
            if meta.timecode.is_none() {
                meta.timecode = Some(tc.clone());
            }
            meta.tags.insert("bmx.start_timecode".to_string(), tc);
        }
    }
    Ok(meta)
}

/// Fast header/tail binary scan for C2PA Content Credentials JUMBF UUID or claim box markers.
pub fn detect_c2pa_presence(path: &Path) -> C2paStatus {
    // Standard C2PA ISO BMFF / JUMBF UUID: d8fec3d6-1b0e-483c-9297-5828877ec481
    const C2PA_UUID: &[u8] = &[
        0xd8, 0xfe, 0xc3, 0xd6, 0x1b, 0x0e, 0x48, 0x3c, 0x92, 0x97, 0x58, 0x28, 0x87, 0x7e, 0xc4,
        0x81,
    ];
    const CHUNK_BYTES: usize = 512 * 1024;

    let Ok(mut file) = File::open(path) else {
        return C2paStatus::Unknown;
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let head_len = len.min(CHUNK_BYTES as u64) as usize;
    let mut buf = vec![0u8; head_len];
    if let Ok(n) = file.read(&mut buf)
        && let Some(detail) = scan_c2pa_slice(&buf[..n], C2PA_UUID)
    {
        return C2paStatus::Present { detail };
    }

    if len > CHUNK_BYTES as u64 {
        let start = len.saturating_sub(CHUNK_BYTES as u64);
        if file.seek(SeekFrom::Start(start)).is_ok() {
            buf.resize(CHUNK_BYTES, 0);
            if let Ok(n) = file.read(&mut buf)
                && let Some(detail) = scan_c2pa_slice(&buf[..n], C2PA_UUID)
            {
                return C2paStatus::Present { detail };
            }
        }
    }

    C2paStatus::NotFound
}

fn scan_c2pa_slice(haystack: &[u8], uuid: &[u8]) -> Option<String> {
    if contains_subslice(haystack, uuid) {
        return Some("C2PA JUMBF UUID".to_string());
    }
    if contains_subslice(haystack, b"c2pa.claim") {
        return Some("C2PA Claim".to_string());
    }
    if contains_subslice(haystack, b"jumb") && contains_subslice(haystack, b"c2pa") {
        return Some("JUMBF C2PA Box".to_string());
    }
    None
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub fn parse_ffprobe_json(bytes: &[u8]) -> Result<MediaMetadata, ProbeError> {
    let raw: FfprobeOutput = serde_json::from_slice(bytes)?;
    let broadcast_services = raw
        .programs
        .iter()
        .filter_map(|p| {
            let service = tag_ci(&p.tags, "service_name").filter(|s| !s.trim().is_empty())?;
            Some(match tag_ci(&p.tags, "service_provider").filter(|s| !s.trim().is_empty()) {
                Some(provider) => format!("{service} ({provider})"),
                None => service,
            })
        })
        .collect();
    let mut meta = MediaMetadata {
        broadcast_services,
        ..Default::default()
    };
    let format_name = raw
        .format
        .as_ref()
        .and_then(|f| f.format_name.clone())
        .unwrap_or_default();
    let stream_timecode = raw
        .streams
        .iter()
        .find_map(|st| tag_ci(&st.tags, "timecode").filter(|t| !t.trim().is_empty()));
    let format_timecode = raw
        .format
        .as_ref()
        .and_then(|f| tag_ci(&f.tags, "timecode"))
        .filter(|t| !t.trim().is_empty());
    if format_name.split(',').any(|n| n == "mxf") {
        // FFmpeg puts the Material Package timecode on the format and File (source) Package
        // timecodes on the streams.
        if let Some(tc) = format_timecode.as_deref() {
            meta.add_timecode(TimecodeSource::MxfMaterialPackage, tc);
        }
        if let Some(tc) = stream_timecode.as_deref() {
            meta.add_timecode(TimecodeSource::MxfFilePackage, tc);
        }
    } else if format_name.split(',').any(|n| n == "mov")
        && let Some(tc) = stream_timecode.as_deref()
    {
        meta.add_timecode(TimecodeSource::TmcdTrack, tc);
    }

    if let Some(fmt) = raw.format {
        meta.format_name = fmt.format_name;
        meta.format_long_name = fmt.format_long_name;
        meta.duration = fmt
            .duration
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0);
        meta.size_bytes = fmt.size.and_then(|s| s.parse::<u64>().ok());
        meta.bit_rate = fmt.bit_rate.and_then(|s| s.parse::<u64>().ok());
        meta.timecode = tag_ci(&fmt.tags, "timecode");
        meta.title = tag_ci(&fmt.tags, "title");
        meta.comment = tag_ci(&fmt.tags, "comment");
        meta.tags = fmt.tags.into_iter().collect::<BTreeMap<_, _>>();
    }

    for ch in raw.chapters {
        if let Some(start) = ch.start_time.and_then(|s| s.parse::<f64>().ok()) {
            meta.chapters.push(Chapter {
                start_time: start,
                end_time: ch.end_time.and_then(|s| s.parse::<f64>().ok()),
                title: tag_ci(&ch.tags, "title"),
            });
        }
    }

    let mut fallback_stream_duration: Option<f64> = None;
    for stream in raw.streams {
        if fallback_stream_duration.is_none() {
            fallback_stream_duration = stream
                .duration
                .as_deref()
                .and_then(|d| d.parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d > 0.0);
        }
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
                    .map(amc_core::pixel_format_has_alpha)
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
                    duration: stream
                        .duration
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|d| d.is_finite() && *d > 0.0),
                    color_primaries: stream.color_primaries,
                    color_transfer: stream.color_transfer,
                    color_space: stream.color_space,
                    color_range: stream.color_range,
                    field_order: stream.field_order,
                    is_interlaced,
                    rotation,
                    hdr: has_hdr_data.then_some(hdr),
                    tags: stream.tags.into_iter().collect::<BTreeMap<_, _>>(),
                    chroma_location: stream.chroma_location.filter(|c| c != "unspecified"),
                    has_closed_captions: stream.closed_captions.is_some_and(|c| c != 0),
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
                    tags: stream.tags.into_iter().collect::<BTreeMap<_, _>>(),
                    ..Default::default()
                });
            }
            Some("subtitle") => {
                let (is_default, is_forced) = stream
                    .disposition
                    .as_ref()
                    .map(|d| (d.default != 0, d.forced != 0))
                    .unwrap_or((false, false));
                meta.subtitle_streams.push(SubtitleStream {
                    index: stream.index,
                    language: tag_ci(&stream.tags, "language"),
                    title: tag_ci(&stream.tags, "title"),
                    codec: stream.codec_name,
                    is_default,
                    is_forced,
                    is_hearing_impaired: stream.disposition.as_ref().is_some_and(|d| d.hearing_impaired != 0),
                });
            }
            Some("data") => {
                if meta.timecode.is_none() {
                    meta.timecode = tag_ci(&stream.tags, "timecode");
                }
                meta.data_streams.push(DataStream {
                    index: stream.index,
                    codec: stream.codec_name,
                    codec_tag: stream.codec_tag_string,
                    handler_name: tag_ci(&stream.tags, "handler_name"),
                });
            }
            Some("attachment") => {
                // Use 0-based attachment-relative index to match `probe_file_native` and `-dump_attachment:t:<idx>`.
                let att_idx = meta.attachments.len();
                meta.attachments.push(AttachmentStream {
                    index: Some(att_idx),
                    file_name: tag_ci(&stream.tags, "filename"),
                    mime_type: tag_ci(&stream.tags, "mimetype"),
                    description: tag_ci(&stream.tags, "comment"),
                    size_bytes: None,
                });
            }
            _ => {}
        }
    }

    if meta.duration.is_none() {
        meta.duration = meta
            .video_streams
            .first()
            .and_then(|v| v.duration)
            .or(fallback_stream_duration);
    }

    Ok(meta)
}

fn tag_ci(tags: &HashMap<String, String>, key: &str) -> Option<String> {
    tags.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Extracts an embedded container attachment stream (e.g. Matroska font or cover art) by stream
/// index to `output_path` using FFmpeg's `-dump_attachment:<idx>` option.
pub fn extract_container_attachment(
    ffmpeg_path: &Path,
    input: &Path,
    stream_index: usize,
    output_path: &Path,
) -> Result<(), String> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp_path = output_path.with_extension(format!(
        "attach_tmp.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let mut last_stderr = String::new();
    // Try attachment-relative index (`t:<idx>`) first so ffprobe and native prober agree and never
    // accidentally extract an earlier attachment when an attachment-relative index collides with an
    // absolute stream index; fall back to absolute index for direct callers.
    for dump_flag in [
        format!("-dump_attachment:t:{stream_index}"),
        format!("-dump_attachment:{stream_index}"),
    ] {
        let _ = std::fs::remove_file(&tmp_path);
        let output = Command::new(ffmpeg_path)
            .args(["-hide_banner", "-y", "-nostdin"])
            .arg(&dump_flag)
            .arg(&tmp_path)
            .arg("-i")
            .arg(input)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("Failed to launch ffmpeg for attachment extraction: {e}"))?;
        if tmp_path.is_file()
            && std::fs::metadata(&tmp_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            if let Err(e) = std::fs::rename(&tmp_path, output_path) {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("Failed to move extracted attachment into place: {e}"));
            }
            return Ok(());
        }
        last_stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    }
    let _ = std::fs::remove_file(&tmp_path);
    Err(format!(
        "Failed to extract attachment stream #{stream_index}: {}",
        last_stderr.lines().last().unwrap_or("unknown error")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MediaBinaries;

    #[test]
    fn probes_real_mp4_and_mkv_with_native_xmp_and_sony_nrt_sidecar() {
        let binaries = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (&binaries.ffmpeg, &binaries.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("C0042.MP4");
        let mkv = dir.path().join("sample.mkv");

        // 1. Generate a real H.264/AAC MP4 with FFmpeg
        let status = Command::new(ffmpeg)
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
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&mp4)
            .status()
            .unwrap();
        assert!(status.success());

        // 2. Write lossless XMP UUID box into the real MP4
        let xmp = amc_metadata::XmpData {
            title: Some("Oslo Broadcast Test".into()),
            description: Some("Pure-Rust XMP injection test".into()),
            creators: vec!["Aagedal Studio".into()],
            keywords: vec!["broadcast".into(), "rust".into()],
            rating: Some(5),
            ..Default::default()
        };
        amc_metadata::write_mp4_xmp(&mp4, &xmp).unwrap();

        // 3. Create a matching Sony NonRealTimeMeta sidecar `C0042M01.XML`
        let nrt_path = dir.path().join("C0042M01.XML");
        std::fs::write(
            &nrt_path,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<NonRealTimeMeta xmlns="urn:schemas-professionalDisc:nonRealTimeMeta:ver.2.20">
  <Duration value="25"/>
  <LtcChangeTable tcFps="25">
    <LtcChange frameCount="0" value="00001501" status="increment"/>
  </LtcChangeTable>
  <Device manufacturer="Sony" modelName="FX6" serialNo="998877"/>
  <AcquisitionRecord>
    <Group name="CameraUnitMetadataSet">
      <Item name="CaptureGammaEquation" value="s-log3-cine"/>
      <Item name="CaptureColorPrimaries" value="s-gamut3-cine"/>
      <Item name="ExposureIndex" value="800"/>
    </Group>
  </AcquisitionRecord>
</NonRealTimeMeta>"#,
        )
        .unwrap();

        // 4. Verify ffprobe STILL reads the XMP-modified MP4 cleanly AND probe_file enriches XMP + Sony NRT!
        let probed = probe_file(ffprobe, &mp4).unwrap();
        assert_eq!(probed.primary_video().unwrap().width, Some(320));
        assert_eq!(probed.primary_video().unwrap().height, Some(180));
        assert_eq!(probed.timecode.as_deref(), Some("01:15:00:00"));
        assert_eq!(
            probed.xmp.as_ref().and_then(|x| x.title.as_deref()),
            Some("Oslo Broadcast Test")
        );
        let cam = probed.camera.as_ref().expect("Sony NRT camera metadata");
        assert_eq!(cam.make.as_deref(), Some("Sony"));
        assert_eq!(cam.model.as_deref(), Some("FX6"));
        assert_eq!(cam.capture_gamma.as_deref(), Some("s-log3-cine"));
        assert_eq!(cam.exposure_index, Some(800));

        // 5. Verify pure-Rust probe_file_native works without ffprobe on the MP4
        let native_mp4 = probe_file_native(&mp4).unwrap();
        assert_eq!(native_mp4.video_streams.len(), 1);
        assert_eq!(native_mp4.video_streams[0].width, Some(320));
        assert_eq!(native_mp4.video_streams[0].height, Some(180));
        assert_eq!(native_mp4.audio_streams.len(), 1);

        // 6. Generate a real Matroska MKV and verify pure-Rust EBML reader
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-i",
            ])
            .arg(&mp4)
            .args(["-c", "copy", "-metadata", "title=Matroska Native Check"])
            .arg(&mkv)
            .status()
            .unwrap();
        assert!(status.success());

        let native_mkv = probe_file_native(&mkv).unwrap();
        assert_eq!(native_mkv.video_streams.len(), 1);
        assert_eq!(native_mkv.video_streams[0].width, Some(320));
        assert_eq!(native_mkv.video_streams[0].height, Some(180));
        assert_eq!(native_mkv.audio_streams.len(), 1);
        assert_eq!(
            native_mkv.tags.get("title").map(String::as_str),
            Some("Matroska Native Check")
        );

        // 7. Generate a real fragmented MOV (`empty_moov+frag_keyframe+default_base_moof`)
        //    and verify pure-Rust `probe_file_native` recovers the full ~3.0s duration across all `moof` fragments.
        let frag_mov = dir.path().join("fragmented_live.mov");
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=3.0:size=320x180:rate=25",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
            ])
            .arg(&frag_mov)
            .status()
            .unwrap();
        assert!(status.success());

        let native_frag = probe_file_native(&frag_mov).unwrap();
        let frag_dur = native_frag.duration.expect("fragmented MOV duration");
        assert!(
            (frag_dur - 3.0).abs() < 0.25,
            "expected ~3.0s fragmented duration, got {frag_dur}"
        );

        // 8. Generate a real Matroska MKV with an attached font and verify both ffprobe & pure-Rust probe.
        let font_file = dir.path().join("StudioSans.ttf");
        std::fs::write(&font_file, b"\x00\x01\x00\x00synthetic-ttf-font-bytes").unwrap();
        let mkv_att = dir.path().join("with_font.mkv");
        let status = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&mp4)
            .args(["-c", "copy", "-attach"])
            .arg(&font_file)
            .args(["-metadata:s:t:0", "mimetype=application/x-truetype-font"])
            .arg(&mkv_att)
            .status()
            .unwrap();
        assert!(status.success());

        let probed_mkv_att = probe_file(ffprobe, &mkv_att).unwrap();
        assert_eq!(probed_mkv_att.attachments.len(), 1);
        assert_eq!(probed_mkv_att.ffmpeg_attachment_stream_count(), 1);
        assert_eq!(
            probed_mkv_att.attachments[0].file_name.as_deref(),
            Some("StudioSans.ttf")
        );

        let native_mkv_att = probe_file_native(&mkv_att).unwrap();
        assert_eq!(native_mkv_att.attachments.len(), 1);
        assert_eq!(native_mkv_att.ffmpeg_attachment_stream_count(), 1);
        assert_eq!(
            native_mkv_att.attachments[0].file_name.as_deref(),
            Some("StudioSans.ttf")
        );

        // 9. Generate a real FFmpeg-muxed broadcast MXF (OP1a, MPEG-2 + PCM 48kHz, timecode)
        //    and verify pure-Rust `probe_file_native` decodes its KLV partition metadata & RP 224 ULs.
        let real_mxf = dir.path().join("broadcast_check.mxf");
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1.0:size=720x576:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=48000:duration=1.0",
                "-c:v",
                "mpeg2video",
                "-b:v",
                "15M",
                "-pix_fmt",
                "yuv422p",
                "-c:a",
                "pcm_s16le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-timecode",
                "01:00:00:00",
            ])
            .arg(&real_mxf)
            .status()
            .unwrap();
        assert!(status.success());

        let native_mxf = probe_file_native(&real_mxf).unwrap();
        assert_eq!(
            native_mxf.tags.get("mxf.operational_pattern").map(String::as_str),
            Some("OP1a")
        );
        assert_eq!(native_mxf.timecode.as_deref(), Some("01:00:00:00"));
        assert!(!native_mxf.video_streams.is_empty());
        assert_eq!(
            native_mxf.video_streams[0].codec.as_deref(),
            Some("mpeg2video")
        );
        assert_eq!(native_mxf.video_streams[0].width, Some(720));
        assert_eq!(native_mxf.video_streams[0].height, Some(576));
        assert!(!native_mxf.audio_streams.is_empty());
        assert_eq!(native_mxf.audio_streams[0].sample_rate, Some(48000));
    }

    #[test]
    fn ffprobe_falls_back_to_stream_duration_when_format_duration_is_zero() {
        let json = br#"{
            "format": { "format_name": "mp4", "duration": "0.000000" },
            "streams": [
                { "index": 0, "codec_type": "video", "codec_name": "h264", "duration": "12.5" },
                { "index": 3, "codec_type": "attachment", "tags": { "filename": "fontA.ttf" } },
                { "index": 4, "codec_type": "attachment", "tags": { "filename": "fontB.ttf" } }
            ]
        }"#;
        let meta = parse_ffprobe_json(json).unwrap();
        assert_eq!(meta.duration, Some(12.5));
        assert_eq!(meta.attachments.len(), 2);
        assert_eq!(meta.attachments[0].index, Some(0));
        assert_eq!(meta.attachments[1].index, Some(1));
    }

    #[test]
    fn ffprobe_json_yields_mxf_timecode_sources_and_ts_services() {
        let mxf = br#"{
            "format": { "format_name": "mxf", "tags": { "timecode": "01:00:00:00" } },
            "streams": [
                { "index": 0, "codec_type": "video", "codec_name": "mpeg2video",
                  "tags": { "timecode": "10:00:00:00" } }
            ]
        }"#;
        let meta = parse_ffprobe_json(mxf).unwrap();
        let sources: Vec<_> = meta.timecodes.iter().map(|t| (t.source, t.value.as_str())).collect();
        assert_eq!(
            sources,
            vec![
                (TimecodeSource::MxfMaterialPackage, "01:00:00:00"),
                (TimecodeSource::MxfFilePackage, "10:00:00:00"),
            ]
        );

        let ts = br#"{
            "format": { "format_name": "mpegts" },
            "programs": [
                { "program_id": 1, "tags": { "service_name": "NRK1", "service_provider": "NRK" } },
                { "program_id": 2, "tags": { "service_name": "Radio" } },
                { "program_id": 3, "tags": {} }
            ],
            "streams": []
        }"#;
        let meta = parse_ffprobe_json(ts).unwrap();
        assert_eq!(meta.broadcast_services, vec!["NRK1 (NRK)", "Radio"]);
        assert!(meta.timecodes.is_empty());
    }

    #[test]
    fn probe_warnings_strip_context_and_repeat_once() {
        let stderr = "[h264 @ 0x55d] non-existing PPS 0 referenced\n\
                      [h264 @ 0x56e] non-existing PPS 0 referenced\n\
                      \n\
                      Truncated file\n";
        assert_eq!(
            probe_warnings(stderr),
            vec!["non-existing PPS 0 referenced", "Truncated file"]
        );
    }
}

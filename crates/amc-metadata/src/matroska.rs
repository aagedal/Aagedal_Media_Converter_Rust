use crate::error::{MetadataError, Result};
use crate::mp4::{NativeAudioTrack, NativeSubtitleTrack, NativeVideoTrack};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

// EBML & Matroska Element IDs
const ID_EBML: u32 = 0x1A45_DFA3;
const ID_DOC_TYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_SEEK_HEAD: u32 = 0x114D_9B74;
const ID_INFO: u32 = 0x1549_A966;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_ATTACHMENTS: u32 = 0x1941_A469;
const ID_TAGS: u32 = 0x1254_C367;

// SeekHead children
const ID_SEEK: u32 = 0x4DBB;
const ID_SEEK_ID: u32 = 0x53AB;
const ID_SEEK_POSITION: u32 = 0x53AC;

// Attachments children
const ID_ATTACHED_FILE: u32 = 0x61A7;
const ID_FILE_DESCRIPTION: u32 = 0x467E;
const ID_FILE_NAME: u32 = 0x466E;
const ID_FILE_MIME_TYPE: u32 = 0x4660;
const ID_FILE_DATA: u32 = 0x465C;
const ID_FILE_UID: u32 = 0x46AE;

// Info children
const ID_TIMECODE_SCALE: u32 = 0x002A_D7B1;
const ID_DURATION: u32 = 0x4489;
const ID_TITLE: u32 = 0x7BA9;
const ID_MUXING_APP: u32 = 0x4D80;
const ID_WRITING_APP: u32 = 0x5741;

// TrackEntry children
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_DEFAULT_DURATION: u32 = 0x0023_E383;
const ID_NAME: u32 = 0x536E;
const ID_LANGUAGE: u32 = 0x0022_B59C;
const ID_LANGUAGE_BCP47: u32 = 0x0022_B59D;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_VIDEO: u32 = 0xE0;
const ID_AUDIO: u32 = 0xE1;

// Video / Audio children
const ID_FLAG_INTERLACED: u32 = 0x9A;
const ID_FIELD_ORDER: u32 = 0x9D;
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_DISPLAY_WIDTH: u32 = 0x54B0;
const ID_DISPLAY_HEIGHT: u32 = 0x54BA;
const ID_COLOUR: u32 = 0x55B0;
const ID_COLOUR_MATRIX: u32 = 0x55B1;
const ID_COLOUR_BITS_PER_CHANNEL: u32 = 0x55B2;
const ID_COLOUR_RANGE: u32 = 0x55B9;
const ID_COLOUR_TRANSFER: u32 = 0x55BA;
const ID_COLOUR_PRIMARIES: u32 = 0x55BB;
const ID_COLOUR_MAX_CLL: u32 = 0x55BC;
const ID_COLOUR_MAX_FALL: u32 = 0x55BD;
const ID_SAMPLING_FREQ: u32 = 0xB5;
const ID_OUTPUT_SAMPLING_FREQ: u32 = 0x78B5;
const ID_CHANNELS: u32 = 0x9F;
const ID_BIT_DEPTH: u32 = 0x6264;

// Tag children
const ID_TAG: u32 = 0x7373;
const ID_SIMPLE_TAG: u32 = 0x67C8;
const ID_TAG_NAME: u32 = 0x45A3;
const ID_TAG_STRING: u32 = 0x4487;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAttachment {
    pub file_name: String,
    pub mime_type: Option<String>,
    pub description: Option<String>,
    pub size_bytes: u64,
    pub uid: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MatroskaMetadata {
    pub doc_type: Option<String>,
    pub title: Option<String>,
    pub muxing_app: Option<String>,
    pub writing_app: Option<String>,
    pub duration_secs: Option<f64>,
    pub video_tracks: Vec<NativeVideoTrack>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    pub subtitle_tracks: Vec<NativeSubtitleTrack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<NativeAttachment>,
    pub tags: BTreeMap<String, String>,
}

/// Parses Matroska (`.mkv`) and WebM (`.webm`) headers, tracks, and tags directly from disk
/// without scanning `Cluster` media frames.
pub fn read_matroska_metadata(path: &Path) -> Result<MatroskaMetadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut meta = MatroskaMetadata::default();
    let mut pos = 0u64;

    // 1. Parse EBML header
    let (id, size, hdr_len) = read_element_header(&mut file, pos, file_len)?;
    if id != ID_EBML {
        return Err(MetadataError::InvalidContainer("Missing EBML header".into()));
    }
    if size == u64::MAX {
        return Err(MetadataError::InvalidContainer(
            "EBML header cannot have unknown size".into(),
        ));
    }
    let ebml_end = pos
        .saturating_add(hdr_len)
        .saturating_add(size)
        .min(file_len);
    if size <= 4096 {
        let payload = read_slice(&mut file, pos + hdr_len, size as usize)?;
        parse_ebml_header(&payload, &mut meta);
    }
    pos = ebml_end;

    // 2. Locate Segment element
    if pos >= file_len {
        return Ok(meta);
    }
    let (seg_id, seg_size, seg_hdr_len) = read_element_header(&mut file, pos, file_len)?;
    if seg_id != ID_SEGMENT {
        return Ok(meta);
    }
    let seg_end = if seg_size == u64::MAX {
        file_len
    } else {
        pos.saturating_add(seg_hdr_len + seg_size).min(file_len)
    };
    let seg_data_start = pos + seg_hdr_len;
    pos = seg_data_start;

    // 3. Walk top-level Segment children (stop at first Cluster to keep probing O(1) fast),
    // recording SeekHead targets so post-Cluster Tags / Attachments / Info / Tracks are also found.
    let mut visited_offsets = std::collections::BTreeSet::new();
    let mut seek_targets: Vec<(u32, u64)> = Vec::new();
    let mut elements_visited = 0usize;
    while pos < seg_end && elements_visited < 256 {
        elements_visited += 1;
        let Ok((el_id, el_size, el_hdr)) = read_element_header(&mut file, pos, seg_end) else {
            break;
        };
        let payload_pos = pos + el_hdr;
        if el_id == ID_CLUSTER {
            break; // Media payload starts here
        }
        if el_size == u64::MAX {
            break;
        }
        let next_pos = payload_pos.saturating_add(el_size).min(seg_end);
        visited_offsets.insert(pos);
        match el_id {
            ID_SEEK_HEAD if el_size <= 256 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_seek_head(&buf, seg_data_start, &mut seek_targets);
                }
            }
            ID_INFO if el_size <= 4 * 1024 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_info(&buf, &mut meta);
                }
            }
            ID_TRACKS if el_size <= 4 * 1024 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_tracks(&buf, &mut meta);
                }
            }
            ID_TAGS if el_size <= 4 * 1024 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_tags(&buf, &mut meta.tags);
                }
            }
            ID_ATTACHMENTS => {
                parse_attachments_stream(&mut file, payload_pos, next_pos, &mut meta.attachments);
            }
            _ => {}
        }
        if next_pos <= pos {
            break;
        }
        pos = next_pos;
    }

    // 4. Follow SeekHead pointers for any metadata sections stored after the first Cluster.
    let mut followed = 0usize;
    for (target_id, target_off) in seek_targets {
        if followed >= 16 || target_off >= seg_end || !visited_offsets.insert(target_off) {
            continue;
        }
        if !matches!(target_id, ID_INFO | ID_TRACKS | ID_TAGS | ID_ATTACHMENTS) {
            continue;
        }
        followed += 1;
        let Ok((el_id, el_size, el_hdr)) = read_element_header(&mut file, target_off, seg_end)
        else {
            continue;
        };
        if el_id != target_id || el_size == u64::MAX {
            continue;
        }
        let payload_pos = target_off + el_hdr;
        let next_pos = payload_pos.saturating_add(el_size).min(seg_end);
        match el_id {
            ID_INFO if meta.duration_secs.is_none() && el_size <= 4 * 1024 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_info(&buf, &mut meta);
                }
            }
            ID_TRACKS if meta.video_tracks.is_empty() && meta.audio_tracks.is_empty() && el_size <= 4 * 1024 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_tracks(&buf, &mut meta);
                }
            }
            ID_TAGS if el_size <= 4 * 1024 * 1024 => {
                if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                    parse_tags(&buf, &mut meta.tags);
                }
            }
            ID_ATTACHMENTS => {
                parse_attachments_stream(&mut file, payload_pos, next_pos, &mut meta.attachments);
            }
            _ => {}
        }
    }

    if let Some(dur) = meta.duration_secs {
        for vt in &mut meta.video_tracks {
            if vt.duration_secs.is_none() {
                vt.duration_secs = Some(dur);
            }
        }
    }

    Ok(meta)
}

fn read_slice(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn read_element_header(file: &mut File, offset: u64, limit: u64) -> Result<(u32, u64, u64)> {
    file.seek(SeekFrom::Start(offset))?;
    let avail = (limit.saturating_sub(offset)).min(16) as usize;
    if avail < 2 {
        return Err(MetadataError::UnexpectedEof {
            offset: offset as usize,
            needed: 2,
            remaining: avail,
        });
    }
    let mut buf = [0u8; 16];
    file.read_exact(&mut buf[..avail])?;
    let (id, id_len) = decode_vint_id(&buf[..avail])?;
    let (size, size_len) = decode_vint_size(&buf[id_len..avail])?;
    Ok((id, size, (id_len + size_len) as u64))
}

fn decode_vint_id(buf: &[u8]) -> Result<(u32, usize)> {
    let first = *buf.first().ok_or(MetadataError::InvalidContainer("Empty VINT ID".into()))?;
    if first == 0 {
        return Err(MetadataError::InvalidContainer("Zero VINT ID".into()));
    }
    let len = (first.leading_zeros() as usize) + 1;
    if len > 4 || len > buf.len() {
        return Err(MetadataError::InvalidContainer("Invalid VINT ID length".into()));
    }
    let mut val = 0u32;
    for &b in &buf[..len] {
        val = (val << 8) | b as u32;
    }
    Ok((val, len))
}

fn decode_vint_size(buf: &[u8]) -> Result<(u64, usize)> {
    let first = *buf.first().ok_or(MetadataError::InvalidContainer("Empty VINT size".into()))?;
    if first == 0 {
        return Err(MetadataError::InvalidContainer("Zero VINT size".into()));
    }
    let len = (first.leading_zeros() as usize) + 1;
    if len > 8 || len > buf.len() {
        return Err(MetadataError::InvalidContainer("Invalid VINT size length".into()));
    }
    let mask = if len == 8 { 0 } else { 0xFFu8 >> len };
    let mut val = (first & mask) as u64;
    let mut all_ones = (first & mask) == mask;
    for &b in &buf[1..len] {
        val = (val << 8) | b as u64;
        if b != 0xFF {
            all_ones = false;
        }
    }
    if all_ones {
        Ok((u64::MAX, len)) // Unknown/indefinite EBML size
    } else {
        Ok((val, len))
    }
}

fn iter_ebml_children(data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 2 <= data.len() {
        let Ok((id, id_len)) = decode_vint_id(&data[pos..]) else {
            break;
        };
        let Ok((size, size_len)) = decode_vint_size(&data[pos + id_len..]) else {
            break;
        };
        let start = pos + id_len + size_len;
        if size == u64::MAX {
            out.push((id, &data[start..]));
            break;
        }
        let Ok(sz) = usize::try_from(size) else { break };
        let end = start.saturating_add(sz).min(data.len());
        out.push((id, &data[start..end]));
        if end <= pos {
            break;
        }
        pos = end;
    }
    out
}

fn ebml_uint(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in bytes.iter().take(8) {
        v = (v << 8) | b as u64;
    }
    v
}

fn ebml_float(bytes: &[u8]) -> Option<f64> {
    match bytes.len() {
        4 => Some(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64),
        8 => Some(f64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ])),
        _ => None,
    }
}

fn ebml_str(bytes: &[u8]) -> String {
    let clean = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
    String::from_utf8_lossy(clean).trim().to_string()
}

fn parse_ebml_header(data: &[u8], meta: &mut MatroskaMetadata) {
    for (id, payload) in iter_ebml_children(data) {
        if id == ID_DOC_TYPE {
            meta.doc_type = Some(ebml_str(payload));
        }
    }
}

fn parse_info(data: &[u8], meta: &mut MatroskaMetadata) {
    let mut scale_ns = 1_000_000u64; // Matroska default: 1 ms
    let mut raw_dur = None;
    for (id, payload) in iter_ebml_children(data) {
        match id {
            ID_TIMECODE_SCALE => {
                let s = ebml_uint(payload);
                if s > 0 {
                    scale_ns = s;
                }
            }
            ID_DURATION => raw_dur = ebml_float(payload),
            ID_TITLE => {
                let s = ebml_str(payload);
                if !s.is_empty() {
                    meta.title = Some(s.clone());
                    meta.tags.insert("title".into(), s);
                }
            }
            ID_MUXING_APP => meta.muxing_app = Some(ebml_str(payload)),
            ID_WRITING_APP => meta.writing_app = Some(ebml_str(payload)),
            _ => {}
        }
    }
    if let Some(d) = raw_dur
        && d.is_finite()
        && d > 0.0
    {
        meta.duration_secs = Some(d * (scale_ns as f64) / 1_000_000_000.0);
    }
}

fn parse_tracks(data: &[u8], meta: &mut MatroskaMetadata) {
    for (id, entry) in iter_ebml_children(data) {
        if id != ID_TRACK_ENTRY {
            continue;
        }
        let mut track_type = 0u64;
        let mut codec = String::new();
        let mut codec_private: Option<&[u8]> = None;
        let mut language = None;
        let mut language_bcp47 = None;
        let mut name = None;
        let mut default_dur_ns = 0u64;
        let mut video_block: Option<&[u8]> = None;
        let mut audio_block: Option<&[u8]> = None;

        for (cid, payload) in iter_ebml_children(entry) {
            match cid {
                ID_TRACK_TYPE => track_type = ebml_uint(payload),
                ID_CODEC_ID => codec = ebml_str(payload),
                ID_CODEC_PRIVATE => codec_private = Some(payload),
                ID_LANGUAGE => {
                    let s = ebml_str(payload);
                    if !s.is_empty() && s != "und" {
                        language = Some(s);
                    }
                }
                ID_LANGUAGE_BCP47 => {
                    let s = ebml_str(payload);
                    if !s.is_empty() && s != "und" {
                        language_bcp47 = Some(s);
                    }
                }
                ID_NAME => {
                    let s = ebml_str(payload);
                    if !s.is_empty() {
                        name = Some(s);
                    }
                }
                ID_DEFAULT_DURATION => default_dur_ns = ebml_uint(payload),
                ID_VIDEO => video_block = Some(payload),
                ID_AUDIO => audio_block = Some(payload),
                _ => {}
            }
        }
        let resolved_language = language_bcp47.or(language);

        match track_type {
            1 => {
                let mut vt = NativeVideoTrack {
                    codec,
                    frame_rate: (default_dur_ns > 0).then(|| 1_000_000_000.0 / default_dur_ns as f64),
                    duration_secs: meta.duration_secs,
                    ..Default::default()
                };
                if let Some(vb) = video_block {
                    let mut display_w: Option<u32> = None;
                    let mut display_h: Option<u32> = None;
                    for (vid, vp) in iter_ebml_children(vb) {
                        match vid {
                            ID_PIXEL_WIDTH => vt.width = Some(ebml_uint(vp) as u32),
                            ID_PIXEL_HEIGHT => vt.height = Some(ebml_uint(vp) as u32),
                            ID_DISPLAY_WIDTH => {
                                let w = ebml_uint(vp) as u32;
                                if w > 0 {
                                    display_w = Some(w);
                                }
                            }
                            ID_DISPLAY_HEIGHT => {
                                let h = ebml_uint(vp) as u32;
                                if h > 0 {
                                    display_h = Some(h);
                                }
                            }
                            ID_FLAG_INTERLACED => match ebml_uint(vp) {
                                1 => vt.is_interlaced = Some(true),
                                2 => {
                                    vt.is_interlaced = Some(false);
                                    vt.field_order = Some("progressive".to_string());
                                }
                                _ => {}
                            },
                            ID_FIELD_ORDER => {
                                vt.field_order = match ebml_uint(vp) {
                                    0 => Some("progressive".to_string()),
                                    1 | 9 => Some("tt".to_string()),
                                    6 | 14 => Some("bb".to_string()),
                                    _ => vt.field_order,
                                };
                            }
                            ID_COLOUR => parse_matroska_colour(vp, &mut vt),
                            _ => {}
                        }
                    }
                    if let (Some(pw), Some(ph), Some(dw), Some(dh)) =
                        (vt.width, vt.height, display_w, display_h)
                        && pw > 0
                        && ph > 0
                        && (dw != pw || dh != ph)
                    {
                        let num = u64::from(dw) * u64::from(ph);
                        let den = u64::from(pw) * u64::from(dh);
                        let g = gcd_u64(num, den).max(1);
                        vt.pixel_aspect_ratio = Some(format!("{}:{}", num / g, den / g));
                    }
                }
                meta.video_tracks.push(vt);
            }
            2 => {
                let mut output_sr: Option<u32> = None;
                let mut at = NativeAudioTrack {
                    codec: codec.clone(),
                    language: resolved_language,
                    title: name,
                    ..Default::default()
                };
                if let Some(ab) = audio_block {
                    for (aid, ap) in iter_ebml_children(ab) {
                        match aid {
                            ID_SAMPLING_FREQ => {
                                if let Some(sr) = ebml_float(ap)
                                    && sr > 0.0
                                {
                                    at.sample_rate = Some(sr.round() as u32);
                                }
                            }
                            ID_OUTPUT_SAMPLING_FREQ => {
                                if let Some(sr) = ebml_float(ap)
                                    && sr > 0.0
                                {
                                    output_sr = Some(sr.round() as u32);
                                }
                            }
                            ID_CHANNELS => at.channels = Some(ebml_uint(ap) as u32),
                            ID_BIT_DEPTH => at.bit_depth = Some(ebml_uint(ap) as u32),
                            _ => {}
                        }
                    }
                }
                if let Some(sr) = output_sr {
                    at.sample_rate = Some(sr);
                }
                // Decode exact channel layout from CodecPrivate (OpusHead or AAC AudioSpecificConfig/PCE)
                // instead of falling back to channel-count inference.
                if let Some(priv_bytes) = codec_private {
                    let codec_upper = codec.to_ascii_uppercase();
                    if codec_upper.contains("OPUS")
                        && priv_bytes.len() >= 19
                        && &priv_bytes[0..8] == b"OpusHead"
                    {
                        let ch = priv_bytes[9] as u32;
                        let family = priv_bytes[18];
                        if ch > 0 {
                            at.channels = Some(ch);
                        }
                        if let Some(layout) = crate::mp4::decode_opus_channel_layout(ch, family) {
                            at.channel_layout = Some(layout.to_string());
                        }
                    } else if codec_upper.contains("AAC")
                        && let Some((ch, layout)) =
                            crate::mp4::decode_aac_audio_specific_config(priv_bytes)
                    {
                        if ch > 0 {
                            at.channels = Some(ch);
                        }
                        if let Some(l) = layout {
                            at.channel_layout = Some(l.to_string());
                        }
                    }
                }
                meta.audio_tracks.push(at);
            }
            17 => {
                meta.subtitle_tracks.push(NativeSubtitleTrack {
                    codec,
                    language: resolved_language,
                    title: name,
                });
            }
            _ => {}
        }
    }
}

fn parse_matroska_colour(data: &[u8], vt: &mut NativeVideoTrack) {
    let mut max_cll: Option<u64> = None;
    let mut max_fall: Option<u64> = None;
    for (cid, payload) in iter_ebml_children(data) {
        match cid {
            ID_COLOUR_MATRIX => {
                vt.color_matrix = match ebml_uint(payload) {
                    1 => Some("bt709".to_string()),
                    4 => Some("fcc".to_string()),
                    5 => Some("bt470bg".to_string()),
                    6 => Some("smpte170m".to_string()),
                    7 => Some("smpte240m".to_string()),
                    9 => Some("bt2020nc".to_string()),
                    10 => Some("bt2020c".to_string()),
                    _ => vt.color_matrix.clone(),
                };
            }
            ID_COLOUR_BITS_PER_CHANNEL => {
                let bits = ebml_uint(payload) as u32;
                if (6..=16).contains(&bits) {
                    vt.bit_depth = Some(bits);
                }
            }
            ID_COLOUR_RANGE => match ebml_uint(payload) {
                1 => vt.full_range = Some(false),
                2 => vt.full_range = Some(true),
                _ => {}
            },
            ID_COLOUR_TRANSFER => {
                vt.color_transfer = match ebml_uint(payload) {
                    1 => Some("bt709".to_string()),
                    6 => Some("smpte170m".to_string()),
                    13 => Some("iec61966-2-1".to_string()),
                    14 => Some("bt2020-10".to_string()),
                    15 => Some("bt2020-12".to_string()),
                    16 => Some("smpte2084".to_string()),
                    18 => Some("arib-std-b67".to_string()),
                    _ => vt.color_transfer.clone(),
                };
            }
            ID_COLOUR_PRIMARIES => {
                vt.color_primaries = match ebml_uint(payload) {
                    1 => Some("bt709".to_string()),
                    5 => Some("bt470bg".to_string()),
                    6 => Some("smpte170m".to_string()),
                    9 => Some("bt2020".to_string()),
                    11 => Some("smpte431".to_string()),
                    12 => Some("smpte432".to_string()),
                    _ => vt.color_primaries.clone(),
                };
            }
            ID_COLOUR_MAX_CLL => max_cll = Some(ebml_uint(payload)),
            ID_COLOUR_MAX_FALL => max_fall = Some(ebml_uint(payload)),
            _ => {}
        }
    }
    if max_cll.is_some() || max_fall.is_some() {
        vt.content_light_level = Some(format!(
            "{},{}",
            max_cll.unwrap_or(0),
            max_fall.unwrap_or(0)
        ));
    }
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn parse_tags(data: &[u8], tags: &mut BTreeMap<String, String>) {
    for (id, tag_block) in iter_ebml_children(data) {
        if id != ID_TAG {
            continue;
        }
        for (sid, simple) in iter_ebml_children(tag_block) {
            if sid != ID_SIMPLE_TAG {
                continue;
            }
            let mut k = None;
            let mut v = None;
            for (tid, tp) in iter_ebml_children(simple) {
                match tid {
                    ID_TAG_NAME => k = Some(ebml_str(tp)),
                    ID_TAG_STRING => v = Some(ebml_str(tp)),
                    _ => {}
                }
            }
            if let (Some(key), Some(val)) = (k, v)
                && !key.is_empty()
                && !val.is_empty()
            {
                tags.insert(key.to_ascii_lowercase(), val);
            }
        }
    }
}

fn parse_seek_head(data: &[u8], seg_data_start: u64, out: &mut Vec<(u32, u64)>) {
    for (id, seek_entry) in iter_ebml_children(data) {
        if id != ID_SEEK {
            continue;
        }
        let mut seek_id: Option<u32> = None;
        let mut seek_pos: Option<u64> = None;
        for (cid, payload) in iter_ebml_children(seek_entry) {
            match cid {
                ID_SEEK_ID if !payload.is_empty() && payload.len() <= 4 => {
                    let mut v = 0u32;
                    for &b in payload {
                        v = (v << 8) | b as u32;
                    }
                    seek_id = Some(v);
                }
                ID_SEEK_POSITION => {
                    seek_pos = Some(ebml_uint(payload));
                }
                _ => {}
            }
        }
        if let (Some(sid), Some(rel_pos)) = (seek_id, seek_pos) {
            out.push((sid, seg_data_start.saturating_add(rel_pos)));
        }
    }
}

/// Stream-safely parses a Matroska `Attachments` element directly from `file`, skipping `FileData`
/// payload bytes via `seek` so multi-megabyte font/cover attachments are never copied into memory.
fn parse_attachments_stream(
    file: &mut File,
    start: u64,
    end: u64,
    out: &mut Vec<NativeAttachment>,
) {
    let mut pos = start;
    let mut count = 0usize;
    while pos < end && count < 512 {
        let Ok((id, size, hdr)) = read_element_header(file, pos, end) else {
            break;
        };
        if size == u64::MAX {
            break;
        }
        let payload_start = pos + hdr;
        let next = payload_start.saturating_add(size).min(end);
        if id == ID_ATTACHED_FILE {
            count += 1;
            if let Some(att) = parse_attached_file_stream(file, payload_start, next) {
                out.push(att);
            }
        }
        if next <= pos {
            break;
        }
        pos = next;
    }
}

fn parse_attached_file_stream(file: &mut File, start: u64, end: u64) -> Option<NativeAttachment> {
    let mut pos = start;
    let mut file_name = String::new();
    let mut mime_type = None;
    let mut description = None;
    let mut size_bytes = 0u64;
    let mut uid = None;
    let mut fields = 0usize;

    while pos < end && fields < 64 {
        fields += 1;
        let Ok((id, size, hdr)) = read_element_header(file, pos, end) else {
            break;
        };
        if size == u64::MAX {
            break;
        }
        let payload_start = pos + hdr;
        let next = payload_start.saturating_add(size).min(end);
        match id {
            ID_FILE_NAME if size <= 8192 => {
                if let Ok(buf) = read_slice(file, payload_start, size as usize) {
                    file_name = ebml_str(&buf);
                }
            }
            ID_FILE_MIME_TYPE if size <= 1024 => {
                if let Ok(buf) = read_slice(file, payload_start, size as usize) {
                    let s = ebml_str(&buf);
                    if !s.is_empty() {
                        mime_type = Some(s);
                    }
                }
            }
            ID_FILE_DESCRIPTION if size <= 8192 => {
                if let Ok(buf) = read_slice(file, payload_start, size as usize) {
                    let s = ebml_str(&buf);
                    if !s.is_empty() {
                        description = Some(s);
                    }
                }
            }
            ID_FILE_UID if size <= 8 => {
                if let Ok(buf) = read_slice(file, payload_start, size as usize) {
                    uid = Some(ebml_uint(&buf));
                }
            }
            ID_FILE_DATA => {
                size_bytes = size;
            }
            _ => {}
        }
        if next <= pos {
            break;
        }
        pos = next;
    }

    if file_name.is_empty() && mime_type.is_none() && size_bytes == 0 {
        None
    } else {
        Some(NativeAttachment {
            file_name,
            mime_type,
            description,
            size_bytes,
            uid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn encode_vint_id(id: u32) -> Vec<u8> {
        let bytes = id.to_be_bytes();
        let first = bytes.iter().position(|&b| b != 0).unwrap_or(3);
        bytes[first..].to_vec()
    }

    fn encode_vint_size(size: u64) -> Vec<u8> {
        if size < 0x7F {
            vec![0x80 | (size as u8)]
        } else if size < 0x3FFF {
            let v = 0x4000u16 | (size as u16);
            v.to_be_bytes().to_vec()
        } else {
            let v = 0x1000_0000u32 | (size as u32);
            v.to_be_bytes().to_vec()
        }
    }

    fn ebml_el(id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = encode_vint_id(id);
        out.extend_from_slice(&encode_vint_size(payload.len() as u64));
        out.extend_from_slice(payload);
        out
    }

    fn make_attached_file(name: &str, mime: &str, data_len: usize) -> Vec<u8> {
        let mut inner = Vec::new();
        inner.extend_from_slice(&ebml_el(ID_FILE_NAME, name.as_bytes()));
        inner.extend_from_slice(&ebml_el(ID_FILE_MIME_TYPE, mime.as_bytes()));
        inner.extend_from_slice(&ebml_el(ID_FILE_DATA, &vec![0xAA; data_len]));
        inner.extend_from_slice(&ebml_el(ID_FILE_UID, &42u64.to_be_bytes()));
        ebml_el(ID_ATTACHED_FILE, &inner)
    }

    #[test]
    fn parses_matroska_attachments_after_cluster_via_seek_head() {
        let mut info = Vec::new();
        info.extend_from_slice(&ebml_el(ID_TIMECODE_SCALE, &1_000_000u32.to_be_bytes()));
        info.extend_from_slice(&ebml_el(ID_DURATION, &5000.0f32.to_be_bytes()));
        let info_el = ebml_el(ID_INFO, &info);

        let cluster_el = ebml_el(ID_CLUSTER, &[0u8; 64]);

        let mut att_payload = Vec::new();
        att_payload.extend_from_slice(&make_attached_file(
            "OpenSans-Regular.ttf",
            "application/x-truetype-font",
            256,
        ));
        att_payload.extend_from_slice(&make_attached_file("cover.jpg", "image/jpeg", 128));
        let att_el = ebml_el(ID_ATTACHMENTS, &att_payload);

        // Compute SeekHead with exact offset of Attachments after SeekHead + Info + Cluster.
        // Build placeholder seek entry first to get exact SeekHead byte length.
        let build_seek_head = |att_pos: u64| {
            let mut seek = Vec::new();
            seek.extend_from_slice(&ebml_el(ID_SEEK_ID, &ID_ATTACHMENTS.to_be_bytes()));
            seek.extend_from_slice(&ebml_el(ID_SEEK_POSITION, &att_pos.to_be_bytes()));
            ebml_el(ID_SEEK_HEAD, &ebml_el(ID_SEEK, &seek))
        };
        let sh_len = build_seek_head(0).len() as u64;
        let att_rel_pos = sh_len + info_el.len() as u64 + cluster_el.len() as u64;
        let seek_head_el = build_seek_head(att_rel_pos);
        assert_eq!(seek_head_el.len() as u64, sh_len);

        let mut seg_body = Vec::new();
        seg_body.extend_from_slice(&seek_head_el);
        seg_body.extend_from_slice(&info_el);
        seg_body.extend_from_slice(&cluster_el);
        seg_body.extend_from_slice(&att_el);

        let mut mkv = Vec::new();
        mkv.extend_from_slice(&ebml_el(ID_EBML, &ebml_el(ID_DOC_TYPE, b"matroska")));
        mkv.extend_from_slice(&ebml_el(ID_SEGMENT, &seg_body));

        let tmp = std::env::temp_dir().join("amc_meta_mkv_attachments_test.mkv");
        let mut f = File::create(&tmp).unwrap();
        f.write_all(&mkv).unwrap();
        drop(f);

        let parsed = read_matroska_metadata(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(parsed.doc_type.as_deref(), Some("matroska"));
        assert!((parsed.duration_secs.unwrap_or(0.0) - 5.0).abs() < 0.01);
        assert_eq!(parsed.attachments.len(), 2);
        assert_eq!(parsed.attachments[0].file_name, "OpenSans-Regular.ttf");
        assert_eq!(
            parsed.attachments[0].mime_type.as_deref(),
            Some("application/x-truetype-font")
        );
        assert_eq!(parsed.attachments[0].size_bytes, 256);
        assert_eq!(parsed.attachments[1].file_name, "cover.jpg");
        assert_eq!(parsed.attachments[1].mime_type.as_deref(), Some("image/jpeg"));
        assert_eq!(parsed.attachments[1].size_bytes, 128);
    }

    #[test]
    fn parses_opus_and_aac_codec_private_channel_layouts_and_bcp47_language() {
        // OpusHead 5.1 (family 1, 6 channels)
        let mut opus_head = Vec::new();
        opus_head.extend_from_slice(b"OpusHead");
        opus_head.push(1); // version
        opus_head.push(6); // channels
        opus_head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
        opus_head.extend_from_slice(&48_000u32.to_le_bytes()); // input sr
        opus_head.extend_from_slice(&0i16.to_le_bytes()); // output gain
        opus_head.push(1); // mapping family 1 (Vorbis order -> 5.1)

        // AAC-LC 48kHz 5.1 AudioSpecificConfig: AOT=2 (00010), sr_idx=3 (0011), ch_cfg=6 (0110)
        // Bits: 00010_0011_0110_000 = 0x11, 0xB0
        let aac_asc = [0x11u8, 0xB0];

        let mut audio_el = Vec::new();
        audio_el.extend_from_slice(&ebml_el(ID_SAMPLING_FREQ, &48_000.0f64.to_be_bytes()));
        audio_el.extend_from_slice(&ebml_el(ID_CHANNELS, &[6]));

        let mut te_opus = Vec::new();
        te_opus.extend_from_slice(&ebml_el(ID_TRACK_TYPE, &[2]));
        te_opus.extend_from_slice(&ebml_el(ID_CODEC_ID, b"A_OPUS"));
        te_opus.extend_from_slice(&ebml_el(ID_CODEC_PRIVATE, &opus_head));
        te_opus.extend_from_slice(&ebml_el(ID_LANGUAGE_BCP47, b"nb-NO"));
        te_opus.extend_from_slice(&ebml_el(ID_AUDIO, &audio_el));

        let mut te_aac = Vec::new();
        te_aac.extend_from_slice(&ebml_el(ID_TRACK_TYPE, &[2]));
        te_aac.extend_from_slice(&ebml_el(ID_CODEC_ID, b"A_AAC"));
        te_aac.extend_from_slice(&ebml_el(ID_CODEC_PRIVATE, &aac_asc));
        te_aac.extend_from_slice(&ebml_el(ID_AUDIO, &audio_el));

        let mut tracks_payload = Vec::new();
        tracks_payload.extend_from_slice(&ebml_el(ID_TRACK_ENTRY, &te_opus));
        tracks_payload.extend_from_slice(&ebml_el(ID_TRACK_ENTRY, &te_aac));

        let mut meta = MatroskaMetadata::default();
        parse_tracks(&tracks_payload, &mut meta);

        assert_eq!(meta.audio_tracks.len(), 2);
        assert_eq!(meta.audio_tracks[0].channel_layout.as_deref(), Some("5.1"));
        assert_eq!(meta.audio_tracks[0].language.as_deref(), Some("nb-NO"));
        assert_eq!(meta.audio_tracks[1].channel_layout.as_deref(), Some("5.1"));
    }

    #[test]
    fn parses_matroska_colour_interlace_and_display_aspect() {
        let mut colour_el = Vec::new();
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_PRIMARIES, &[9])); // bt2020
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_TRANSFER, &[16])); // smpte2084 (PQ)
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_MATRIX, &[9])); // bt2020nc
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_BITS_PER_CHANNEL, &[10]));
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_RANGE, &[1])); // limited/tv
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_MAX_CLL, &1000u16.to_be_bytes()));
        colour_el.extend_from_slice(&ebml_el(ID_COLOUR_MAX_FALL, &400u16.to_be_bytes()));

        let mut video_el = Vec::new();
        video_el.extend_from_slice(&ebml_el(ID_PIXEL_WIDTH, &1440u16.to_be_bytes()));
        video_el.extend_from_slice(&ebml_el(ID_PIXEL_HEIGHT, &1080u16.to_be_bytes()));
        video_el.extend_from_slice(&ebml_el(ID_DISPLAY_WIDTH, &1920u16.to_be_bytes()));
        video_el.extend_from_slice(&ebml_el(ID_DISPLAY_HEIGHT, &1080u16.to_be_bytes()));
        video_el.extend_from_slice(&ebml_el(ID_FLAG_INTERLACED, &[2])); // progressive
        video_el.extend_from_slice(&ebml_el(ID_COLOUR, &colour_el));

        let mut te_vid = Vec::new();
        te_vid.extend_from_slice(&ebml_el(ID_TRACK_TYPE, &[1]));
        te_vid.extend_from_slice(&ebml_el(ID_CODEC_ID, b"V_MPEGH/ISO/HEVC"));
        te_vid.extend_from_slice(&ebml_el(ID_VIDEO, &video_el));

        let tracks_payload = ebml_el(ID_TRACK_ENTRY, &te_vid);
        let mut meta = MatroskaMetadata::default();
        parse_tracks(&tracks_payload, &mut meta);

        assert_eq!(meta.video_tracks.len(), 1);
        let vt = &meta.video_tracks[0];
        assert_eq!(vt.color_primaries.as_deref(), Some("bt2020"));
        assert_eq!(vt.color_transfer.as_deref(), Some("smpte2084"));
        assert_eq!(vt.color_matrix.as_deref(), Some("bt2020nc"));
        assert_eq!(vt.bit_depth, Some(10));
        assert_eq!(vt.full_range, Some(false));
        assert_eq!(vt.content_light_level.as_deref(), Some("1000,400"));
        assert_eq!(vt.pixel_aspect_ratio.as_deref(), Some("4:3"));
        assert_eq!(vt.is_interlaced, Some(false));
    }
}

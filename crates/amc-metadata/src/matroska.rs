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
const ID_INFO: u32 = 0x1549_A966;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_TAGS: u32 = 0x1254_C367;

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
const ID_CODEC_ID: u32 = 0x86;
const ID_VIDEO: u32 = 0xE0;
const ID_AUDIO: u32 = 0xE1;

// Video / Audio children
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_SAMPLING_FREQ: u32 = 0xB5;
const ID_CHANNELS: u32 = 0x9F;
const ID_BIT_DEPTH: u32 = 0x6264;

// Tag children
const ID_TAG: u32 = 0x7373;
const ID_SIMPLE_TAG: u32 = 0x67C8;
const ID_TAG_NAME: u32 = 0x45A3;
const ID_TAG_STRING: u32 = 0x4487;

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
    let ebml_end = pos.saturating_add(hdr_len + size).min(file_len);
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
    pos += seg_hdr_len;

    // 3. Walk top-level Segment children (stop at first Cluster to keep probing O(1) fast)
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
        if el_size <= 4 * 1024 * 1024 {
            match el_id {
                ID_INFO => {
                    if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                        parse_info(&buf, &mut meta);
                    }
                }
                ID_TRACKS => {
                    if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                        parse_tracks(&buf, &mut meta);
                    }
                }
                ID_TAGS => {
                    if let Ok(buf) = read_slice(&mut file, payload_pos, el_size as usize) {
                        parse_tags(&buf, &mut meta.tags);
                    }
                }
                _ => {}
            }
        }
        if next_pos <= pos {
            break;
        }
        pos = next_pos;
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
    let n = file.read(&mut buf[..avail])?;
    let (id, id_len) = decode_vint_id(&buf[..n])?;
    let (size, size_len) = decode_vint_size(&buf[id_len..n])?;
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
        let mut language = None;
        let mut name = None;
        let mut default_dur_ns = 0u64;
        let mut video_block: Option<&[u8]> = None;
        let mut audio_block: Option<&[u8]> = None;

        for (cid, payload) in iter_ebml_children(entry) {
            match cid {
                ID_TRACK_TYPE => track_type = ebml_uint(payload),
                ID_CODEC_ID => codec = ebml_str(payload),
                ID_LANGUAGE => {
                    let s = ebml_str(payload);
                    if !s.is_empty() && s != "und" {
                        language = Some(s);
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

        match track_type {
            1 => {
                let mut vt = NativeVideoTrack {
                    codec,
                    frame_rate: (default_dur_ns > 0).then(|| 1_000_000_000.0 / default_dur_ns as f64),
                    duration_secs: meta.duration_secs,
                    ..Default::default()
                };
                if let Some(vb) = video_block {
                    for (vid, vp) in iter_ebml_children(vb) {
                        match vid {
                            ID_PIXEL_WIDTH => vt.width = Some(ebml_uint(vp) as u32),
                            ID_PIXEL_HEIGHT => vt.height = Some(ebml_uint(vp) as u32),
                            _ => {}
                        }
                    }
                }
                meta.video_tracks.push(vt);
            }
            2 => {
                let mut at = NativeAudioTrack {
                    codec,
                    language,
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
                            ID_CHANNELS => at.channels = Some(ebml_uint(ap) as u32),
                            ID_BIT_DEPTH => at.bit_depth = Some(ebml_uint(ap) as u32),
                            _ => {}
                        }
                    }
                }
                meta.audio_tracks.push(at);
            }
            17 => {
                meta.subtitle_tracks.push(NativeSubtitleTrack {
                    codec,
                    language,
                    title: name,
                });
            }
            _ => {}
        }
    }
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

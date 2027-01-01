use crate::error::{MetadataError, Result};
use crate::mp4::{NativeAudioTrack, NativeVideoTrack};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_METADATA_CHUNK: u64 = 4 * 1024 * 1024;

/// Broadcast Wave Format (`bext`) chunk metadata (EBU Tech 3285 v0/v1/v2).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BwfMetadata {
    pub description: Option<String>,
    pub originator: Option<String>,
    pub originator_reference: Option<String>,
    pub origination_date: Option<String>,
    pub origination_time: Option<String>,
    pub time_reference: u64,
    pub version: u16,
    pub umid_hex: Option<String>,
    /// Integrated loudness in LUFS (bext v2, stored as i16 * 100).
    pub loudness_value_lufs: Option<f64>,
    /// Loudness range in LU (bext v2, stored as i16 * 100).
    pub loudness_range_lu: Option<f64>,
    /// Max true peak in dBTP (bext v2, stored as i16 * 100).
    pub max_true_peak_dbtp: Option<f64>,
}

/// Parsed WAV / Broadcast WAVE / RF64 metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WavMetadata {
    pub is_rf64: bool,
    pub duration_secs: Option<f64>,
    pub start_timecode: Option<String>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    pub bwf: Option<BwfMetadata>,
    pub tags: BTreeMap<String, String>,
}

/// Parsed AVI (RIFF) metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AviMetadata {
    pub duration_secs: Option<f64>,
    pub video_tracks: Vec<NativeVideoTrack>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    pub tags: BTreeMap<String, String>,
}

/// Parses a RIFF/WAVE or RF64/WAVE file in constant memory by seeking over `data` payloads.
pub fn read_wav_metadata(path: &Path) -> Result<WavMetadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Err(MetadataError::InvalidContainer(
            "Truncated RIFF header".into(),
        ));
    }

    let mut hdr = [0u8; 12];
    file.read_exact(&mut hdr)?;
    let is_rf64 = &hdr[0..4] == b"RF64";
    if (&hdr[0..4] != b"RIFF" && !is_rf64) || &hdr[8..12] != b"WAVE" {
        return Err(MetadataError::InvalidContainer(
            "Not a RIFF/RF64 WAVE file".into(),
        ));
    }

    let mut meta = WavMetadata {
        is_rf64,
        ..Default::default()
    };

    let mut sample_rate: Option<u32> = None;
    let mut byte_rate: Option<u32> = None;
    let mut data_size: Option<u64> = None;
    let mut ds64_data_size: Option<u64> = None;
    let mut ixml_fps: Option<f64> = None;

    const MAX_RIFF_CHUNKS: usize = 16_384;
    let mut pos: u64 = 12;
    let mut chunks_seen = 0usize;
    while pos + 8 <= file_len && chunks_seen < MAX_RIFF_CHUNKS {
        chunks_seen += 1;
        file.seek(SeekFrom::Start(pos))?;
        let mut chdr = [0u8; 8];
        if file.read_exact(&mut chdr).is_err() {
            break;
        }
        let chunk_id = &chdr[0..4];
        let raw_size = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let payload_start = pos + 8;

        let effective_size = if is_rf64 && chunk_id == b"data" && raw_size == 0xFFFF_FFFF {
            ds64_data_size.unwrap_or(file_len.saturating_sub(payload_start))
        } else {
            raw_size.min(file_len.saturating_sub(payload_start))
        };

        match chunk_id {
            b"ds64" if (24..=MAX_METADATA_CHUNK).contains(&effective_size) => {
                let mut buf = vec![0u8; effective_size as usize];
                if file.read_exact(&mut buf).is_ok() {
                    let ds_data = u64::from_le_bytes(buf[8..16].try_into().unwrap());
                    ds64_data_size = Some(ds_data);
                }
            }
            b"fmt " if (16..=MAX_METADATA_CHUNK).contains(&effective_size) => {
                let mut buf = vec![0u8; effective_size as usize];
                if file.read_exact(&mut buf).is_ok() {
                    let format_tag = u16::from_le_bytes([buf[0], buf[1]]);
                    let channels = u16::from_le_bytes([buf[2], buf[3]]) as u32;
                    let sr = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                    let br = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
                    let bits_per_sample = u16::from_le_bytes([buf[14], buf[15]]) as u32;

                    sample_rate = (sr > 0).then_some(sr);
                    byte_rate = (br > 0).then_some(br);

                    let (effective_tag, valid_bits, channel_layout) =
                        if format_tag == 0xFFFE && buf.len() >= 26 {
                            let valid = u16::from_le_bytes([buf[18], buf[19]]) as u32;
                            let mask = u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);
                            let sub_tag = u16::from_le_bytes([buf[24], buf[25]]);
                            (
                                sub_tag,
                                if valid > 0 { valid } else { bits_per_sample },
                                wav_channel_mask_layout(mask).map(str::to_string),
                            )
                        } else {
                            (format_tag, bits_per_sample, None)
                        };

                    let codec = wav_format_tag_name(
                        effective_tag,
                        if bits_per_sample > 0 {
                            bits_per_sample
                        } else {
                            valid_bits
                        },
                    );
                    meta.audio_tracks.push(NativeAudioTrack {
                        codec,
                        channels: (channels > 0).then_some(channels),
                        channel_layout,
                        sample_rate,
                        bit_depth: (valid_bits > 0).then_some(valid_bits),
                        language: None,
                        title: None,
                        ..Default::default()
                    });
                }
            }
            b"data" => {
                data_size = Some(effective_size);
            }
            b"bext" if (348..=MAX_METADATA_CHUNK).contains(&effective_size) => {
                let mut buf = vec![0u8; effective_size as usize];
                if file.read_exact(&mut buf).is_ok() {
                    let bwf = parse_bext_chunk(&buf);
                    if let Some(v) = &bwf.description {
                        meta.tags.insert("bwf.description".into(), v.clone());
                    }
                    if let Some(v) = &bwf.originator {
                        meta.tags.insert("bwf.originator".into(), v.clone());
                    }
                    if let Some(v) = &bwf.originator_reference {
                        meta.tags
                            .insert("bwf.originator_reference".into(), v.clone());
                    }
                    if let Some(v) = &bwf.origination_date {
                        meta.tags.insert("bwf.origination_date".into(), v.clone());
                    }
                    if let Some(v) = &bwf.origination_time {
                        meta.tags.insert("bwf.origination_time".into(), v.clone());
                    }
                    meta.tags
                        .insert("bwf.time_reference".into(), bwf.time_reference.to_string());
                    if let Some(v) = &bwf.umid_hex {
                        meta.tags.insert("bwf.umid".into(), v.clone());
                    }
                    if let Some(lufs) = bwf.loudness_value_lufs {
                        meta.tags
                            .insert("bwf.loudness_value".into(), format!("{lufs:.2} LUFS"));
                    }
                    if let Some(lra) = bwf.loudness_range_lu {
                        meta.tags
                            .insert("bwf.loudness_range".into(), format!("{lra:.2} LU"));
                    }
                    if let Some(tp) = bwf.max_true_peak_dbtp {
                        meta.tags
                            .insert("bwf.max_true_peak".into(), format!("{tp:.2} dBTP"));
                    }
                    meta.bwf = Some(bwf);
                }
            }
            b"iXML" | b"IXML" if (1..=MAX_METADATA_CHUNK).contains(&effective_size) => {
                let mut buf = vec![0u8; effective_size as usize];
                if file.read_exact(&mut buf).is_ok() {
                    let xml = String::from_utf8_lossy(&buf);
                    ixml_fps = parse_ixml_tags(&xml, &mut meta.tags);
                }
            }
            b"LIST" if (4..=MAX_METADATA_CHUNK).contains(&effective_size) => {
                let mut buf = vec![0u8; effective_size as usize];
                if file.read_exact(&mut buf).is_ok() && &buf[0..4] == b"INFO" {
                    parse_riff_info_list(&buf[4..], &mut meta.tags);
                }
            }
            _ => {}
        }

        let padded = effective_size + (effective_size & 1);
        pos = match payload_start.checked_add(padded) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }

    if let (Some(bytes), Some(br)) = (data_size, byte_rate)
        && br > 0
    {
        meta.duration_secs = Some(bytes as f64 / br as f64);
    }

    if let (Some(bwf), Some(sr)) = (&meta.bwf, sample_rate)
        && bwf.time_reference > 0
        && sr > 0
    {
        let fps = ixml_fps.unwrap_or(25.0);
        let drop_frame = meta
            .tags
            .get("ixml.timecode_flag")
            .is_some_and(|f| f.eq_ignore_ascii_case("DF"));
        meta.start_timecode = Some(samples_to_timecode(bwf.time_reference, sr, fps, drop_frame));
    }

    Ok(meta)
}

/// Parses a RIFF/AVI container in constant memory by seeking past `movi` payloads.
pub fn read_avi_metadata(path: &Path) -> Result<AviMetadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Err(MetadataError::InvalidContainer(
            "Truncated AVI header".into(),
        ));
    }

    let mut hdr = [0u8; 12];
    file.read_exact(&mut hdr)?;
    if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"AVI " {
        return Err(MetadataError::InvalidContainer(
            "Not a RIFF AVI file".into(),
        ));
    }

    let mut meta = AviMetadata::default();
    let mut avih_us_per_frame: Option<u32> = None;
    let mut avih_total_frames: Option<u32> = None;
    let mut avih_width: Option<u32> = None;
    let mut avih_height: Option<u32> = None;

    const MAX_RIFF_CHUNKS: usize = 16_384;
    let mut pos: u64 = 12;
    let mut chunks_seen = 0usize;
    while pos + 8 <= file_len && chunks_seen < MAX_RIFF_CHUNKS {
        chunks_seen += 1;
        file.seek(SeekFrom::Start(pos))?;
        let mut chdr = [0u8; 8];
        if file.read_exact(&mut chdr).is_err() {
            break;
        }
        let chunk_id = &chdr[0..4];
        let raw_size = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let payload_start = pos + 8;
        let effective_size = raw_size.min(file_len.saturating_sub(payload_start));

        if chunk_id == b"LIST" && effective_size >= 4 {
            let mut list_type = [0u8; 4];
            if file.read_exact(&mut list_type).is_ok() {
                match &list_type {
                    b"hdrl" if effective_size <= MAX_METADATA_CHUNK => {
                        let mut buf = vec![0u8; (effective_size - 4) as usize];
                        if file.read_exact(&mut buf).is_ok() {
                            parse_avi_hdrl(
                                &buf,
                                &mut meta,
                                &mut avih_us_per_frame,
                                &mut avih_total_frames,
                                &mut avih_width,
                                &mut avih_height,
                            );
                        }
                    }
                    b"INFO" if effective_size <= MAX_METADATA_CHUNK => {
                        let mut buf = vec![0u8; (effective_size - 4) as usize];
                        if file.read_exact(&mut buf).is_ok() {
                            parse_riff_info_list(&buf, &mut meta.tags);
                        }
                    }
                    _ => {} // skip `movi`, etc.
                }
            }
        }

        let padded = effective_size + (effective_size & 1);
        pos = match payload_start.checked_add(padded) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }

    if let (Some(us), Some(frames)) = (avih_us_per_frame, avih_total_frames)
        && us > 0
        && frames > 0
    {
        meta.duration_secs = Some((us as f64 * frames as f64) / 1_000_000.0);
    }

    // Backfill dimensions/duration onto primary video track if missing
    if let Some(vt) = meta.video_tracks.first_mut() {
        if vt.width.is_none() {
            vt.width = avih_width;
        }
        if vt.height.is_none() {
            vt.height = avih_height;
        }
        if vt.duration_secs.is_none() {
            vt.duration_secs = meta.duration_secs;
        }
        if vt.frame_rate.is_none()
            && let Some(us) = avih_us_per_frame
            && us > 0
        {
            vt.frame_rate = Some(1_000_000.0 / us as f64);
        }
    }

    Ok(meta)
}

fn parse_avi_hdrl(
    data: &[u8],
    meta: &mut AviMetadata,
    avih_us: &mut Option<u32>,
    avih_frames: &mut Option<u32>,
    avih_w: &mut Option<u32>,
    avih_h: &mut Option<u32>,
) {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(size).min(data.len());
        let payload = &data[payload_start..payload_end];

        if id == b"avih" && payload.len() >= 40 {
            let us = u32::from_le_bytes(payload[0..4].try_into().unwrap());
            let frames = u32::from_le_bytes(payload[16..20].try_into().unwrap());
            let w = u32::from_le_bytes(payload[32..36].try_into().unwrap());
            let h = u32::from_le_bytes(payload[36..40].try_into().unwrap());
            if us > 0 {
                *avih_us = Some(us);
            }
            if frames > 0 {
                *avih_frames = Some(frames);
            }
            if w > 0 {
                *avih_w = Some(w);
            }
            if h > 0 {
                *avih_h = Some(h);
            }
        } else if id == b"LIST" && payload.len() >= 4 && &payload[0..4] == b"strl" {
            parse_avi_strl(&payload[4..], meta);
        }

        let padded = size + (size & 1);
        pos = payload_start.saturating_add(padded);
    }
}

fn parse_avi_strl(data: &[u8], meta: &mut AviMetadata) {
    let mut stream_type: Option<[u8; 4]> = None;
    let mut handler_fcc: Option<String> = None;
    let mut fps: Option<f64> = None;
    let mut duration_secs: Option<f64> = None;
    let mut strf_payload: Option<&[u8]> = None;

    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(size).min(data.len());
        let payload = &data[payload_start..payload_end];

        if id == b"strh" && payload.len() >= 36 {
            stream_type = Some(payload[0..4].try_into().unwrap());
            let fcc = String::from_utf8_lossy(&payload[4..8]).trim().to_string();
            if !fcc.is_empty() && fcc.bytes().all(|b| b.is_ascii_graphic()) {
                handler_fcc = Some(fcc);
            }
            let scale = u32::from_le_bytes(payload[20..24].try_into().unwrap());
            let rate = u32::from_le_bytes(payload[24..28].try_into().unwrap());
            let length = u32::from_le_bytes(payload[32..36].try_into().unwrap());
            if scale > 0 && rate > 0 {
                let f = rate as f64 / scale as f64;
                fps = Some(f);
                if length > 0 {
                    duration_secs = Some(length as f64 / f);
                }
            }
        } else if id == b"strf" {
            strf_payload = Some(payload);
        }

        let padded = size + (size & 1);
        pos = payload_start.saturating_add(padded);
    }

    match stream_type.as_ref() {
        Some(b"vids") => {
            let mut width = None;
            let mut height = None;
            let mut bit_depth = None;
            let mut codec = handler_fcc.unwrap_or_else(|| "avi_video".to_string());
            if let Some(sf) = strf_payload
                && sf.len() >= 20
            {
                let w = i32::from_le_bytes(sf[4..8].try_into().unwrap());
                let h = i32::from_le_bytes(sf[8..12].try_into().unwrap()).unsigned_abs();
                let bpp = u16::from_le_bytes(sf[14..16].try_into().unwrap()) as u32;
                if w > 0 {
                    width = Some(w as u32);
                }
                if h > 0 {
                    height = Some(h);
                }
                if bpp > 0 {
                    bit_depth = Some(bpp);
                }
                let comp = &sf[16..20];
                if comp.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
                    let comp_str = String::from_utf8_lossy(comp).trim().to_string();
                    if !comp_str.is_empty() {
                        codec = comp_str;
                    }
                }
            }
            meta.video_tracks.push(NativeVideoTrack {
                codec,
                width,
                height,
                bit_depth,
                frame_rate: fps,
                duration_secs,
                ..Default::default()
            });
        }
        Some(b"auds") => {
            if let Some(sf) = strf_payload
                && sf.len() >= 16
            {
                let tag = u16::from_le_bytes([sf[0], sf[1]]);
                let channels = u16::from_le_bytes([sf[2], sf[3]]) as u32;
                let sr = u32::from_le_bytes([sf[4], sf[5], sf[6], sf[7]]);
                let bits = u16::from_le_bytes([sf[14], sf[15]]) as u32;
                meta.audio_tracks.push(NativeAudioTrack {
                    codec: wav_format_tag_name(tag, bits),
                    channels: (channels > 0).then_some(channels),
                    channel_layout: None,
                    sample_rate: (sr > 0).then_some(sr),
                    bit_depth: (bits > 0).then_some(bits),
                    language: None,
                    title: None,
                    ..Default::default()
                });
            }
        }
        _ => {}
    }
}

fn parse_bext_chunk(buf: &[u8]) -> BwfMetadata {
    let description = clean_fixed_ascii(&buf[0..256]);
    let originator = clean_fixed_ascii(&buf[256..288]);
    let originator_reference = clean_fixed_ascii(&buf[288..320]);
    let origination_date = clean_fixed_ascii(&buf[320..330]);
    let origination_time = clean_fixed_ascii(&buf[330..338]);
    let time_ref_low = u32::from_le_bytes(buf[338..342].try_into().unwrap()) as u64;
    let time_ref_high = u32::from_le_bytes(buf[342..346].try_into().unwrap()) as u64;
    let time_reference = (time_ref_high << 32) | time_ref_low;
    let version = u16::from_le_bytes(buf[346..348].try_into().unwrap());

    let umid_hex = if buf.len() >= 412 {
        let umid = &buf[348..412];
        if umid.iter().any(|&b| b != 0) {
            Some(
                umid.iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(""),
            )
        } else {
            None
        }
    } else {
        None
    };

    let (loudness_value_lufs, loudness_range_lu, max_true_peak_dbtp) =
        if version >= 2 && buf.len() >= 418 {
            let lv = i16::from_le_bytes([buf[412], buf[413]]);
            let lr = i16::from_le_bytes([buf[414], buf[415]]);
            let tp = i16::from_le_bytes([buf[416], buf[417]]);
            (
                (lv != 0x7FFF).then_some(lv as f64 / 100.0),
                (lr != 0x7FFF).then_some(lr as f64 / 100.0),
                (tp != 0x7FFF).then_some(tp as f64 / 100.0),
            )
        } else {
            (None, None, None)
        };

    BwfMetadata {
        description,
        originator,
        originator_reference,
        origination_date,
        origination_time,
        time_reference,
        version,
        umid_hex,
        loudness_value_lufs,
        loudness_range_lu,
        max_true_peak_dbtp,
    }
}

fn parse_ixml_tags(xml: &str, tags: &mut BTreeMap<String, String>) -> Option<f64> {
    let fields = [
        ("PROJECT", "ixml.project"),
        ("SCENE", "ixml.scene"),
        ("TAKE", "ixml.take"),
        ("TAPE", "ixml.tape"),
        ("NOTE", "ixml.note"),
        ("TIMECODE_RATE", "ixml.timecode_rate"),
        ("TIMECODE_FLAG", "ixml.timecode_flag"),
    ];
    let mut fps = None;
    for (tag, key) in fields {
        if let Some(val) = extract_xml_text(xml, tag) {
            if tag == "TIMECODE_RATE" {
                fps = parse_rational_fps(&val);
            }
            tags.insert(key.to_string(), val);
        }
    }
    fps
}

fn extract_xml_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let value = xml[start..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn parse_rational_fps(raw: &str) -> Option<f64> {
    if let Some((num, den)) = raw.split_once('/') {
        let n: f64 = num.trim().parse().ok()?;
        let d: f64 = den.trim().parse().ok()?;
        (d > 0.0).then_some(n / d)
    } else {
        raw.trim().parse::<f64>().ok().filter(|&v| v > 0.0)
    }
}

fn parse_riff_info_list(data: &[u8], tags: &mut BTreeMap<String, String>) {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(size).min(data.len());
        if let Some(val) = clean_fixed_ascii(&data[payload_start..payload_end]) {
            let key = match id {
                b"INAM" => "title",
                b"IART" => "artist",
                b"IPRD" => "album",
                b"ICRD" => "creation_date",
                b"ISFT" => "encoder",
                b"ICMT" => "comment",
                b"ICOP" => "copyright",
                b"IGNR" => "genre",
                _ => {
                    let padded = size + (size & 1);
                    pos = payload_start.saturating_add(padded);
                    continue;
                }
            };
            tags.entry(key.to_string()).or_insert(val);
        }
        let padded = size + (size & 1);
        pos = payload_start.saturating_add(padded);
    }
}

fn clean_fixed_ascii(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Maps a Microsoft `WAVE_FORMAT_EXTENSIBLE` / CoreAudio `dwChannelMask` speaker bitmask
/// to a canonical FFmpeg-compatible channel layout name.
pub(crate) fn wav_channel_mask_layout(mask: u32) -> Option<&'static str> {
    match mask {
        0x0004 => Some("mono"),                  // FC
        0x0003 => Some("stereo"),                // FL | FR
        0x0007 => Some("3.0"),                   // FL | FR | FC
        0x000B => Some("2.1"),                   // FL | FR | LFE
        0x0033 => Some("quad"),                  // FL | FR | BL | BR
        0x0107 => Some("4.0"),                   // FL | FR | FC | BC
        0x0037 | 0x0607 => Some("5.0"),          // FL | FR | FC | (BL|BR or SL|SR)
        0x003F | 0x060F => Some("5.1"),          // FL | FR | FC | LFE | (BL|BR or SL|SR)
        0x070F | 0x013F => Some("6.1"),          // 5.1 + BC
        0x063F => Some("7.1"),                   // FL | FR | FC | LFE | BL | BR | SL | SR
        _ => None,
    }
}

/// Extracts embedded `EXIF` and `XMP ` RIFF chunks from a WebP container (`RIFF....WEBP`).
pub(crate) fn read_webp_exif_xmp(
    path: &Path,
) -> Result<(Option<crate::exif::ExifData>, Option<crate::xmp::XmpData>)> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Ok((None, None));
    }
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WEBP" {
        return Ok((None, None));
    }

    let mut exif_out = None;
    let mut xmp_out = None;
    let mut pos = 12u64;
    let mut chunks_seen = 0usize;

    while pos + 8 <= file_len && chunks_seen < 256 {
        chunks_seen += 1;
        file.seek(SeekFrom::Start(pos))?;
        let mut ch = [0u8; 8];
        if file.read_exact(&mut ch).is_err() {
            break;
        }
        let id = &ch[0..4];
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        let payload_start = pos + 8;
        let effective = size.min(file_len.saturating_sub(payload_start));
        match id {
            b"EXIF" if exif_out.is_none() && (8..=MAX_METADATA_CHUNK).contains(&effective) => {
                let mut buf = vec![0u8; effective as usize];
                if file.read_exact(&mut buf).is_ok()
                    && let Ok(ex) = crate::exif::parse_exif(&buf)
                {
                    exif_out = Some(ex);
                }
            }
            b"XMP " if xmp_out.is_none() && (8..=MAX_METADATA_CHUNK).contains(&effective) => {
                let mut buf = vec![0u8; effective as usize];
                if file.read_exact(&mut buf).is_ok() {
                    let xml = String::from_utf8_lossy(&buf);
                    if let Ok(x) = crate::xmp::parse_xmp(&xml) {
                        xmp_out = Some(x);
                    }
                }
            }
            _ => {}
        }
        let padded = effective + (effective & 1);
        pos = match payload_start.checked_add(padded) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }

    Ok((exif_out, xmp_out))
}

fn wav_format_tag_name(tag: u16, bits: u32) -> String {
    match tag {
        0x0001 => match bits {
            8 => "pcm_u8".into(),
            16 => "pcm_s16le".into(),
            24 => "pcm_s24le".into(),
            32 => "pcm_s32le".into(),
            _ => "pcm".into(),
        },
        0x0003 => match bits {
            64 => "pcm_f64le".into(),
            _ => "pcm_f32le".into(),
        },
        0x0006 => "pcm_alaw".into(),
        0x0007 => "pcm_mulaw".into(),
        0x0055 => "mp3".into(),
        0x00FF | 0x1610 => "aac".into(),
        0x2000 => "ac3".into(),
        other => format!("wav_0x{other:04x}"),
    }
}

fn samples_to_timecode(samples: u64, sample_rate: u32, fps: f64, drop_frame: bool) -> String {
    let total_secs = samples as f64 / sample_rate as f64;
    let effective_fps = if fps.is_finite() && fps > 0.0 { fps } else { 25.0 };
    let nominal = effective_fps.round().max(1.0) as u64;
    let total_frames = (total_secs * effective_fps).round().max(0.0) as u64;
    crate::mp4::format_frame_count_timecode(total_frames, nominal, drop_frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len() + 1);
        out.extend_from_slice(id);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    #[test]
    fn parses_wav_bwf_ixml_and_info_chunks() {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
        fmt.extend_from_slice(&2u16.to_le_bytes()); // stereo
        fmt.extend_from_slice(&48_000u32.to_le_bytes());
        fmt.extend_from_slice(&(48_000u32 * 2 * 3).to_le_bytes()); // 24-bit stereo byte rate
        fmt.extend_from_slice(&6u16.to_le_bytes()); // block align
        fmt.extend_from_slice(&24u16.to_le_bytes());

        let mut bext = vec![0u8; 418];
        bext[0..11].copy_from_slice(b"Boom Mix 01");
        bext[256..269].copy_from_slice(b"Sound Devices");
        bext[320..330].copy_from_slice(b"2026-12-06");
        bext[330..338].copy_from_slice(b"14:30:00");
        // 1 hour at 48 kHz = 172_800_000 samples -> 01:00:00:00
        let tc_samples: u64 = 3600 * 48_000;
        bext[338..342].copy_from_slice(&(tc_samples as u32).to_le_bytes());
        bext[342..346].copy_from_slice(&((tc_samples >> 32) as u32).to_le_bytes());
        bext[346..348].copy_from_slice(&2u16.to_le_bytes()); // v2
        bext[412..414].copy_from_slice(&(-2300i16).to_le_bytes()); // -23.00 LUFS
        bext[414..416].copy_from_slice(&(650i16).to_le_bytes()); // 6.50 LU
        bext[416..418].copy_from_slice(&(-120i16).to_le_bytes()); // -1.20 dBTP

        let ixml = b"<BWFXML><PROJECT>Docu2026</PROJECT><SCENE>12A</SCENE><TAKE>3</TAKE><SPEED><TIMECODE_RATE>25/1</TIMECODE_RATE></SPEED></BWFXML>";
        let mut info = b"INFO".to_vec();
        info.extend_from_slice(&chunk(b"INAM", b"Interview Take 3\0"));

        // 2 seconds of 24-bit stereo 48kHz = 576_000 bytes
        let data_bytes = vec![0u8; 48_000 * 6 * 2];

        let mut body = b"WAVE".to_vec();
        body.extend_from_slice(&chunk(b"fmt ", &fmt));
        body.extend_from_slice(&chunk(b"bext", &bext));
        body.extend_from_slice(&chunk(b"iXML", ixml));
        body.extend_from_slice(&chunk(b"LIST", &info));
        body.extend_from_slice(&chunk(b"data", &data_bytes));

        let mut riff = b"RIFF".to_vec();
        riff.extend_from_slice(&(body.len() as u32).to_le_bytes());
        riff.extend_from_slice(&body);

        let dir = tempfile::tempdir().unwrap();
        let wav_path = dir.path().join("take03.wav");
        std::fs::write(&wav_path, &riff).unwrap();

        let parsed = read_wav_metadata(&wav_path).unwrap();
        assert!(!parsed.is_rf64);
        assert!((parsed.duration_secs.unwrap() - 2.0).abs() < 1e-4);
        assert_eq!(parsed.start_timecode.as_deref(), Some("01:00:00:00"));
        assert_eq!(parsed.audio_tracks.len(), 1);
        assert_eq!(parsed.audio_tracks[0].codec, "pcm_s24le");
        assert_eq!(parsed.audio_tracks[0].channels, Some(2));
        assert_eq!(parsed.audio_tracks[0].sample_rate, Some(48_000));
        assert_eq!(parsed.audio_tracks[0].bit_depth, Some(24));
        let bwf = parsed.bwf.as_ref().unwrap();
        assert_eq!(bwf.originator.as_deref(), Some("Sound Devices"));
        assert_eq!(bwf.loudness_value_lufs, Some(-23.0));
        assert_eq!(parsed.tags.get("ixml.scene").map(String::as_str), Some("12A"));
        assert_eq!(
            parsed.tags.get("title").map(String::as_str),
            Some("Interview Take 3")
        );
    }

    #[test]
    fn parses_avi_video_and_audio_streams() {
        let mut avih = vec![0u8; 56];
        avih[0..4].copy_from_slice(&40_000u32.to_le_bytes()); // 25 fps
        avih[16..20].copy_from_slice(&250u32.to_le_bytes()); // 10 s
        avih[32..36].copy_from_slice(&1920u32.to_le_bytes());
        avih[36..40].copy_from_slice(&1080u32.to_le_bytes());

        let mut strh_v = vec![0u8; 56];
        strh_v[0..4].copy_from_slice(b"vids");
        strh_v[4..8].copy_from_slice(b"MJPG");
        strh_v[20..24].copy_from_slice(&1u32.to_le_bytes());
        strh_v[24..28].copy_from_slice(&25u32.to_le_bytes());
        strh_v[32..36].copy_from_slice(&250u32.to_le_bytes());

        let mut strf_v = vec![0u8; 40];
        strf_v[0..4].copy_from_slice(&40u32.to_le_bytes());
        strf_v[4..8].copy_from_slice(&1920i32.to_le_bytes());
        strf_v[8..12].copy_from_slice(&1080i32.to_le_bytes());
        strf_v[14..16].copy_from_slice(&24u16.to_le_bytes());
        strf_v[16..20].copy_from_slice(b"MJPG");

        let mut strl_v = b"strl".to_vec();
        strl_v.extend_from_slice(&chunk(b"strh", &strh_v));
        strl_v.extend_from_slice(&chunk(b"strf", &strf_v));

        let mut hdrl = b"hdrl".to_vec();
        hdrl.extend_from_slice(&chunk(b"avih", &avih));
        hdrl.extend_from_slice(&chunk(b"LIST", &strl_v));

        let mut body = b"AVI ".to_vec();
        body.extend_from_slice(&chunk(b"LIST", &hdrl));

        let mut riff = b"RIFF".to_vec();
        riff.extend_from_slice(&(body.len() as u32).to_le_bytes());
        riff.extend_from_slice(&body);

        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("clip.avi");
        std::fs::write(&avi_path, &riff).unwrap();

        let parsed = read_avi_metadata(&avi_path).unwrap();
        assert!((parsed.duration_secs.unwrap() - 10.0).abs() < 1e-4);
        assert_eq!(parsed.video_tracks.len(), 1);
        assert_eq!(parsed.video_tracks[0].codec, "MJPG");
        assert_eq!(parsed.video_tracks[0].width, Some(1920));
        assert_eq!(parsed.video_tracks[0].height, Some(1080));
        assert!((parsed.video_tracks[0].frame_rate.unwrap() - 25.0).abs() < 1e-4);
    }
}

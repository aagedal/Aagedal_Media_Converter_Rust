use crate::binary::{BinaryReader, BinaryWriter, parse_iso_boxes, scan_stream_boxes};
use crate::c2pa::{BMFF_C2PA_UUID, C2paData, parse_c2pa_manifest_store};
use crate::camera::CameraMetadata;
use crate::error::{MetadataError, Result};
use crate::nrt::parse_sony_nrt_xml;
use crate::xmp::{BMFF_XMP_UUID, XmpData, parse_xmp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeVideoTrack {
    pub codec: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
    pub rotation: Option<i32>,
    pub duration_secs: Option<f64>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_matrix: Option<String>,
    pub full_range: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeAudioTrack {
    pub codec: String,
    pub channels: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub language: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeSubtitleTrack {
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mp4Metadata {
    pub major_brand: Option<String>,
    pub compatible_brands: Vec<String>,
    pub duration_secs: Option<f64>,
    pub video_tracks: Vec<NativeVideoTrack>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    pub subtitle_tracks: Vec<NativeSubtitleTrack>,
    pub tags: BTreeMap<String, String>,
    pub camera: Option<CameraMetadata>,
    pub xmp: Option<XmpData>,
    pub c2pa: Option<C2paData>,
}

/// Parses an ISO-BMFF / QuickTime container (`MP4`, `MOV`, `M4V`, `M4A`, `BRAW`, `N-RAW`, `CRM`)
/// directly from disk in constant memory (skips `mdat` via `seek`).
pub fn read_mp4_metadata(path: &Path) -> Result<Mp4Metadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let top_boxes = scan_stream_boxes(&mut file, 0, file_len)?;

    let mut meta = Mp4Metadata::default();
    let mut camera = CameraMetadata::default();

    for b in top_boxes {
        match &b.box_type {
            b"ftyp" if b.payload_size <= 4096 => {
                let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                if data.len() >= 4 {
                    meta.major_brand = Some(String::from_utf8_lossy(&data[0..4]).trim().to_string());
                }
                if data.len() >= 12 {
                    for chunk in data[8..].as_chunks::<4>().0 {
                        let brand = String::from_utf8_lossy(chunk).trim().to_string();
                        if !brand.is_empty() {
                            meta.compatible_brands.push(brand);
                        }
                    }
                }
            }
            b"moov" if b.payload_size <= MAX_MOOV_BYTES => {
                let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                parse_moov(&data, &mut meta, &mut camera);
            }
            b"meta" if b.payload_size <= 16 * 1024 * 1024 => {
                let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                parse_meta_box(&data, &mut meta.tags, &mut camera);
            }
            b"uuid" if b.payload_size <= 32 * 1024 * 1024 => {
                if b.uuid == Some(BMFF_XMP_UUID) {
                    let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                    let xml = String::from_utf8_lossy(&data);
                    if let Ok(xmp) = parse_xmp(&xml) {
                        meta.xmp = Some(xmp);
                    }
                } else if b.uuid == Some(BMFF_C2PA_UUID) {
                    let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                    let slice = find_jumb_offset(&data).map(|i| &data[i..]).unwrap_or(&data);
                    if let Ok(c2pa) = parse_c2pa_manifest_store(slice, "Embedded ISO-BMFF") {
                        meta.c2pa = Some(c2pa);
                    }
                } else if b.payload_size <= 4 * 1024 * 1024 {
                    // Sony NonRealTimeMeta is sometimes embedded inside a top-level `uuid` box
                    let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                    if let Ok(text) = std::str::from_utf8(&data)
                        && let Some(nrt) = parse_sony_nrt_xml(text)
                    {
                        camera.merge_from(&nrt);
                    }
                }
            }
            _ => {}
        }
    }

    if !camera.is_empty() {
        meta.camera = Some(camera);
    }

    Ok(meta)
}

/// Losslessly writes or updates an embedded XMP `uuid` box at the tail of an MP4/MOV file
/// atomically (without modifying `mdat` offsets, so `stco`/`co64` remain 100% valid).
pub fn write_mp4_xmp(path: &Path, xmp: &XmpData) -> Result<()> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let top_boxes = scan_stream_boxes(&mut file, 0, file_len)?;

    let xmp_xml = xmp.to_xml();
    let mut new_uuid_box = BinaryWriter::with_capacity(xmp_xml.len() + 32);
    new_uuid_box.write_uuid_box(&BMFF_XMP_UUID, xmp_xml.as_bytes());

    // Check if the final box is already an XMP `uuid` box we can cleanly replace at EOF,
    // OR if an earlier XMP `uuid` exists before `mdat` (we avoid shifting `mdat`; instead we
    // convert any pre-mdat XMP box to `free` and append the fresh XMP box at EOF).
    let tmp_path = path.with_extension(format!(
        "{}.amc_tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("mp4")
    ));
    let mut out = File::create(&tmp_path)?;

    let trailing_xmp_offset = top_boxes
        .last()
        .filter(|b| b.uuid == Some(BMFF_XMP_UUID))
        .map(|b| b.file_offset);

    let copy_end = trailing_xmp_offset.unwrap_or(file_len);
    let mdat_first_offset = top_boxes
        .iter()
        .find(|b| &b.box_type == b"mdat")
        .map(|b| b.file_offset)
        .unwrap_or(u64::MAX);

    // Copy `[0..copy_end)` in 256 KiB chunks, neutering any older XMP `uuid` box into `free`
    // in-place (same byte length, zero offset shift).
    let old_xmp_headers: Vec<u64> = top_boxes
        .iter()
        .filter(|b| {
            b.uuid == Some(BMFF_XMP_UUID)
                && Some(b.file_offset) != trailing_xmp_offset
                && b.file_offset < mdat_first_offset
        })
        .map(|b| b.file_offset)
        .collect();

    file.seek(SeekFrom::Start(0))?;
    let mut remaining = copy_end;
    let mut buf = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        file.read_exact(&mut buf[..to_read])?;
        out.write_all(&buf[..to_read])?;
        remaining -= to_read as u64;
    }

    // Neuter any earlier XMP uuid box type (`uuid` -> `free`) without changing byte offsets.
    for hdr_off in old_xmp_headers {
        out.seek(SeekFrom::Start(hdr_off + 4))?;
        out.write_all(b"free")?;
    }

    out.seek(SeekFrom::End(0))?;
    out.write_all(new_uuid_box.as_slice())?;
    out.flush()?;
    drop(out);
    drop(file);

    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

fn read_box_payload(file: &mut File, offset: u64, size: u64) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let len = usize::try_from(size)
        .map_err(|_| MetadataError::InvalidContainer("Box payload size overflow".into()))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn find_jumb_offset(data: &[u8]) -> Option<usize> {
    (0..data.len().saturating_sub(8)).find(|&i| &data[i + 4..i + 8] == b"jumb")
}

fn parse_moov(data: &[u8], meta: &mut Mp4Metadata, camera: &mut CameraMetadata) {
    let Ok(children) = parse_iso_boxes(data) else {
        return;
    };
    for b in children {
        match &b.box_type {
            b"mvhd" => {
                if let Some(dur) = parse_mvhd_duration(b.data) {
                    meta.duration_secs = Some(dur);
                }
            }
            b"trak" => parse_trak(b.data, meta),
            b"udta" => parse_udta(b.data, &mut meta.tags, camera),
            b"meta" => parse_meta_box(b.data, &mut meta.tags, camera),
            _ => {}
        }
    }
}

fn parse_mvhd_duration(data: &[u8]) -> Option<f64> {
    let mut r = BinaryReader::new(data);
    let version = r.read_u8().ok()?;
    r.skip(3).ok()?; // flags
    let (timescale, duration) = if version == 1 {
        r.skip(16).ok()?; // creation + modification (8+8)
        let ts = r.read_u32_be().ok()?;
        let dur = r.read_u64_be().ok()?;
        (ts, dur)
    } else {
        r.skip(8).ok()?; // creation + modification (4+4)
        let ts = r.read_u32_be().ok()?;
        let dur = r.read_u32_be().ok()? as u64;
        (ts, dur)
    };
    if timescale == 0 || duration == 0 || duration == u32::MAX as u64 || duration == u64::MAX {
        return None;
    }
    Some(duration as f64 / timescale as f64)
}

fn parse_trak(data: &[u8], meta: &mut Mp4Metadata) {
    let Ok(boxes) = parse_iso_boxes(data) else {
        return;
    };
    let mut tkhd_dims: Option<(u32, u32)> = None;
    let mut rotation: Option<i32> = None;
    let mut handler_type: Option<[u8; 4]> = None;
    let mut mdhd_timescale: u32 = 0;
    let mut mdhd_duration: u64 = 0;
    let mut language: Option<String> = None;
    let mut stsd_data: Option<&[u8]> = None;
    let mut stts_data: Option<&[u8]> = None;

    for b in boxes {
        match &b.box_type {
            b"tkhd" => {
                if let Some((w, h, rot)) = parse_tkhd(b.data) {
                    if w > 0 && h > 0 {
                        tkhd_dims = Some((w, h));
                    }
                    rotation = rot;
                }
            }
            b"mdia" => {
                if let Ok(mdia_boxes) = parse_iso_boxes(b.data) {
                    for mb in mdia_boxes {
                        match &mb.box_type {
                            b"mdhd" => {
                                if let Some((ts, dur, lang)) = parse_mdhd(mb.data) {
                                    mdhd_timescale = ts;
                                    mdhd_duration = dur;
                                    language = lang;
                                }
                            }
                            b"hdlr" => {
                                if mb.data.len() >= 12 {
                                    handler_type =
                                        Some([mb.data[8], mb.data[9], mb.data[10], mb.data[11]]);
                                }
                            }
                            b"minf" => {
                                if let Ok(minf_boxes) = parse_iso_boxes(mb.data)
                                    && let Some(stbl) =
                                        minf_boxes.iter().find(|x| &x.box_type == b"stbl")
                                    && let Ok(stbl_boxes) = parse_iso_boxes(stbl.data)
                                {
                                    for sb in stbl_boxes {
                                        if &sb.box_type == b"stsd" {
                                            stsd_data = Some(sb.data);
                                        } else if &sb.box_type == b"stts" {
                                            stts_data = Some(sb.data);
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let dur_secs = (mdhd_timescale > 0 && mdhd_duration > 0)
        .then(|| mdhd_duration as f64 / mdhd_timescale as f64);

    let Some(hdlr) = handler_type else { return };
    match &hdlr {
        b"vide" => {
            let mut vt = NativeVideoTrack {
                duration_secs: dur_secs,
                rotation,
                ..Default::default()
            };
            if let Some(stsd) = stsd_data {
                parse_video_stsd(stsd, &mut vt);
            }
            if vt.width.is_none()
                && let Some((w, h)) = tkhd_dims
            {
                vt.width = Some(w);
                vt.height = Some(h);
            }
            if let Some(stts) = stts_data
                && mdhd_timescale > 0
            {
                vt.frame_rate = parse_stts_fps(stts, mdhd_timescale);
            }
            meta.video_tracks.push(vt);
        }
        b"soun" => {
            let mut at = NativeAudioTrack {
                language,
                ..Default::default()
            };
            if let Some(stsd) = stsd_data {
                parse_audio_stsd(stsd, &mut at);
            }
            meta.audio_tracks.push(at);
        }
        b"sbtl" | b"text" | b"subt" => {
            let codec = stsd_data
                .and_then(first_stsd_fourcc)
                .unwrap_or_else(|| "subtitle".to_string());
            meta.subtitle_tracks.push(NativeSubtitleTrack {
                codec,
                language,
                title: None,
            });
        }
        _ => {}
    }
}

fn parse_tkhd(data: &[u8]) -> Option<(u32, u32, Option<i32>)> {
    let mut r = BinaryReader::new(data);
    let version = r.read_u8().ok()?;
    r.skip(3).ok()?;
    if version == 1 {
        r.skip(32).ok()?;
    } else {
        r.skip(20).ok()?;
    }
    r.skip(8).ok()?; // reserved
    r.skip(8).ok()?; // layer, alt_group, volume, reserved
    // 3x3 matrix (36 bytes): a, b, u, c, d, v, x, y, w (16.16 fixed point for a,b,c,d)
    let a = r.read_i32().ok()? as f64 / 65536.0;
    let b = r.read_i32().ok()? as f64 / 65536.0;
    r.skip(28).ok()?;
    let width = r.read_u32_be().ok()? >> 16;
    let height = r.read_u32_be().ok()? >> 16;

    let angle_deg = b.atan2(a).to_degrees().round() as i32;
    let rot = if angle_deg == 0 {
        None
    } else {
        Some(angle_deg)
    };
    Some((width, height, rot))
}

fn parse_mdhd(data: &[u8]) -> Option<(u32, u64, Option<String>)> {
    let mut r = BinaryReader::new(data);
    let version = r.read_u8().ok()?;
    r.skip(3).ok()?;
    let (ts, dur) = if version == 1 {
        r.skip(16).ok()?;
        (r.read_u32_be().ok()?, r.read_u64_be().ok()?)
    } else {
        r.skip(8).ok()?;
        (r.read_u32_be().ok()?, r.read_u32_be().ok()? as u64)
    };
    let lang_bits = r.read_u16_be().ok().unwrap_or(0);
    let lang = decode_iso639_packed(lang_bits);
    Some((ts, dur, lang))
}

fn decode_iso639_packed(bits: u16) -> Option<String> {
    let c1 = (((bits >> 10) & 0x1F) as u8) + 0x60;
    let c2 = (((bits >> 5) & 0x1F) as u8) + 0x60;
    let c3 = ((bits & 0x1F) as u8) + 0x60;
    if c1.is_ascii_lowercase() && c2.is_ascii_lowercase() && c3.is_ascii_lowercase() {
        let s = format!("{}{}{}", c1 as char, c2 as char, c3 as char);
        (s != "und").then_some(s)
    } else {
        None
    }
}

fn first_stsd_fourcc(stsd: &[u8]) -> Option<String> {
    if stsd.len() < 16 {
        return None;
    }
    let entries = parse_iso_boxes(&stsd[8..]).ok()?;
    entries
        .first()
        .map(|e| e.type_str().trim().to_string())
}

fn parse_video_stsd(stsd: &[u8], track: &mut NativeVideoTrack) {
    if stsd.len() < 16 {
        return;
    }
    let Ok(entries) = parse_iso_boxes(&stsd[8..]) else {
        return;
    };
    let Some(entry) = entries.first() else { return };
    track.codec = entry.type_str().trim().to_string();

    // VisualSampleEntry payload: 6 reserved + 2 data_ref_idx + 16 pre_defined/reserved + 2 width + 2 height = 28 bytes
    if entry.data.len() >= 28 {
        let w = u16::from_be_bytes([entry.data[24], entry.data[25]]) as u32;
        let h = u16::from_be_bytes([entry.data[26], entry.data[27]]) as u32;
        if w > 0 && h > 0 {
            track.width = Some(w);
            track.height = Some(h);
        }
    }

    // VisualSampleEntry fixed fields end at byte 78; child boxes (`colr`, `avcC`, `hvcC`, etc.) follow.
    if entry.data.len() > 78
        && let Ok(sub) = parse_iso_boxes(&entry.data[78..])
    {
        for b in sub {
            if &b.box_type == b"colr" && b.data.len() >= 10 {
                let colr_type = &b.data[0..4];
                if colr_type == b"nclx" || colr_type == b"nclc" {
                    let prim = u16::from_be_bytes([b.data[4], b.data[5]]);
                    let trc = u16::from_be_bytes([b.data[6], b.data[7]]);
                    let mat = u16::from_be_bytes([b.data[8], b.data[9]]);
                    track.color_primaries = cicp_primaries_name(prim).map(str::to_string);
                    track.color_transfer = cicp_transfer_name(trc).map(str::to_string);
                    track.color_matrix = cicp_matrix_name(mat).map(str::to_string);
                    if colr_type == b"nclx" && b.data.len() >= 11 {
                        track.full_range = Some((b.data[10] & 0x80) != 0);
                    }
                }
            }
        }
    }
}

fn parse_audio_stsd(stsd: &[u8], track: &mut NativeAudioTrack) {
    if stsd.len() < 16 {
        return;
    }
    let Ok(entries) = parse_iso_boxes(&stsd[8..]) else {
        return;
    };
    let Some(entry) = entries.first() else { return };
    track.codec = entry.type_str().trim().to_string();

    // AudioSampleEntry: 6 reserved + 2 data_ref_idx + 8 reserved + 2 channels + 2 sample_size + 4 reserved + 4 sample_rate (16.16)
    if entry.data.len() >= 28 {
        let ch = u16::from_be_bytes([entry.data[16], entry.data[17]]) as u32;
        let bits = u16::from_be_bytes([entry.data[18], entry.data[19]]) as u32;
        let sr = u32::from_be_bytes([
            entry.data[24],
            entry.data[25],
            entry.data[26],
            entry.data[27],
        ]) >> 16;
        if ch > 0 {
            track.channels = Some(ch);
        }
        if bits > 0 {
            track.bit_depth = Some(bits);
        }
        if sr > 0 {
            track.sample_rate = Some(sr);
        }
    }
}

fn parse_stts_fps(stts: &[u8], timescale: u32) -> Option<f64> {
    let mut r = BinaryReader::new(stts);
    r.skip(4).ok()?; // version + flags
    let count = r.read_u32_be().ok()?.min(4096);
    let mut total_samples = 0u64;
    let mut total_delta = 0u64;
    for _ in 0..count {
        let sc = r.read_u32_be().ok()? as u64;
        let sd = r.read_u32_be().ok()? as u64;
        total_samples = total_samples.saturating_add(sc);
        total_delta = total_delta.saturating_add(sc.saturating_mul(sd));
    }
    if total_samples == 0 || total_delta == 0 {
        return None;
    }
    let fps = (total_samples as f64 * timescale as f64) / total_delta as f64;
    (fps.is_finite() && fps > 0.1 && fps <= 1000.0).then_some(fps)
}

fn parse_udta(data: &[u8], tags: &mut BTreeMap<String, String>, camera: &mut CameraMetadata) {
    let Ok(boxes) = parse_iso_boxes(data) else {
        return;
    };
    for b in boxes {
        match &b.box_type {
            b"meta" => parse_meta_box(b.data, tags, camera),
            b"\xA9xyz" => {
                // QuickTime ISO-6709 GPS string: 2-byte len + 2-byte lang + "+59.9138+010.7522/"
                if b.data.len() >= 4 {
                    let s = String::from_utf8_lossy(&b.data[4..]);
                    if let Some((lat, lon, alt)) = parse_iso6709_gps(&s) {
                        camera.gps_latitude = Some(lat);
                        camera.gps_longitude = Some(lon);
                        camera.gps_altitude = alt;
                    }
                }
            }
            _ => {}
        }
    }
}

fn parse_meta_box(data: &[u8], tags: &mut BTreeMap<String, String>, camera: &mut CameraMetadata) {
    // QuickTime `meta` may be either FullBox (4 bytes version+flags before children) or raw child boxes.
    let children = if data.len() >= 12 && is_ascii_fourcc(&data[8..12]) {
        parse_iso_boxes(&data[4..]).unwrap_or_default()
    } else {
        parse_iso_boxes(data).unwrap_or_default()
    };

    let mut mdta_keys: Vec<String> = Vec::new();
    for b in &children {
        if &b.box_type == b"keys" && b.data.len() >= 8 {
            let mut r = BinaryReader::new(b.data);
            let _ = r.skip(4);
            if let Ok(count) = r.read_u32_be() {
                for _ in 0..count.min(1024) {
                    let Ok(key_size) = r.read_u32_be() else {
                        break;
                    };
                    if key_size < 8 {
                        break;
                    }
                    let _ns = r.read_bytes(4);
                    if let Ok(val_bytes) = r.read_bytes((key_size - 8) as usize) {
                        mdta_keys.push(String::from_utf8_lossy(val_bytes).into_owned());
                    }
                }
            }
        }
    }

    for b in &children {
        if &b.box_type == b"ilst"
            && let Ok(items) = parse_iso_boxes(b.data)
        {
            for item in items {
                let value = extract_ilst_string(item.data);
                let Some(val) = value else { continue };
                let key_idx = u32::from_be_bytes(item.box_type) as usize;
                let key_name = if key_idx >= 1 && key_idx <= mdta_keys.len() {
                    mdta_keys[key_idx - 1].clone()
                } else {
                    match &item.box_type {
                        b"\xA9nam" => "title".to_string(),
                        b"\xA9ART" => "artist".to_string(),
                        b"\xA9alb" => "album".to_string(),
                        b"\xA9cmt" => "comment".to_string(),
                        b"\xA9day" => "date".to_string(),
                        b"\xA9too" => "encoder".to_string(),
                        b"cprt" => "copyright".to_string(),
                        b"\xA9gen" => "genre".to_string(),
                        _ => item.type_str().into_owned(),
                    }
                };

                // Map well-known QuickTime / Apple / Blackmagic RAW `mdta` keys onto `CameraMetadata`
                match key_name.as_str() {
                    "com.apple.quicktime.make" | "manufacturer" => {
                        camera.make = Some(val.clone());
                    }
                    "com.apple.quicktime.model" | "camera_type" => {
                        camera.model = Some(val.clone());
                    }
                    "com.apple.quicktime.software" | "firmware_version" => {
                        camera.firmware = Some(val.clone());
                    }
                    "com.apple.quicktime.location.ISO6709" => {
                        if let Some((lat, lon, alt)) = parse_iso6709_gps(&val) {
                            camera.gps_latitude = Some(lat);
                            camera.gps_longitude = Some(lon);
                            camera.gps_altitude = alt;
                        }
                    }
                    "viewing_gamma" | "gamma" => camera.capture_gamma = Some(val.clone()),
                    "viewing_gamut" | "gamut" => camera.capture_color_primaries = Some(val.clone()),
                    "reel_name" => camera.reel = Some(val.clone()),
                    "scene" => camera.scene = Some(val.clone()),
                    "take" => camera.take = Some(val.clone()),
                    "lens_type" => camera.lens_model = Some(val.clone()),
                    _ => {}
                }
                tags.insert(key_name, val);
            }
        }
    }
}

fn extract_ilst_string(data: &[u8]) -> Option<String> {
    let sub = parse_iso_boxes(data).ok()?;
    let data_box = sub.iter().find(|b| &b.box_type == b"data")?;
    if data_box.data.len() <= 8 {
        return None;
    }
    // `data` box starts with 4-byte type indicator + 4-byte locale; UTF-8 is type 1.
    let type_ind = u32::from_be_bytes([
        data_box.data[0],
        data_box.data[1],
        data_box.data[2],
        data_box.data[3],
    ]);
    let payload = &data_box.data[8..];
    match type_ind {
        1 => {
            let s = String::from_utf8_lossy(payload).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        2 => {
            // UTF-16BE
            let u16s: Vec<u16> = payload
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            let s = String::from_utf16_lossy(&u16s).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        21 | 22 if payload.len() == 4 => {
            let v = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
            Some(v.to_string())
        }
        23 if payload.len() == 4 => {
            let v = f32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
            Some(format!("{v}"))
        }
        _ => None,
    }
}

fn is_ascii_fourcc(bytes: &[u8]) -> bool {
    bytes.len() == 4 && bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
}

/// Parses ISO-6709 GPS coordinates (e.g. `"+59.9138+010.7522+025.0/"`).
pub fn parse_iso6709_gps(raw: &str) -> Option<(f64, f64, Option<f64>)> {
    let clean = raw.trim().trim_end_matches('/');
    let mut parts = Vec::new();
    let mut cur = String::new();
    for ch in clean.chars() {
        if (ch == '+' || ch == '-') && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    if parts.len() < 2 {
        return None;
    }
    let lat = parts[0].parse::<f64>().ok()?;
    let lon = parts[1].parse::<f64>().ok()?;
    let alt = parts.get(2).and_then(|s| s.parse::<f64>().ok());
    if lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Some((lat, lon, alt))
    } else {
        None
    }
}

fn cicp_primaries_name(code: u16) -> Option<&'static str> {
    match code {
        1 => Some("bt709"),
        5 => Some("bt470bg"),
        6 => Some("smpte170m"),
        9 => Some("bt2020"),
        11 => Some("smpte431"),
        12 => Some("smpte432"),
        _ => None,
    }
}

fn cicp_transfer_name(code: u16) -> Option<&'static str> {
    match code {
        1 | 6 => Some("bt709"),
        13 => Some("iec61966-2-1"),
        14 | 15 => Some("bt2020-10"),
        16 => Some("smpte2084"),
        18 => Some("arib-std-b67"),
        _ => None,
    }
}

fn cicp_matrix_name(code: u16) -> Option<&'static str> {
    match code {
        0 => Some("rgb"),
        1 => Some("bt709"),
        5 | 6 => Some("smpte170m"),
        9 => Some("bt2020nc"),
        10 => Some("bt2020c"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso6709_gps() {
        let (lat, lon, alt) = parse_iso6709_gps("+59.9138+010.7522+025.5/").unwrap();
        assert!((lat - 59.9138).abs() < 1e-6);
        assert!((lon - 10.7522).abs() < 1e-6);
        assert!((alt.unwrap() - 25.5).abs() < 1e-6);
    }

    #[test]
    fn writes_and_reads_xmp_uuid_in_mp4_without_shifting_mdat() {
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("sample.mp4");

        // Build minimal valid MP4 container: ftyp + mdat
        let mut w = BinaryWriter::new();
        w.write_iso_box(b"ftyp", b"isom\0\0\x02\0isommp41");
        w.write_iso_box(b"mdat", b"0123456789abcdef");
        std::fs::write(&mp4, w.as_slice()).unwrap();

        let xmp = XmpData {
            title: Some("Native XMP Title".into()),
            make: Some("Blackmagic Design".into()),
            ..Default::default()
        };
        write_mp4_xmp(&mp4, &xmp).unwrap();

        let parsed = read_mp4_metadata(&mp4).unwrap();
        assert_eq!(parsed.major_brand.as_deref(), Some("isom"));
        assert_eq!(
            parsed.xmp.as_ref().and_then(|x| x.title.as_deref()),
            Some("Native XMP Title")
        );

        // Overwriting XMP replaces trailing uuid cleanly without duplicating it
        let xmp2 = XmpData {
            title: Some("Updated XMP Title".into()),
            ..Default::default()
        };
        write_mp4_xmp(&mp4, &xmp2).unwrap();
        let parsed2 = read_mp4_metadata(&mp4).unwrap();
        assert_eq!(
            parsed2.xmp.as_ref().and_then(|x| x.title.as_deref()),
            Some("Updated XMP Title")
        );
    }
}

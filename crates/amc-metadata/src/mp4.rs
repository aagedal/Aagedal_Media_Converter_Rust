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
const MAX_MOOF_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Default)]
struct TrackFragmentState {
    timescale: u32,
    moov_duration_ticks: u64,
    moov_samples: u64,
    moov_sample_delta: u64,
    trex_default_sample_duration: Option<u32>,
    fragment_duration_ticks: u64,
    fragment_samples: u64,
    video_track_index: Option<usize>,
}

#[derive(Debug, Default)]
struct FragmentAccum {
    tracks: BTreeMap<u32, TrackFragmentState>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeVideoTrack {
    pub codec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_alpha: Option<bool>,
    pub frame_rate: Option<f64>,
    pub rotation: Option<i32>,
    pub duration_secs: Option<f64>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_matrix: Option<String>,
    pub full_range: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_interlaced: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mastering_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_light_level: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeAudioTrack {
    pub codec: String,
    pub channels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_layout: Option<String>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub language: Option<String>,
    pub title: Option<String>,
    /// MXF ST 377-4 channel label(s), as `Name (Symbol)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mca_label: Option<String>,
    /// MXF ST 377-4 soundfield group, as `Name (Symbol)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mca_soundfield_group: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_timecode: Option<String>,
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
    let mut frag = FragmentAccum::default();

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
                parse_moov(&data, &mut file, file_len, &mut meta, &mut camera, &mut frag);
            }
            b"moof" if b.payload_size <= MAX_MOOF_BYTES => {
                let data = read_box_payload(&mut file, b.payload_offset, b.payload_size)?;
                parse_moof(&data, &mut frag);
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
                    if let Ok(c2pa) = parse_c2pa_manifest_store(slice, "Embedded ISO-BMFF")
                        && !c2pa.manifests.is_empty()
                    {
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

    apply_fragment_durations(&frag, &mut meta);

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
    if top_boxes.is_empty()
        || !top_boxes
            .iter()
            .any(|b| b.box_type == *b"ftyp" || b.box_type == *b"moov")
    {
        return Err(MetadataError::InvalidContainer(
            "File is not a valid ISO-BMFF (MP4/MOV) container".into(),
        ));
    }

    let xmp_xml = xmp.to_xml();
    let mut new_uuid_box = BinaryWriter::with_capacity(xmp_xml.len() + 32);
    new_uuid_box.write_uuid_box(&BMFF_XMP_UUID, xmp_xml.as_bytes());

    // Check if the final box is an `mfra` (Movie Fragment Random Access) box — per ISO 14496-12,
    // its trailing `mfro` box MUST remain the final 16 bytes of the file so readers can locate
    // `mfra` from EOF. Insert the XMP `uuid` box immediately before `mfra` instead of after it
    // (leaving all `ftyp`/`moov`/`moof`/`mdat` offsets untouched).
    let trailing_mfra_offset = top_boxes
        .last()
        .filter(|b| b.box_type == *b"mfra")
        .map(|b| b.file_offset);

    // Create a non-predictable staging file in the same directory using `create_new(true)`
    // (`O_CREAT | O_EXCL`) so we never follow a pre-existing symlink or clobber a peer write.
    let (tmp_path, mut out) = {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let mut created = None;
        for attempt in 0u64..16 {
            let unique_tag = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let mut tmp_os = path.as_os_str().to_os_string();
            tmp_os.push(format!(".amc_tmp.{pid}.{unique_tag}.{seq}.{attempt}"));
            let candidate = std::path::PathBuf::from(tmp_os);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => {
                    created = Some((candidate, f));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        created.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Failed to allocate unique temporary staging file for MP4 XMP write",
            )
        })?
    };

    struct TempCleanup(std::path::PathBuf, bool);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            if self.1 {
                let _ = std::fs::remove_file(&self.0);
            }
        }
    }
    let mut cleanup = TempCleanup(tmp_path.clone(), true);

    let box_before_insert = if trailing_mfra_offset.is_some() {
        top_boxes.get(top_boxes.len().saturating_sub(2))
    } else {
        top_boxes.last()
    };

    let trailing_xmp_offset = box_before_insert
        .filter(|b| b.uuid == Some(BMFF_XMP_UUID))
        .map(|b| b.file_offset);

    // If we are appending after a box whose on-disk 32-bit size header is `0` (meaning
    // "extends to EOF"), patch that box's size header so our appended `uuid` box isn't
    // absorbed into it.
    let eof_box_to_patch: Option<(u64, u32)> =
        if trailing_xmp_offset.is_none() && trailing_mfra_offset.is_none() {
            if let Some(last) = top_boxes.last() {
                file.seek(SeekFrom::Start(last.file_offset))?;
                let mut sz_bytes = [0u8; 4];
                file.read_exact(&mut sz_bytes)?;
                if u32::from_be_bytes(sz_bytes) == 0 {
                    let actual_box_size = file_len.saturating_sub(last.file_offset);
                    let sz_u32 = u32::try_from(actual_box_size).map_err(|_| {
                        MetadataError::InvalidContainer(
                            "Cannot append XMP after a >4 GiB open-ended (size=0) MP4 box".into(),
                        )
                    })?;
                    Some((last.file_offset, sz_u32))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

    let copy_end = trailing_xmp_offset
        .or(trailing_mfra_offset)
        .unwrap_or(file_len);

    // Copy `[0..copy_end)` in 256 KiB chunks, neutering any older XMP `uuid` box into `free`
    // in-place (same byte length, zero offset shift).
    let old_xmp_headers: Vec<u64> = top_boxes
        .iter()
        .filter(|b| b.uuid == Some(BMFF_XMP_UUID) && b.file_offset < copy_end)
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

    // Patch open-ended trailing box size header before appending our XMP `uuid` box.
    if let Some((box_off, box_size)) = eof_box_to_patch {
        out.seek(SeekFrom::Start(box_off))?;
        out.write_all(&box_size.to_be_bytes())?;
    }

    // Neuter any earlier XMP uuid box type (`uuid` -> `free`) without changing byte offsets.
    for hdr_off in old_xmp_headers {
        out.seek(SeekFrom::Start(hdr_off + 4))?;
        out.write_all(b"free")?;
    }

    out.seek(SeekFrom::End(0))?;
    out.write_all(new_uuid_box.as_slice())?;

    // Preserve trailing `mfra` box at EOF so `mfro` stays in the final 16 bytes.
    if let Some(mfra_off) = trailing_mfra_offset {
        file.seek(SeekFrom::Start(mfra_off))?;
        let mut tail_remaining = file_len.saturating_sub(mfra_off);
        while tail_remaining > 0 {
            let to_read = (tail_remaining as usize).min(buf.len());
            file.read_exact(&mut buf[..to_read])?;
            out.write_all(&buf[..to_read])?;
            tail_remaining -= to_read as u64;
        }
    }

    out.flush()?;
    out.sync_all()?;
    if let Ok(src_meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp_path, src_meta.permissions());
    }
    drop(out);
    drop(file);

    std::fs::rename(&tmp_path, path)?;
    cleanup.1 = false;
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

fn parse_moov(
    data: &[u8],
    file: &mut File,
    file_len: u64,
    meta: &mut Mp4Metadata,
    camera: &mut CameraMetadata,
    frag: &mut FragmentAccum,
) {
    let Ok(children) = parse_iso_boxes(data) else {
        return;
    };
    for b in children {
        match &b.box_type {
            b"mvhd" => {
                if let Some(dur) = parse_mvhd_duration(b.data) {
                    meta.duration_secs = Some(dur);
                }
                if let Some(modified) = parse_mvhd_modification_iso(b.data) {
                    meta.tags.insert("modification_time".to_string(), modified);
                }
            }
            b"trak" => parse_trak(b.data, file, file_len, meta, frag),
            b"mvex" => parse_mvex(b.data, frag),
            b"udta" => parse_udta(b.data, &mut meta.tags, camera),
            b"meta" => parse_meta_box(b.data, &mut meta.tags, camera),
            _ => {}
        }
    }
}

fn parse_mvex(data: &[u8], frag: &mut FragmentAccum) {
    let Ok(children) = parse_iso_boxes(data) else {
        return;
    };
    for b in children {
        if &b.box_type == b"trex" {
            let mut r = BinaryReader::new(b.data);
            if r.skip(4).is_err() {
                continue;
            }
            let Ok(track_id) = r.read_u32_be() else {
                continue;
            };
            let _ = r.read_u32_be(); // default_sample_description_index
            let Ok(default_dur) = r.read_u32_be() else {
                continue;
            };
            if default_dur > 0 {
                frag.tracks
                    .entry(track_id)
                    .or_default()
                    .trex_default_sample_duration = Some(default_dur);
            }
        }
    }
}

fn parse_moof(data: &[u8], frag: &mut FragmentAccum) {
    let Ok(children) = parse_iso_boxes(data) else {
        return;
    };
    for b in children {
        if &b.box_type != b"traf" {
            continue;
        }
        let Ok(traf_boxes) = parse_iso_boxes(b.data) else {
            continue;
        };
        let mut track_id: Option<u32> = None;
        let mut tfhd_default_duration: Option<u32> = None;
        let mut duration_is_empty = false;

        for tb in &traf_boxes {
            if &tb.box_type == b"tfhd"
                && let Some((tid, def_dur, empty)) = parse_tfhd(tb.data)
            {
                track_id = Some(tid);
                tfhd_default_duration = def_dur;
                duration_is_empty = empty;
            }
        }

        let Some(tid) = track_id else { continue };
        if duration_is_empty {
            continue;
        }

        let default_dur = tfhd_default_duration.or_else(|| {
            frag.tracks
                .get(&tid)
                .and_then(|t| t.trex_default_sample_duration)
        });

        let mut added_ticks = 0u64;
        let mut added_samples = 0u64;
        for tb in &traf_boxes {
            if &tb.box_type == b"trun"
                && let Some((ticks, samples)) = parse_trun(tb.data, default_dur)
            {
                added_ticks = added_ticks.saturating_add(ticks);
                added_samples = added_samples.saturating_add(samples);
            }
        }

        if added_ticks > 0 || added_samples > 0 {
            let entry = frag.tracks.entry(tid).or_default();
            entry.fragment_duration_ticks =
                entry.fragment_duration_ticks.saturating_add(added_ticks);
            entry.fragment_samples = entry.fragment_samples.saturating_add(added_samples);
        }
    }
}

fn parse_tfhd(data: &[u8]) -> Option<(u32, Option<u32>, bool)> {
    let mut r = BinaryReader::new(data);
    let _version = r.read_u8().ok()?;
    let f0 = r.read_u8().ok()? as u32;
    let f1 = r.read_u8().ok()? as u32;
    let f2 = r.read_u8().ok()? as u32;
    let flags = (f0 << 16) | (f1 << 8) | f2;
    let track_id = r.read_u32_be().ok()?;

    if (flags & 0x000001) != 0 {
        r.skip(8).ok()?; // base_data_offset
    }
    if (flags & 0x000002) != 0 {
        r.skip(4).ok()?; // sample_description_index
    }
    let default_sample_duration = if (flags & 0x000008) != 0 {
        Some(r.read_u32_be().ok()?)
    } else {
        None
    };
    let duration_is_empty = (flags & 0x010000) != 0;
    Some((track_id, default_sample_duration, duration_is_empty))
}

fn parse_trun(data: &[u8], default_sample_duration: Option<u32>) -> Option<(u64, u64)> {
    let mut r = BinaryReader::new(data);
    let _version = r.read_u8().ok()?;
    let f0 = r.read_u8().ok()? as u32;
    let f1 = r.read_u8().ok()? as u32;
    let f2 = r.read_u8().ok()? as u32;
    let flags = (f0 << 16) | (f1 << 8) | f2;
    let sample_count = r.read_u32_be().ok()? as u64;

    if (flags & 0x000001) != 0 {
        r.skip(4).ok()?; // data_offset
    }
    if (flags & 0x000004) != 0 {
        r.skip(4).ok()?; // first_sample_flags
    }

    let has_duration = (flags & 0x000100) != 0;
    let has_size = (flags & 0x000200) != 0;
    let has_flags = (flags & 0x000400) != 0;
    let has_cto = (flags & 0x000800) != 0;

    if !has_duration {
        let dur = default_sample_duration.unwrap_or(0) as u64;
        return Some((sample_count.saturating_mul(dur), sample_count));
    }

    let per_sample_skip =
        (if has_size { 4 } else { 0 }) + (if has_flags { 4 } else { 0 }) + (if has_cto { 4 } else { 0 });

    let mut total_ticks = 0u64;
    let mut parsed_samples = 0u64;
    for _ in 0..sample_count {
        let Ok(d) = r.read_u32_be() else { break };
        total_ticks = total_ticks.saturating_add(d as u64);
        parsed_samples += 1;
        if per_sample_skip > 0 && r.skip(per_sample_skip).is_err() {
            break;
        }
    }
    Some((total_ticks, parsed_samples))
}

fn apply_fragment_durations(frag: &FragmentAccum, meta: &mut Mp4Metadata) {
    let mut max_dur = meta.duration_secs.unwrap_or(0.0);
    let mut any_fragment = false;

    for state in frag.tracks.values() {
        if state.fragment_duration_ticks == 0 || state.timescale == 0 {
            continue;
        }
        any_fragment = true;
        // Prefer stts sample deltas + fragment ticks to avoid doubling when `mdhd` already
        // records total duration while `stts` is empty (e.g. FFmpeg/CMAF fragmented MP4).
        let sample_ticks = state
            .moov_sample_delta
            .saturating_add(state.fragment_duration_ticks);
        let total_ticks = if state.moov_sample_delta > 0 {
            sample_ticks
        } else {
            sample_ticks.max(state.moov_duration_ticks)
        };
        let dur_secs = total_ticks as f64 / state.timescale as f64;
        if dur_secs.is_finite() && dur_secs > max_dur {
            max_dur = dur_secs;
        }
        if let Some(v_idx) = state.video_track_index
            && let Some(vt) = meta.video_tracks.get_mut(v_idx)
        {
            vt.duration_secs = Some(dur_secs);
            let total_samples = state.moov_samples.saturating_add(state.fragment_samples);
            let total_delta = state
                .moov_sample_delta
                .saturating_add(state.fragment_duration_ticks);
            if total_samples > 0 && total_delta > 0 {
                let fps = (total_samples as f64 * state.timescale as f64) / total_delta as f64;
                if fps.is_finite() && fps > 0.1 && fps <= 1000.0 {
                    vt.frame_rate = Some(fps);
                }
            }
        }
    }

    if any_fragment && max_dur > 0.0 {
        meta.duration_secs = Some(max_dur);
    }
}

/// The movie header's modification time as ISO 8601 UTC, when it is set (QuickTime counts
/// seconds from 1904-01-01; zero means "not set").
fn parse_mvhd_modification_iso(data: &[u8]) -> Option<String> {
    const SECS_1904_TO_1970: i64 = 2_082_844_800;
    let mut r = BinaryReader::new(data);
    let version = r.read_u8().ok()?;
    r.skip(3).ok()?; // flags
    let modified = if version == 1 {
        r.skip(8).ok()?; // creation
        r.read_u64_be().ok()? as i64
    } else {
        r.skip(4).ok()?; // creation
        r.read_u32_be().ok()? as i64
    };
    if modified <= 0 {
        return None;
    }
    let unix = modified - SECS_1904_TO_1970;
    // Ignore dates before 1990: muxers that leave the field garbage-filled.
    if unix < 631_152_000 {
        return None;
    }
    let days = unix.div_euclid(86_400);
    let rem = unix.rem_euclid(86_400);
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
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

fn parse_trak(
    data: &[u8],
    file: &mut File,
    file_len: u64,
    meta: &mut Mp4Metadata,
    frag: &mut FragmentAccum,
) {
    let Ok(boxes) = parse_iso_boxes(data) else {
        return;
    };
    let mut track_id: Option<u32> = None;
    let mut tkhd_dims: Option<(u32, u32)> = None;
    let mut rotation: Option<i32> = None;
    let mut handler_type: Option<[u8; 4]> = None;
    let mut mdhd_timescale: u32 = 0;
    let mut mdhd_duration: u64 = 0;
    let mut language: Option<String> = None;
    let mut stsd_data: Option<&[u8]> = None;
    let mut stts_data: Option<&[u8]> = None;
    let mut stco_data: Option<&[u8]> = None;
    let mut co64_data: Option<&[u8]> = None;

    for b in boxes {
        match &b.box_type {
            b"tkhd" => {
                if let Some((tid, w, h, rot)) = parse_tkhd(b.data) {
                    track_id = Some(tid);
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
                                        match &sb.box_type {
                                            b"stsd" => stsd_data = Some(sb.data),
                                            b"stts" => stts_data = Some(sb.data),
                                            b"stco" => stco_data = Some(sb.data),
                                            b"co64" => co64_data = Some(sb.data),
                                            _ => {}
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
    let mut video_track_index = None;
    let mut stts_totals: Option<(u64, u64)> = None;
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
            if matches!(vt.codec.as_str(), "ap4h" | "ap4x")
                && vt.has_alpha.is_none()
                && let Some(offset) = first_chunk_offset(stco_data, co64_data)
                && offset.saturating_add(26) <= file_len
            {
                let mut frame_hdr = [0u8; 26];
                if file.seek(SeekFrom::Start(offset)).is_ok()
                    && file.read_exact(&mut frame_hdr).is_ok()
                    && let Some(has_alpha) = detect_prores_frame_alpha(&frame_hdr)
                {
                    vt.has_alpha = Some(has_alpha);
                    vt.pixel_format = Some(if has_alpha {
                        "yuva444p12le".to_string()
                    } else {
                        "yuv444p12le".to_string()
                    });
                }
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
                stts_totals = parse_stts_totals(stts);
                vt.frame_rate = stts_totals.and_then(|(samples, delta)| {
                    let fps = (samples as f64 * mdhd_timescale as f64) / delta as f64;
                    (fps.is_finite() && fps > 0.1 && fps <= 1000.0).then_some(fps)
                });
            }
            video_track_index = Some(meta.video_tracks.len());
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
        b"tmcd" => {
            if meta.start_timecode.is_none()
                && let Some(stsd) = stsd_data
                && let Some(tc) = parse_tmcd_track(stsd, stco_data, co64_data, file, file_len)
            {
                meta.start_timecode = Some(tc);
            }
        }
        _ => {}
    }

    if let Some(tid) = track_id {
        let entry = frag.tracks.entry(tid).or_default();
        entry.timescale = mdhd_timescale;
        entry.moov_duration_ticks = mdhd_duration;
        if let Some((samples, delta)) = stts_totals {
            entry.moov_samples = samples;
            entry.moov_sample_delta = delta;
        }
        if video_track_index.is_some() {
            entry.video_track_index = video_track_index;
        }
    }
}

fn parse_tkhd(data: &[u8]) -> Option<(u32, u32, u32, Option<i32>)> {
    let mut r = BinaryReader::new(data);
    let version = r.read_u8().ok()?;
    r.skip(3).ok()?;
    let track_id = if version == 1 {
        r.skip(16).ok()?; // creation + modification (8+8)
        let tid = r.read_u32_be().ok()?;
        r.skip(12).ok()?; // reserved (4) + duration (8)
        tid
    } else {
        r.skip(8).ok()?; // creation + modification (4+4)
        let tid = r.read_u32_be().ok()?;
        r.skip(8).ok()?; // reserved (4) + duration (4)
        tid
    };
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
    Some((track_id, width, height, rot))
}

fn parse_mdhd(data: &[u8]) -> Option<(u32, u64, Option<String>)> {
    let mut r = BinaryReader::new(data);
    let version = r.read_u8().ok()?;
    r.skip(3).ok()?;
    let (ts, raw_dur) = if version == 1 {
        r.skip(16).ok()?;
        (r.read_u32_be().ok()?, r.read_u64_be().ok()?)
    } else {
        r.skip(8).ok()?;
        (r.read_u32_be().ok()?, r.read_u32_be().ok()? as u64)
    };
    // ISO 14496-12 §8.4.2: all-1s duration means "undetermined / unknown".
    let dur = if (version == 0 && raw_dur == u32::MAX as u64)
        || (version == 1 && raw_dur == u64::MAX)
    {
        0
    } else {
        raw_dur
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

    // VisualSampleEntry payload:
    // 0..24: header/vendor/quality, 24..28: width/height, 28..74: res/frame_count/compressorname,
    // 74..76: depth (u16 BE: 32 = alpha, 24 = opaque), 76..78: pre_defined.
    if entry.data.len() >= 28 {
        let w = u16::from_be_bytes([entry.data[24], entry.data[25]]) as u32;
        let h = u16::from_be_bytes([entry.data[26], entry.data[27]]) as u32;
        if w > 0 && h > 0 {
            track.width = Some(w);
            track.height = Some(h);
        }
    }

    let sample_entry_depth = (entry.data.len() >= 76)
        .then(|| u16::from_be_bytes([entry.data[74], entry.data[75]]));

    // Apply FourCC defaults (including ProRes 4444 alpha resolution from sample-entry depth,
    // matching SwiftMediaMetadata 3.1.1) even when the sample entry has no child boxes.
    apply_video_fourcc_defaults(track, sample_entry_depth);

    // VisualSampleEntry fixed fields end at byte 78; child boxes (`colr`, `pasp`, `fiel`, `mdcv`, `clli`, etc.) follow.
    if entry.data.len() > 78
        && let Ok(sub) = parse_iso_boxes(&entry.data[78..])
    {
        for b in sub {
            match &b.box_type {
                b"colr" if b.data.len() >= 10 => {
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
                b"pasp" if b.data.len() >= 8 => {
                    let h = u32::from_be_bytes([b.data[0], b.data[1], b.data[2], b.data[3]]);
                    let v = u32::from_be_bytes([b.data[4], b.data[5], b.data[6], b.data[7]]);
                    if h > 0 && v > 0 {
                        track.pixel_aspect_ratio = Some(format!("{h}:{v}"));
                    }
                }
                b"fiel" if b.data.len() >= 2 => {
                    let fields = b.data[0];
                    let detail = b.data[1];
                    match fields {
                        1 => {
                            track.is_interlaced = Some(false);
                            track.field_order = Some("progressive".to_string());
                        }
                        2 => {
                            track.is_interlaced = Some(true);
                            track.field_order = Some(
                                match detail {
                                    1 | 9 => "tt",
                                    6 | 14 => "bb",
                                    _ => "interlaced",
                                }
                                .to_string(),
                            );
                        }
                        _ => {}
                    }
                }
                b"mdcv" if b.data.len() >= 24 => {
                    let max_lum = u32::from_be_bytes([b.data[16], b.data[17], b.data[18], b.data[19]])
                        as f64
                        / 10_000.0;
                    let min_lum = u32::from_be_bytes([b.data[20], b.data[21], b.data[22], b.data[23]])
                        as f64
                        / 10_000.0;
                    if max_lum > 0.0 {
                        track.mastering_display =
                            Some(format!("{min_lum:.4}-{max_lum:.0} cd/m2"));
                    }
                }
                b"clli" if b.data.len() >= 4 => {
                    let max_cll = u16::from_be_bytes([b.data[0], b.data[1]]);
                    let max_fall = u16::from_be_bytes([b.data[2], b.data[3]]);
                    if max_cll > 0 || max_fall > 0 {
                        track.content_light_level = Some(format!("{max_cll},{max_fall}"));
                    }
                }
                _ => {}
            }
        }
    }
}

fn first_chunk_offset(stco: Option<&[u8]>, co64: Option<&[u8]>) -> Option<u64> {
    stco.and_then(|d| {
        if d.len() >= 12 {
            let count = u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
            (count >= 1).then(|| u32::from_be_bytes([d[8], d[9], d[10], d[11]]) as u64)
        } else {
            None
        }
    })
    .or_else(|| {
        co64.and_then(|d| {
            if d.len() >= 16 {
                let count = u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
                (count >= 1).then(|| {
                    u64::from_be_bytes([d[8], d[9], d[10], d[11], d[12], d[13], d[14], d[15]])
                })
            } else {
                None
            }
        })
    })
}

fn parse_tmcd_track(
    stsd: &[u8],
    stco: Option<&[u8]>,
    co64: Option<&[u8]>,
    file: &mut File,
    file_len: u64,
) -> Option<String> {
    if stsd.len() < 16 {
        return None;
    }
    let entries = parse_iso_boxes(&stsd[8..]).ok()?;
    let entry = entries.iter().find(|e| &e.box_type == b"tmcd")?;
    // QuickTime Timecode Sample Description payload (after 8-byte box header):
    // 0..8: reserved(6) + data_ref_index(2)
    // 8..12: reserved(4)
    // 12..16: flags (bit 0 = DropFrame)
    // 16..20: timescale
    // 20..24: frame_duration
    // 24: number_of_frames (u8)
    if entry.data.len() < 25 {
        return None;
    }
    let flags = u32::from_be_bytes([entry.data[12], entry.data[13], entry.data[14], entry.data[15]]);
    let drop_frame = (flags & 0x01) != 0;
    let num_frames = entry.data[24] as u64;
    if num_frames == 0 {
        return None;
    }

    let sample_offset = first_chunk_offset(stco, co64)?;

    if sample_offset.saturating_add(4) > file_len {
        return None;
    }
    let mut raw = [0u8; 4];
    file.seek(SeekFrom::Start(sample_offset)).ok()?;
    file.read_exact(&mut raw).ok()?;
    let frame_count = u32::from_be_bytes(raw) as u64;
    Some(format_frame_count_timecode(frame_count, num_frames, drop_frame))
}

pub(crate) fn format_frame_count_timecode(
    frame_count: u64,
    fps_nominal: u64,
    drop_frame: bool,
) -> String {
    let fps = fps_nominal.max(1);
    if drop_frame && (fps == 30 || fps == 60) {
        let drop_frames = if fps == 60 { 4u64 } else { 2u64 };
        let frames_per_hour = fps * 3600 - drop_frames * 54;
        let frames_per_10min = fps * 600 - drop_frames * 9;
        let frames_per_min = fps * 60 - drop_frames;
        let mut fc = frame_count % (frames_per_hour * 24);
        let d = fc / frames_per_10min;
        let m = fc % frames_per_10min;
        if m >= drop_frames {
            fc += drop_frames * 9 * d + drop_frames * ((m - drop_frames) / frames_per_min);
        } else {
            fc += drop_frames * 9 * d;
        }
        let ff = fc % fps;
        let total_secs = fc / fps;
        let ss = total_secs % 60;
        let mm = (total_secs / 60) % 60;
        let hh = (total_secs / 3600) % 24;
        format!("{hh:02}:{mm:02}:{ss:02};{ff:02}")
    } else {
        let ff = frame_count % fps;
        let total_secs = frame_count / fps;
        let ss = total_secs % 60;
        let mm = (total_secs / 60) % 60;
        let hh = (total_secs / 3600) % 24;
        format!("{hh:02}:{mm:02}:{ss:02}:{ff:02}")
    }
}

/// Applies codec profile, pixel format, bit depth, and alpha defaults from a QuickTime/ISOBMFF
/// video FourCC and optional `VisualSampleEntry.depth` (32 = alpha, 24 = opaque).
/// Mirrors SwiftMediaMetadata 3.1.1's `MP4VisualSampleEntry` ProRes 4444 alpha rules.
pub(crate) fn apply_video_fourcc_defaults(
    track: &mut NativeVideoTrack,
    sample_entry_depth: Option<u16>,
) {
    match track.codec.as_str() {
        "apco" => {
            track.profile.get_or_insert_with(|| "Proxy".to_string());
            track.pixel_format.get_or_insert_with(|| "yuv422p10le".to_string());
            track.bit_depth.get_or_insert(10);
            track.has_alpha.get_or_insert(false);
        }
        "apcs" => {
            track.profile.get_or_insert_with(|| "LT".to_string());
            track.pixel_format.get_or_insert_with(|| "yuv422p10le".to_string());
            track.bit_depth.get_or_insert(10);
            track.has_alpha.get_or_insert(false);
        }
        "apcn" => {
            track.profile.get_or_insert_with(|| "Standard".to_string());
            track.pixel_format.get_or_insert_with(|| "yuv422p10le".to_string());
            track.bit_depth.get_or_insert(10);
            track.has_alpha.get_or_insert(false);
        }
        "apch" => {
            track.profile.get_or_insert_with(|| "HQ".to_string());
            track.pixel_format.get_or_insert_with(|| "yuv422p10le".to_string());
            track.bit_depth.get_or_insert(10);
            track.has_alpha.get_or_insert(false);
        }
        "ap4h" | "ap4x" => {
            let profile = if track.codec == "ap4x" {
                "4444 XQ"
            } else {
                "4444"
            };
            track.profile.get_or_insert_with(|| profile.to_string());
            track.bit_depth.get_or_insert(12);
            // ProRes 4444 alpha is optional: depth 32 indicates an alpha plane, depth 24 is opaque.
            let has_alpha = match sample_entry_depth {
                Some(32) => Some(true),
                Some(24) => Some(false),
                _ => None,
            };
            if track.has_alpha.is_none() {
                track.has_alpha = has_alpha;
            }
            let effective_alpha = track.has_alpha.unwrap_or(false);
            track.pixel_format.get_or_insert_with(|| {
                if effective_alpha {
                    "yuva444p12le".to_string()
                } else {
                    "yuv444p12le".to_string()
                }
            });
        }
        "aprn" => {
            track.profile.get_or_insert_with(|| "RAW".to_string());
            track.bit_depth.get_or_insert(12);
            track.has_alpha.get_or_insert(false);
        }
        "aprh" => {
            track.profile.get_or_insert_with(|| "RAW HQ".to_string());
            track.bit_depth.get_or_insert(12);
            track.has_alpha.get_or_insert(false);
        }
        "v210" => {
            track.pixel_format.get_or_insert_with(|| "yuv422p10le".to_string());
            track.bit_depth.get_or_insert(10);
            track.has_alpha.get_or_insert(false);
        }
        "r210" => {
            track.pixel_format.get_or_insert_with(|| "gbrp10le".to_string());
            track.bit_depth.get_or_insert(10);
            track.has_alpha.get_or_insert(false);
        }
        _ => {}
    }
}

/// Inspects a raw Apple ProRes frame header (`icpf` signature) to determine whether the frame
/// carries an alpha channel (`alpha_channel_type != 0` in header flags2 low nibble).
pub fn detect_prores_frame_alpha(frame: &[u8]) -> Option<bool> {
    // ProRes frame container: [0..4] frame_size, [4..8] "icpf", [8..10] header_size,
    // [10..12] version, [12..16] creator, [16..18] width, [18..20] height,
    // [20] flags1 (chroma/interlace), [21] reserved, [22..25] primaries/transfer/matrix,
    // [25] flags2 (low 4 bits = alpha_channel_type: 0 = none, 1 = 8-bit, 2 = 16-bit).
    if frame.len() < 26 || &frame[4..8] != b"icpf" {
        return None;
    }
    let alpha_type = frame[25] & 0x0F;
    Some(alpha_type != 0)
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

    if entry.data.len() < 28 {
        return;
    }

    let version = u16::from_be_bytes([entry.data[8], entry.data[9]]);
    let child_offset = match version {
        2 if entry.data.len() >= 64 => {
            // QuickTime Sound Sample Description v2 (entry.data begins after the 8-byte box header):
            // [28..32] u32 sizeOfStructOnly (72 incl. 8-byte header),
            // [32..40] f64 audioSampleRate, [40..44] u32 numAudioChannels,
            // [44..48] always7F000000, [48..52] u32 constBitsPerChannel.
            let struct_size = u32::from_be_bytes(entry.data[28..32].try_into().unwrap()) as usize;
            let sr = f64::from_be_bytes(entry.data[32..40].try_into().unwrap());
            let ch = u32::from_be_bytes(entry.data[40..44].try_into().unwrap());
            let bits = u32::from_be_bytes(entry.data[48..52].try_into().unwrap());
            if sr.is_finite() && sr > 0.0 {
                track.sample_rate = Some(sr.round() as u32);
            }
            if ch > 0 {
                track.channels = Some(ch);
            }
            if bits > 0 {
                track.bit_depth = Some(bits);
            }
            struct_size.saturating_sub(8).max(64)
        }
        1 if entry.data.len() >= 44 => {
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
            44usize
        }
        _ => {
            // AudioSampleEntry v0: 6 reserved + 2 data_ref_idx + 8 reserved + 2 channels + 2 sample_size + 4 reserved + 4 sample_rate (16.16)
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
            28usize
        }
    };

    if child_offset < entry.data.len()
        && let Ok(children) = parse_iso_boxes(&entry.data[child_offset..])
    {
        for child in children {
            match &child.box_type {
                b"chan" if child.data.len() >= 12 => {
                    // QuickTime/CoreAudio `chan` FullBox: 4 bytes version/flags + 4 bytes mChannelLayoutTag + 4 bytes mChannelBitmap
                    let layout_tag = u32::from_be_bytes([
                        child.data[4],
                        child.data[5],
                        child.data[6],
                        child.data[7],
                    ]);
                    let bitmap = u32::from_be_bytes([
                        child.data[8],
                        child.data[9],
                        child.data[10],
                        child.data[11],
                    ]);
                    if let Some(layout) = decode_coreaudio_channel_layout(layout_tag, bitmap) {
                        track.channel_layout = Some(layout.to_string());
                    }
                }
                b"dOps" if child.data.len() >= 11 => {
                    // ISO-BMFF OpusSpecificBox (`dOps`): version(1), OutputChannelCount(1), PreSkip(2),
                    // InputSampleRate(4), OutputGain(2), ChannelMappingFamily(1)
                    let out_ch = child.data[1] as u32;
                    let mapping_family = child.data[10];
                    if out_ch > 0 {
                        track.channels = Some(out_ch);
                    }
                    if let Some(layout) = decode_opus_channel_layout(out_ch, mapping_family) {
                        track.channel_layout = Some(layout.to_string());
                    }
                }
                b"esds" if child.data.len() >= 16 => {
                    if let Some((ch, layout)) = parse_esds_aac_layout(child.data) {
                        if ch > 0 {
                            track.channels = Some(ch);
                        }
                        if track.channel_layout.is_none()
                            && let Some(l) = layout
                        {
                            track.channel_layout = Some(l.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Decodes CoreAudio `AudioChannelLayoutTag` / `mChannelBitmap` from a QuickTime `chan` atom.
fn decode_coreaudio_channel_layout(tag: u32, bitmap: u32) -> Option<&'static str> {
    if tag == 0x0001_0000 {
        // kAudioChannelLayoutTag_UseChannelBitmap
        return crate::riff::wav_channel_mask_layout(bitmap);
    }
    match tag {
        0x0064_0001 => Some("mono"),
        0x0065_0002 | 0x0066_0002 | 0x0067_0002 | 0x0068_0002 => Some("stereo"),
        0x006A_0002 => Some("stereo"), // Binaural
        0x006C_0004 => Some("quad"),
        0x006D_0005 => Some("5.0"), // Pentagonal
        0x0071_0003 | 0x0072_0003 => Some("3.0"), // MPEG_3_0_A..B
        0x0073_0004 | 0x0074_0004 => Some("4.0"), // MPEG_4_0_A..B
        0x0075_0005 | 0x0076_0005 | 0x0077_0005 | 0x0078_0005 => Some("5.0"), // MPEG_5_0_A..D
        0x0079_0006 | 0x007A_0006 | 0x007B_0006 | 0x007C_0006 => Some("5.1"), // MPEG_5_1_A..D
        0x007D_0007 => Some("6.1"), // MPEG_6_1_A
        0x007E_0008 | 0x007F_0008 | 0x0080_0008 | 0x0081_0008 => Some("7.1"), // MPEG_7_1_A..C, EmagicDefault_7_1
        _ => None,
    }
}

/// Maps Opus `OutputChannelCount` and RFC 7845 `ChannelMappingFamily` to a standard layout label.
pub(crate) fn decode_opus_channel_layout(channels: u32, mapping_family: u8) -> Option<&'static str> {
    match mapping_family {
        0 => match channels {
            1 => Some("mono"),
            2 => Some("stereo"),
            _ => None,
        },
        1 => match channels {
            1 => Some("mono"),
            2 => Some("stereo"),
            3 => Some("3.0"),
            4 => Some("quad"),
            5 => Some("5.0"),
            6 => Some("5.1"),
            7 => Some("6.1"),
            8 => Some("7.1"),
            _ => None,
        },
        2 | 3 => Some("ambisonic"),
        _ => None,
    }
}

/// Decodes MPEG-4 ISO 14496-3 `AudioSpecificConfig` channel count and layout (including PCE).
pub(crate) fn decode_aac_audio_specific_config(asc: &[u8]) -> Option<(u32, Option<&'static str>)> {
    if asc.len() < 2 {
        return None;
    }
    let mut bit_pos = 0usize;
    let read_bits = |pos: &mut usize, n: usize| -> Option<u32> {
        if *pos + n > asc.len() * 8 {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..n {
            let byte = asc[*pos / 8];
            let bit = (byte >> (7 - (*pos % 8))) & 1;
            val = (val << 1) | bit as u32;
            *pos += 1;
        }
        Some(val)
    };

    let mut aot = read_bits(&mut bit_pos, 5)?;
    if aot == 31 {
        aot = 32 + read_bits(&mut bit_pos, 6)?;
    }
    let sr_idx = read_bits(&mut bit_pos, 4)?;
    if sr_idx == 15 {
        let _ = read_bits(&mut bit_pos, 24)?;
    }
    let ch_cfg = read_bits(&mut bit_pos, 4)?;
    let is_ps = aot == 29;
    // ISO 14496-3 §1.6.2.1: explicit SBR (5) and PS (29) carry an extension sampling frequency
    // and inner audioObjectType before GASpecificConfig.
    if aot == 5 || aot == 29 {
        let ext_sr_idx = read_bits(&mut bit_pos, 4)?;
        if ext_sr_idx == 15 {
            let _ = read_bits(&mut bit_pos, 24)?;
        }
        let mut inner_aot = read_bits(&mut bit_pos, 5)?;
        if inner_aot == 31 {
            inner_aot = 32 + read_bits(&mut bit_pos, 6)?;
        }
        if inner_aot == 22 {
            let _ = read_bits(&mut bit_pos, 4)?; // extensionChannelConfiguration
        }
    }
    match ch_cfg {
        1 if is_ps => Some((2, Some("stereo"))),
        1 => Some((1, Some("mono"))),
        2 => Some((2, Some("stereo"))),
        3 => Some((3, Some("3.0"))),
        4 => Some((4, Some("4.0"))),
        5 => Some((5, Some("5.0"))),
        6 => Some((6, Some("5.1"))),
        7 => Some((8, Some("7.1"))),
        0 => {
            // GASpecificConfig: frameLengthFlag(1), dependsOnCoreCoder(1) [+ coreCoderDelay(14)], extensionFlag(1)
            let _frame_len = read_bits(&mut bit_pos, 1)?;
            let depends = read_bits(&mut bit_pos, 1)?;
            if depends != 0 {
                let _ = read_bits(&mut bit_pos, 14)?;
            }
            let _ext = read_bits(&mut bit_pos, 1)?;
            // ProgramConfigElement (ISO 14496-3 Table 4.2):
            let _element_instance_tag = read_bits(&mut bit_pos, 4)?;
            let _object_type = read_bits(&mut bit_pos, 2)?;
            let _sr_idx = read_bits(&mut bit_pos, 4)?;
            let num_front = read_bits(&mut bit_pos, 4)?;
            let num_side = read_bits(&mut bit_pos, 4)?;
            let num_back = read_bits(&mut bit_pos, 4)?;
            let num_lfe = read_bits(&mut bit_pos, 2)?;
            let _num_assoc_data = read_bits(&mut bit_pos, 3)?;
            let _num_valid_cc = read_bits(&mut bit_pos, 4)?;
            if read_bits(&mut bit_pos, 1)? != 0 {
                let _ = read_bits(&mut bit_pos, 4)?;
            }
            if read_bits(&mut bit_pos, 1)? != 0 {
                let _ = read_bits(&mut bit_pos, 4)?;
            }
            if read_bits(&mut bit_pos, 1)? != 0 {
                let _ = read_bits(&mut bit_pos, 3)?;
            }
            let mut total = 0u32;
            for count in [num_front, num_side, num_back] {
                for _ in 0..count {
                    let is_cpe = read_bits(&mut bit_pos, 1)?;
                    let _tag = read_bits(&mut bit_pos, 4)?;
                    total += if is_cpe != 0 { 2 } else { 1 };
                }
            }
            total += num_lfe;
            let layout = match (total, num_lfe) {
                (1, 0) => Some("mono"),
                (2, 0) => Some("stereo"),
                (3, 0) => Some("3.0"),
                (4, 0) => Some("quad"),
                (5, 0) => Some("5.0"),
                (6, 1) => Some("5.1"),
                (7, 1) => Some("6.1"),
                (8, 1) => Some("7.1"),
                _ => None,
            };
            (total > 0).then_some((total, layout))
        }
        _ => None,
    }
}

fn parse_esds_aac_layout(esds: &[u8]) -> Option<(u32, Option<&'static str>)> {
    // FullBox: 4 bytes version+flags, then ISO 14496-1 descriptors; locate DecoderSpecificInfo tag 0x05.
    if esds.len() < 8 {
        return None;
    }
    let data = &esds[4..];
    let mut object_type_indication: Option<u8> = None;
    let mut i = 0usize;
    while i + 2 < data.len() {
        let tag = data[i];
        i += 1;
        let mut size = 0usize;
        let mut len_bytes = 0usize;
        while i < data.len() && len_bytes < 4 {
            let b = data[i];
            i += 1;
            len_bytes += 1;
            size = (size << 7) | (b & 0x7F) as usize;
            if (b & 0x80) == 0 {
                break;
            }
        }
        match tag {
            0x03 => {
                // ES_Descriptor: skip 2-byte ES_ID + 1-byte flags (+ optional fields)
                if i + 3 > data.len() {
                    break;
                }
                let flags = data[i + 2];
                i += 3;
                if (flags & 0x80) != 0 {
                    i += 2;
                }
                if (flags & 0x40) != 0 && i < data.len() {
                    let url_len = data[i] as usize;
                    i += 1 + url_len;
                }
                if (flags & 0x20) != 0 {
                    i += 2;
                }
            }
            0x04 => {
                // DecoderConfigDescriptor: 1-byte objectTypeIndication + 12-byte header before DecoderSpecificInfo
                if i + 13 > data.len() {
                    break;
                }
                object_type_indication = Some(data[i]);
                i += 13;
            }
            0x05 => {
                // Only decode AudioSpecificConfig for MPEG-4/MPEG-2 AAC object types (0x40, 0x66..=0x68).
                if let Some(oti) = object_type_indication
                    && !matches!(oti, 0x40 | 0x66 | 0x67 | 0x68)
                {
                    return None;
                }
                let end = i.saturating_add(size).min(data.len());
                return decode_aac_audio_specific_config(&data[i..end]);
            }
            _ => {
                i = i.saturating_add(size);
            }
        }
    }
    None
}

fn parse_stts_totals(stts: &[u8]) -> Option<(u64, u64)> {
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
    Some((total_samples, total_delta))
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
        21 => match payload.len() {
            1 => Some((payload[0] as i8).to_string()),
            2 => Some(i16::from_be_bytes([payload[0], payload[1]]).to_string()),
            4 => Some(
                i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]).to_string(),
            ),
            8 => Some(
                i64::from_be_bytes([
                    payload[0], payload[1], payload[2], payload[3], payload[4], payload[5],
                    payload[6], payload[7],
                ])
                .to_string(),
            ),
            _ => None,
        },
        22 => match payload.len() {
            1 => Some(payload[0].to_string()),
            2 => Some(u16::from_be_bytes([payload[0], payload[1]]).to_string()),
            4 => Some(
                u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]).to_string(),
            ),
            8 => Some(
                u64::from_be_bytes([
                    payload[0], payload[1], payload[2], payload[3], payload[4], payload[5],
                    payload[6], payload[7],
                ])
                .to_string(),
            ),
            _ => None,
        },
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
        14 => Some("bt2020-10"),
        15 => Some("bt2020-12"),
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

    #[test]
    fn parses_fragmented_mp4_moof_durations_and_fps() {
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("frag.mp4");

        // Build empty-moov fragmented MP4:
        // track 1 (vide), timescale = 24000, default sample duration = 1000 (24 fps)
        // Two moof fragments: 24 samples each -> 2.0 seconds total.
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&[0, 0, 0, 3]); // v0 flags
        tkhd.extend_from_slice(&0u32.to_be_bytes()); // creation
        tkhd.extend_from_slice(&0u32.to_be_bytes()); // mod
        tkhd.extend_from_slice(&1u32.to_be_bytes()); // track_id = 1
        tkhd.extend_from_slice(&0u32.to_be_bytes()); // reserved
        tkhd.extend_from_slice(&0u32.to_be_bytes()); // duration = 0 (empty_moov)
        tkhd.extend_from_slice(&[0u8; 8]); // reserved
        tkhd.extend_from_slice(&[0u8; 8]); // layer/alt/vol/reserved
        // identity matrix
        tkhd.extend_from_slice(&(1i32 << 16).to_be_bytes());
        tkhd.extend_from_slice(&0i32.to_be_bytes());
        tkhd.extend_from_slice(&[0u8; 28]);
        tkhd.extend_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd.extend_from_slice(&(1080u32 << 16).to_be_bytes());

        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&[0, 0, 0, 0]); // v0 flags
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&24000u32.to_be_bytes()); // timescale
        mdhd.extend_from_slice(&0u32.to_be_bytes()); // duration = 0
        mdhd.extend_from_slice(&0u16.to_be_bytes()); // lang
        mdhd.extend_from_slice(&0u16.to_be_bytes());

        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"vide");

        let mut mdia = BinaryWriter::new();
        mdia.write_iso_box(b"mdhd", &mdhd);
        mdia.write_iso_box(b"hdlr", &hdlr);

        let mut trak = BinaryWriter::new();
        trak.write_iso_box(b"tkhd", &tkhd);
        trak.write_iso_box(b"mdia", mdia.as_slice());

        let mut trex = Vec::new();
        trex.extend_from_slice(&[0, 0, 0, 0]);
        trex.extend_from_slice(&1u32.to_be_bytes()); // track_id
        trex.extend_from_slice(&1u32.to_be_bytes()); // sample_desc_idx
        trex.extend_from_slice(&1000u32.to_be_bytes()); // default_sample_duration
        trex.extend_from_slice(&0u32.to_be_bytes());
        trex.extend_from_slice(&0u32.to_be_bytes());

        let mut mvex = BinaryWriter::new();
        mvex.write_iso_box(b"trex", &trex);

        let mut mvhd = vec![0u8; 20];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale
        // duration = 0

        let mut moov = BinaryWriter::new();
        moov.write_iso_box(b"mvhd", &mvhd);
        moov.write_iso_box(b"trak", trak.as_slice());
        moov.write_iso_box(b"mvex", mvex.as_slice());

        // Fragment 1: uses trex default_sample_duration (24 samples * 1000 = 1.0s)
        let mut tfhd1 = Vec::new();
        tfhd1.extend_from_slice(&[0, 0, 0, 0]);
        tfhd1.extend_from_slice(&1u32.to_be_bytes());
        let mut trun1 = Vec::new();
        trun1.extend_from_slice(&[0, 0, 0, 0]);
        trun1.extend_from_slice(&24u32.to_be_bytes());
        let mut traf1 = BinaryWriter::new();
        traf1.write_iso_box(b"tfhd", &tfhd1);
        traf1.write_iso_box(b"trun", &trun1);
        let mut moof1 = BinaryWriter::new();
        moof1.write_iso_box(b"traf", traf1.as_slice());

        // Fragment 2: explicit per-sample durations in trun (24 samples * 1000 = 1.0s)
        let mut trun2 = Vec::new();
        trun2.extend_from_slice(&[0, 0, 0x01, 0x00]); // sample-duration-present
        trun2.extend_from_slice(&24u32.to_be_bytes());
        for _ in 0..24 {
            trun2.extend_from_slice(&1000u32.to_be_bytes());
        }
        let mut traf2 = BinaryWriter::new();
        traf2.write_iso_box(b"tfhd", &tfhd1);
        traf2.write_iso_box(b"trun", &trun2);
        let mut moof2 = BinaryWriter::new();
        moof2.write_iso_box(b"traf", traf2.as_slice());

        let mut file = BinaryWriter::new();
        file.write_iso_box(b"ftyp", b"isom\0\0\x02\0isommp41");
        file.write_iso_box(b"moov", moov.as_slice());
        file.write_iso_box(b"moof", moof1.as_slice());
        file.write_iso_box(b"mdat", b"01234567");
        file.write_iso_box(b"moof", moof2.as_slice());
        file.write_iso_box(b"mdat", b"89abcdef");
        std::fs::write(&mp4, file.as_slice()).unwrap();

        let parsed = read_mp4_metadata(&mp4).unwrap();
        assert!((parsed.duration_secs.unwrap() - 2.0).abs() < 1e-4);
        assert_eq!(parsed.video_tracks.len(), 1);
        assert!((parsed.video_tracks[0].duration_secs.unwrap() - 2.0).abs() < 1e-4);
        assert!((parsed.video_tracks[0].frame_rate.unwrap() - 24.0).abs() < 1e-4);
    }

    #[test]
    fn detects_prores_4444_alpha_from_sample_entry_depth_and_fourcc_defaults() {
        let build_stsd = |fourcc: &[u8; 4], depth: u16| {
            let mut sample_entry = vec![0u8; 78];
            sample_entry[24..26].copy_from_slice(&1920u16.to_be_bytes());
            sample_entry[26..28].copy_from_slice(&1080u16.to_be_bytes());
            sample_entry[74..76].copy_from_slice(&depth.to_be_bytes());
            let mut stsd_payload = Vec::new();
            stsd_payload.extend_from_slice(&[0, 0, 0, 0]); // version + flags
            stsd_payload.extend_from_slice(&1u32.to_be_bytes()); // entry_count
            let mut entry_box = BinaryWriter::new();
            entry_box.write_iso_box(fourcc, &sample_entry);
            stsd_payload.extend_from_slice(entry_box.as_slice());
            stsd_payload
        };

        // Opaque ProRes 4444 (depth = 24)
        let mut opaque = NativeVideoTrack::default();
        parse_video_stsd(&build_stsd(b"ap4h", 24), &mut opaque);
        assert_eq!(opaque.codec, "ap4h");
        assert_eq!(opaque.profile.as_deref(), Some("4444"));
        assert_eq!(opaque.has_alpha, Some(false));
        assert_eq!(opaque.pixel_format.as_deref(), Some("yuv444p12le"));
        assert_eq!(opaque.bit_depth, Some(12));

        // Alpha ProRes 4444 XQ (depth = 32)
        let mut alpha = NativeVideoTrack::default();
        parse_video_stsd(&build_stsd(b"ap4x", 32), &mut alpha);
        assert_eq!(alpha.codec, "ap4x");
        assert_eq!(alpha.profile.as_deref(), Some("4444 XQ"));
        assert_eq!(alpha.has_alpha, Some(true));
        assert_eq!(alpha.pixel_format.as_deref(), Some("yuva444p12le"));
        assert_eq!(alpha.bit_depth, Some(12));

        // ProRes 422 HQ (apch)
        let mut hq = NativeVideoTrack::default();
        parse_video_stsd(&build_stsd(b"apch", 24), &mut hq);
        assert_eq!(hq.profile.as_deref(), Some("HQ"));
        assert_eq!(hq.has_alpha, Some(false));
        assert_eq!(hq.pixel_format.as_deref(), Some("yuv422p10le"));
        assert_eq!(hq.bit_depth, Some(10));

        // Frame-header ProRes alpha fallback check
        let mut frame = vec![0u8; 32];
        frame[4..8].copy_from_slice(b"icpf");
        frame[25] = 0x02; // 16-bit alpha
        assert_eq!(detect_prores_frame_alpha(&frame), Some(true));
        frame[25] = 0x00; // opaque
        assert_eq!(detect_prores_frame_alpha(&frame), Some(false));
    }

    #[test]
    fn parses_pasp_fiel_mdcv_clli_and_formats_tmcd_timecodes() {
        let mut sample_entry = vec![0u8; 78];
        sample_entry[24..26].copy_from_slice(&1440u16.to_be_bytes());
        sample_entry[26..28].copy_from_slice(&1080u16.to_be_bytes());
        sample_entry[74..76].copy_from_slice(&24u16.to_be_bytes());

        let mut children = BinaryWriter::new();
        let mut pasp = Vec::new();
        pasp.extend_from_slice(&4u32.to_be_bytes());
        pasp.extend_from_slice(&3u32.to_be_bytes());
        children.write_iso_box(b"pasp", &pasp);
        children.write_iso_box(b"fiel", &[2u8, 1u8]); // interlaced TFF
        let mut mdcv = vec![0u8; 24];
        mdcv[16..20].copy_from_slice(&10_000_000u32.to_be_bytes()); // 1000 cd/m2
        mdcv[20..24].copy_from_slice(&50u32.to_be_bytes()); // 0.0050 cd/m2
        children.write_iso_box(b"mdcv", &mdcv);
        let mut clli = Vec::new();
        clli.extend_from_slice(&1000u16.to_be_bytes());
        clli.extend_from_slice(&400u16.to_be_bytes());
        children.write_iso_box(b"clli", &clli);
        sample_entry.extend_from_slice(children.as_slice());

        let mut stsd_payload = Vec::new();
        stsd_payload.extend_from_slice(&[0, 0, 0, 0]);
        stsd_payload.extend_from_slice(&1u32.to_be_bytes());
        let mut entry_box = BinaryWriter::new();
        entry_box.write_iso_box(b"hvc1", &sample_entry);
        stsd_payload.extend_from_slice(entry_box.as_slice());

        let mut track = NativeVideoTrack::default();
        parse_video_stsd(&stsd_payload, &mut track);
        assert_eq!(track.pixel_aspect_ratio.as_deref(), Some("4:3"));
        assert_eq!(track.is_interlaced, Some(true));
        assert_eq!(track.field_order.as_deref(), Some("tt"));
        assert_eq!(track.mastering_display.as_deref(), Some("0.0050-1000 cd/m2"));
        assert_eq!(track.content_light_level.as_deref(), Some("1000,400"));

        // Verify QuickTime tmcd frame count formatting (NDF 24fps & DF 29.97fps)
        assert_eq!(format_frame_count_timecode(86_400, 24, false), "01:00:00:00");
        assert_eq!(format_frame_count_timecode(1800, 30, true), "00:01:00;02");
        assert_eq!(format_frame_count_timecode(107_892, 30, true), "01:00:00;00");

        // Verify CoreAudio AudioChannelLayoutTag constants (MPEG 5.1 A & MPEG 7.1 A) and CICP 15
        assert_eq!(decode_coreaudio_channel_layout(0x006D_0005, 0), Some("5.0"));
        assert_eq!(decode_coreaudio_channel_layout(0x0079_0006, 0), Some("5.1"));
        assert_eq!(decode_coreaudio_channel_layout(0x007D_0007, 0), Some("6.1"));
        assert_eq!(decode_coreaudio_channel_layout(0x007E_0008, 0), Some("7.1"));
        assert_eq!(cicp_transfer_name(14), Some("bt2020-10"));
        assert_eq!(cicp_transfer_name(15), Some("bt2020-12"));

        // Verify mdhd all-1s unknown duration sentinel normalizes to 0
        let mut mdhd_v0 = vec![0u8; 24];
        mdhd_v0[12..16].copy_from_slice(&90_000u32.to_be_bytes());
        mdhd_v0[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(parse_mdhd(&mdhd_v0).map(|(_, d, _)| d), Some(0));
    }

    #[test]
    fn parses_quicktime_sound_description_v2_offsets_and_chan_child_box() {
        // SoundDescriptionV2 payload after the 8-byte sample entry header is 64 bytes
        // (sizeOfStructOnly = 72 includes the 8-byte box header).
        let mut v2 = vec![0u8; 64];
        v2[8..10].copy_from_slice(&2u16.to_be_bytes()); // version = 2
        v2[16..18].copy_from_slice(&3u16.to_be_bytes()); // always3
        v2[18..20].copy_from_slice(&16u16.to_be_bytes()); // always16
        v2[24..28].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // always65536
        v2[28..32].copy_from_slice(&72u32.to_be_bytes()); // sizeOfStructOnly
        v2[32..40].copy_from_slice(&48_000.0_f64.to_be_bytes()); // audioSampleRate
        v2[40..44].copy_from_slice(&6u32.to_be_bytes()); // numAudioChannels
        v2[44..48].copy_from_slice(&0x7F00_0000u32.to_be_bytes()); // always7F000000
        v2[48..52].copy_from_slice(&24u32.to_be_bytes()); // constBitsPerChannel

        // Append a CoreAudio `chan` box for MPEG 5.1 A (0x0079_0006)
        let mut chan_payload = Vec::new();
        chan_payload.extend_from_slice(&0u32.to_be_bytes()); // version/flags
        chan_payload.extend_from_slice(&0x0079_0006u32.to_be_bytes()); // layoutTag = 5.1
        chan_payload.extend_from_slice(&0u32.to_be_bytes()); // bitmap
        chan_payload.extend_from_slice(&0u32.to_be_bytes()); // numDescriptions
        let mut chan_box = BinaryWriter::new();
        chan_box.write_iso_box(b"chan", &chan_payload);

        // Test both without child boxes (exact 64-byte payload) and with `chan` child box
        for with_chan in [false, true] {
            let mut payload = v2.clone();
            if with_chan {
                payload.extend_from_slice(chan_box.as_slice());
            }
            let mut entry_box = BinaryWriter::new();
            entry_box.write_iso_box(b"lpcm", &payload);
            let mut stsd_payload = Vec::new();
            stsd_payload.extend_from_slice(&[0, 0, 0, 0]);
            stsd_payload.extend_from_slice(&1u32.to_be_bytes());
            stsd_payload.extend_from_slice(entry_box.as_slice());

            let mut track = NativeAudioTrack::default();
            parse_audio_stsd(&stsd_payload, &mut track);
            assert_eq!(track.codec, "lpcm");
            assert_eq!(track.sample_rate, Some(48_000));
            assert_eq!(track.channels, Some(6));
            assert_eq!(track.bit_depth, Some(24));
            if with_chan {
                assert_eq!(track.channel_layout.as_deref(), Some("5.1"));
            }
        }
    }

    #[test]
    fn esds_ignores_non_aac_oti_and_decodes_he_aac_v2_ps_stereo() {
        // HE-AAC v2 (AOT=29, sr_idx=6 (24kHz), ch_cfg=1, ext_sr_idx=3 (48kHz), inner_aot=2):
        // Bits: 11101 0110 0001 0011 00010 000 -> 0xEB 0x09 0x88
        assert_eq!(
            decode_aac_audio_specific_config(&[0xEB, 0x09, 0x88]),
            Some((2, Some("stereo")))
        );

        // Non-AAC objectTypeIndication (0xDD = Vorbis) inside esds must NOT be decoded as AAC
        let mut esds_vorbis = vec![0, 0, 0, 0]; // fullbox
        esds_vorbis.push(0x04); // DecoderConfigDescriptor
        esds_vorbis.push(18);
        esds_vorbis.push(0xDD); // OTI = Vorbis
        esds_vorbis.extend_from_slice(&[0u8; 12]);
        esds_vorbis.push(0x05); // DecoderSpecificInfo
        esds_vorbis.push(2);
        esds_vorbis.extend_from_slice(&[0x11, 0x90]); // would look like AAC stereo if misparsed
        assert_eq!(parse_esds_aac_layout(&esds_vorbis), None);
    }

    #[test]
    fn fragmented_mp4_does_not_double_duration_when_mdhd_matches_fragments() {
        let mut frag = FragmentAccum::default();
        frag.tracks.insert(
            1,
            TrackFragmentState {
                timescale: 1000,
                moov_duration_ticks: 10_000,
                moov_sample_delta: 0,
                moov_samples: 0,
                fragment_duration_ticks: 10_000,
                fragment_samples: 250,
                trex_default_sample_duration: Some(40),
                video_track_index: Some(0),
            },
        );
        let mut meta = Mp4Metadata {
            duration_secs: Some(10.0),
            video_tracks: vec![NativeVideoTrack::default()],
            ..Default::default()
        };
        apply_fragment_durations(&frag, &mut meta);
        assert!((meta.duration_secs.unwrap() - 10.0).abs() < 1e-6);
        assert!((meta.video_tracks[0].duration_secs.unwrap() - 10.0).abs() < 1e-6);
    }

    #[test]
    fn write_mp4_xmp_rejects_non_mp4_and_preserves_trailing_mfra() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("not_mp4.bin");
        std::fs::write(&bad, b"hello world not an mp4").unwrap();
        let xmp = XmpData {
            title: Some("Test".into()),
            ..Default::default()
        };
        assert!(write_mp4_xmp(&bad, &xmp).is_err());

        // Build a minimal fMP4 ending with an `mfra` box containing an `mfro` tail.
        let mut fmp4 = BinaryWriter::new();
        fmp4.write_iso_box(b"ftyp", b"isom\0\0\0\x01isom");
        fmp4.write_iso_box(b"mdat", b"fragment-payload");
        let mut mfro = BinaryWriter::new();
        mfro.write_iso_box(b"mfro", &[0, 0, 0, 0, 0, 0, 0, 24]);
        fmp4.write_iso_box(b"mfra", mfro.as_slice());

        let fmp4_path = dir.path().join("frag.mp4");
        std::fs::write(&fmp4_path, fmp4.as_slice()).unwrap();

        write_mp4_xmp(&fmp4_path, &xmp).unwrap();
        let mut f = File::open(&fmp4_path).unwrap();
        let len = f.metadata().unwrap().len();
        let boxes = scan_stream_boxes(&mut f, 0, len).unwrap();
        assert_eq!(boxes.last().unwrap().box_type, *b"mfra");
        assert_eq!(boxes[boxes.len() - 2].uuid, Some(BMFF_XMP_UUID));

        // Second update replaces the XMP box right before `mfra` cleanly.
        let xmp2 = XmpData {
            title: Some("Updated".into()),
            ..Default::default()
        };
        write_mp4_xmp(&fmp4_path, &xmp2).unwrap();
        let parsed = read_mp4_metadata(&fmp4_path).unwrap();
        assert_eq!(
            parsed.xmp.as_ref().and_then(|x| x.title.as_deref()),
            Some("Updated")
        );
    }

    #[test]
    fn quicktime_ilst_type_22_decodes_as_unsigned_int() {
        let mut data_payload = vec![0u8; 8];
        data_payload[0..4].copy_from_slice(&22u32.to_be_bytes());
        data_payload.extend_from_slice(&3_000_000_000u32.to_be_bytes());
        let mut unsigned_box = BinaryWriter::new();
        unsigned_box.write_iso_box(b"data", &data_payload);
        assert_eq!(
            extract_ilst_string(unsigned_box.as_slice()).as_deref(),
            Some("3000000000")
        );

        let mut signed_payload = vec![0u8; 8];
        signed_payload[0..4].copy_from_slice(&21u32.to_be_bytes());
        signed_payload.extend_from_slice(&(-42i32).to_be_bytes());
        let mut signed_box = BinaryWriter::new();
        signed_box.write_iso_box(b"data", &signed_payload);
        assert_eq!(
            extract_ilst_string(signed_box.as_slice()).as_deref(),
            Some("-42")
        );
    }

    #[test]
    fn reads_mvhd_modification_time_as_iso_utc() {
        let mut mvhd = vec![0u8; 20];
        // 2024-05-01T10:20:30Z = 1714558830 unix = 3797403630 since 1904.
        mvhd[8..12].copy_from_slice(&3_797_403_630u32.to_be_bytes());
        assert_eq!(
            parse_mvhd_modification_iso(&mvhd).as_deref(),
            Some("2024-05-01T10:20:30Z")
        );
        let unset = vec![0u8; 20];
        assert_eq!(parse_mvhd_modification_iso(&unset), None);
    }
}

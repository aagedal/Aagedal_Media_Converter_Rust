//! Pure-Rust media metadata engine (Rust port of `SwiftMediaMetadata`).
//!
//! Provides zero-external-binary, in-process parsing and writing for:
//! - Container & format detection (`MP4`, `MOV`, `BRAW`, `R3D`, `N-RAW`, `CRM`, `MXF`, `MKV`, `WebM`, `AVI`, `WAV`, `FLAC`, `JPEG`, `PNG`, `TIFF`, `HEIF`, `AVIF`, `WebP`, etc.)
//! - **C2PA** Content Credentials (pure-Rust JUMBF superbox + RFC 8949 CBOR + COSE signer CN extraction from ISOBMFF, JPEG APP11, PNG `caBX`, RIFF, and `.c2pa` sidecars)
//! - **XMP** XML packet reading, writing, and sidecar discovery
//! - **EXIF** TIFF/IFD0/ExifIFD/GPS parsing
//! - **Sony NonRealTimeMeta (RDD-18)** XML camera & ASC CDL metadata (embedded and sidecar)
//! - **ISO-BMFF (MP4/MOV)** stream-safe track/tag reader (with fragmented `moof`/`mvex` durations & ProRes 4444 alpha detection) + atomic lossless XMP writer
//! - **Matroska / WebM** stream-safe EBML track/tag/attachment (`SeekHead` + `AttachedFile`) reader
//! - **MXF (SMPTE ST 377-1)** partition-skipping KLV reader with RP 224 essence coding UL registry

pub mod binary;
pub mod c2pa;
pub mod camera;
pub mod cbor;
pub mod error;
pub mod exif;
pub mod flac;
pub mod format;
pub mod matroska;
pub mod mp4;
pub mod mxf;
pub mod nrt;
pub mod riff;
pub mod xmp;

pub use c2pa::{
    BMFF_C2PA_UUID, C2paAction, C2paClaim, C2paData, C2paIngredient, C2paManifest,
    C2paSignatureInfo, C2paThumbnail, C2paTrainingPermission, is_generative_ai_source_type,
    parse_c2pa_manifest_store, read_c2pa_from_path,
};
pub use camera::{AscCdl, CameraMetadata};
pub use cbor::{CborValue, decode_cbor};
pub use error::{MetadataError, Result};
pub use exif::{ExifData, parse_exif};
pub use flac::{FlacMetadata, read_flac_metadata};
pub use format::{AudioFormat, ImageFormat, MediaFormat, VideoFormat, detect_format};
pub use matroska::{MatroskaMetadata, NativeAttachment, read_matroska_metadata};
pub use mp4::{
    Mp4Metadata, NativeAudioTrack, NativeSubtitleTrack, NativeVideoTrack, detect_prores_frame_alpha,
    read_mp4_metadata, write_mp4_xmp,
};
pub use mxf::{
    MxfEssenceCoding, MxfMetadata, decode_mxf_essence_coding_ul,
    decode_mxf_operational_pattern_ul, read_mxf_metadata,
};
pub use nrt::{find_sony_nrt_sidecar, parse_sony_nrt_xml};
pub use riff::{AviMetadata, BwfMetadata, WavMetadata, read_avi_metadata, read_wav_metadata};
pub use xmp::{BMFF_XMP_UUID, XmpData, parse_xmp, read_xmp_sidecar_for};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Unified native metadata summary returned by `probe_path` with zero external subprocesses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ParsedMetadata {
    pub format: Option<MediaFormat>,
    pub file_size: u64,
    pub duration_secs: Option<f64>,
    pub video_tracks: Vec<NativeVideoTrack>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    pub subtitle_tracks: Vec<NativeSubtitleTrack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<NativeAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_timecode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operational_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mca_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c2pa: Option<C2paData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xmp: Option<XmpData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exif: Option<ExifData>,
}

/// Probes any supported media file completely in-process using pure Rust parsers.
pub fn probe_path(path: &Path) -> Result<ParsedMetadata> {
    let mut file = File::open(path)?;
    let file_size = file.metadata()?.len();
    let mut header = [0u8; 512];
    let n = file.read(&mut header)?;
    let format = detect_format(&header[..n], Some(path));

    let mut parsed = ParsedMetadata {
        format,
        file_size,
        ..Default::default()
    };
    let mut camera = CameraMetadata::default();

    match format {
        Some(
            MediaFormat::Video(
                VideoFormat::Mp4
                | VideoFormat::Mov
                | VideoFormat::M4v
                | VideoFormat::Braw
                | VideoFormat::NikonRaw
                | VideoFormat::CanonCrm
                | VideoFormat::CanonCrl,
            )
            | MediaFormat::Audio(AudioFormat::M4a),
        ) => {
            if let Ok(mp4) = read_mp4_metadata(path) {
                parsed.duration_secs = mp4.duration_secs;
                parsed.video_tracks = mp4.video_tracks;
                parsed.audio_tracks = mp4.audio_tracks;
                parsed.subtitle_tracks = mp4.subtitle_tracks;
                if mp4.start_timecode.is_some() {
                    parsed.start_timecode = mp4.start_timecode;
                }
                parsed.tags = mp4.tags;
                if let Some(cam) = mp4.camera {
                    camera.merge_from(&cam);
                }
                parsed.xmp = mp4.xmp;
                parsed.c2pa = mp4.c2pa;
            }
            if let Some(sidecar_nrt) = find_sony_nrt_sidecar(path) {
                camera.merge_from(&sidecar_nrt);
            }
        }
        Some(MediaFormat::Video(VideoFormat::Matroska | VideoFormat::Webm)) => {
            if let Ok(mkv) = read_matroska_metadata(path) {
                parsed.duration_secs = mkv.duration_secs;
                parsed.video_tracks = mkv.video_tracks;
                parsed.audio_tracks = mkv.audio_tracks;
                parsed.subtitle_tracks = mkv.subtitle_tracks;
                parsed.attachments = mkv.attachments;
                parsed.tags = mkv.tags;
            }
        }
        Some(MediaFormat::Video(VideoFormat::Mxf | VideoFormat::SonyXocn | VideoFormat::ArriRaw)) => {
            if let Ok(mxf) = read_mxf_metadata(path) {
                parsed.duration_secs = mxf.duration_secs;
                parsed.video_tracks = mxf.video_tracks;
                parsed.audio_tracks = mxf.audio_tracks;
                parsed.start_timecode = mxf.start_timecode;
                parsed.operational_pattern = mxf.operational_pattern;
                parsed.mca_labels = mxf.mca_labels;
                if let Some(op) = &parsed.operational_pattern {
                    parsed
                        .tags
                        .insert("mxf.operational_pattern".to_string(), op.clone());
                }
                if !parsed.mca_labels.is_empty() {
                    parsed
                        .tags
                        .insert("mxf.mca_labels".to_string(), parsed.mca_labels.join(", "));
                }
                if let Some(c2pa) = mxf.c2pa {
                    parsed.c2pa = Some(c2pa);
                }
                if let Some(cam) = mxf.camera {
                    camera.merge_from(&cam);
                }
                if mxf.is_xocn {
                    parsed.format = Some(MediaFormat::Video(VideoFormat::SonyXocn));
                }
            }
            // Check Sony NRT sidecar or embedded NonRealTimeMeta XML in MXF header/footer
            if let Some(sidecar_nrt) = find_sony_nrt_sidecar(path) {
                camera.merge_from(&sidecar_nrt);
            } else if camera.is_empty()
                && let Some(embedded_nrt) = scan_mxf_for_nrt_xml(path, file_size)
            {
                camera.merge_from(&embedded_nrt);
            }
        }
        Some(MediaFormat::Video(VideoFormat::Avi)) => {
            if let Ok(avi) = read_avi_metadata(path) {
                parsed.duration_secs = avi.duration_secs;
                parsed.video_tracks = avi.video_tracks;
                parsed.audio_tracks = avi.audio_tracks;
                parsed.tags = avi.tags;
            }
        }
        Some(MediaFormat::Audio(AudioFormat::Wav)) => {
            if let Ok(wav) = read_wav_metadata(path) {
                parsed.duration_secs = wav.duration_secs;
                parsed.start_timecode = wav.start_timecode;
                parsed.audio_tracks = wav.audio_tracks;
                parsed.tags = wav.tags;
            }
        }
        Some(MediaFormat::Audio(AudioFormat::Flac)) => {
            if let Ok(flac) = read_flac_metadata(path) {
                parsed.duration_secs = flac.duration_secs;
                parsed.audio_tracks = flac.audio_tracks;
                parsed.tags = flac.tags;
            }
        }
        Some(MediaFormat::Image(ImageFormat::Jpeg)) => {
            if file_size <= 64 * 1024 * 1024
                && let Ok(bytes) = std::fs::read(path)
            {
                parsed.exif = exif::extract_exif_from_jpeg(&bytes);
                parsed.xmp = xmp::extract_xmp_from_jpeg(&bytes);
            }
        }
        Some(MediaFormat::Image(ImageFormat::Png)) => {
            if let Some(exif_bytes) = c2pa::extract_png_chunk(&mut file, file_size, b"eXIf")
                && let Ok(ex) = parse_exif(&exif_bytes)
            {
                parsed.exif = Some(ex);
            }
            if let Some(itxt) = c2pa::extract_png_chunk_matching(&mut file, file_size, b"iTXt", |b| {
                b.starts_with(b"XML:com.adobe.xmp\0")
            }) {
                let xml_str = String::from_utf8_lossy(&itxt);
                if let Some(idx) = xml_str.find("<x:xmpmeta").or_else(|| xml_str.find("<rdf:RDF"))
                    && let Ok(x) = parse_xmp(&xml_str[idx..])
                {
                    parsed.xmp = Some(x);
                }
            }
        }
        Some(MediaFormat::Image(ImageFormat::Tiff | ImageFormat::Dng | ImageFormat::Raw)) => {
            if file_size <= 64 * 1024 * 1024
                && let Ok(bytes) = std::fs::read(path)
            {
                if let Ok(ex) = parse_exif(&bytes) {
                    parsed.exif = Some(ex);
                }
                if let Some(x) = exif::extract_xmp_from_tiff(&bytes) {
                    parsed.xmp = Some(x);
                }
            }
        }
        Some(MediaFormat::Image(ImageFormat::Webp)) => {
            if let Ok((ex, x)) = riff::read_webp_exif_xmp(path) {
                parsed.exif = ex;
                parsed.xmp = x;
            }
        }
        Some(MediaFormat::XmpSidecar) => {
            if let Some(raw) = read_bounded_utf8_sidecar(path, 16 * 1024 * 1024)
                && let Ok(x) = parse_xmp(&raw)
            {
                parsed.xmp = Some(x);
            }
        }
        _ => {}
    }

    // Always check C2PA (embedded or `.c2pa` sidecar) and `.xmp` sidecar if not already populated
    if parsed.c2pa.is_none() {
        parsed.c2pa = read_c2pa_from_path(path);
    }
    if parsed.xmp.is_none() {
        parsed.xmp = read_xmp_sidecar_for(path);
    }

    // Fold EXIF / XMP camera fields into `CameraMetadata`
    if let Some(ex) = &parsed.exif {
        let ex_cam = CameraMetadata {
            make: ex.make.clone(),
            model: ex.model.clone(),
            lens_model: ex.lens_model.clone(),
            firmware: ex.software.clone(),
            creation_date: ex.date_time_original.clone().or_else(|| ex.date_time.clone()),
            iso: ex.iso,
            shutter_time: ex.exposure_time.clone(),
            f_number: ex.f_number,
            focal_length_mm: ex.focal_length_mm,
            gps_latitude: ex.gps_latitude,
            gps_longitude: ex.gps_longitude,
            gps_altitude: ex.gps_altitude,
            ..Default::default()
        };
        camera.merge_from(&ex_cam);
    }
    if let Some(xm) = &parsed.xmp {
        let xm_cam = CameraMetadata {
            make: xm.make.clone(),
            model: xm.model.clone(),
            lens_model: xm.lens.clone(),
            creation_date: xm.create_date.clone(),
            gps_latitude: xm.gps_latitude,
            gps_longitude: xm.gps_longitude,
            ..Default::default()
        };
        camera.merge_from(&xm_cam);
    }

    if !camera.is_empty() {
        parsed.camera = Some(camera);
    }

    Ok(parsed)
}

/// Reads a UTF-8 sidecar file up to `max_bytes`, rejecting oversized files to prevent OOM.
pub(crate) fn read_bounded_utf8_sidecar(path: &Path, max_bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() > max_bytes {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    let n = file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if (n as u64) > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// Scans the head & tail (up to 1 MiB each) of an MXF file for embedded Sony NonRealTimeMeta XML.
fn scan_mxf_for_nrt_xml(path: &Path, file_size: u64) -> Option<CameraMetadata> {
    use std::io::Seek;
    use std::io::SeekFrom;
    const SCAN_BYTES: usize = 1024 * 1024;
    let mut file = File::open(path).ok()?;
    let head_len = file_size.min(SCAN_BYTES as u64) as usize;
    let mut buf = vec![0u8; head_len];
    let n = file.read(&mut buf).ok()?;
    if let Some(cam) = extract_nrt_from_bytes(&buf[..n]) {
        return Some(cam);
    }
    if file_size > SCAN_BYTES as u64 {
        let start = file_size.saturating_sub(SCAN_BYTES as u64);
        file.seek(SeekFrom::Start(start)).ok()?;
        buf.resize(SCAN_BYTES, 0);
        let n = file.read(&mut buf).ok()?;
        if let Some(cam) = extract_nrt_from_bytes(&buf[..n]) {
            return Some(cam);
        }
    }
    None
}

fn extract_nrt_from_bytes(bytes: &[u8]) -> Option<CameraMetadata> {
    let needle = b"<NonRealTimeMeta";
    let start = bytes.windows(needle.len()).position(|w| w == needle)?;
    let tail = &bytes[start..];
    let end_tag = b"</NonRealTimeMeta>";
    let end = tail
        .windows(end_tag.len())
        .position(|w| w == end_tag)
        .map(|i| i + end_tag.len())
        .unwrap_or_else(|| tail.len().min(256 * 1024));
    let xml = String::from_utf8_lossy(&tail[..end]);
    parse_sony_nrt_xml(&xml)
}

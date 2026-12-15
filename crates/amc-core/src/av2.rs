//! Pure-Rust AV2 (`avmenc` / `avmdec`) encoding support, IVF container parser &
//! chunk concatenator, and streaming EBML Matroska (`.mkv`) muxer.
//!
//! Ported from Swift `AV2Settings.swift`, `AV2TrimPlan.swift`, `AV2CommandBuilder.swift`,
//! `IVFHeaderParser.swift`, `IVFConcatenator.swift`, and `MatroskaMuxer.swift`.

use crate::crop::CropRect;
use crate::preset::{AudioBitrate, CodecResolutionLimit};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

// ---------------------------------------------------------------------------
// AV2 Settings & Trim Plan
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Av2Container {
    /// Raw AV2 bitstream wrapped in IVF (video only).
    Ivf,
    /// Seekable Matroska container (`V_AV2` + optional audio & tags).
    #[default]
    Mkv,
}

impl Av2Container {
    pub const ALL: &'static [Self] = &[Self::Mkv, Self::Ivf];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mkv => "MKV (Matroska)",
            Self::Ivf => "IVF (Raw AV2)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::Ivf => "ivf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Av2AudioCodec {
    #[default]
    Opus,
    Aac,
    None,
}

impl Av2AudioCodec {
    pub const ALL: &'static [Self] = &[Self::Opus, Self::Aac, Self::None];

    pub fn label(self) -> &'static str {
        match self {
            Self::Opus => "Opus",
            Self::Aac => "AAC",
            Self::None => "No Audio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Av2BitDepth {
    #[default]
    Auto,
    Bit8,
    Bit10,
}

impl Av2BitDepth {
    pub const ALL: &'static [Self] = &[Self::Auto, Self::Bit8, Self::Bit10];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Bit8 => "8-bit",
            Self::Bit10 => "10-bit",
        }
    }

    pub fn resolve(self, source_bit_depth: Option<u32>) -> u32 {
        match self {
            Self::Bit8 => 8,
            Self::Bit10 => 10,
            Self::Auto => {
                if source_bit_depth.unwrap_or(8) > 8 {
                    10
                } else {
                    8
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Av2RateControl {
    #[default]
    ConstantQuality,
    TargetBitrate,
}

impl Av2RateControl {
    pub const ALL: &'static [Self] = &[Self::ConstantQuality, Self::TargetBitrate];

    pub fn label(self) -> &'static str {
        match self {
            Self::ConstantQuality => "Constant Quality (QP)",
            Self::TargetBitrate => "Target Bitrate (VBR)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Av2Settings {
    #[serde(default)]
    pub container: Av2Container,
    #[serde(default)]
    pub audio_codec: Av2AudioCodec,
    #[serde(default = "default_av2_audio_bitrate")]
    pub audio_bitrate: AudioBitrate,
    #[serde(default = "default_av2_res_limit")]
    pub resolution_limit: CodecResolutionLimit,
    #[serde(default)]
    pub bit_depth: Av2BitDepth,
    #[serde(default)]
    pub rate_control: Av2RateControl,
    /// Quantization parameter (0..=255; lower = higher quality). Default 135.
    #[serde(default = "default_av2_qp")]
    pub quality_qp: u32,
    /// Target video bitrate in kbps when `rate_control == TargetBitrate`.
    #[serde(default = "default_av2_bitrate")]
    pub target_bitrate_kbps: u32,
    /// `avmenc --cpu-used` speed preset (0 = slowest/best, 9 = fastest).
    #[serde(default = "default_av2_speed")]
    pub speed: u32,
    /// Log2 tile columns (`0` = auto).
    #[serde(default)]
    pub tile_columns: u32,
    /// Log2 tile rows (`0` = auto).
    #[serde(default)]
    pub tile_rows: u32,
    /// Encoder threads per worker (`0` = auto).
    #[serde(default)]
    pub threads: u32,
    /// Parallel frame-range chunk workers (`0` = auto, `1` = single-process).
    #[serde(default)]
    pub parallel_chunks: u32,
}

fn default_av2_audio_bitrate() -> AudioBitrate {
    AudioBitrate::K192
}
fn default_av2_res_limit() -> CodecResolutionLimit {
    CodecResolutionLimit::Unlimited
}
fn default_av2_qp() -> u32 {
    135
}
fn default_av2_bitrate() -> u32 {
    4000
}
fn default_av2_speed() -> u32 {
    6
}

impl Default for Av2Settings {
    fn default() -> Self {
        Self {
            container: Av2Container::default(),
            audio_codec: Av2AudioCodec::default(),
            audio_bitrate: AudioBitrate::K192,
            resolution_limit: CodecResolutionLimit::Unlimited,
            bit_depth: Av2BitDepth::Auto,
            rate_control: Av2RateControl::ConstantQuality,
            quality_qp: default_av2_qp(),
            target_bitrate_kbps: default_av2_bitrate(),
            speed: default_av2_speed(),
            tile_columns: 0,
            tile_rows: 0,
            threads: 0,
            parallel_chunks: 0,
        }
    }
}

/// Shared seek/duration trim policy for AV2 picture, audio, progress, and chunk planning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Av2TrimPlan {
    pub start: f64,
    pub end: Option<f64>,
}

impl Av2TrimPlan {
    pub fn new(start: Option<f64>, end: Option<f64>) -> Self {
        let s = start.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
        let e = end.filter(|v| v.is_finite() && *v > 0.0);
        Self { start: s, end: e }
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(end) = self.end
            && end <= self.start
        {
            return Err("End trim must be after start trim.".to_string());
        }
        Ok(())
    }

    pub fn input_args(&self) -> Vec<String> {
        if self.start > 0.0 {
            vec!["-ss".to_string(), format!("{:.6}", self.start)]
        } else {
            Vec::new()
        }
    }

    pub fn output_args(&self) -> Vec<String> {
        if self.validate().is_err() {
            return Vec::new();
        }
        match self.end {
            Some(end) => vec!["-t".to_string(), format!("{:.6}", end - self.start)],
            None => Vec::new(),
        }
    }

    pub fn effective_duration(&self, source_duration: Option<f64>) -> Option<f64> {
        self.validate().ok()?;
        let src = source_duration.filter(|v| v.is_finite()).map(|v| v.max(0.0));
        match self.end {
            Some(end) => {
                let capped = src.map_or(end, |s| end.min(s));
                Some((capped - self.start).max(0.0))
            }
            None => src.map(|s| (s - self.start).max(0.0)),
        }
    }
}

// ---------------------------------------------------------------------------
// IVF Header Parser & Concatenator (Pure Rust)
// ---------------------------------------------------------------------------

/// Fixed 32-byte IVF bitstream header (`DKIF`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IvfHeader {
    pub fourcc: String,
    pub width: u16,
    pub height: u16,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub frame_count: u32,
}

impl IvfHeader {
    pub fn is_av2(&self) -> bool {
        self.fourcc == "AV02"
    }

    pub fn duration_seconds(&self) -> Option<f64> {
        if self.fps_numerator == 0 || self.frame_count == 0 {
            return None;
        }
        Some(self.frame_count as f64 * self.fps_denominator as f64 / self.fps_numerator as f64)
    }

    pub fn fps(&self) -> Option<f64> {
        if self.fps_denominator == 0 || self.fps_numerator == 0 {
            return None;
        }
        Some(self.fps_numerator as f64 / self.fps_denominator as f64)
    }

    /// Serializes this header back to its canonical 32-byte little-endian IVF header.
    pub fn to_bytes(&self) -> [u8; 32] {
        let mut buf = [0u8; 32];
        buf[0..4].copy_from_slice(b"DKIF");
        buf[4..6].copy_from_slice(&0u16.to_le_bytes()); // version 0
        buf[6..8].copy_from_slice(&32u16.to_le_bytes()); // header len 32
        let fcc = self.fourcc.as_bytes();
        for i in 0..4 {
            buf[8 + i] = fcc.get(i).copied().unwrap_or(b' ');
        }
        buf[12..14].copy_from_slice(&self.width.to_le_bytes());
        buf[14..16].copy_from_slice(&self.height.to_le_bytes());
        buf[16..20].copy_from_slice(&self.fps_numerator.to_le_bytes());
        buf[20..24].copy_from_slice(&self.fps_denominator.to_le_bytes());
        buf[24..28].copy_from_slice(&self.frame_count.to_le_bytes());
        buf
    }
}

/// Parses a 32-byte IVF header slice.
pub fn parse_ivf_header(bytes: &[u8]) -> Option<IvfHeader> {
    if bytes.len() < 32 || &bytes[0..4] != b"DKIF" {
        return None;
    }
    let width = u16::from_le_bytes([bytes[12], bytes[13]]);
    let height = u16::from_le_bytes([bytes[14], bytes[15]]);
    if width == 0 || height == 0 {
        return None;
    }
    let fourcc = String::from_utf8_lossy(&bytes[8..12]).into_owned();
    Some(IvfHeader {
        fourcc,
        width,
        height,
        fps_numerator: u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
        fps_denominator: u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
        frame_count: u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
    })
}

/// Reads and parses the 32-byte IVF header from a file on disk.
pub fn parse_ivf_header_file(path: &Path) -> Option<IvfHeader> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 32];
    file.read_exact(&mut buf).ok()?;
    parse_ivf_header(&buf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IvfFrameRecord {
    pub payload_offset: u64,
    pub payload_size: usize,
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IvfConcatResult {
    pub total_frames: usize,
    pub keyframe_indices: Vec<usize>,
    pub width: u16,
    pub height: u16,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
}

#[derive(Debug, Error)]
pub enum IvfError {
    #[error("No AV2 segments to concatenate")]
    NoSegments,
    #[error("I/O error reading/writing IVF: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid or truncated IVF bitstream: {0}")]
    InvalidIvf(String),
    #[error("Incompatible IVF segments: {0}")]
    Mismatch(String),
}

/// Indexes all frame records in an IVF file without buffering frame payloads in memory.
pub fn scan_ivf_frame_records(path: &Path) -> Result<(IvfHeader, Vec<IvfFrameRecord>), IvfError> {
    let mut file = File::open(path)?;
    let file_size = file.metadata()?.len();
    let mut header_bytes = [0u8; 32];
    file.read_exact(&mut header_bytes)
        .map_err(|_| IvfError::InvalidIvf(path.display().to_string()))?;
    let header = parse_ivf_header(&header_bytes)
        .ok_or_else(|| IvfError::InvalidIvf(path.display().to_string()))?;
    if header_bytes[4] != 0
        || header_bytes[5] != 0
        || header_bytes[6] != 32
        || header_bytes[7] != 0
        || header.fps_numerator == 0
        || header.fps_denominator == 0
    {
        return Err(IvfError::InvalidIvf(path.display().to_string()));
    }

    let mut records = Vec::new();
    let mut pos = 32u64;
    let mut fh = [0u8; 12];
    while pos < file_size {
        if file_size - pos < 12 {
            return Err(IvfError::InvalidIvf(format!(
                "{}: truncated frame header",
                path.display()
            )));
        }
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut fh)?;
        let size = u32::from_le_bytes([fh[0], fh[1], fh[2], fh[3]]) as usize;
        let ts = u64::from_le_bytes([fh[4], fh[5], fh[6], fh[7], fh[8], fh[9], fh[10], fh[11]]);
        let payload_offset = pos + 12;
        if size == 0 || (size as u64) > file_size - payload_offset {
            return Err(IvfError::InvalidIvf(format!(
                "{}: invalid frame size {size}",
                path.display()
            )));
        }
        records.push(IvfFrameRecord {
            payload_offset,
            payload_size: size,
            timestamp: ts,
        });
        pos = payload_offset + size as u64;
    }

    if records.is_empty()
        || (header.frame_count != 0 && header.frame_count as usize != records.len())
    {
        return Err(IvfError::InvalidIvf(format!(
            "{}: frame count mismatch",
            path.display()
        )));
    }
    Ok((header, records))
}

/// Joins multiple AV2 `.ivf` segment files into one valid `.ivf` file, re-stamping monotonic
/// presentation timestamps `0, 1, 2, ...` and rewriting the total frame count header field.
pub fn concatenate_ivf_segments(
    segments: &[PathBuf],
    output: &Path,
) -> Result<IvfConcatResult, IvfError> {
    let Some(first_path) = segments.first() else {
        return Err(IvfError::NoSegments);
    };
    let (first_header, _) = scan_ivf_frame_records(first_path)?;

    let mut validated: Vec<(&Path, Vec<IvfFrameRecord>)> = Vec::with_capacity(segments.len());
    for seg in segments {
        let (h, recs) = scan_ivf_frame_records(seg)?;
        if h.fps_numerator != first_header.fps_numerator
            || h.fps_denominator != first_header.fps_denominator
        {
            return Err(IvfError::Mismatch(format!(
                "{}: frame rate {}/{} != {}/{}",
                seg.display(),
                h.fps_numerator,
                h.fps_denominator,
                first_header.fps_numerator,
                first_header.fps_denominator
            )));
        }
        if h.fourcc != first_header.fourcc
            || h.width != first_header.width
            || h.height != first_header.height
        {
            return Err(IvfError::Mismatch(format!(
                "{}: {} {}x{} != {} {}x{}",
                seg.display(),
                h.fourcc,
                h.width,
                h.height,
                first_header.fourcc,
                first_header.width,
                first_header.height
            )));
        }
        validated.push((seg.as_path(), recs));
    }

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut tmp_os = output.as_os_str().to_os_string();
    tmp_os.push(format!(
        ".ivf.partial.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let tmp_path = PathBuf::from(tmp_os);
    let mut out = BufWriter::new(File::create(&tmp_path)?);
    let write_res: Result<IvfConcatResult, IvfError> = (|| {
        // Placeholder 32-byte header (frame_count patched once total is known)
        out.write_all(&first_header.to_bytes())?;

        let mut total_frames = 0usize;
        let mut keyframe_indices = Vec::with_capacity(validated.len());
        let mut copy_buf = vec![0u8; 256 * 1024];

        for (seg_path, records) in &validated {
            keyframe_indices.push(total_frames);
            let mut input = BufReader::new(File::open(seg_path)?);
            for rec in records {
                if total_frames >= u32::MAX as usize {
                    return Err(IvfError::Mismatch(
                        "frame count exceeds IVF u32 capacity".to_string(),
                    ));
                }
                let mut fh = [0u8; 12];
                fh[0..4].copy_from_slice(&(rec.payload_size as u32).to_le_bytes());
                fh[4..12].copy_from_slice(&(total_frames as u64).to_le_bytes());
                out.write_all(&fh)?;

                input.seek(SeekFrom::Start(rec.payload_offset))?;
                let mut remaining = rec.payload_size;
                while remaining > 0 {
                    let chunk = remaining.min(copy_buf.len());
                    input.read_exact(&mut copy_buf[..chunk])?;
                    out.write_all(&copy_buf[..chunk])?;
                    remaining -= chunk;
                }
                total_frames += 1;
            }
        }

        out.flush()?;
        let mut file = out.into_inner().map_err(|e| e.into_error())?;
        file.seek(SeekFrom::Start(24))?;
        file.write_all(&(total_frames as u32).to_le_bytes())?;
        file.sync_all()?;

        Ok(IvfConcatResult {
            total_frames,
            keyframe_indices,
            width: first_header.width,
            height: first_header.height,
            fps_numerator: first_header.fps_numerator,
            fps_denominator: first_header.fps_denominator,
        })
    })();

    match write_res {
        Ok(res) => {
            fs::rename(&tmp_path, output)?;
            Ok(res)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

/// Scans an `.ivf` file's AV1/AV2 OBU headers to locate every keyframe index (always including
/// frame 0). Used for single-shot AV2 Matroska muxing so seeking across the full timeline works.
pub fn detect_ivf_keyframe_indices(ivf_path: &Path) -> Result<Vec<usize>, IvfError> {
    let (_header, records) = scan_ivf_frame_records(ivf_path)?;
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut file = File::open(ivf_path)?;
    let mut keys = Vec::with_capacity((records.len() / 60).max(1));
    let mut head_buf = [0u8; 64];

    for (idx, rec) in records.iter().enumerate() {
        if idx == 0 {
            keys.push(0);
            continue;
        }
        let to_read = rec.payload_size.min(head_buf.len());
        if to_read < 2 {
            continue;
        }
        file.seek(SeekFrom::Start(rec.payload_offset))?;
        file.read_exact(&mut head_buf[..to_read])?;
        if obu_buffer_starts_with_keyframe(&head_buf[..to_read]) {
            keys.push(idx);
        }
    }
    Ok(keys)
}

/// Checks if a raw AV1/AV2 temporal unit OBU prefix begins with a Sequence Header (`type == 1`)
/// or a Frame/FrameHeader OBU signalling a keyframe.
fn obu_buffer_starts_with_keyframe(buf: &[u8]) -> bool {
    let mut pos = 0usize;
    let mut seen_obuf = 0usize;
    while pos < buf.len() && seen_obuf < 6 {
        seen_obuf += 1;
        let hdr = buf[pos];
        // Forbidden bit (MSB) must be 0
        if (hdr & 0x80) != 0 {
            return false;
        }
        let obu_type = (hdr >> 3) & 0x0F;
        let has_ext = (hdr & 0x04) != 0;
        let has_size = (hdr & 0x02) != 0;
        pos += 1;
        if has_ext {
            pos += 1;
        }
        if pos >= buf.len() {
            break;
        }
        // OBU_SEQUENCE_HEADER (type 1) marks a random-access point / keyframe temporal unit
        if obu_type == 1 {
            return true;
        }
        let payload_len = if has_size {
            let mut val = 0usize;
            let mut shift = 0u32;
            let mut ok = false;
            while pos < buf.len() && shift <= 28 {
                let b = buf[pos];
                pos += 1;
                val |= ((b & 0x7F) as usize) << shift;
                if (b & 0x80) == 0 {
                    ok = true;
                    break;
                }
                shift += 7;
            }
            if !ok {
                break;
            }
            val
        } else {
            buf.len().saturating_sub(pos)
        };
        if pos < buf.len() && (obu_type == 3 || obu_type == 6) {
            // OBU_FRAME_HEADER (3) or OBU_FRAME (6):
            // Uncompressed header starts with show_existing_frame(1), frame_type(2):
            // 0 = KEY_FRAME -> top 3 bits are 000.
            let b0 = buf[pos];
            let show_existing = (b0 & 0x80) != 0;
            let frame_type = (b0 >> 5) & 0x03;
            if !show_existing && frame_type == 0 {
                return true;
            }
        }
        match pos.checked_add(payload_len) {
            Some(next) if next <= buf.len() => pos = next,
            _ => break,
        }
    }
    false
}

/// Builds `avmenc` CLI arguments for piping synthesized/waveform Y4M video into AV2.
pub fn build_av2_waveform_avmenc_args(
    width: u32,
    height: u32,
    fps: u32,
    settings: &Av2Settings,
    output_ivf: &Path,
) -> Vec<String> {
    let bit_depth = settings.bit_depth.resolve(Some(8));
    let threads = if settings.threads > 0 {
        settings.threads
    } else {
        std::thread::available_parallelism()
            .map(|n| (n.get() as u32).min(8))
            .unwrap_or(4)
    };
    let mut args = base_avmenc_args(width, height, bit_depth, fps.max(1), 1, settings, threads);
    args.push("-o".to_string());
    args.push(output_ivf.to_string_lossy().into_owned());
    args.push("-".to_string());
    args
}

// ---------------------------------------------------------------------------
// Pure-Rust Streaming EBML Matroska (.mkv) Muxer
// ---------------------------------------------------------------------------

/// Matroska `Colour` (`0x55B0`) signaling metadata (ITU-T H.273 / CICP code points).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatroskaColorMetadata {
    pub bits_per_channel: Option<u32>,
    pub matrix_coefficients: Option<u32>,
    pub transfer_characteristics: Option<u32>,
    pub primaries: Option<u32>,
    /// 1 = broadcast/limited, 2 = full range.
    pub range: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct MatroskaVideoTrack {
    pub codec_id: String,
    pub codec_private: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub color: Option<MatroskaColorMetadata>,
}

impl MatroskaVideoTrack {
    pub fn av2(
        width: u32,
        height: u32,
        fps_numerator: u32,
        fps_denominator: u32,
        codec_private: Option<Vec<u8>>,
    ) -> Self {
        Self {
            codec_id: "V_AV2".to_string(),
            codec_private,
            width,
            height,
            fps_numerator,
            fps_denominator,
            color: None,
        }
    }

    pub fn with_color(mut self, color: MatroskaColorMetadata) -> Self {
        self.color = Some(color);
        self
    }
}

#[derive(Debug, Clone)]
pub struct MatroskaAudioTrackInfo {
    pub codec_id: String,
    pub codec_private: Option<Vec<u8>>,
    pub sample_rate: f64,
    pub channels: u32,
    pub codec_delay_ns: Option<i64>,
    pub seek_pre_roll_ns: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MatroskaVideoFrame {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
}

#[derive(Debug, Clone)]
pub struct MatroskaAudioFrame {
    pub data: Vec<u8>,
    pub duration_samples: u32,
    pub presentation_timestamp_ms: Option<i64>,
    pub discard_padding_ns: i64,
}

#[derive(Debug, Clone)]
pub struct MatroskaAudioTrack {
    pub info: MatroskaAudioTrackInfo,
    pub frames: Vec<MatroskaAudioFrame>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatroskaMetadata {
    pub comment: Option<String>,
    pub timecode: Option<String>,
    pub description: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub source_url: Option<String>,
}

#[derive(Debug, Error)]
pub enum MatroskaMuxError {
    #[error("No video frames to mux")]
    NoVideoFrames,
    #[error("I/O error writing Matroska file: {0}")]
    Io(#[from] std::io::Error),
    #[error("IVF error: {0}")]
    Ivf(#[from] IvfError),
    #[error("Failed to write Matroska file: {0}")]
    Invalid(String),
}

/// Writes a seekable `.mkv` from in-memory video frames and zero or more audio tracks.
pub fn write_matroska_from_frames(
    output: &Path,
    video: &MatroskaVideoTrack,
    video_frames: &[MatroskaVideoFrame],
    audio_tracks: &[MatroskaAudioTrack],
    metadata: Option<&MatroskaMetadata>,
) -> Result<(), MatroskaMuxError> {
    let sizes: Vec<usize> = video_frames.iter().map(|f| f.data.len()).collect();
    write_matroska_stream(
        output,
        video,
        &sizes,
        |idx| video_frames[idx].is_keyframe,
        |idx, writer| {
            writer.write_all(&video_frames[idx].data)?;
            Ok(())
        },
        audio_tracks,
        metadata,
    )
}

/// Streams video payloads directly from an `.ivf` file into a seekable `.mkv` with bounded memory.
pub fn write_matroska_from_ivf(
    output: &Path,
    video: &MatroskaVideoTrack,
    ivf_path: &Path,
    keyframe_indices: &[usize],
    audio_tracks: &[MatroskaAudioTrack],
    metadata: Option<&MatroskaMetadata>,
) -> Result<(), MatroskaMuxError> {
    let (header, records) = scan_ivf_frame_records(ivf_path)?;
    if header.width as u32 != video.width
        || header.height as u32 != video.height
        || header.fps_numerator != video.fps_numerator
        || header.fps_denominator != video.fps_denominator
    {
        return Err(MatroskaMuxError::Invalid(
            "IVF geometry or frame rate does not match video track".to_string(),
        ));
    }
    let keys: HashSet<usize> = keyframe_indices.iter().copied().collect();
    let sizes: Vec<usize> = records.iter().map(|r| r.payload_size).collect();
    let mut ivf_file = File::open(ivf_path)?;
    let mut copy_buf = vec![0u8; 256 * 1024];

    write_matroska_stream(
        output,
        video,
        &sizes,
        |idx| idx == 0 || keys.contains(&idx),
        |idx, writer| {
            let rec = records[idx];
            ivf_file.seek(SeekFrom::Start(rec.payload_offset))?;
            let mut rem = rec.payload_size;
            while rem > 0 {
                let chunk = rem.min(copy_buf.len());
                ivf_file.read_exact(&mut copy_buf[..chunk])?;
                writer.write_all(&copy_buf[..chunk])?;
                rem -= chunk;
            }
            Ok(())
        },
        audio_tracks,
        metadata,
    )
}

fn write_matroska_stream<FKey, FWrite>(
    output: &Path,
    video: &MatroskaVideoTrack,
    video_sizes: &[usize],
    is_keyframe: FKey,
    mut write_video: FWrite,
    audio_tracks: &[MatroskaAudioTrack],
    metadata: Option<&MatroskaMetadata>,
) -> Result<(), MatroskaMuxError>
where
    FKey: Fn(usize) -> bool,
    FWrite: FnMut(usize, &mut File) -> Result<(), MatroskaMuxError>,
{
    if video_sizes.is_empty() {
        return Err(MatroskaMuxError::NoVideoFrames);
    }
    let active_audio: Vec<&MatroskaAudioTrack> =
        audio_tracks.iter().filter(|t| !t.frames.is_empty()).collect();
    let fps_num = video.fps_numerator.max(1) as f64;
    let fps_den = video.fps_denominator.max(1) as f64;

    struct MuxBlock<'a> {
        track: usize,
        order: usize,
        pts_ms: i64,
        video_index: Option<usize>,
        audio_data: Option<&'a [u8]>,
        payload_size: usize,
        key: bool,
        discard_padding_ns: i64,
    }

    let total_audio: usize = active_audio.iter().map(|t| t.frames.len()).sum();
    let mut blocks = Vec::with_capacity(video_sizes.len() + total_audio);

    for (idx, &size) in video_sizes.iter().enumerate() {
        let pts_ms = ((idx as f64) * 1000.0 * fps_den / fps_num).round() as i64;
        blocks.push(MuxBlock {
            track: 1,
            order: blocks.len(),
            pts_ms,
            video_index: Some(idx),
            audio_data: None,
            payload_size: size,
            key: is_keyframe(idx),
            discard_padding_ns: 0,
        });
    }

    let mut last_audio_end_ms = 0.0f64;
    for (audio_idx, track) in active_audio.iter().enumerate() {
        let mut sample_offset = 0u64;
        let sr = track.info.sample_rate.max(1.0);
        for frame in &track.frames {
            let pts_ms = frame
                .presentation_timestamp_ms
                .unwrap_or_else(|| ((sample_offset as f64) * 1000.0 / sr).round() as i64);
            blocks.push(MuxBlock {
                track: audio_idx + 2,
                order: blocks.len(),
                pts_ms,
                video_index: None,
                audio_data: Some(&frame.data),
                payload_size: frame.data.len(),
                key: true,
                discard_padding_ns: frame.discard_padding_ns,
            });
            let dur_ms = (frame.duration_samples as f64) * 1000.0 / sr;
            let end_ms = pts_ms as f64 + dur_ms
                - (frame.discard_padding_ns as f64) / 1_000_000.0
                - (track.info.codec_delay_ns.unwrap_or(0) as f64) / 1_000_000.0;
            if end_ms > last_audio_end_ms {
                last_audio_end_ms = end_ms;
            }
            sample_offset = sample_offset.saturating_add(frame.duration_samples as u64);
        }
    }

    blocks.sort_by(|a, b| {
        a.pts_ms
            .cmp(&b.pts_ms)
            .then_with(|| a.track.cmp(&b.track))
            .then_with(|| a.order.cmp(&b.order))
    });

    let video_dur_ms = ((video_sizes.len() as f64) * 1000.0 * fps_den / fps_num).round();
    let duration_ms = video_dur_ms.max(last_audio_end_ms);

    // EBML Header
    let mut ebml = Vec::new();
    ebml.extend_from_slice(&ebml_elem(0x4286, &ebml_uint(1)));
    ebml.extend_from_slice(&ebml_elem(0x42F7, &ebml_uint(1)));
    ebml.extend_from_slice(&ebml_elem(0x42F2, &ebml_uint(4)));
    ebml.extend_from_slice(&ebml_elem(0x42F3, &ebml_uint(8)));
    ebml.extend_from_slice(&ebml_elem(0x4282, b"matroska"));
    ebml.extend_from_slice(&ebml_elem(0x4287, &ebml_uint(4)));
    ebml.extend_from_slice(&ebml_elem(0x4285, &ebml_uint(2)));

    // Segment Info
    let mut info = Vec::new();
    info.extend_from_slice(&ebml_elem(0x2AD7B1, &ebml_uint(1_000_000))); // TimestampScale = 1ms
    info.extend_from_slice(&ebml_elem(0x4D80, b"Aagedal Media Converter"));
    info.extend_from_slice(&ebml_elem(0x5741, b"Aagedal Media Converter"));
    info.extend_from_slice(&ebml_elem(0x4489, &duration_ms.to_be_bytes()));

    // Tracks
    let default_duration_ns = (1_000_000_000.0 * fps_den / fps_num).round() as u64;
    let mut tracks = build_video_track_entry(video, default_duration_ns);
    for (idx, tr) in active_audio.iter().enumerate() {
        tracks.extend_from_slice(&build_audio_track_entry(&tr.info, (idx + 2) as u64));
    }

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = output.with_extension(format!("mkv.{}.partial", std::process::id()));
    let mut out = File::create(&tmp_path)?;

    let res: Result<(), MatroskaMuxError> = (|| {
        out.write_all(&ebml_elem(0x1A45DFA3, &ebml))?;
        let segment_size_offset = ebml_begin(&mut out, 0x18538067)?;
        let segment_start = out.stream_position()?;

        // Reserve 128 bytes at the start of the Segment for a SeekHead (padded with EBML Void)
        // so parsers that stop at the first Cluster can still jump to post-Cluster Cues & Tags.
        const SEEK_HEAD_RESERVE: usize = 128;
        let seek_head_file_offset = out.stream_position()?;
        out.write_all(&[0u8; SEEK_HEAD_RESERVE])?;

        let info_pos = out.stream_position()? - segment_start;
        out.write_all(&ebml_elem(0x1549A966, &info))?;
        let tracks_pos = out.stream_position()? - segment_start;
        out.write_all(&ebml_elem(0x1654AE6B, &tracks))?;

        let mut cluster_size_offset: Option<u64> = None;
        let mut cluster_position = 0u64;
        let mut cluster_start = 0i64;
        let mut cluster_base = 0i64;
        let mut cluster_has_keyframe = false;
        let mut cues: Vec<(i64, u64)> = Vec::new();

        for block in &blocks {
            let start_new_cluster = cluster_size_offset.is_none()
                || (block.track == 1 && block.key)
                || block.pts_ms - cluster_start > 1000;
            if start_new_cluster {
                if let Some(off) = cluster_size_offset.take() {
                    ebml_finish(&mut out, off)?;
                    if cluster_has_keyframe {
                        cues.push((cluster_base, cluster_position));
                    }
                }
                cluster_start = block.pts_ms;
                cluster_base = block.pts_ms.max(0);
                cluster_position = out.stream_position()? - segment_start;
                cluster_size_offset = Some(ebml_begin(&mut out, 0x1F43B675)?);
                cluster_has_keyframe = false;
                out.write_all(&ebml_elem(0xE7, &ebml_uint(cluster_base as u64)))?;
            }
            cluster_has_keyframe |= block.track == 1 && block.key;
            let rel = block.pts_ms - cluster_base;
            let rel_i16 = i16::try_from(rel).map_err(|_| {
                MatroskaMuxError::Invalid("Block timestamp exceeds cluster int16 range".to_string())
            })?;

            let mut prefix = ebml_vint(block.track as u64);
            prefix.extend_from_slice(&rel_i16.to_be_bytes());
            let flags = if block.discard_padding_ns == 0 && block.key {
                0x80u8
            } else {
                0u8
            };
            prefix.push(flags);

            let block_size = prefix.len() + block.payload_size;
            if block.discard_padding_ns > 0 {
                let padding = ebml_elem(0x75A2, &block.discard_padding_ns.to_be_bytes());
                let group_size = ebml_id_bytes(0xA1).len()
                    + ebml_vint(block_size as u64).len()
                    + block_size
                    + padding.len();
                ebml_write_header(&mut out, 0xA0, group_size as u64)?;
                ebml_write_header(&mut out, 0xA1, block_size as u64)?;
                out.write_all(&prefix)?;
                if let Some(v_idx) = block.video_index {
                    write_video(v_idx, &mut out)?;
                } else if let Some(data) = block.audio_data {
                    out.write_all(data)?;
                }
                out.write_all(&padding)?;
            } else {
                ebml_write_header(&mut out, 0xA3, block_size as u64)?;
                out.write_all(&prefix)?;
                if let Some(v_idx) = block.video_index {
                    write_video(v_idx, &mut out)?;
                } else if let Some(data) = block.audio_data {
                    out.write_all(data)?;
                }
            }
        }

        if let Some(off) = cluster_size_offset.take() {
            ebml_finish(&mut out, off)?;
            if cluster_has_keyframe {
                cues.push((cluster_base, cluster_position));
            }
        }

        let cues_pos = if !cues.is_empty() {
            let pos = out.stream_position()? - segment_start;
            let cues_off = ebml_begin(&mut out, 0x1C53BB6B)?;
            for (time, pos) in cues {
                let mut track_pos = ebml_elem(0xF7, &ebml_uint(1));
                track_pos.extend_from_slice(&ebml_elem(0xF1, &ebml_uint(pos)));
                let mut point = ebml_elem(0xB3, &ebml_uint(time.max(0) as u64));
                point.extend_from_slice(&ebml_elem(0xB7, &track_pos));
                out.write_all(&ebml_elem(0xBB, &point))?;
            }
            ebml_finish(&mut out, cues_off)?;
            Some(pos)
        } else {
            None
        };

        let tags = build_matroska_tags(metadata);
        let tags_pos = if !tags.is_empty() {
            let pos = out.stream_position()? - segment_start;
            out.write_all(&tags)?;
            Some(pos)
        } else {
            None
        };

        // Back-patch the reserved SeekHead + Void padding at the beginning of the Segment.
        let end_pos = out.stream_position()?;
        let mut seek_entries = Vec::new();
        let mut push_seek = |id_bytes: &[u8], rel_pos: u64| {
            let mut body = ebml_elem(0x53AB, id_bytes);
            body.extend_from_slice(&ebml_elem(0x53AC, &ebml_uint(rel_pos)));
            seek_entries.extend_from_slice(&ebml_elem(0x4DBB, &body));
        };
        push_seek(&[0x15, 0x49, 0xA9, 0x66], info_pos);
        push_seek(&[0x16, 0x54, 0xAE, 0x6B], tracks_pos);
        if let Some(cp) = cues_pos {
            push_seek(&[0x1C, 0x53, 0xBB, 0x6B], cp);
        }
        if let Some(tp) = tags_pos {
            push_seek(&[0x12, 0x54, 0xC3, 0x67], tp);
        }
        let seek_head = ebml_elem(0x114D9B74, &seek_entries);
        out.seek(SeekFrom::Start(seek_head_file_offset))?;
        if seek_head.len() + 2 <= SEEK_HEAD_RESERVE {
            out.write_all(&seek_head)?;
            let rem = SEEK_HEAD_RESERVE - seek_head.len();
            // 1-byte Void ID (0xEC) + 1-byte VINT size (rem - 2, always < 127)
            let void_payload_len = rem - 2;
            out.write_all(&[0xEC, 0x80 | (void_payload_len as u8)])?;
            out.write_all(&vec![0u8; void_payload_len])?;
        } else {
            // Fallback: fill entire reserve with a single Void element (1 + 2 + 125 = 128)
            let payload_len = SEEK_HEAD_RESERVE - 3;
            out.write_all(&[0xEC, 0x40, payload_len as u8])?;
            out.write_all(&vec![0u8; payload_len])?;
        }
        out.seek(SeekFrom::Start(end_pos))?;

        ebml_finish(&mut out, segment_size_offset)?;
        out.sync_all()?;
        Ok(())
    })();

    drop(out);
    match res {
        Ok(()) => {
            #[cfg(windows)]
            if output.exists() {
                let _ = fs::remove_file(output);
            }
            fs::rename(&tmp_path, output)?;
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

fn build_video_track_entry(video: &MatroskaVideoTrack, default_duration_ns: u64) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_elem(0xD7, &ebml_uint(1)));
    entry.extend_from_slice(&ebml_elem(0x73C5, &ebml_uint(1)));
    entry.extend_from_slice(&ebml_elem(0x83, &ebml_uint(1))); // video
    entry.extend_from_slice(&ebml_elem(0x9C, &ebml_uint(0))); // FlagLacing = 0
    entry.extend_from_slice(&ebml_elem(0x86, video.codec_id.as_bytes()));
    if let Some(cp) = &video.codec_private
        && !cp.is_empty()
    {
        entry.extend_from_slice(&ebml_elem(0x63A2, cp));
    }
    if default_duration_ns > 0 {
        entry.extend_from_slice(&ebml_elem(0x23E383, &ebml_uint(default_duration_ns)));
    }
    let mut vsub = Vec::new();
    vsub.extend_from_slice(&ebml_elem(0xB0, &ebml_uint(video.width as u64)));
    vsub.extend_from_slice(&ebml_elem(0xBA, &ebml_uint(video.height as u64)));
    if let Some(col) = &video.color {
        let mut csub = Vec::new();
        if let Some(m) = col.matrix_coefficients {
            csub.extend_from_slice(&ebml_elem(0x55B1, &ebml_uint(m as u64)));
        }
        if let Some(b) = col.bits_per_channel {
            csub.extend_from_slice(&ebml_elem(0x55B2, &ebml_uint(b as u64)));
        }
        if let Some(r) = col.range {
            csub.extend_from_slice(&ebml_elem(0x55B9, &ebml_uint(r as u64)));
        }
        if let Some(t) = col.transfer_characteristics {
            csub.extend_from_slice(&ebml_elem(0x55BA, &ebml_uint(t as u64)));
        }
        if let Some(p) = col.primaries {
            csub.extend_from_slice(&ebml_elem(0x55BB, &ebml_uint(p as u64)));
        }
        if !csub.is_empty() {
            vsub.extend_from_slice(&ebml_elem(0x55B0, &csub));
        }
    }
    entry.extend_from_slice(&ebml_elem(0xE0, &vsub));
    ebml_elem(0xAE, &entry)
}

fn build_audio_track_entry(audio: &MatroskaAudioTrackInfo, track_number: u64) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_elem(0xD7, &ebml_uint(track_number)));
    entry.extend_from_slice(&ebml_elem(0x73C5, &ebml_uint(track_number)));
    entry.extend_from_slice(&ebml_elem(0x83, &ebml_uint(2))); // audio
    entry.extend_from_slice(&ebml_elem(0x88, &ebml_uint(if track_number == 2 { 1 } else { 0 })));
    entry.extend_from_slice(&ebml_elem(0x9C, &ebml_uint(0)));
    entry.extend_from_slice(&ebml_elem(0x86, audio.codec_id.as_bytes()));
    if let Some(cp) = &audio.codec_private
        && !cp.is_empty()
    {
        entry.extend_from_slice(&ebml_elem(0x63A2, cp));
    }
    if let Some(delay) = audio.codec_delay_ns
        && delay > 0
    {
        entry.extend_from_slice(&ebml_elem(0x56AA, &ebml_uint(delay as u64)));
    }
    if let Some(preroll) = audio.seek_pre_roll_ns
        && preroll > 0
    {
        entry.extend_from_slice(&ebml_elem(0x56BB, &ebml_uint(preroll as u64)));
    }
    let mut asub = Vec::new();
    asub.extend_from_slice(&ebml_elem(0xB5, &audio.sample_rate.to_be_bytes()));
    asub.extend_from_slice(&ebml_elem(0x9F, &ebml_uint(audio.channels.max(1) as u64)));
    entry.extend_from_slice(&ebml_elem(0xE1, &asub));
    ebml_elem(0xAE, &entry)
}

fn build_matroska_tags(metadata: Option<&MatroskaMetadata>) -> Vec<u8> {
    let Some(meta) = metadata else {
        return Vec::new();
    };
    let pairs = [
        ("COMMENT", meta.comment.as_deref()),
        ("TIMECODE", meta.timecode.as_deref()),
        ("DESCRIPTION", meta.description.as_deref()),
        ("TITLE", meta.title.as_deref()),
        ("ARTIST", meta.artist.as_deref()),
        ("PURL", meta.source_url.as_deref()),
    ];
    let populated: Vec<(&str, &str)> = pairs
        .into_iter()
        .filter_map(|(k, v)| {
            let s = v?.trim();
            if s.is_empty() { None } else { Some((k, s)) }
        })
        .collect();
    if populated.is_empty() {
        return Vec::new();
    }

    let mut global_tag = ebml_elem(0x63C0, &[]);
    for (name, val) in &populated {
        let mut st = ebml_elem(0x45A3, name.as_bytes());
        st.extend_from_slice(&ebml_elem(0x4487, val.as_bytes()));
        global_tag.extend_from_slice(&ebml_elem(0x67C8, &st));
    }
    let mut tags = ebml_elem(0x7373, &global_tag);

    if let Some(tc) = meta.timecode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let targets = ebml_elem(0x63C5, &ebml_uint(1));
        let mut track_tag = ebml_elem(0x63C0, &targets);
        let mut st = ebml_elem(0x45A3, b"TIMECODE");
        st.extend_from_slice(&ebml_elem(0x4487, tc.as_bytes()));
        track_tag.extend_from_slice(&ebml_elem(0x67C8, &st));
        tags.extend_from_slice(&ebml_elem(0x7373, &track_tag));
    }
    ebml_elem(0x1254C367, &tags)
}

fn ebml_id_bytes(id: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(4);
    if id & 0xFF00_0000 != 0 {
        out.push(((id >> 24) & 0xFF) as u8);
    }
    if id & 0xFFFF_0000 != 0 {
        out.push(((id >> 16) & 0xFF) as u8);
    }
    if id & 0xFFFF_FF00 != 0 {
        out.push(((id >> 8) & 0xFF) as u8);
    }
    out.push((id & 0xFF) as u8);
    out
}

fn ebml_vint(value: u64) -> Vec<u8> {
    let mut len = 1usize;
    while len < 8 && value > (1u64 << (7 * len)) - 2 {
        len += 1;
    }
    let mut bytes = vec![0u8; len];
    let mut v = value;
    for i in (0..len).rev() {
        bytes[i] = (v & 0xFF) as u8;
        v >>= 8;
    }
    bytes[0] |= 0x80u8 >> (len - 1);
    bytes
}

fn ebml_uint(value: u64) -> Vec<u8> {
    if value == 0 {
        return vec![0];
    }
    let mut bytes = Vec::new();
    let mut v = value;
    while v > 0 {
        bytes.push((v & 0xFF) as u8);
        v >>= 8;
    }
    bytes.reverse();
    bytes
}

fn ebml_elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = ebml_id_bytes(id);
    out.extend_from_slice(&ebml_vint(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn ebml_write_header(out: &mut File, id: u32, size: u64) -> std::io::Result<()> {
    out.write_all(&ebml_id_bytes(id))?;
    out.write_all(&ebml_vint(size))?;
    Ok(())
}

fn ebml_begin(out: &mut File, id: u32) -> std::io::Result<u64> {
    out.write_all(&ebml_id_bytes(id))?;
    let off = out.stream_position()?;
    out.write_all(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])?;
    Ok(off)
}

fn ebml_finish(out: &mut File, size_offset: u64) -> Result<(), MatroskaMuxError> {
    let end = out.stream_position()?;
    let size = end.saturating_sub(size_offset + 8);
    if size >= (1u64 << 56) - 1 {
        return Err(MatroskaMuxError::Invalid(
            "Matroska element exceeds 56-bit size limit".to_string(),
        ));
    }
    let mut bytes = [0u8; 8];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = ((size >> (8 * (7 - i))) & 0xFF) as u8;
    }
    bytes[0] |= 0x01;
    out.seek(SeekFrom::Start(size_offset))?;
    out.write_all(&bytes)?;
    out.seek(SeekFrom::Start(end))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// AV2 Command Builder (ffmpeg -> y4m pipe | avmenc -> .ivf)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Av2SourceGeometry {
    pub width: u32,
    pub height: u32,
    pub bit_depth: Option<u32>,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub duration_secs: Option<f64>,
}

impl Av2SourceGeometry {
    pub fn fps(&self) -> f64 {
        if self.fps_denominator == 0 {
            30.0
        } else {
            self.fps_numerator as f64 / self.fps_denominator as f64
        }
    }
}

#[derive(Debug, Clone)]
pub struct Av2CommandPlan {
    pub ffmpeg_args: Vec<String>,
    pub avmenc_args: Vec<String>,
    pub output_width: u32,
    pub output_height: u32,
    pub bit_depth: u32,
    pub effective_duration: Option<f64>,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
}

#[derive(Debug, Clone)]
pub struct Av2SegmentCommand {
    pub index: usize,
    pub ffmpeg_args: Vec<String>,
    pub avmenc_args: Vec<String>,
    pub output_ivf: PathBuf,
    pub frame_count: usize,
}

#[derive(Debug, Clone)]
pub struct Av2SegmentPlan {
    pub segments: Vec<Av2SegmentCommand>,
    pub output_width: u32,
    pub output_height: u32,
    pub bit_depth: u32,
    pub total_frames: usize,
    pub effective_duration: Option<f64>,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
}

fn resolve_av2_dimensions(
    source_w: u32,
    source_h: u32,
    crop: Option<&CropRect>,
    limit: CodecResolutionLimit,
) -> (u32, u32, String) {
    let mut filters = Vec::new();
    let (mut w, mut h) = (source_w.max(2), source_h.max(2));
    if let Some(c) = crop
        && !c.is_full_frame()
    {
        let cw = (((w as f64) * c.width).round() as u32 & !1).max(2).min(w);
        let ch = (((h as f64) * c.height).round() as u32 & !1).max(2).min(h);
        let cx = (((w as f64) * c.x).round() as u32 & !1).min(w.saturating_sub(cw));
        let cy = (((h as f64) * c.y).round() as u32 & !1).min(h.saturating_sub(ch));
        w = cw;
        h = ch;
        filters.push(format!("crop={cw}:{ch}:{cx}:{cy}"));
    }

    if let Some(max_short) = limit.max_short_edge()
        && w.min(h) > max_short
    {
        if h <= w {
            let scaled_w = ((w as f64 * (max_short as f64 / h as f64)).round() as u32) & !1;
            w = scaled_w.max(2);
            h = (max_short & !1).max(2);
        } else {
            let scaled_h = ((h as f64 * (max_short as f64 / w as f64)).round() as u32) & !1;
            w = (max_short & !1).max(2);
            h = scaled_h.max(2);
        }
    } else {
        w = (w & !1).max(2);
        h = (h & !1).max(2);
    }
    filters.push(format!("scale={w}:{h}:flags=lanczos"));
    (w, h, filters.join(","))
}

fn base_avmenc_args(
    width: u32,
    height: u32,
    bit_depth: u32,
    fps_num: u32,
    fps_den: u32,
    settings: &Av2Settings,
    threads: u32,
) -> Vec<String> {
    let mut args = vec![
        "--ivf".to_string(),
        "-w".to_string(),
        width.to_string(),
        "-h".to_string(),
        height.to_string(),
        format!("--bit-depth={bit_depth}"),
        format!("--input-bit-depth={bit_depth}"),
        format!("--fps={}/{}", fps_num.max(1), fps_den.max(1)),
    ];
    match settings.rate_control {
        Av2RateControl::ConstantQuality => {
            args.push("--end-usage=q".to_string());
            args.push(format!("--qp={}", settings.quality_qp.min(255)));
        }
        Av2RateControl::TargetBitrate => {
            args.push("--end-usage=vbr".to_string());
            args.push(format!(
                "--target-bitrate={}",
                settings.target_bitrate_kbps.max(1)
            ));
        }
    }
    args.push(format!("--cpu-used={}", settings.speed.min(9)));
    args.push("-t".to_string());
    args.push(threads.max(1).to_string());
    if settings.container == Av2Container::Mkv {
        // Matroska muxer assigns 1 timestamp per IVF record; disable lag/alt-ref frames.
        args.push("--lag-in-frames=0".to_string());
    }
    if settings.tile_columns > 0 {
        args.push(format!("--tile-columns={}", settings.tile_columns.min(6)));
    }
    if settings.tile_rows > 0 {
        args.push(format!("--tile-rows={}", settings.tile_rows.min(6)));
    }
    args
}

/// Builds a single-process `ffmpeg (y4m) | avmenc (.ivf)` command plan.
pub fn build_av2_command(
    input: &Path,
    output_ivf: &Path,
    geometry: &Av2SourceGeometry,
    trim: Av2TrimPlan,
    crop: Option<&CropRect>,
    settings: &Av2Settings,
) -> Result<Av2CommandPlan, String> {
    trim.validate()?;
    let (w, h, vf) = resolve_av2_dimensions(
        geometry.width,
        geometry.height,
        crop,
        settings.resolution_limit,
    );
    let bit_depth = settings.bit_depth.resolve(geometry.bit_depth);
    let pix_fmt = if bit_depth >= 10 {
        "yuv420p10le"
    } else {
        "yuv420p"
    };
    let threads = if settings.threads > 0 {
        settings.threads
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
            .clamp(1, 16)
    };

    let mut ffmpeg = vec![
        "-y".to_string(),
        "-nostdin".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];
    ffmpeg.extend(trim.input_args());
    ffmpeg.push("-i".to_string());
    ffmpeg.push(input.to_string_lossy().into_owned());
    ffmpeg.extend(trim.output_args());
    ffmpeg.extend([
        "-map".to_string(),
        "0:v:0".to_string(),
        "-an".to_string(),
        "-sn".to_string(),
        "-dn".to_string(),
        "-vf".to_string(),
        vf,
        "-pix_fmt".to_string(),
        pix_fmt.to_string(),
        "-f".to_string(),
        "yuv4mpegpipe".to_string(),
        "-strict".to_string(),
        "-1".to_string(),
        "pipe:1".to_string(),
    ]);

    let mut avmenc = base_avmenc_args(
        w,
        h,
        bit_depth,
        geometry.fps_numerator,
        geometry.fps_denominator,
        settings,
        threads,
    );
    avmenc.push("-o".to_string());
    avmenc.push(output_ivf.to_string_lossy().into_owned());
    avmenc.push("-".to_string());

    Ok(Av2CommandPlan {
        ffmpeg_args: ffmpeg,
        avmenc_args: avmenc,
        output_width: w,
        output_height: h,
        bit_depth,
        effective_duration: trim.effective_duration(geometry.duration_secs),
        fps_numerator: geometry.fps_numerator.max(1),
        fps_denominator: geometry.fps_denominator.max(1),
    })
}

/// Builds a parallel chunk plan when encoding in Constant Quality mode with enough frames to split.
/// Returns `Ok(None)` when single-process encoding should be used instead.
pub fn build_av2_segment_plan(
    input: &Path,
    scratch_dir: &Path,
    geometry: &Av2SourceGeometry,
    trim: Av2TrimPlan,
    crop: Option<&CropRect>,
    settings: &Av2Settings,
) -> Result<Option<Av2SegmentPlan>, String> {
    trim.validate()?;
    if settings.rate_control != Av2RateControl::ConstantQuality || settings.parallel_chunks == 1 {
        return Ok(None);
    }
    let Some(effective_dur) = trim.effective_duration(geometry.duration_secs) else {
        return Ok(None);
    };
    let fps = geometry.fps();
    let total_frames = (effective_dur * fps).round() as usize;
    if total_frames < 120 {
        return Ok(None);
    }

    let cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    let desired_chunks = if settings.parallel_chunks > 1 {
        settings.parallel_chunks.min(8) as usize
    } else {
        (cpus / 2).clamp(2, 4) as usize
    };
    let chunk_count = desired_chunks.min(total_frames / 60);
    if chunk_count < 2 {
        return Ok(None);
    }

    let (w, h, vf) = resolve_av2_dimensions(
        geometry.width,
        geometry.height,
        crop,
        settings.resolution_limit,
    );
    let bit_depth = settings.bit_depth.resolve(geometry.bit_depth);
    let pix_fmt = if bit_depth >= 10 {
        "yuv420p10le"
    } else {
        "yuv420p"
    };
    let threads_per_worker = if settings.threads > 0 {
        settings.threads
    } else {
        (cpus / chunk_count as u32).max(1)
    };

    let base_frames = total_frames / chunk_count;
    let remainder = total_frames % chunk_count;
    let mut segments = Vec::with_capacity(chunk_count);
    let mut cursor_frame = 0usize;

    for idx in 0..chunk_count {
        let count = base_frames + usize::from(idx < remainder);
        let seg_start = trim.start + (cursor_frame as f64) / fps;
        let seg_ivf = scratch_dir.join(format!("chunk_{idx:03}.ivf"));

        let mut ffmpeg = vec![
            "-y".to_string(),
            "-nostdin".to_string(),
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-ss".to_string(),
            format!("{seg_start:.6}"),
            "-i".to_string(),
            input.to_string_lossy().into_owned(),
            "-map".to_string(),
            "0:v:0".to_string(),
            "-an".to_string(),
            "-sn".to_string(),
            "-dn".to_string(),
            "-frames:v".to_string(),
            count.to_string(),
            "-vf".to_string(),
            vf.clone(),
            "-pix_fmt".to_string(),
            pix_fmt.to_string(),
            "-f".to_string(),
            "yuv4mpegpipe".to_string(),
            "-strict".to_string(),
            "-1".to_string(),
            "pipe:1".to_string(),
        ];
        if idx == 0 && trim.start == 0.0 {
            // Avoid seeking past frame 0 on first chunk
            ffmpeg.drain(5..7);
        }

        let mut avmenc = base_avmenc_args(
            w,
            h,
            bit_depth,
            geometry.fps_numerator,
            geometry.fps_denominator,
            settings,
            threads_per_worker,
        );
        avmenc.push("-o".to_string());
        avmenc.push(seg_ivf.to_string_lossy().into_owned());
        avmenc.push("-".to_string());

        segments.push(Av2SegmentCommand {
            index: idx,
            ffmpeg_args: ffmpeg,
            avmenc_args: avmenc,
            output_ivf: seg_ivf,
            frame_count: count,
        });
        cursor_frame += count;
    }

    Ok(Some(Av2SegmentPlan {
        segments,
        output_width: w,
        output_height: h,
        bit_depth,
        total_frames,
        effective_duration: Some(effective_dur),
        fps_numerator: geometry.fps_numerator.max(1),
        fps_denominator: geometry.fps_denominator.max(1),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_synthetic_ivf(path: &Path, frames: &[&[u8]], w: u16, h: u16, fps_num: u32, fps_den: u32) {
        let header = IvfHeader {
            fourcc: "AV02".to_string(),
            width: w,
            height: h,
            fps_numerator: fps_num,
            fps_denominator: fps_den,
            frame_count: frames.len() as u32,
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&header.to_bytes());
        for (i, payload) in frames.iter().enumerate() {
            bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&(i as u64).to_le_bytes());
            bytes.extend_from_slice(payload);
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn parses_and_concatenates_ivf_segments_and_muxes_matroska() {
        let dir = tempfile::tempdir().unwrap();
        let seg1 = dir.path().join("seg1.ivf");
        let seg2 = dir.path().join("seg2.ivf");
        let joined = dir.path().join("joined.ivf");
        let out_mkv = dir.path().join("out.mkv");

        write_synthetic_ivf(&seg1, &[b"KEY1", b"FRM1"], 1920, 1080, 24, 1);
        write_synthetic_ivf(&seg2, &[b"KEY2", b"FRM2", b"FRM3"], 1920, 1080, 24, 1);

        let h1 = parse_ivf_header_file(&seg1).unwrap();
        assert!(h1.is_av2());
        assert_eq!(h1.width, 1920);
        assert_eq!(h1.height, 1080);
        assert_eq!(h1.frame_count, 2);

        let concat = concatenate_ivf_segments(&[seg1, seg2], &joined).unwrap();
        assert_eq!(concat.total_frames, 5);
        assert_eq!(concat.keyframe_indices, vec![0, 2]);

        let (joined_hdr, records) = scan_ivf_frame_records(&joined).unwrap();
        assert_eq!(joined_hdr.frame_count, 5);
        assert_eq!(records.len(), 5);
        assert_eq!(records[4].timestamp, 4);

        let video = MatroskaVideoTrack::av2(1920, 1080, 24, 1, Some(vec![0x81, 0x04]));
        let audio = MatroskaAudioTrack {
            info: MatroskaAudioTrackInfo {
                codec_id: "A_OPUS".to_string(),
                codec_private: Some(b"OpusHead".to_vec()),
                sample_rate: 48_000.0,
                channels: 2,
                codec_delay_ns: Some(6_500_000),
                seek_pre_roll_ns: Some(80_000_000),
            },
            frames: vec![
                MatroskaAudioFrame {
                    data: vec![0xAA; 16],
                    duration_samples: 960,
                    presentation_timestamp_ms: Some(0),
                    discard_padding_ns: 0,
                },
                MatroskaAudioFrame {
                    data: vec![0xBB; 16],
                    duration_samples: 960,
                    presentation_timestamp_ms: Some(20),
                    discard_padding_ns: 1_000_000,
                },
            ],
        };
        let meta = MatroskaMetadata {
            title: Some("AV2 Test".to_string()),
            comment: Some("Muxed by AMC".to_string()),
            timecode: Some("01:00:00:00".to_string()),
            ..Default::default()
        };

        write_matroska_from_ivf(
            &out_mkv,
            &video,
            &joined,
            &concat.keyframe_indices,
            &[audio],
            Some(&meta),
        )
        .unwrap();

        let mkv_bytes = fs::read(&out_mkv).unwrap();
        // Verify EBML magic header & embedded codec IDs / tags
        assert_eq!(&mkv_bytes[0..4], &[0x1A, 0x45, 0xDF, 0xA3]);
        assert!(mkv_bytes.windows(5).any(|w| w == b"V_AV2"));
        assert!(mkv_bytes.windows(6).any(|w| w == b"A_OPUS"));
        assert!(mkv_bytes.windows(8).any(|w| w == b"AV2 Test"));
        assert!(mkv_bytes.windows(11).any(|w| w == b"01:00:00:00"));
    }

    #[test]
    fn builds_single_and_chunked_av2_command_plans() {
        let geom = Av2SourceGeometry {
            width: 3840,
            height: 2160,
            bit_depth: Some(10),
            fps_numerator: 24000,
            fps_denominator: 1001,
            duration_secs: Some(20.0),
        };
        let settings = Av2Settings {
            resolution_limit: CodecResolutionLimit::R1080,
            parallel_chunks: 3,
            ..Default::default()
        };
        let trim = Av2TrimPlan::new(Some(2.0), Some(14.0));
        let single = build_av2_command(
            Path::new("/in/src.mov"),
            Path::new("/tmp/out.ivf"),
            &geom,
            trim,
            None,
            &settings,
        )
        .unwrap();
        assert_eq!(single.output_width, 1920);
        assert_eq!(single.output_height, 1080);
        assert_eq!(single.bit_depth, 10);
        assert!(single.avmenc_args.contains(&"--bit-depth=10".to_string()));
        assert!(single.avmenc_args.contains(&"--lag-in-frames=0".to_string()));

        let plan = build_av2_segment_plan(
            Path::new("/in/src.mov"),
            Path::new("/tmp/chunks"),
            &geom,
            trim,
            None,
            &settings,
        )
        .unwrap()
        .unwrap();
        assert_eq!(plan.segments.len(), 3);
        let summed: usize = plan.segments.iter().map(|s| s.frame_count).sum();
        assert_eq!(summed, plan.total_frames);
    }

    #[test]
    fn obu_keyframe_detector_advances_past_zero_byte_temporal_delimiter() {
        // 0x12, 0x00 = OBU_TEMPORAL_DELIMITER (type=2, has_size=1, payload_len=0)
        // followed by 0x0A, 0x01, 0x00 = OBU_SEQUENCE_HEADER (type=1, has_size=1, len=1)
        assert!(obu_buffer_starts_with_keyframe(&[0x12, 0x00, 0x0A, 0x01, 0x00]));
        // Temporal delimiter followed by OBU_FRAME_HEADER (type=3, has_size=1, len=1) with KEY_FRAME (top 3 bits 000)
        assert!(obu_buffer_starts_with_keyframe(&[0x12, 0x00, 0x1A, 0x01, 0x00]));
        // Temporal delimiter followed by INTER_FRAME (frame_type=1 -> top 3 bits 001 = 0x20)
        assert!(!obu_buffer_starts_with_keyframe(&[0x12, 0x00, 0x1A, 0x01, 0x20]));
    }
}

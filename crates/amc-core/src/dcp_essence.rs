use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use thiserror::Error;

/// Essence kind detected from SMPTE ST 377-1 MXF file descriptors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MxfEssenceKind {
    Picture,
    Sound,
    Other,
}

/// Pure-Rust summary of an MXF (SMPTE ST 377-1) AS-DCP essence file, ported from
/// Swift `DCPEssenceInspector.swift`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MxfEssenceInfo {
    pub kind: MxfEssenceKind,
    /// AssetUUID: material number (last 16 bytes) of the Source Package UMID.
    pub asset_uuid: Option<String>,
    pub edit_rate: Option<(i32, i32)>,
    pub container_duration: Option<i64>,
    pub stored_width: Option<u32>,
    pub stored_height: Option<u32>,
    pub audio_sample_rate: Option<u32>,
    pub channel_count: Option<u32>,
    pub quantization_bits: Option<u32>,
    pub has_mca_labels: bool,
    pub is_encrypted: bool,
    /// Byte ranges `(start, end)` of each essence element value in file order.
    pub frame_ranges: Vec<(u64, u64)>,
    /// Parsed JPEG 2000 main header of the first picture frame (when unencrypted J2K).
    pub first_j2k_frame: Option<J2kCodestreamInfo>,
}

impl Default for MxfEssenceInfo {
    fn default() -> Self {
        Self {
            kind: MxfEssenceKind::Other,
            asset_uuid: None,
            edit_rate: None,
            container_duration: None,
            stored_width: None,
            stored_height: None,
            audio_sample_rate: None,
            channel_count: None,
            quantization_bits: None,
            has_mca_labels: false,
            is_encrypted: false,
            frame_ranges: Vec::new(),
            first_j2k_frame: None,
        }
    }
}

impl MxfEssenceInfo {
    pub fn frame_count(&self) -> usize {
        self.frame_ranges.len()
    }

    pub fn max_frame_size(&self) -> u64 {
        self.frame_ranges
            .iter()
            .map(|(s, e)| e.saturating_sub(*s))
            .max()
            .unwrap_or(0)
    }

    /// Peak bitrate in bits/second computed from `max_frame_size` and `edit_rate`.
    pub fn peak_bitrate_bps(&self) -> Option<u64> {
        let (num, den) = self.edit_rate?;
        if num <= 0 || den <= 0 {
            return None;
        }
        let max_bytes = self.max_frame_size();
        Some((max_bytes.saturating_mul(8).saturating_mul(num as u64)) / (den as u64))
    }
}

/// Main-header summary of an ISO 15444-1 JPEG 2000 codestream, matching libdcp checks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct J2kCodestreamInfo {
    pub rsiz: u16,
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub components: u16,
    pub bit_depth: u8,
    pub progression_order: i16,
    pub layers: u16,
    pub decomposition_levels: u8,
    pub code_block_width: u32,
    pub code_block_height: u32,
    pub guard_bits: u8,
    pub has_tlm: bool,
    pub has_poc: bool,
    pub tile_parts: u32,
}

impl J2kCodestreamInfo {
    /// DCI requires CPRL (Component-Position-Resolution-Layer = 4) progression order.
    pub const PROGRESSION_CPRL: i16 = 4;

    /// Parses the J2K main header and walks SOT (`0xFF90`) tile-part headers via `Psot`.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let soc = find_pattern(bytes, &[0xFF, 0x4F, 0xFF, 0x51], 4096)?;
        let mut info = Self {
            progression_order: -1,
            ..Default::default()
        };
        let mut pos = soc + 2;

        let u16_at = |at: usize| -> u16 { u16::from_be_bytes([bytes[at], bytes[at + 1]]) };
        let u32_at = |at: usize| -> u32 {
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };

        while pos + 4 <= bytes.len() {
            let marker = u16_at(pos);
            if marker == 0xFF90 {
                break;
            }
            let length = u16_at(pos + 2) as usize;
            let seg = pos + 4;
            if length < 2 || pos + 2 + length > bytes.len() {
                return None;
            }
            match marker {
                0xFF51 if length >= 41 => {
                    info.rsiz = u16_at(seg);
                    info.width = u32_at(seg + 2).saturating_sub(u32_at(seg + 10));
                    info.height = u32_at(seg + 6).saturating_sub(u32_at(seg + 14));
                    info.tile_width = u32_at(seg + 18);
                    info.tile_height = u32_at(seg + 22);
                    info.components = u16_at(seg + 34);
                    info.bit_depth = (bytes[seg + 36] & 0x7F) + 1;
                }
                0xFF52 if length >= 12 => {
                    info.progression_order = bytes[seg + 1] as i16;
                    info.layers = u16_at(seg + 2);
                    info.decomposition_levels = bytes[seg + 5];
                    info.code_block_width =
                        1u32.checked_shl((bytes[seg + 6] & 0x0F) as u32 + 2).unwrap_or(0);
                    info.code_block_height =
                        1u32.checked_shl((bytes[seg + 7] & 0x0F) as u32 + 2).unwrap_or(0);
                }
                0xFF5C if length >= 3 => {
                    info.guard_bits = bytes[seg] >> 5;
                }
                0xFF55 => info.has_tlm = true,
                0xFF5F => info.has_poc = true,
                _ => {}
            }
            pos += 2 + length;
        }

        // Tile parts: SOT(FF90) Lsot(2) Isot(2) Psot(4) TPsot(1) TNsot(1)
        while pos + 12 <= bytes.len() && u16_at(pos) == 0xFF90 {
            info.tile_parts += 1;
            let psot = u32_at(pos + 6) as usize;
            if psot == 0 {
                break;
            }
            pos = pos.saturating_add(psot);
        }

        Some(info)
    }
}

#[derive(Debug, Error)]
pub enum MxfEssenceError {
    #[error("I/O error reading MXF: {0}")]
    Io(#[from] std::io::Error),
    #[error("Not an MXF file (missing SMPTE header partition pack)")]
    NotMxf,
    #[error("MXF file is truncated or has invalid BER length")]
    Truncated,
}

const UL_PREFIX: [u8; 4] = [0x06, 0x0E, 0x2B, 0x34];
const ENCRYPTED_TRIPLET_KEY: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x04, 0x01, 0x07, 0x0D, 0x01, 0x03, 0x01, 0x02, 0x7E, 0x01, 0x00,
];

/// Decodes an MXF BER length field, returning `(length, header_bytes_consumed)`.
pub fn decode_ber_length(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    if first < 0x80 {
        return Some((first as u64, 1));
    }
    let count = (first & 0x7F) as usize;
    if count == 0 || count > 8 || bytes.len() <= count {
        return None;
    }
    let mut val = 0u64;
    for &b in &bytes[1..=count] {
        val = (val << 8) | b as u64;
    }
    Some((val, count + 1))
}

/// Inspects an MXF file in pure Rust (SMPTE ST 377-1 KLV scanner), extracting descriptor
/// metadata, MCA label presence, encryption state, frame byte ranges, and first J2K frame header.
pub fn inspect_mxf_essence(path: &Path) -> Result<MxfEssenceInfo, MxfEssenceError> {
    inspect_mxf_essence_impl(path, false)
}

/// Fast header-only MXF inspection: parses header partition metadata descriptors and stops at the
/// first essence element (O(1) disk seeks for multi-GB IMF/DCP tracks).
pub fn inspect_mxf_essence_header(path: &Path) -> Result<MxfEssenceInfo, MxfEssenceError> {
    inspect_mxf_essence_impl(path, true)
}

fn find_header_partition_offset(file: &mut File, file_size: u64) -> Result<u64, MxfEssenceError> {
    // SMPTE ST 377-1 allows up to 64 KiB of run-in bytes before the Header Partition Pack UL.
    const HEADER_PART_PREFIX: [u8; 14] = [
        0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x02,
    ];
    let probe_len = file_size.min(65_536) as usize;
    if probe_len < 16 {
        return Err(MxfEssenceError::NotMxf);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; probe_len];
    file.read_exact(&mut buf)?;
    buf.windows(HEADER_PART_PREFIX.len())
        .position(|w| w == HEADER_PART_PREFIX)
        .map(|p| p as u64)
        .ok_or(MxfEssenceError::NotMxf)
}

fn inspect_mxf_essence_impl(path: &Path, header_only: bool) -> Result<MxfEssenceInfo, MxfEssenceError> {
    let mut file = File::open(path)?;
    let file_size = file.metadata()?.len();

    let mut info = MxfEssenceInfo::default();
    let mut offset = find_header_partition_offset(&mut file, file_size)?;
    let mut saw_header_partition = false;
    let mut head_buf = [0u8; 25];

    while offset + 17 <= file_size {
        file.seek(SeekFrom::Start(offset))?;
        let to_read = (file_size - offset).min(25) as usize;
        file.read_exact(&mut head_buf[..to_read])?;

        let key = &head_buf[..16];
        if !key.starts_with(&UL_PREFIX) {
            return Err(MxfEssenceError::NotMxf);
        }
        let Some((length, len_size)) = decode_ber_length(&head_buf[16..to_read]) else {
            return Err(MxfEssenceError::Truncated);
        };
        let value_start = offset + 16 + len_size as u64;
        let Some(value_end) = value_start.checked_add(length) else {
            return Err(MxfEssenceError::Truncated);
        };
        if value_end > file_size {
            return Err(MxfEssenceError::Truncated);
        }

        if !saw_header_partition {
            // Header partition pack: 06.0e.2b.34.02.05.01.01.0d.01.02.01.01.02.xx
            if key[4] != 0x02 || key[5] != 0x05 || key[12] != 0x01 || key[13] != 0x02 {
                return Err(MxfEssenceError::NotMxf);
            }
            saw_header_partition = true;
        } else if key == ENCRYPTED_TRIPLET_KEY {
            info.is_encrypted = true;
            info.frame_ranges.push((value_start, value_end));
            if header_only {
                break;
            }
        } else if key[4] == 0x01
            && key[8] == 0x0D
            && key[9] == 0x01
            && key[10] == 0x03
            && key[11] == 0x01
            && (key[12] == 0x15 || key[12] == 0x16)
        {
            // Generic Container essence element: 0x15 picture, 0x16 sound
            info.frame_ranges.push((value_start, value_end));
            if header_only {
                break;
            }
        } else if key[4] == 0x02 && key[5] == 0x53 && length < 1_000_000 {
            file.seek(SeekFrom::Start(value_start))?;
            let mut val = vec![0u8; length as usize];
            file.read_exact(&mut val)?;
            parse_local_set(key, &val, &mut info);
        }

        offset = value_end;
    }

    if !saw_header_partition {
        return Err(MxfEssenceError::NotMxf);
    }

    if info.stored_width.is_some() {
        info.kind = MxfEssenceKind::Picture;
    } else if info.audio_sample_rate.is_some() || info.channel_count.is_some() {
        info.kind = MxfEssenceKind::Sound;
    }

    // Parse first J2K frame main header if unencrypted picture essence exists
    if info.kind == MxfEssenceKind::Picture
        && !info.is_encrypted
        && let Some(&(start, end)) = info.frame_ranges.first()
    {
        // DCI 24fps maximum JPEG2000 frame is ~1.302 MB; read up to 2 MiB so all SOT tile-parts are walked.
        let read_len = end.saturating_sub(start).min(2 * 1024 * 1024) as usize;
        if read_len >= 64 {
            file.seek(SeekFrom::Start(start))?;
            let mut frame_head = vec![0u8; read_len];
            if file.read_exact(&mut frame_head).is_ok() {
                info.first_j2k_frame = J2kCodestreamInfo::parse(&frame_head);
            }
        }
    }

    Ok(info)
}

fn parse_local_set(key: &[u8], value: &[u8], info: &mut MxfEssenceInfo) {
    let set_type = if key[13] == 0x01 { key[14] } else { 0 };
    // 0x6B AudioChannelLabel, 0x6C SoundfieldGroupLabel, 0x6D GroupOfSoundfieldGroupsLabel
    if matches!(set_type, 0x6B..=0x6D) {
        info.has_mca_labels = true;
    }

    let mut tags: HashMap<u16, &[u8]> = HashMap::new();
    let mut idx = 0usize;
    while idx + 4 <= value.len() {
        let tag = u16::from_be_bytes([value[idx], value[idx + 1]]);
        let len = u16::from_be_bytes([value[idx + 2], value[idx + 3]]) as usize;
        let start = idx + 4;
        if start + len > value.len() {
            break;
        }
        tags.insert(tag, &value[start..start + len]);
        idx = start + len;
    }

    // Source Package (0x37): Top-Level File Package PackageUID UMID (last 16 bytes = AssetUUID).
    // Preserve the first Source Package UUID so lower-level tape/physical packages don't overwrite it.
    if set_type == 0x37
        && info.asset_uuid.is_none()
        && let Some(umid) = tags.get(&0x4401)
        && umid.len() == 32
    {
        info.asset_uuid = Some(format_uuid_bytes(&umid[16..32]));
    }

    // File descriptors carry ContainerDuration (0x3002) and SampleRate/EditRate (0x3001)
    if tags.contains_key(&0x3002) || tags.contains_key(&0x3203) || tags.contains_key(&0x3D03) {
        if let Some(dur) = tags.get(&0x3002).and_then(|b| read_be_i64(b)) {
            info.container_duration = Some(dur);
        }
        if let Some(rate) = tags.get(&0x3001).and_then(|b| read_rational(b)) {
            info.edit_rate = Some(rate);
        }
    }

    if let Some(w) = tags.get(&0x3203).and_then(|b| read_be_u32(b)) {
        info.stored_width = Some(w);
    }
    if let Some(h) = tags.get(&0x3202).and_then(|b| read_be_u32(b)) {
        info.stored_height = Some(h);
    }
    if let Some((num, den)) = tags.get(&0x3D03).and_then(|b| read_rational(b))
        && den > 0
        && num > 0
    {
        info.audio_sample_rate = Some((num / den) as u32);
    }
    if let Some(ch) = tags.get(&0x3D07).and_then(|b| read_be_u32(b)) {
        info.channel_count = Some(ch);
    }
    if let Some(bits) = tags.get(&0x3D01).and_then(|b| read_be_u32(b)) {
        info.quantization_bits = Some(bits);
    }
}

fn read_be_i64(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | b as u64;
    }
    Some(v as i64)
}

fn read_be_u32(bytes: &[u8]) -> Option<u32> {
    let v = read_be_i64(bytes)?;
    u32::try_from(v).ok()
}

fn read_rational(bytes: &[u8]) -> Option<(i32, i32)> {
    if bytes.len() != 8 {
        return None;
    }
    let num = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let den = i32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    Some((num, den))
}

pub fn format_uuid_bytes(bytes: &[u8]) -> String {
    if bytes.len() != 16 {
        return String::new();
    }
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn find_pattern(haystack: &[u8], needle: &[u8], max_offset: usize) -> Option<usize> {
    if haystack.len() < needle.len() {
        return None;
    }
    let limit = (haystack.len() - needle.len()).min(max_offset);
    (0..=limit).find(|&i| &haystack[i..i + needle.len()] == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn klv(key: [u8; 16], val: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + 5 + val.len());
        out.extend_from_slice(&key);
        if val.len() < 0x80 {
            out.push(val.len() as u8);
        } else {
            out.push(0x84);
            out.extend_from_slice(&(val.len() as u32).to_be_bytes());
        }
        out.extend_from_slice(val);
        out
    }

    #[test]
    fn parses_synthetic_mxf_picture_essence_and_j2k_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.mxf");

        // Header partition pack UL
        let hdr_key = [
            0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x02,
            0x04, 0x00,
        ];
        // Picture descriptor local set (02.53 ... 01.28)
        let desc_key = [
            0x06, 0x0E, 0x2B, 0x34, 0x02, 0x53, 0x01, 0x01, 0x0D, 0x01, 0x01, 0x01, 0x01, 0x01,
            0x28, 0x00,
        ];
        let mut desc = Vec::new();
        // 0x3001 SampleRate = 24/1
        desc.extend_from_slice(&0x3001u16.to_be_bytes());
        desc.extend_from_slice(&8u16.to_be_bytes());
        desc.extend_from_slice(&24i32.to_be_bytes());
        desc.extend_from_slice(&1i32.to_be_bytes());
        // 0x3002 ContainerDuration = 1
        desc.extend_from_slice(&0x3002u16.to_be_bytes());
        desc.extend_from_slice(&8u16.to_be_bytes());
        desc.extend_from_slice(&1i64.to_be_bytes());
        // 0x3203 StoredWidth = 1998
        desc.extend_from_slice(&0x3203u16.to_be_bytes());
        desc.extend_from_slice(&4u16.to_be_bytes());
        desc.extend_from_slice(&1998u32.to_be_bytes());
        // 0x3202 StoredHeight = 1080
        desc.extend_from_slice(&0x3202u16.to_be_bytes());
        desc.extend_from_slice(&4u16.to_be_bytes());
        desc.extend_from_slice(&1080u32.to_be_bytes());

        // Synthetic J2K frame (SOC + SIZ + COD + SOT)
        let mut j2k = Vec::new();
        j2k.extend_from_slice(&[0xFF, 0x4F]); // SOC
        j2k.extend_from_slice(&[0xFF, 0x51]); // SIZ
        j2k.extend_from_slice(&47u16.to_be_bytes()); // Lsiz (38 + 3*3 = 47)
        j2k.extend_from_slice(&3u16.to_be_bytes()); // Rsiz (Cinema 2K)
        j2k.extend_from_slice(&1998u32.to_be_bytes()); // Xsiz
        j2k.extend_from_slice(&1080u32.to_be_bytes()); // Ysiz
        j2k.extend_from_slice(&0u32.to_be_bytes()); // XOsiz
        j2k.extend_from_slice(&0u32.to_be_bytes()); // YOsiz
        j2k.extend_from_slice(&1998u32.to_be_bytes()); // XTsiz
        j2k.extend_from_slice(&1080u32.to_be_bytes()); // YTsiz
        j2k.extend_from_slice(&0u32.to_be_bytes()); // XTOsiz
        j2k.extend_from_slice(&0u32.to_be_bytes()); // YTOsiz
        j2k.extend_from_slice(&3u16.to_be_bytes()); // Csiz = 3
        j2k.extend_from_slice(&[11, 1, 1, 11, 1, 1, 11, 1, 1]); // 12-bit unsigned x3
        // COD marker
        j2k.extend_from_slice(&[0xFF, 0x52]);
        j2k.extend_from_slice(&12u16.to_be_bytes());
        j2k.extend_from_slice(&[0, 4, 0, 1, 0, 5, 3, 3, 0, 0]); // CPRL=4, layers=1, decomp=5, cb=32x32
        // SOT marker
        j2k.extend_from_slice(&[0xFF, 0x90, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x00, 0x01]);

        let pic_key = [
            0x06, 0x0E, 0x2B, 0x34, 0x01, 0x02, 0x01, 0x01, 0x0D, 0x01, 0x03, 0x01, 0x15, 0x01,
            0x08, 0x01,
        ];

        let mut bytes = Vec::new();
        bytes.extend_from_slice(&klv(hdr_key, &[0u8; 88]));
        bytes.extend_from_slice(&klv(desc_key, &desc));
        bytes.extend_from_slice(&klv(pic_key, &j2k));
        std::fs::write(&path, &bytes).unwrap();

        let info = inspect_mxf_essence(&path).unwrap();
        assert_eq!(info.kind, MxfEssenceKind::Picture);
        assert_eq!(info.stored_width, Some(1998));
        assert_eq!(info.stored_height, Some(1080));
        assert_eq!(info.edit_rate, Some((24, 1)));
        assert_eq!(info.frame_count(), 1);
        let j = info.first_j2k_frame.expect("parsed j2k");
        assert_eq!(j.width, 1998);
        assert_eq!(j.height, 1080);
        assert_eq!(j.components, 3);
        assert_eq!(j.bit_depth, 12);
        assert_eq!(j.progression_order, J2kCodestreamInfo::PROGRESSION_CPRL);
        assert_eq!(j.tile_parts, 1);
    }
}

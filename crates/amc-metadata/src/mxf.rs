use crate::c2pa::{C2paData, parse_c2pa_manifest_store};
use crate::camera::CameraMetadata;
use crate::error::{MetadataError, Result};
use crate::mp4::{NativeAudioTrack, NativeVideoTrack, apply_video_fourcc_defaults};
use crate::nrt::parse_sony_nrt_xml;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// SMPTE ST 377-1 Partition Pack key prefix (byte 13: 0x02 Header, 0x03 Body, 0x04 Footer).
const PARTITION_PACK_PREFIX: [u8; 13] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01,
];

/// SMPTE ST 377-1 Header Metadata local-set key prefix (2-byte local tags).
const HEADER_METADATA_PREFIX: [u8; 13] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x53, 0x01, 0x01, 0x0D, 0x01, 0x01, 0x01, 0x01,
];

/// SMPTE Essence Element key prefix (body picture/sound/data payload).
const ESSENCE_ELEMENT_PREFIX: [u8; 12] = [
    0x06, 0x0E, 0x2B, 0x34, 0x01, 0x02, 0x01, 0x01, 0x0D, 0x01, 0x03, 0x01,
];

/// C2PA Manifest Store UL prefix in MXF.
const C2PA_UL_PREFIX: [u8; 13] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x53, 0x01, 0x01, 0x0D, 0x01, 0x03, 0x01, 0x20,
];

/// SMPTE ST 377-1 SubDescriptors (strong reference batch on a file descriptor).
const SUB_DESCRIPTORS_UL: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x09, 0x06, 0x01, 0x01, 0x04, 0x06, 0x10, 0x00, 0x00,
];
/// SMPTE ST 377-4 MCA label items.
const MCA_TAG_SYMBOL_UL: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x07, 0x01, 0x02, 0x00, 0x00, 0x00,
];
const MCA_TAG_NAME_UL: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x07, 0x01, 0x03, 0x00, 0x00, 0x00,
];
const MCA_LINK_ID_UL: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x07, 0x01, 0x05, 0x00, 0x00, 0x00,
];
const SOUNDFIELD_GROUP_LINK_ID_UL: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x07, 0x01, 0x06, 0x00, 0x00, 0x00,
];

const MAX_HEADER_SCAN_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LOCAL_SET_BYTES: u64 = 4 * 1024 * 1024;

/// Decoded SMPTE RP 224 / vendor essence coding label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MxfEssenceCoding {
    pub codec: String,
    pub long_name: String,
    pub profile: Option<String>,
}

/// Pure-Rust summary of an MXF (SMPTE ST 377-1) container parsed directly from Header/Footer
/// Partition KLV metadata without reading body essence frames.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MxfMetadata {
    pub operational_pattern: Option<String>,
    pub duration_secs: Option<f64>,
    pub edit_rate: Option<(u32, u32)>,
    pub start_timecode: Option<String>,
    pub video_tracks: Vec<NativeVideoTrack>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mca_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c2pa: Option<C2paData>,
    pub is_xocn: bool,
}

/// Kind of ST 377-4 MCA label sub-descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McaLabelKind {
    Channel,
    SoundfieldGroup,
    GroupOfSoundfieldGroups,
}

/// One parsed MCA label sub-descriptor.
#[derive(Debug, Clone)]
struct McaLabel {
    kind: McaLabelKind,
    symbol: Option<String>,
    name: Option<String>,
    link_id: Option<[u8; 16]>,
    soundfield_group_link_id: Option<[u8; 16]>,
}

impl McaLabel {
    /// `Name (Symbol)`, like Swift's MXF channel label rows.
    fn display(&self) -> Option<String> {
        match (self.name.as_deref(), self.symbol.as_deref()) {
            (Some(name), Some(symbol)) if name != symbol => Some(format!("{name} ({symbol})")),
            (Some(name), _) => Some(name.to_string()),
            (None, Some(symbol)) => Some(symbol.to_string()),
            (None, None) => None,
        }
    }
}

/// Per-file state for linking sound descriptors to their MCA labels.
#[derive(Debug, Default)]
struct McaScan {
    /// The current partition's Primer Pack: local tag → UL.
    primer: HashMap<u16, [u8; 16]>,
    labels: HashMap<[u8; 16], McaLabel>,
    /// Audio track index → its descriptor's SubDescriptors.
    track_subs: BTreeMap<usize, Vec<[u8; 16]>>,
}

impl McaScan {
    /// The UL a local tag stands for in this partition.
    fn ul(&self, tag: u16) -> Option<&[u8; 16]> {
        self.primer.get(&tag)
    }

    fn tag_is(&self, tag: u16, ul: &[u8; 16]) -> bool {
        // Ignore the registry version byte (7).
        self.ul(tag)
            .is_some_and(|u| u[..7] == ul[..7] && u[8..] == ul[8..])
    }

    /// Fills each audio track's MCA channel label and soundfield group.
    fn apply(&self, tracks: &mut [NativeAudioTrack]) {
        for (&idx, subs) in &self.track_subs {
            let Some(track) = tracks.get_mut(idx) else {
                continue;
            };
            let labels: Vec<&McaLabel> = subs.iter().filter_map(|u| self.labels.get(u)).collect();
            let channels: Vec<&McaLabel> = labels
                .iter()
                .copied()
                .filter(|l| l.kind == McaLabelKind::Channel)
                .collect();
            let channel_text: Vec<String> = channels.iter().filter_map(|l| l.display()).collect();
            if !channel_text.is_empty() {
                track.mca_label = Some(channel_text.join(", "));
            }
            let find_group = |link: &[u8; 16]| {
                self.labels
                    .values()
                    .find(|l| l.kind == McaLabelKind::SoundfieldGroup && l.link_id.as_ref() == Some(link))
            };
            let group = channels
                .iter()
                .find_map(|c| c.soundfield_group_link_id.as_ref().and_then(find_group))
                .or_else(|| {
                    labels
                        .iter()
                        .copied()
                        .find(|l| l.kind == McaLabelKind::SoundfieldGroup)
                });
            if let Some(text) = group.and_then(McaLabel::display) {
                track.mca_soundfield_group = Some(text);
            }
        }
    }
}

/// Decodes a 16-byte SMPTE RP 224 Picture or Sound Essence Coding Universal Label by registry
/// category (byte 9), compression (byte 11), and family/member (bytes 12–14), cross-checked
/// against FFmpeg's `mxf.c`, BBC `bmx`, and `SwiftMediaMetadata` 3.1.3.
pub fn decode_mxf_essence_coding_ul(ul: &[u8]) -> Option<MxfEssenceCoding> {
    if ul.len() < 16 {
        return None;
    }

    // ARRIRAW: urn:smpte:ul:060e2b34.0401010d.04010201.02010103
    if ul[8..16] == [0x04, 0x01, 0x02, 0x01, 0x02, 0x01, 0x01, 0x03] {
        return Some(MxfEssenceCoding {
            codec: "arriraw".into(),
            long_name: "ARRIRAW".into(),
            profile: None,
        });
    }

    // Sony X-OCN vendor-private UL: 060e2b34.0401.01xx.0e06.0401.02xx.xxxx
    if ul[0..6] == [0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01]
        && ul[8..13] == [0x0E, 0x06, 0x04, 0x01, 0x02]
    {
        let (long_name, profile) = match ul[15] {
            0x01 => ("Sony X-OCN LT", Some("LT")),
            0x02 => ("Sony X-OCN ST", Some("ST")),
            0x03 => ("Sony X-OCN XT", Some("XT")),
            _ => ("Sony X-OCN", None),
        };
        return Some(MxfEssenceCoding {
            codec: "xocn".into(),
            long_name: long_name.into(),
            profile: profile.map(str::to_string),
        });
    }

    if ul[8] != 0x04 || ul[10] != 0x02 {
        return None;
    }

    let category = ul[9];
    let compression = ul[11];
    let family = ul[12];
    let member = ul[13];
    let byte14 = ul[14];

    match (category, compression) {
        // Uncompressed Picture (ST 377-1 / ST 384)
        (0x01, 0x01) => {
            if family == 0x01 && member == 0x02 && byte14 == 0x02 && ul[15] == 0x01 {
                Some(MxfEssenceCoding {
                    codec: "v210".into(),
                    long_name: "Uncompressed 4:2:2 10-bit".into(),
                    profile: None,
                })
            } else {
                Some(MxfEssenceCoding {
                    codec: "rawvideo".into(),
                    long_name: "Uncompressed video".into(),
                    profile: None,
                })
            }
        }
        // Compressed Picture
        (0x01, 0x02) => decode_compressed_picture_ul(family, member, byte14),
        // Uncompressed Sound (ST 382 PCM / BWF / AES3)
        (0x02, 0x01) => {
            let (codec, long_name) = match (family, member) {
                (0x01, 0x01) => ("pcm_s16le", "PCM Uncompressed (Little-Endian)"),
                (0x01, 0x7F) => ("pcm_s24be", "PCM Uncompressed (Big-Endian)"),
                (0x02, _) => ("pcm_f32le", "PCM IEEE Float"),
                _ => ("pcm_s24le", "PCM Uncompressed"),
            };
            Some(MxfEssenceCoding {
                codec: codec.into(),
                long_name: long_name.into(),
                profile: None,
            })
        }
        // Compressed Sound
        (0x02, 0x02) => decode_compressed_sound_ul(family, member, byte14),
        _ => None,
    }
}

fn decode_compressed_picture_ul(family: u8, member: u8, byte14: u8) -> Option<MxfEssenceCoding> {
    match (family, member) {
        // MPEG-2 (RP 224 / ST 381-1): 01.01 MP@ML, 01.02 422P@ML (D-10), 01.03 MP@HL, 01.04 422P@HL (XDCAM HD422), 01.05 MP@H-14
        (0x01, 0x01) | (0x01, 0x03) | (0x01, 0x05) => Some(MxfEssenceCoding {
            codec: "mpeg2video".into(),
            long_name: "MPEG-2 Video".into(),
            profile: Some("Main".into()),
        }),
        (0x01, 0x02) | (0x01, 0x04) => Some(MxfEssenceCoding {
            codec: "mpeg2video".into(),
            long_name: "MPEG-2 Video".into(),
            profile: Some("4:2:2".into()),
        }),
        (0x01, 0x20) => Some(MxfEssenceCoding {
            codec: "mpeg4".into(),
            long_name: "MPEG-4 Visual".into(),
            profile: None,
        }),
        // AVC Long GOP (RP 2008, Sony XAVC Long / bmx / FFmpeg H.264 MXF)
        (0x01, 0x31) => {
            let profile = match byte14 {
                0x10 => Some("Baseline"),
                0x20 => Some("Main"),
                0x30 => Some("Extended"),
                0x40 => Some("High"),
                0x50 => Some("High 10"),
                0x60 => Some("High 4:2:2"),
                0x70 => Some("High 4:4:4 Predictive"),
                _ => None,
            };
            Some(MxfEssenceCoding {
                codec: "avc1".into(),
                long_name: "H.264 / AVC".into(),
                profile: profile.map(str::to_string),
            })
        }
        // AVC-Intra (ST 381-3 / RP 2008 / RP 2027)
        (0x01, 0x32) => {
            let profile = match byte14 & 0xF0 {
                0x20 => Some("High 10 Intra"),
                0x30 => Some("High 4:2:2 Intra"),
                0x40 => Some("High 4:4:4 Intra"),
                0x50 => Some("CAVLC 4:4:4 Intra"),
                _ => None,
            };
            Some(MxfEssenceCoding {
                codec: "avc1".into(),
                long_name: "H.264 / AVC".into(),
                profile: profile.map(str::to_string),
            })
        }
        // HEVC / H.265
        (0x01, 0x33) => Some(MxfEssenceCoding {
            codec: "hvc1".into(),
            long_name: "H.265 / HEVC".into(),
            profile: None,
        }),
        // DV / DVCPRO / DVCPRO HD (ST 383)
        (0x02, 0x01) | (0x02, 0x02) => Some(MxfEssenceCoding {
            codec: "dvvideo".into(),
            long_name: "DV".into(),
            profile: None,
        }),
        // JPEG 2000 (ST 422)
        (0x03, 0x01) => Some(MxfEssenceCoding {
            codec: "jpeg2000".into(),
            long_name: "JPEG 2000".into(),
            profile: None,
        }),
        // VC-3 / DNxHD / DNxHR (ST 2019-4)
        (0x03, 0x02) => Some(MxfEssenceCoding {
            codec: "dnxhd".into(),
            long_name: "VC-3 / DNxHD".into(),
            profile: None,
        }),
        // Apple ProRes (RDD 44)
        (0x03, 0x06) => {
            let codec = match byte14 {
                0x01 => "apco",
                0x02 => "apcs",
                0x03 => "apcn",
                0x04 => "apch",
                0x05 => "ap4h",
                0x06 => "ap4x",
                _ => "prores",
            };
            Some(MxfEssenceCoding {
                codec: codec.into(),
                long_name: "Apple ProRes".into(),
                profile: None,
            })
        }
        // DNxUncompressed (RDD 50)
        (0x03, 0x07) => Some(MxfEssenceCoding {
            codec: "dnxuc".into(),
            long_name: "DNxUncompressed".into(),
            profile: None,
        }),
        // FFV1 (RDD 48)
        (0x03, 0x09) => Some(MxfEssenceCoding {
            codec: "ffv1".into(),
            long_name: "FFV1".into(),
            profile: None,
        }),
        // VC-1 (RP 2025)
        (0x04, 0x01..=0x0A) => Some(MxfEssenceCoding {
            codec: "vc1".into(),
            long_name: "VC-1".into(),
            profile: None,
        }),
        // Legacy VC-3 / DNxHD / DNxHR labels (member encodes CID)
        (0x71, _) => {
            let profile = match member {
                0x24 => Some("DNXHR 444"),
                0x25 => Some("DNXHR HQX"),
                0x26 => Some("DNXHR HQ"),
                0x27 => Some("DNXHR SQ"),
                0x28 => Some("DNXHR LB"),
                _ => Some("DNxHD"),
            };
            Some(MxfEssenceCoding {
                codec: "dnxhd".into(),
                long_name: "VC-3 / DNxHD".into(),
                profile: profile.map(str::to_string),
            })
        }
        _ => None,
    }
}

fn decode_compressed_sound_ul(family: u8, member: u8, byte14: u8) -> Option<MxfEssenceCoding> {
    match (family, member, byte14) {
        (0x03, 0x01, 0x01) => Some(MxfEssenceCoding {
            codec: "pcm_alaw".into(),
            long_name: "A-law PCM".into(),
            profile: None,
        }),
        (0x03, 0x02, 0x01) => Some(MxfEssenceCoding {
            codec: "ac3".into(),
            long_name: "Dolby Digital (AC-3)".into(),
            profile: None,
        }),
        (0x03, 0x02, 0x05) => Some(MxfEssenceCoding {
            codec: "mp2".into(),
            long_name: "MPEG Audio".into(),
            profile: None,
        }),
        (0x03, 0x02, 0x1C) => Some(MxfEssenceCoding {
            codec: "dolby_e".into(),
            long_name: "Dolby E".into(),
            profile: None,
        }),
        (0x03, 0x03, _) | (0x04, 0x03, _) | (0x04, 0x04, _) => Some(MxfEssenceCoding {
            codec: "aac".into(),
            long_name: "AAC".into(),
            profile: None,
        }),
        _ => None,
    }
}

/// Decodes a 16-byte SMPTE Operational Pattern UL into a human-readable OP label (`OP1a`, `OP-Atom`, etc.).
pub fn decode_mxf_operational_pattern_ul(ul: &[u8]) -> Option<&'static str> {
    if ul.len() < 16 {
        return None;
    }
    // OP UL: 06 0E 2B 34 04 01 01 xx 0D 01 02 01 <item_complexity> <package_complexity> ...
    if ul[0..6] != [0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01] || ul[8..12] != [0x0D, 0x01, 0x02, 0x01] {
        return None;
    }
    match (ul[12], ul[13]) {
        (0x01, 0x01) => Some("OP1a"),
        (0x01, 0x02) => Some("OP1b"),
        (0x01, 0x03) => Some("OP1c"),
        (0x02, 0x01) => Some("OP2a"),
        (0x02, 0x02) => Some("OP2b"),
        (0x02, 0x03) => Some("OP2c"),
        (0x03, 0x01) => Some("OP3a"),
        (0x03, 0x02) => Some("OP3b"),
        (0x03, 0x03) => Some("OP3c"),
        (0x10, _) => Some("OP-Atom"),
        _ => None,
    }
}

/// Reads SMPTE ST 377-1 MXF metadata directly from disk in constant memory, skipping essence
/// payloads and jumping directly to the Footer Partition when the Header Partition is open/incomplete.
pub fn read_mxf_metadata(path: &Path) -> Result<MxfMetadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut meta = MxfMetadata::default();

    // Locate first Partition Pack (allow optional run-in up to 64 KiB per SMPTE ST 377-1).
    let Some(header_pos) = find_partition_pack_offset(&mut file, file_len)? else {
        return Err(MetadataError::InvalidContainer(
            "Missing MXF Partition Pack".into(),
        ));
    };

    let mut seen_picture_uids: Vec<[u8; 16]> = Vec::new();
    let mut seen_sound_uids: Vec<[u8; 16]> = Vec::new();
    let mut mca = McaScan::default();

    let footer_offset = scan_partition_metadata(
        &mut file,
        header_pos,
        file_len,
        &mut meta,
        &mut seen_picture_uids,
        &mut seen_sound_uids,
        &mut mca,
        false,
    )?;

    // If Header Partition was open/incomplete (missing duration or descriptors), jump straight to
    // FooterPartition without reading body essence. When the Header Partition Pack left
    // `FooterPartition == 0` (common on open-header live/camera/FFmpeg MXFs), fall back to the
    // Random Index Pack (RIP) at EOF to locate the final partition offset.
    let needs_footer = meta.duration_secs.is_none()
        || (meta.video_tracks.is_empty() && meta.audio_tracks.is_empty());
    if needs_footer {
        let resolved_footer_rel = footer_offset
            .filter(|&rel| rel > 0)
            .or_else(|| find_footer_offset_from_rip(&mut file, file_len, header_pos).ok().flatten());
        if let Some(footer_rel) = resolved_footer_rel
            && footer_rel > 0
        {
            let footer_abs = header_pos.saturating_add(footer_rel);
            if footer_abs > header_pos && footer_abs < file_len {
                let _ = scan_partition_metadata(
                    &mut file,
                    footer_abs,
                    file_len,
                    &mut meta,
                    &mut seen_picture_uids,
                    &mut seen_sound_uids,
                    &mut mca,
                    true,
                );
            }
        }
    }

    mca.apply(&mut meta.audio_tracks);

    // Promote Sony X-OCN flag when codec UL or NRT camera metadata indicates X-OCN.
    meta.is_xocn = meta.video_tracks.iter().any(|v| v.codec == "xocn")
        || meta
            .camera
            .as_ref()
            .and_then(|c| c.recording_mode.as_deref())
            .is_some_and(|s| s.to_ascii_uppercase().contains("X-OCN"));

    Ok(meta)
}

/// Reads the SMPTE ST 377-1 Random Index Pack (RIP) at EOF to locate the final partition offset
/// relative to `header_pos` when the Header Partition Pack left `FooterPartition == 0`.
fn find_footer_offset_from_rip(
    file: &mut File,
    file_len: u64,
    header_pos: u64,
) -> Result<Option<u64>> {
    const RIP_UL: [u8; 16] = [
        0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x11, 0x01,
        0x00,
    ];
    if file_len < 24 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(file_len - 4))?;
    let mut len_buf = [0u8; 4];
    file.read_exact(&mut len_buf)?;
    let rip_len = u32::from_be_bytes(len_buf) as u64;
    // Reasonable RIP bounds: at least 16B UL + 1B BER + 4B overall length, capped at 1 MiB.
    if !(21..=(1024 * 1024)).contains(&rip_len) || rip_len > file_len {
        return Ok(None);
    }
    let rip_start = file_len - rip_len;
    file.seek(SeekFrom::Start(rip_start))?;
    let mut rip = vec![0u8; rip_len as usize];
    file.read_exact(&mut rip)?;
    if rip.len() < 21 || rip[..16] != RIP_UL {
        return Ok(None);
    }
    let (ber_len, val_len) = match decode_ber_slice(&rip[16..]) {
        Some(v) => v,
        None => return Ok(None),
    };
    let val_start = 16 + ber_len;
    let val_end = val_start.saturating_add(val_len as usize).min(rip.len());
    // RIP value consists of N × (BodySID: u32, ByteOffset: u64) entries followed by OverallLength: u32.
    if val_end < val_start + 4 {
        return Ok(None);
    }
    let entries_bytes = &rip[val_start..val_end - 4];
    if !entries_bytes.len().is_multiple_of(12) {
        return Ok(None);
    }
    let mut last_rel: Option<u64> = None;
    for chunk in entries_bytes.as_chunks::<12>().0 {
        let byte_offset = u64::from_be_bytes([
            chunk[4], chunk[5], chunk[6], chunk[7], chunk[8], chunk[9], chunk[10], chunk[11],
        ]);
        if byte_offset > 0 && header_pos.saturating_add(byte_offset) < file_len {
            last_rel = Some(byte_offset);
        }
    }
    Ok(last_rel)
}

fn decode_ber_slice(buf: &[u8]) -> Option<(usize, u64)> {
    let first = *buf.first()?;
    if first < 0x80 {
        Some((1, first as u64))
    } else {
        let n = (first & 0x7F) as usize;
        if n == 0 || n > 8 || buf.len() < 1 + n {
            return None;
        }
        let mut val = 0u64;
        for &b in &buf[1..1 + n] {
            val = (val << 8) | b as u64;
        }
        Some((1 + n, val))
    }
}

fn find_partition_pack_offset(file: &mut File, file_len: u64) -> Result<Option<u64>> {
    let probe_len = file_len.min(64 * 1024) as usize;
    if probe_len < 16 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; probe_len];
    file.read_exact(&mut buf)?;
    for i in 0..=buf.len().saturating_sub(16) {
        if buf[i..i + 13] == PARTITION_PACK_PREFIX && matches!(buf[i + 13], 0x02..=0x04) {
            return Ok(Some(i as u64));
        }
    }
    Ok(None)
}

/// Walks KLV packets in one MXF partition starting at `start_offset`, stopping when the next
/// partition pack or essence element begins. Returns the partition's `FooterPartition` offset
/// (relative to the header partition) when present.
#[allow(clippy::too_many_arguments)]
fn scan_partition_metadata(
    file: &mut File,
    start_offset: u64,
    file_len: u64,
    meta: &mut MxfMetadata,
    seen_picture_uids: &mut Vec<[u8; 16]>,
    seen_sound_uids: &mut Vec<[u8; 16]>,
    mca: &mut McaScan,
    is_secondary_partition: bool,
) -> Result<Option<u64>> {
    mca.primer.clear();
    let mut pos = start_offset;
    let scan_end = start_offset
        .saturating_add(MAX_HEADER_SCAN_BYTES)
        .min(file_len);
    let mut footer_partition: Option<u64> = None;
    let mut pending_header_byte_count: Option<u64> = None;
    let mut header_meta_end: Option<u64> = None;
    let mut first_pack = true;
    let mut packets = 0usize;

    while pos + 17 <= scan_end && packets < 4096 {
        packets += 1;
        let Some((key, val_pos, val_len)) = read_klv_header(file, pos, file_len)? else {
            break;
        };
        let next_pos = val_pos.saturating_add(val_len);
        if next_pos <= pos || next_pos > file_len {
            break;
        }

        // Partition Pack
        if key[0..13] == PARTITION_PACK_PREFIX && matches!(key[13], 0x02..=0x04) {
            if !first_pack {
                break; // Reached the next partition
            }
            first_pack = false;
            if (80..=4096).contains(&val_len) {
                let pack = read_bytes(file, val_pos, val_len as usize)?;
                let fp = u64::from_be_bytes(pack[24..32].try_into().unwrap());
                if fp > 0 {
                    footer_partition = Some(fp);
                }
                // SMPTE ST 377-1 §7.1 Partition Pack:
                // [24..32] FooterPartition, [32..40] HeaderByteCount, [40..48] IndexByteCount.
                // HeaderByteCount begins at the first packet of Header Metadata (Primer Pack),
                // after any KAG-alignment KLVFill that follows the Partition Pack itself.
                let header_byte_count = u64::from_be_bytes(pack[32..40].try_into().unwrap());
                if header_byte_count > 0 {
                    pending_header_byte_count = Some(header_byte_count);
                }
                if meta.operational_pattern.is_none()
                    && let Some(op) = decode_mxf_operational_pattern_ul(&pack[64..80])
                {
                    meta.operational_pattern = Some(op.to_string());
                }
            }
            pos = next_pos;
            continue;
        }

        // Stop as soon as body essence elements start.
        if key[0..12] == ESSENCE_ELEMENT_PREFIX {
            break;
        }

        // SMPTE ST 377-1 KLVFill UL: 06.0e.2b.34.01.01.01.<ver>.03.01.02.10.01.00.00.00
        let is_klv_fill = key[0..7] == [0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01]
            && key[8..13] == [0x03, 0x01, 0x02, 0x10, 0x01];
        if !is_klv_fill
            && let Some(hbc) = pending_header_byte_count.take()
        {
            header_meta_end = Some(pos.saturating_add(hbc).min(scan_end));
        }

        // Primer Pack: maps this partition's dynamic local tags to ULs.
        if key[0..13] == PARTITION_PACK_PREFIX
            && key[13] == 0x05
            && key[14] == 0x01
            && (8..=MAX_LOCAL_SET_BYTES).contains(&val_len)
        {
            let payload = read_bytes(file, val_pos, val_len as usize)?;
            parse_primer_pack(&payload, &mut mca.primer);
        }

        // Header Metadata local set (2-byte local tags)
        if key[0..13] == HEADER_METADATA_PREFIX && val_len <= MAX_LOCAL_SET_BYTES {
            let class_hi = key[13];
            let class_lo = key[14];
            if class_hi == 0x01 {
                let payload = read_bytes(file, val_pos, val_len as usize)?;
                match class_lo {
                    // Picture descriptors: GenericPicture(0x27), CDCI(0x28), RGBA(0x29), MPEGVideo(0x51)
                    0x27 | 0x28 | 0x29 | 0x51 => parse_picture_descriptor(
                        &payload,
                        meta,
                        seen_picture_uids,
                        is_secondary_partition,
                    ),
                    // Sound descriptors: GenericSound(0x42), AES3(0x47), WaveAudio(0x48)
                    0x42 | 0x47 | 0x48 => parse_sound_descriptor(
                        &payload,
                        meta,
                        seen_sound_uids,
                        mca,
                        is_secondary_partition,
                    ),
                    // Timecode Component (0x14)
                    0x14 => parse_timecode_component(&payload, meta),
                    // MCA Audio Labels: AudioChannelLabel(0x6A/0x6B), SoundfieldGroup(0x6C), GroupOfSoundfield(0x6D)
                    0x6A..=0x6D => parse_mca_label(&payload, class_lo, meta, mca),
                    _ => {}
                }
            }
        } else if key[0..13] == C2PA_UL_PREFIX && val_len <= 16 * 1024 * 1024 {
            let payload = read_bytes(file, val_pos, val_len as usize)?;
            let slice = find_subslice(&payload, b"jumb")
                .and_then(|j| j.checked_sub(4))
                .map(|off| &payload[off..])
                .unwrap_or(&payload);
            if let Ok(c2pa) = parse_c2pa_manifest_store(slice, "Embedded MXF")
                && !c2pa.manifests.is_empty()
            {
                meta.c2pa = Some(c2pa);
            }
        } else if (32..=2 * 1024 * 1024).contains(&val_len) && meta.camera.is_none() {
            // Check for embedded Sony NonRealTimeMeta XML dark metadata KLV
            let peek_len = (val_len as usize).min(256);
            if let Ok(peek) = read_bytes(file, val_pos, peek_len)
                && (find_subslice(&peek, b"NonRealTimeMeta").is_some()
                    || find_subslice(&peek, b"<?xml").is_some())
                && let Ok(full) = read_bytes(file, val_pos, val_len as usize)
                && let Ok(text) = std::str::from_utf8(&full)
                && let Some(cam) = parse_sony_nrt_xml(text)
            {
                meta.camera = Some(cam);
            }
        }

        pos = next_pos;
        if let Some(limit) = header_meta_end
            && pos >= limit
        {
            break;
        }
    }

    Ok(footer_partition)
}

fn read_klv_header(file: &mut File, offset: u64, file_len: u64) -> Result<Option<([u8; 16], u64, u64)>> {
    if offset + 17 > file_len {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut key = [0u8; 16];
    file.read_exact(&mut key)?;
    let mut first = [0u8; 1];
    file.read_exact(&mut first)?;
    let (val_len, len_bytes) = if (first[0] & 0x80) == 0 {
        (first[0] as u64, 1u64)
    } else {
        let count = (first[0] & 0x7F) as usize;
        if count == 0 || count > 8 || offset + 17 + count as u64 > file_len {
            return Ok(None);
        }
        let mut lb = [0u8; 8];
        file.read_exact(&mut lb[..count])?;
        let mut v = 0u64;
        for &b in &lb[..count] {
            v = (v << 8) | b as u64;
        }
        (v, 1 + count as u64)
    };
    Ok(Some((key, offset + 16 + len_bytes, val_len)))
}

fn read_bytes(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn iter_local_tags(data: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let tag = u16::from_be_bytes([data[pos], data[pos + 1]]);
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + len > data.len() {
            break;
        }
        out.push((tag, &data[pos..pos + len]));
        pos += len;
    }
    out
}

fn parse_picture_descriptor(
    data: &[u8],
    meta: &mut MxfMetadata,
    seen_uids: &mut Vec<[u8; 16]>,
    is_secondary_partition: bool,
) {
    let mut track = NativeVideoTrack::default();
    let mut instance_uid: Option<[u8; 16]> = None;
    let mut sample_rate: Option<(u32, u32)> = None;
    let mut container_duration: Option<u64> = None;
    let mut stored_w: Option<u32> = None;
    let mut stored_h: Option<u32> = None;
    let mut display_w: Option<u32> = None;
    let mut display_h: Option<u32> = None;
    let mut component_depth: Option<u32> = None;
    let mut alpha_sample_depth: Option<u32> = None;
    let mut frame_layout: Option<u8> = None;
    let mut field_dominance: Option<u8> = None;

    for (tag, val) in iter_local_tags(data) {
        match tag {
            0x3C0A if val.len() == 16 => {
                let mut uid = [0u8; 16];
                uid.copy_from_slice(val);
                instance_uid = Some(uid);
            }
            0x3001 if val.len() == 8 => {
                let num = u32::from_be_bytes([val[0], val[1], val[2], val[3]]);
                let den = u32::from_be_bytes([val[4], val[5], val[6], val[7]]);
                if num > 0 && den > 0 {
                    sample_rate = Some((num, den));
                }
            }
            0x3002 if val.len() == 8 => {
                let dur = i64::from_be_bytes(val.try_into().unwrap());
                if dur > 0 {
                    container_duration = Some(dur as u64);
                }
            }
            0x3201 if val.len() >= 16 => {
                if let Some(coding) = decode_mxf_essence_coding_ul(val) {
                    track.codec = coding.codec;
                    track.profile = coding.profile;
                }
            }
            0x3202 if val.len() == 4 => {
                let h = u32::from_be_bytes(val.try_into().unwrap());
                if h > 0 {
                    stored_h = Some(h);
                }
            }
            0x3203 if val.len() == 4 => {
                let w = u32::from_be_bytes(val.try_into().unwrap());
                if w > 0 {
                    stored_w = Some(w);
                }
            }
            0x3208 if val.len() == 4 => {
                let h = u32::from_be_bytes(val.try_into().unwrap());
                if h > 0 {
                    display_h = Some(h);
                }
            }
            0x3209 if val.len() == 4 => {
                let w = u32::from_be_bytes(val.try_into().unwrap());
                if w > 0 {
                    display_w = Some(w);
                }
            }
            0x320C if val.len() == 1 => {
                frame_layout = Some(val[0]);
            }
            0x3212 if val.len() == 1 => {
                field_dominance = Some(val[0]);
            }
            0x3210 if val.len() >= 16 => {
                track.color_transfer = mxf_transfer_ul_name(val).map(str::to_string);
            }
            0x3219 if val.len() >= 16 => {
                track.color_primaries = mxf_primaries_ul_name(val).map(str::to_string);
            }
            0x321A if val.len() >= 16 => {
                track.color_matrix = mxf_matrix_ul_name(val).map(str::to_string);
            }
            0x3301 if val.len() == 4 => {
                let bits = u32::from_be_bytes(val.try_into().unwrap());
                if (6..=16).contains(&bits) {
                    component_depth = Some(bits);
                }
            }
            0x3309 if val.len() == 4 => {
                alpha_sample_depth = Some(u32::from_be_bytes(val.try_into().unwrap()));
            }
            _ => {}
        }
    }

    track.width = display_w.or(stored_w);
    // SMPTE ST 377-1: FrameLayout == 1 (SeparateFields, standard for 1080i XDCAM/AVC-Intra)
    // stores single-field height (e.g. 540 for 1080i). Double it for frame height.
    let raw_height = display_h.or(stored_h);
    match frame_layout {
        Some(1) => {
            track.height = raw_height.map(|h| h.saturating_mul(2));
            track.is_interlaced = Some(true);
            track.field_order = Some(
                match field_dominance {
                    Some(2) => "bb",
                    _ => "tt",
                }
                .to_string(),
            );
        }
        Some(3) => {
            track.height = raw_height;
            track.is_interlaced = Some(true);
            track.field_order = Some(
                match field_dominance {
                    Some(2) => "bb",
                    _ => "tt",
                }
                .to_string(),
            );
        }
        Some(0 | 4) => {
            track.height = raw_height;
            track.is_interlaced = Some(false);
            track.field_order = Some("progressive".to_string());
        }
        _ => {
            track.height = raw_height;
        }
    }

    if let Some((num, den)) = sample_rate {
        let fps = num as f64 / den as f64;
        if fps.is_finite() && fps > 0.1 && fps <= 1000.0 {
            track.frame_rate = Some(fps);
            meta.edit_rate.get_or_insert((num, den));
        }
        if let Some(dur_frames) = container_duration {
            let secs = (dur_frames as f64 * den as f64) / num as f64;
            if secs.is_finite() && secs > 0.0 {
                track.duration_secs = Some(secs);
                if meta.duration_secs.is_none_or(|d| secs > d) {
                    meta.duration_secs = Some(secs);
                }
            }
        }
    }

    // ProRes in MXF uses MOV FourCC defaults (decode depth rather than ComponentDepth)
    // and resolves 4444 alpha from AlphaSampleDepth (SwiftMediaMetadata 3.1.3 parity).
    let is_prores = matches!(
        track.codec.as_str(),
        "apco" | "apcs" | "apcn" | "apch" | "ap4h" | "ap4x"
    );
    if is_prores {
        let sample_depth = match alpha_sample_depth {
            Some(d) if d > 0 => Some(32u16),
            Some(0) => Some(24u16),
            _ => None,
        };
        apply_video_fourcc_defaults(&mut track, sample_depth);
    } else if let Some(bits) = component_depth {
        track.bit_depth = Some(bits);
    }

    if !track.codec.is_empty() || track.width.is_some() {
        // Deduplicate by InstanceUID (0x3C0A) when present, or merge across Header/Footer
        // partitions when no InstanceUID was written.
        let existing_idx = if let Some(uid) = instance_uid {
            seen_uids.iter().position(|u| *u == uid)
        } else if is_secondary_partition && !meta.video_tracks.is_empty() {
            Some(0)
        } else {
            None
        };

        if let Some(idx) = existing_idx
            && let Some(existing) = meta.video_tracks.get_mut(idx)
        {
            if existing.codec.is_empty() && !track.codec.is_empty() {
                existing.codec = track.codec;
            }
            if existing.profile.is_none() {
                existing.profile = track.profile;
            }
            if existing.width.is_none() {
                existing.width = track.width;
                existing.height = track.height;
            }
            if existing.duration_secs.is_none() {
                existing.duration_secs = track.duration_secs;
            }
            if existing.frame_rate.is_none() {
                existing.frame_rate = track.frame_rate;
            }
            if existing.pixel_format.is_none() {
                existing.pixel_format = track.pixel_format;
            }
            if existing.bit_depth.is_none() {
                existing.bit_depth = track.bit_depth;
            }
            if existing.has_alpha.is_none() {
                existing.has_alpha = track.has_alpha;
            }
            if existing.color_primaries.is_none() {
                existing.color_primaries = track.color_primaries;
            }
            if existing.color_transfer.is_none() {
                existing.color_transfer = track.color_transfer;
            }
            if existing.color_matrix.is_none() {
                existing.color_matrix = track.color_matrix;
            }
            if existing.is_interlaced.is_none() {
                existing.is_interlaced = track.is_interlaced;
            }
            if existing.field_order.is_none() {
                existing.field_order = track.field_order;
            }
        } else {
            seen_uids.push(instance_uid.unwrap_or([0u8; 16]));
            meta.video_tracks.push(track);
        }
    }
}

fn parse_sound_descriptor(
    data: &[u8],
    meta: &mut MxfMetadata,
    seen_uids: &mut Vec<[u8; 16]>,
    mca: &mut McaScan,
    is_secondary_partition: bool,
) {
    let mut track = NativeAudioTrack::default();
    let mut instance_uid: Option<[u8; 16]> = None;
    let sub_descriptors: Vec<[u8; 16]> = iter_local_tags(data)
        .into_iter()
        .find(|(tag, _)| mca.tag_is(*tag, &SUB_DESCRIPTORS_UL))
        .map(|(_, val)| parse_uid_batch(val))
        .unwrap_or_default();
    let mut sample_rate: Option<(u32, u32)> = None;
    let mut container_duration: Option<u64> = None;

    for (tag, val) in iter_local_tags(data) {
        match tag {
            0x3C0A if val.len() == 16 => {
                let mut uid = [0u8; 16];
                uid.copy_from_slice(val);
                instance_uid = Some(uid);
            }
            0x3001 if val.len() == 8 => {
                let num = u32::from_be_bytes([val[0], val[1], val[2], val[3]]);
                let den = u32::from_be_bytes([val[4], val[5], val[6], val[7]]);
                if num > 0 && den > 0 {
                    sample_rate = Some((num, den));
                }
            }
            0x3002 if val.len() == 8 => {
                let dur = i64::from_be_bytes(val.try_into().unwrap());
                if dur > 0 {
                    container_duration = Some(dur as u64);
                }
            }
            0x3D03 if val.len() == 8 => {
                let num = u32::from_be_bytes([val[0], val[1], val[2], val[3]]);
                let den = u32::from_be_bytes([val[4], val[5], val[6], val[7]]);
                if num > 0 && den > 0 {
                    track.sample_rate = Some(num / den);
                }
            }
            0x3D07 if val.len() == 4 => {
                let ch = u32::from_be_bytes(val.try_into().unwrap());
                if ch > 0 {
                    track.channels = Some(ch);
                }
            }
            0x3D01 if val.len() == 4 => {
                let bits = u32::from_be_bytes(val.try_into().unwrap());
                if bits > 0 {
                    track.bit_depth = Some(bits);
                }
            }
            0x3D06 if val.len() >= 16 => {
                if let Some(coding) = decode_mxf_essence_coding_ul(val) {
                    track.codec = coding.codec;
                }
            }
            _ => {}
        }
    }

    // Refine bit-depth-agnostic SMPTE ST 382 uncompressed PCM essence ULs using QuantizationBits (0x3D01).
    if let Some(bits) = track.bit_depth {
        match track.codec.as_str() {
            "pcm_s16le" | "pcm_s24le" | "pcm_s32le" => {
                track.codec = match bits {
                    8 => "pcm_u8".into(),
                    16 => "pcm_s16le".into(),
                    24 => "pcm_s24le".into(),
                    32 => "pcm_s32le".into(),
                    _ => track.codec,
                };
            }
            "pcm_s16be" | "pcm_s24be" | "pcm_s32be" => {
                track.codec = match bits {
                    16 => "pcm_s16be".into(),
                    24 => "pcm_s24be".into(),
                    32 => "pcm_s32be".into(),
                    _ => track.codec,
                };
            }
            "pcm_f32le" | "pcm_f64le" => {
                track.codec = match bits {
                    32 => "pcm_f32le".into(),
                    64 => "pcm_f64le".into(),
                    _ => track.codec,
                };
            }
            _ => {}
        }
    }

    if track.codec.is_empty() && track.channels.is_some() {
        track.codec = match track.bit_depth {
            Some(8) => "pcm_u8".into(),
            Some(16) => "pcm_s16le".into(),
            Some(24) => "pcm_s24le".into(),
            Some(32) => "pcm_s32le".into(),
            _ => "pcm".into(),
        };
    }

    if let (Some((num, den)), Some(dur_units)) = (sample_rate, container_duration) {
        let secs = (dur_units as f64 * den as f64) / num as f64;
        if secs.is_finite() && secs > 0.0 && meta.duration_secs.is_none_or(|d| secs > d) {
            meta.duration_secs = Some(secs);
        }
    }

    if !track.codec.is_empty() || track.channels.is_some() {
        // Deduplicate by InstanceUID (0x3C0A) across Header and Footer partitions, while
        // preserving distinct mono/stereo tracks within the same partition (e.g., 8-track PCM).
        let existing_idx = if let Some(uid) = instance_uid {
            seen_uids.iter().position(|u| *u == uid)
        } else if is_secondary_partition {
            meta.audio_tracks.iter().position(|t| {
                t.codec == track.codec
                    && t.channels == track.channels
                    && t.sample_rate == track.sample_rate
                    && t.bit_depth == track.bit_depth
            })
        } else {
            None
        };

        let track_idx = existing_idx.unwrap_or(meta.audio_tracks.len());
        if !sub_descriptors.is_empty() {
            mca.track_subs.insert(track_idx, sub_descriptors);
        }
        if let Some(idx) = existing_idx
            && let Some(existing) = meta.audio_tracks.get_mut(idx)
        {
            if existing.codec.is_empty() {
                existing.codec = track.codec;
            }
            if existing.channels.is_none() {
                existing.channels = track.channels;
            }
            if existing.sample_rate.is_none() {
                existing.sample_rate = track.sample_rate;
            }
            if existing.bit_depth.is_none() {
                existing.bit_depth = track.bit_depth;
            }
        } else {
            seen_uids.push(instance_uid.unwrap_or([0u8; 16]));
            meta.audio_tracks.push(track);
        }
    }
}

fn parse_timecode_component(data: &[u8], meta: &mut MxfMetadata) {
    if meta.start_timecode.is_some() {
        return;
    }
    let mut start_frames: Option<u64> = None;
    let mut rounded_base: Option<u16> = None;
    let mut drop_frame = false;

    for (tag, val) in iter_local_tags(data) {
        match tag {
            0x1501 if val.len() == 8 => {
                let v = i64::from_be_bytes(val.try_into().unwrap());
                if v >= 0 {
                    start_frames = Some(v as u64);
                }
            }
            0x1502 if val.len() == 2 => {
                let base = u16::from_be_bytes([val[0], val[1]]);
                if base > 0 {
                    rounded_base = Some(base);
                }
            }
            0x1503 if val.len() == 1 => {
                drop_frame = val[0] != 0;
            }
            _ => {}
        }
    }

    if let (Some(frames), Some(base)) = (start_frames, rounded_base) {
        meta.start_timecode = Some(format_smpte_timecode(frames, base as u64, drop_frame));
    }
}

/// Formats a SMPTE frame counter as `HH:MM:SS:FF` (NDF) or `HH:MM:SS;FF` (SMPTE 12M drop-frame
/// for 30 / 60 fps timebases, dropping 2 or 4 frame numbers at the start of every minute except
/// every 10th minute).
fn format_smpte_timecode(frames: u64, base: u64, drop_frame: bool) -> String {
    let base = base.max(1);
    let drop_frames: u64 = if drop_frame {
        match base {
            30 => 2,
            60 => 4,
            _ => 0,
        }
    } else {
        0
    };

    let adjusted = if drop_frames > 0 {
        let frames_per_minute = base * 60 - drop_frames;
        let frames_per_10_min = base * 600 - drop_frames * 9;
        let d = frames / frames_per_10_min;
        let m = frames % frames_per_10_min;
        let extra_drops = if m >= drop_frames {
            drop_frames * 9 * d + drop_frames * ((m - drop_frames) / frames_per_minute)
        } else {
            drop_frames * 9 * d
        };
        frames.saturating_add(extra_drops)
    } else {
        frames
    };

    let ff = adjusted % base;
    let total_secs = adjusted / base;
    let ss = total_secs % 60;
    let mm = (total_secs / 60) % 60;
    let hh = (total_secs / 3600) % 24;
    let sep = if drop_frame { ';' } else { ':' };
    format!("{hh:02}:{mm:02}:{ss:02}{sep}{ff:02}")
}

fn parse_mca_label(data: &[u8], class_lo: u8, meta: &mut MxfMetadata, mca: &mut McaScan) {
    let kind = match class_lo {
        0x6C => McaLabelKind::SoundfieldGroup,
        0x6D => McaLabelKind::GroupOfSoundfieldGroups,
        _ => McaLabelKind::Channel,
    };
    let mut label = McaLabel {
        kind,
        symbol: None,
        name: None,
        link_id: None,
        soundfield_group_link_id: None,
    };
    let mut instance_uid: Option<[u8; 16]> = None;
    let uid = |val: &[u8]| -> Option<[u8; 16]> { val.try_into().ok() };
    for (tag, val) in iter_local_tags(data) {
        if tag == 0x3C0A {
            instance_uid = uid(val);
        } else if mca.tag_is(tag, &MCA_TAG_SYMBOL_UL) {
            label.symbol = Some(decode_utf16be_or_ascii(val)).filter(|t| !t.is_empty());
        } else if mca.tag_is(tag, &MCA_TAG_NAME_UL) {
            label.name = Some(decode_utf16be_or_ascii(val)).filter(|t| !t.is_empty());
        } else if mca.tag_is(tag, &MCA_LINK_ID_UL) {
            label.link_id = uid(val);
        } else if mca.tag_is(tag, &SOUNDFIELD_GROUP_LINK_ID_UL) {
            label.soundfield_group_link_id = uid(val);
        } else if mca.ul(tag).is_none() && matches!(tag, 0x3D0B | 0x0303 | 0x0304) && val.len() >= 2 {
            // Files without a usable Primer Pack: fall back to the common static tags.
            let text = decode_utf16be_or_ascii(val);
            if !text.is_empty() && !meta.mca_labels.contains(&text) {
                meta.mca_labels.push(text);
            }
        }
    }
    for text in [&label.symbol, &label.name].into_iter().flatten() {
        if !meta.mca_labels.contains(text) {
            meta.mca_labels.push(text.clone());
        }
    }
    if let Some(uid) = instance_uid {
        mca.labels.insert(uid, label);
    }
}

/// Primer Pack batch: `count: u32, item_len: u32`, then `(local tag: u16, UL: [u8; 16])` items.
fn parse_primer_pack(data: &[u8], primer: &mut HashMap<u16, [u8; 16]>) {
    let Some(header) = data.get(..8) else {
        return;
    };
    let count = u32::from_be_bytes(header[0..4].try_into().unwrap()) as usize;
    let item_len = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
    if item_len < 18 {
        return;
    }
    for item in data[8..].chunks_exact(item_len).take(count) {
        let tag = u16::from_be_bytes([item[0], item[1]]);
        let mut ul = [0u8; 16];
        ul.copy_from_slice(&item[2..18]);
        primer.insert(tag, ul);
    }
}

/// Strong/weak reference batch of 16-byte UIDs: `count: u32, item_len: u32`, then the items.
fn parse_uid_batch(data: &[u8]) -> Vec<[u8; 16]> {
    let Some(header) = data.get(..8) else {
        return Vec::new();
    };
    let count = u32::from_be_bytes(header[0..4].try_into().unwrap()) as usize;
    let item_len = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
    if item_len < 16 {
        return Vec::new();
    }
    data[8..]
        .chunks_exact(item_len)
        .take(count)
        .map(|item| item[..16].try_into().unwrap())
        .collect()
}

fn decode_utf16be_or_ascii(bytes: &[u8]) -> String {
    // SMPTE ST 377-4 UTF-16BE strings: even length and either start with NUL high byte
    // (Latin-1), contain NUL high bytes on even offsets, or contain invalid UTF-8 sequences
    // that decode cleanly as UTF-16BE (e.g., CJK / Cyrillic / Greek labels).
    let looks_utf16be = bytes.len() >= 2
        && bytes.len().is_multiple_of(2)
        && (bytes[0] == 0
            || bytes.as_chunks::<2>().0.iter().any(|c| c[0] == 0 && c[1] != 0)
            || std::str::from_utf8(bytes.split(|&b| b == 0).next().unwrap_or(bytes)).is_err());
    if looks_utf16be {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&units).trim().to_string()
    } else {
        let clean = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
        String::from_utf8_lossy(clean).trim().to_string()
    }
}

fn mxf_primaries_ul_name(ul: &[u8]) -> Option<&'static str> {
    // SMPTE RP 224 Color Primaries UL: 060e2b34.040101xx.04010101.03<enum>0000
    if ul.len() < 16
        || ul[0..6] != [0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01]
        || ul[8..13] != [0x04, 0x01, 0x01, 0x01, 0x03]
    {
        return None;
    }
    match ul[13] {
        0x01 => Some("smpte170m"),
        0x02 => Some("bt470bg"),
        0x03 => Some("bt709"),
        0x04 => Some("bt2020"),
        0x05 => Some("smpte428"),
        0x06 => Some("smpte431"),
        0x07 => Some("smpte432"),
        _ => None,
    }
}

fn mxf_transfer_ul_name(ul: &[u8]) -> Option<&'static str> {
    // SMPTE RP 224 Transfer Characteristic UL: 060e2b34.040101xx.04010101.01<enum>0000
    if ul.len() < 16
        || ul[0..6] != [0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01]
        || ul[8..13] != [0x04, 0x01, 0x01, 0x01, 0x01]
    {
        return None;
    }
    match ul[13] {
        0x01 => Some("gamma22"),
        0x02 => Some("bt709"),
        0x03 => Some("smpte240m"),
        0x06 => Some("linear"),
        0x08 => Some("gamma28"),
        0x09 => Some("bt2020-10"),
        0x0A => Some("smpte2084"),
        0x0B => Some("arib-std-b67"),
        0x0C => Some("iec61966-2-1"),
        _ => None,
    }
}

fn mxf_matrix_ul_name(ul: &[u8]) -> Option<&'static str> {
    // SMPTE RP 224 Coding Equations (Matrix) UL: 060e2b34.040101xx.04010101.02<enum>0000
    if ul.len() < 16
        || ul[0..6] != [0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01]
        || ul[8..13] != [0x04, 0x01, 0x01, 0x01, 0x02]
    {
        return None;
    }
    match ul[13] {
        0x01 => Some("bt470bg"),
        0x02 => Some("bt709"),
        0x03 => Some("smpte240m"),
        0x04 => Some("ycgco"),
        0x05 => Some("gbr"),
        0x06 => Some("bt2020nc"),
        0x07 => Some("bt2020c"),
        _ => None,
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_klv(buf: &mut Vec<u8>, key: &[u8; 16], val: &[u8]) {
        buf.extend_from_slice(key);
        let len = val.len();
        if len < 128 {
            buf.push(len as u8);
        } else {
            buf.push(0x84);
            buf.extend_from_slice(&(len as u32).to_be_bytes());
        }
        buf.extend_from_slice(val);
    }

    fn push_tag(buf: &mut Vec<u8>, tag: u16, val: &[u8]) {
        buf.extend_from_slice(&tag.to_be_bytes());
        buf.extend_from_slice(&(val.len() as u16).to_be_bytes());
        buf.extend_from_slice(val);
    }

    #[test]
    fn decodes_rp224_picture_and_sound_coding_uls_by_registry_category_and_family() {
        // AVC Long GOP High 4:2:2 (Sony XAVC Long / bmx H.264 MXF)
        let xavc_long = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0A, 0x04, 0x01, 0x02, 0x02, 0x01, 0x31,
            0x60, 0x01,
        ];
        let c = decode_mxf_essence_coding_ul(&xavc_long).unwrap();
        assert_eq!(c.codec, "avc1");
        assert_eq!(c.profile.as_deref(), Some("High 4:2:2"));

        // AVC-Intra 100 (High 4:2:2 Intra)
        let avci = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0A, 0x04, 0x01, 0x02, 0x02, 0x01, 0x32,
            0x31, 0x01,
        ];
        let c = decode_mxf_essence_coding_ul(&avci).unwrap();
        assert_eq!(c.codec, "avc1");
        assert_eq!(c.profile.as_deref(), Some("High 4:2:2 Intra"));

        // MPEG-2 422P@HL (XDCAM HD422)
        let xdcam = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x03, 0x04, 0x01, 0x02, 0x02, 0x01, 0x04,
            0x03, 0x00,
        ];
        let c = decode_mxf_essence_coding_ul(&xdcam).unwrap();
        assert_eq!(c.codec, "mpeg2video");
        assert_eq!(c.profile.as_deref(), Some("4:2:2"));

        // Apple ProRes 4444 (RDD 44)
        let prores4444 = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0D, 0x04, 0x01, 0x02, 0x02, 0x03, 0x06,
            0x05, 0x00,
        ];
        let c = decode_mxf_essence_coding_ul(&prores4444).unwrap();
        assert_eq!(c.codec, "ap4h");

        // DNxHR HQX (legacy VC-3 label)
        let dnxhr = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0A, 0x04, 0x01, 0x02, 0x02, 0x71, 0x25,
            0x00, 0x00,
        ];
        let c = decode_mxf_essence_coding_ul(&dnxhr).unwrap();
        assert_eq!(c.codec, "dnxhd");
        assert_eq!(c.profile.as_deref(), Some("DNXHR HQX"));

        // Sony X-OCN LT
        let xocn = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x06, 0x0E, 0x06, 0x04, 0x01, 0x02, 0x06,
            0x06, 0x01,
        ];
        let c = decode_mxf_essence_coding_ul(&xocn).unwrap();
        assert_eq!(c.codec, "xocn");
        assert_eq!(c.profile.as_deref(), Some("LT"));

        // AC-3 Sound
        let ac3 = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x01, 0x04, 0x02, 0x02, 0x02, 0x03, 0x02,
            0x01, 0x00,
        ];
        let c = decode_mxf_essence_coding_ul(&ac3).unwrap();
        assert_eq!(c.codec, "ac3");

        // PCM Sound (must not collide with picture)
        let pcm = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x01, 0x04, 0x02, 0x02, 0x01, 0x01, 0x01,
            0x00, 0x00,
        ];
        let c = decode_mxf_essence_coding_ul(&pcm).unwrap();
        assert_eq!(c.codec, "pcm_s16le");
    }

    #[test]
    fn parses_mxf_header_and_skips_body_to_footer_partition() {
        // Build an open Header Partition (no duration) + Body Essence + Footer Partition (with duration,
        // ProRes 4444 alpha descriptor, PCM sound descriptor, and Timecode Component).
        let op1a: [u8; 16] = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x01,
            0x09, 0x00,
        ];
        let mut header_key = [0u8; 16];
        header_key[..13].copy_from_slice(&PARTITION_PACK_PREFIX);
        header_key[13] = 0x02; // Header
        header_key[14] = 0x03; // Open and Incomplete

        let mut footer_key = [0u8; 16];
        footer_key[..13].copy_from_slice(&PARTITION_PACK_PREFIX);
        footer_key[13] = 0x04; // Footer
        footer_key[14] = 0x04; // Closed and Complete

        let mut essence_key = [0u8; 16];
        essence_key[..12].copy_from_slice(&ESSENCE_ELEMENT_PREFIX);
        essence_key[12..16].copy_from_slice(&[0x15, 0x01, 0x05, 0x01]);

        let build_pack = |footer_off: u64| {
            let mut p = vec![0u8; 88];
            p[24..32].copy_from_slice(&footer_off.to_be_bytes());
            p[64..80].copy_from_slice(&op1a);
            p
        };

        // Measure header + essence size to compute exact FooterPartition offset.
        let mut prefix = Vec::new();
        write_klv(&mut prefix, &header_key, &build_pack(0));
        write_klv(&mut prefix, &essence_key, &vec![0x55; 1024]);
        let footer_offset = prefix.len() as u64;

        let mut mxf = Vec::new();
        write_klv(&mut mxf, &header_key, &build_pack(footer_offset));
        write_klv(&mut mxf, &essence_key, &vec![0x55; 1024]);
        assert_eq!(mxf.len() as u64, footer_offset);

        // Footer partition pack + descriptors
        write_klv(&mut mxf, &footer_key, &build_pack(footer_offset));

        // Picture descriptor (CDCI 0x28): ProRes 4444 with AlphaSampleDepth=16 -> yuva444p12le
        let mut pic_key = [0u8; 16];
        pic_key[..13].copy_from_slice(&HEADER_METADATA_PREFIX);
        pic_key[13] = 0x01;
        pic_key[14] = 0x28;
        let prores4444_ul = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0D, 0x04, 0x01, 0x02, 0x02, 0x03, 0x06,
            0x05, 0x00,
        ];
        let mut pic_set = Vec::new();
        push_tag(&mut pic_set, 0x3001, &[0, 0, 0, 25, 0, 0, 0, 1]); // 25/1 fps
        push_tag(&mut pic_set, 0x3002, &250i64.to_be_bytes()); // 10.0 s
        push_tag(&mut pic_set, 0x3201, &prores4444_ul);
        push_tag(&mut pic_set, 0x3203, &1920u32.to_be_bytes());
        push_tag(&mut pic_set, 0x3202, &1080u32.to_be_bytes());
        push_tag(&mut pic_set, 0x3309, &16u32.to_be_bytes()); // AlphaSampleDepth = 16
        write_klv(&mut mxf, &pic_key, &pic_set);

        // Sound descriptor (WaveAudio 0x48)
        let mut snd_key = [0u8; 16];
        snd_key[..13].copy_from_slice(&HEADER_METADATA_PREFIX);
        snd_key[13] = 0x01;
        snd_key[14] = 0x48;
        let mut snd_set = Vec::new();
        push_tag(&mut snd_set, 0x3D03, &[0, 0, 0xBB, 0x80, 0, 0, 0, 1]); // 48000/1
        push_tag(&mut snd_set, 0x3D07, &2u32.to_be_bytes());
        push_tag(&mut snd_set, 0x3D01, &24u32.to_be_bytes());
        write_klv(&mut mxf, &snd_key, &snd_set);

        // Timecode Component (0x14): 01:00:00:00 @ 25 fps = 90000 frames
        let mut tc_key = [0u8; 16];
        tc_key[..13].copy_from_slice(&HEADER_METADATA_PREFIX);
        tc_key[13] = 0x01;
        tc_key[14] = 0x14;
        let mut tc_set = Vec::new();
        push_tag(&mut tc_set, 0x1501, &90_000i64.to_be_bytes());
        push_tag(&mut tc_set, 0x1502, &25u16.to_be_bytes());
        push_tag(&mut tc_set, 0x1503, &[0u8]);
        write_klv(&mut mxf, &tc_key, &tc_set);

        let tmp = std::env::temp_dir().join("amc_meta_mxf_footer_test.mxf");
        let mut f = File::create(&tmp).unwrap();
        f.write_all(&mxf).unwrap();
        drop(f);

        let parsed = read_mxf_metadata(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(parsed.operational_pattern.as_deref(), Some("OP1a"));
        assert!((parsed.duration_secs.unwrap() - 10.0).abs() < 1e-4);
        assert_eq!(parsed.start_timecode.as_deref(), Some("01:00:00:00"));
        assert_eq!(parsed.video_tracks.len(), 1);
        assert_eq!(parsed.video_tracks[0].codec, "ap4h");
        assert_eq!(parsed.video_tracks[0].profile.as_deref(), Some("4444"));
        assert_eq!(parsed.video_tracks[0].has_alpha, Some(true));
        assert_eq!(
            parsed.video_tracks[0].pixel_format.as_deref(),
            Some("yuva444p12le")
        );
        assert_eq!(parsed.video_tracks[0].bit_depth, Some(12));
        assert_eq!(parsed.audio_tracks.len(), 1);
        assert_eq!(parsed.audio_tracks[0].sample_rate, Some(48000));
        assert_eq!(parsed.audio_tracks[0].channels, Some(2));
        assert_eq!(parsed.audio_tracks[0].bit_depth, Some(24));
    }

    #[test]
    fn formats_smpte_12m_drop_frame_and_non_drop_frame_timecodes() {
        // Non-drop 25 fps
        assert_eq!(format_smpte_timecode(90_000, 25, false), "01:00:00:00");
        // Drop-frame 29.97 (base 30):
        // Frame 1799 is 00:00:59;29; frame 1800 skips ;00 and ;01 -> 00:01:00;02
        assert_eq!(format_smpte_timecode(1799, 30, true), "00:00:59;29");
        assert_eq!(format_smpte_timecode(1800, 30, true), "00:01:00;02");
        // 10-minute boundary does NOT drop frames: 17982 frames = 00:10:00;00
        assert_eq!(format_smpte_timecode(17_982, 30, true), "00:10:00;00");
        // 1 hour at 29.97 DF = 107892 frames = 01:00:00;00
        assert_eq!(format_smpte_timecode(107_892, 30, true), "01:00:00;00");
        // 59.94 DF (base 60): skips 4 frames at 1-minute mark
        assert_eq!(format_smpte_timecode(3600, 60, true), "00:01:00;04");
    }

    #[test]
    fn decodes_rp224_colorimetry_ul_byte_13_and_preserves_multi_mono_audio_tracks() {
        // SMPTE RP 224 BT.2020 primaries, PQ transfer, BT.2020nc matrix (enum in byte 13)
        let bt2020_prim = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0D, 0x04, 0x01, 0x01, 0x01, 0x03, 0x04,
            0x00, 0x00,
        ];
        let pq_trc = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0D, 0x04, 0x01, 0x01, 0x01, 0x01, 0x0A,
            0x00, 0x00,
        ];
        let bt2020_mat = [
            0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0D, 0x04, 0x01, 0x01, 0x01, 0x02, 0x06,
            0x00, 0x00,
        ];
        assert_eq!(mxf_primaries_ul_name(&bt2020_prim), Some("bt2020"));
        assert_eq!(mxf_transfer_ul_name(&pq_trc), Some("smpte2084"));
        assert_eq!(mxf_matrix_ul_name(&bt2020_mat), Some("bt2020nc"));

        // Verify 4 distinct mono PCM sound descriptors in the same partition are preserved
        let mut meta = MxfMetadata::default();
        let mut seen = Vec::new();
        for idx in 1u8..=4 {
            let mut set = Vec::new();
            let mut uid = [0u8; 16];
            uid[15] = idx;
            push_tag(&mut set, 0x3C0A, &uid);
            push_tag(&mut set, 0x3D03, &[0x00, 0x00, 0xBB, 0x80, 0, 0, 0, 1]);
            push_tag(&mut set, 0x3D07, &1u32.to_be_bytes());
            push_tag(&mut set, 0x3D01, &24u32.to_be_bytes());
            parse_sound_descriptor(&set, &mut meta, &mut seen, &mut McaScan::default(), false);
        }
        assert_eq!(meta.audio_tracks.len(), 4);
        // Re-scanning the same UID in a footer partition should deduplicate
        let mut dup = Vec::new();
        let mut uid1 = [0u8; 16];
        uid1[15] = 1;
        push_tag(&mut dup, 0x3C0A, &uid1);
        push_tag(&mut dup, 0x3D07, &1u32.to_be_bytes());
        parse_sound_descriptor(&dup, &mut meta, &mut seen, &mut McaScan::default(), true);
        assert_eq!(meta.audio_tracks.len(), 4);
    }

    #[test]
    fn doubles_separate_fields_height_for_interlaced_1080i_mxf() {
        let mut meta = MxfMetadata::default();
        let mut seen = Vec::new();
        let mut set = Vec::new();
        push_tag(&mut set, 0x3203, &1920u32.to_be_bytes()); // StoredWidth
        push_tag(&mut set, 0x3202, &540u32.to_be_bytes()); // StoredHeight (single field)
        push_tag(&mut set, 0x320C, &[1u8]); // FrameLayout = SeparateFields
        push_tag(&mut set, 0x3212, &[1u8]); // FieldDominance = Field 1 (TFF)
        parse_picture_descriptor(&set, &mut meta, &mut seen, false);

        assert_eq!(meta.video_tracks.len(), 1);
        assert_eq!(meta.video_tracks[0].width, Some(1920));
        assert_eq!(meta.video_tracks[0].height, Some(1080));
        assert_eq!(meta.video_tracks[0].is_interlaced, Some(true));
        assert_eq!(meta.video_tracks[0].field_order.as_deref(), Some("tt"));
    }

    #[test]
    fn uses_header_byte_count_not_index_byte_count_in_partition_pack() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("header_vs_index.mxf");

        // Build a valid Header Partition Pack where HeaderByteCount = 512 and IndexByteCount = 16
        // (smaller than the picture descriptor offset) to ensure we don't abort metadata scan early.
        let mut pack = vec![0u8; 88];
        pack[0..2].copy_from_slice(&1u16.to_be_bytes()); // MajorVersion
        pack[2..4].copy_from_slice(&3u16.to_be_bytes()); // MinorVersion
        pack[32..40].copy_from_slice(&512u64.to_be_bytes()); // HeaderByteCount
        pack[40..48].copy_from_slice(&16u64.to_be_bytes()); // IndexByteCount (smaller!)

        let mut pic_set = Vec::new();
        push_tag(&mut pic_set, 0x3203, &3840u32.to_be_bytes());
        push_tag(&mut pic_set, 0x3202, &2160u32.to_be_bytes());

        let mut buf = Vec::new();
        // Header Partition Pack key (Open/Complete = 0x02, 0x04, 0x00)
        buf.extend_from_slice(&PARTITION_PACK_PREFIX);
        buf.extend_from_slice(&[0x02, 0x04, 0x00]);
        buf.push(pack.len() as u8);
        buf.extend_from_slice(&pack);

        // Insert a 64-byte KLV filler before the Picture Descriptor so its position > IndexByteCount (16)
        buf.extend_from_slice(&[
            0x06, 0x0E, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x02, 0x03, 0x01, 0x02, 0x10, 0x01, 0x00,
            0x00, 0x00,
        ]);
        buf.push(64);
        buf.extend_from_slice(&[0u8; 64]);

        // CDCI Picture Descriptor local set
        buf.extend_from_slice(&HEADER_METADATA_PREFIX);
        buf.extend_from_slice(&[0x01, 0x28, 0x00]);
        buf.push(pic_set.len() as u8);
        buf.extend_from_slice(&pic_set);

        std::fs::write(&path, &buf).unwrap();
        let parsed = read_mxf_metadata(&path).unwrap();
        assert_eq!(parsed.video_tracks.len(), 1);
        assert_eq!(parsed.video_tracks[0].width, Some(3840));
        assert_eq!(parsed.video_tracks[0].height, Some(2160));
    }

    #[test]
    fn refines_st382_pcm_codec_by_quantization_bits() {
        let mut sound = Vec::new();
        push_tag(&mut sound, 0x3D07, &2u32.to_be_bytes()); // 2 channels
        push_tag(&mut sound, 0x3D01, &24u32.to_be_bytes()); // 24-bit QuantizationBits
        // Generic ST 382 Little-Endian Uncompressed PCM UL
        push_tag(
            &mut sound,
            0x3D06,
            &[
                0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x01, 0x04, 0x02, 0x02, 0x01, 0x01, 0x01,
                0x00, 0x00,
            ],
        );
        let mut meta = MxfMetadata::default();
        let mut seen = Vec::new();
        parse_sound_descriptor(&sound, &mut meta, &mut seen, &mut McaScan::default(), false);
        assert_eq!(meta.audio_tracks.len(), 1);
        assert_eq!(meta.audio_tracks[0].codec, "pcm_s24le");
        assert_eq!(meta.audio_tracks[0].bit_depth, Some(24));
    }

    #[test]
    fn open_header_mxf_with_zero_footer_offset_falls_back_to_rip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("open_rip.mxf");

        // Header Partition Pack with FooterPartition == 0 (open header, no descriptors).
        let mut header_pack = vec![0u8; 88];
        header_pack[0..2].copy_from_slice(&1u16.to_be_bytes());
        header_pack[2..4].copy_from_slice(&3u16.to_be_bytes());
        header_pack[32..40].copy_from_slice(&0u64.to_be_bytes()); // HeaderByteCount = 0

        let mut buf = Vec::new();
        buf.extend_from_slice(&PARTITION_PACK_PREFIX);
        buf.extend_from_slice(&[0x02, 0x01, 0x00]); // Open/Incomplete Header
        buf.push(header_pack.len() as u8);
        buf.extend_from_slice(&header_pack);

        // Simulated body filler
        buf.extend_from_slice(&[0u8; 64]);

        // Footer Partition Pack with Picture Descriptor
        let footer_offset = buf.len() as u64;
        let mut pic_set = Vec::new();
        push_tag(&mut pic_set, 0x3203, &1920u32.to_be_bytes());
        push_tag(&mut pic_set, 0x3202, &1080u32.to_be_bytes());

        let mut footer_pack = vec![0u8; 88];
        footer_pack[0..2].copy_from_slice(&1u16.to_be_bytes());
        footer_pack[2..4].copy_from_slice(&3u16.to_be_bytes());
        footer_pack[32..40].copy_from_slice(&((17 + pic_set.len()) as u64).to_be_bytes());

        buf.extend_from_slice(&PARTITION_PACK_PREFIX);
        buf.extend_from_slice(&[0x04, 0x04, 0x00]); // Closed/Complete Footer
        buf.push(footer_pack.len() as u8);
        buf.extend_from_slice(&footer_pack);

        buf.extend_from_slice(&HEADER_METADATA_PREFIX);
        buf.extend_from_slice(&[0x01, 0x28, 0x00]);
        buf.push(pic_set.len() as u8);
        buf.extend_from_slice(&pic_set);

        // Random Index Pack (RIP) pointing to header (0) and footer_offset.
        let mut rip_val = Vec::new();
        rip_val.extend_from_slice(&0u32.to_be_bytes());
        rip_val.extend_from_slice(&0u64.to_be_bytes());
        rip_val.extend_from_slice(&0u32.to_be_bytes());
        rip_val.extend_from_slice(&footer_offset.to_be_bytes());
        let overall_len = (16 + 1 + rip_val.len() + 4) as u32;
        rip_val.extend_from_slice(&overall_len.to_be_bytes());

        buf.extend_from_slice(&[
            0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x11,
            0x01, 0x00,
        ]);
        buf.push(rip_val.len() as u8);
        buf.extend_from_slice(&rip_val);

        std::fs::write(&path, &buf).unwrap();
        let parsed = read_mxf_metadata(&path).unwrap();
        assert_eq!(parsed.video_tracks.len(), 1);
        assert_eq!(parsed.video_tracks[0].width, Some(1920));
        assert_eq!(parsed.video_tracks[0].height, Some(1080));
    }

    #[test]
    fn links_mca_channel_labels_and_soundfield_groups_to_audio_tracks() {
        fn utf16(text: &str) -> Vec<u8> {
            text.encode_utf16().flat_map(u16::to_be_bytes).collect()
        }
        fn batch(uids: &[[u8; 16]]) -> Vec<u8> {
            let mut v = (uids.len() as u32).to_be_bytes().to_vec();
            v.extend_from_slice(&16u32.to_be_bytes());
            uids.iter().for_each(|u| v.extend_from_slice(u));
            v
        }
        // Primer Pack assigning dynamic tags like bmx does.
        let mut primer_val = 5u32.to_be_bytes().to_vec();
        primer_val.extend_from_slice(&18u32.to_be_bytes());
        for (tag, ul) in [
            (0xFF01u16, SUB_DESCRIPTORS_UL),
            (0xFF02, MCA_TAG_SYMBOL_UL),
            (0xFF03, MCA_TAG_NAME_UL),
            (0xFF04, MCA_LINK_ID_UL),
            (0xFF05, SOUNDFIELD_GROUP_LINK_ID_UL),
        ] {
            primer_val.extend_from_slice(&tag.to_be_bytes());
            primer_val.extend_from_slice(&ul);
        }
        let mut mca = McaScan::default();
        parse_primer_pack(&primer_val, &mut mca.primer);
        assert_eq!(mca.primer.len(), 5);

        let (left, right, group) = ([1u8; 16], [2u8; 16], [3u8; 16]);
        let (left_link, right_link, group_link) = ([11u8; 16], [12u8; 16], [13u8; 16]);
        let mut meta = MxfMetadata::default();
        let mut seen = Vec::new();
        for (uid, channel) in [([21u8; 16], left), ([22u8; 16], right)] {
            let mut sound = Vec::new();
            push_tag(&mut sound, 0x3C0A, &uid);
            push_tag(&mut sound, 0x3D07, &1u32.to_be_bytes());
            push_tag(&mut sound, 0x3D01, &24u32.to_be_bytes());
            push_tag(&mut sound, 0xFF01, &batch(&[channel, group]));
            parse_sound_descriptor(&sound, &mut meta, &mut seen, &mut mca, false);
        }
        for (uid, link, symbol, name, class) in [
            (left, left_link, "chL", "Left", 0x6B),
            (right, right_link, "chR", "Right", 0x6B),
            (group, group_link, "sgST", "Standard Stereo", 0x6C),
        ] {
            let mut set = Vec::new();
            push_tag(&mut set, 0x3C0A, &uid);
            push_tag(&mut set, 0xFF02, &utf16(symbol));
            push_tag(&mut set, 0xFF03, &utf16(name));
            push_tag(&mut set, 0xFF04, &link);
            if class == 0x6B {
                push_tag(&mut set, 0xFF05, &group_link);
            }
            parse_mca_label(&set, class, &mut meta, &mut mca);
        }
        mca.apply(&mut meta.audio_tracks);

        assert_eq!(meta.audio_tracks.len(), 2);
        assert_eq!(meta.audio_tracks[0].mca_label.as_deref(), Some("Left (chL)"));
        assert_eq!(meta.audio_tracks[1].mca_label.as_deref(), Some("Right (chR)"));
        for track in &meta.audio_tracks {
            assert_eq!(
                track.mca_soundfield_group.as_deref(),
                Some("Standard Stereo (sgST)")
            );
        }
        assert!(meta.mca_labels.contains(&"chL".to_string()));
    }
}

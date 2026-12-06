use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Standard SMPTE ST 377-4 / BBC bmx Multi-Channel Audio (MCA) soundfield groups
/// for broadcast MXF exports (`bmxtranswrap --track-mca-labels`), ported from
/// Swift `MCALabelsBuilder.swift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum McaStandardSoundfield {
    Mono,
    Stereo,
    Surround51,
    Surround71,
}

impl McaStandardSoundfield {
    pub const ALL: &'static [Self] = &[
        Self::Mono,
        Self::Stereo,
        Self::Surround51,
        Self::Surround71,
    ];

    pub fn channel_count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mono => "Mono (M)",
            Self::Stereo => "Stereo (L, R)",
            Self::Surround51 => "5.1 Surround (L, R, C, LFE, Ls, Rs)",
            Self::Surround71 => "7.1 Surround (L, R, C, LFE, Ls, Rs, Lss, Rss)",
        }
    }

    pub fn soundfield_symbol(self) -> &'static str {
        match self {
            Self::Mono => "sgM",
            Self::Stereo => "sgST",
            Self::Surround51 => "sg51",
            Self::Surround71 => "sg71DS",
        }
    }

    pub fn channel_symbols(self) -> &'static [&'static str] {
        match self {
            Self::Mono => &["chM1"],
            Self::Stereo => &["chL", "chR"],
            Self::Surround51 => &["chL", "chR", "chC", "chLFE", "chLs", "chRs"],
            Self::Surround71 => &[
                "chL", "chR", "chC", "chLFE", "chLs", "chRs", "chLss", "chRss",
            ],
        }
    }

    /// Infers a standard soundfield from an FFmpeg channel layout string & channel count.
    pub fn from_layout(layout: Option<&str>, channels: usize) -> Option<Self> {
        let lower = layout.unwrap_or("").to_ascii_lowercase();
        if lower.contains("7.1") && channels == 8 {
            return Some(Self::Surround71);
        }
        if lower.contains("5.1") && channels == 6 {
            return Some(Self::Surround51);
        }
        if lower.contains("stereo") && channels == 2 {
            return Some(Self::Stereo);
        }
        if lower.contains("mono") && channels == 1 {
            return Some(Self::Mono);
        }
        match channels {
            1 => Some(Self::Mono),
            2 => Some(Self::Stereo),
            6 => Some(Self::Surround51),
            8 => Some(Self::Surround71),
            _ => None,
        }
    }
}

/// Per-input-stream descriptor used to generate `bmxtranswrap --track-mca-labels`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McaInputStream {
    pub channels: usize,
    pub channel_layout: Option<String>,
    pub explicit_soundfield: Option<McaStandardSoundfield>,
}

/// Builds the text file consumed by `bmxtranswrap --track-mca-labels` for broadcast MXF
/// exports (e.g. TV AVC-Intra MXF / XDCAM HD422).
///
/// Each mono output audio track receives its SMPTE ST 377-4 channel label and soundfield
/// group ID (`sg1`, `sg2`, ...). Tracks past `output_track_count` or streams whose channel
/// count cannot fit cleanly are skipped without emitting partial soundfield groups.
pub fn build_mca_labels_file(
    input_streams: &[McaInputStream],
    output_track_count: usize,
) -> Option<String> {
    if output_track_count == 0 || input_streams.is_empty() {
        return None;
    }

    let mut lines: Vec<String> = Vec::new();
    let mut output_track_index = 0usize;
    let mut soundfield_counter = 1usize;
    let mut emitted_any = false;

    for stream in input_streams {
        if output_track_index >= output_track_count {
            break;
        }
        let soundfield = stream.explicit_soundfield.or_else(|| {
            McaStandardSoundfield::from_layout(stream.channel_layout.as_deref(), stream.channels)
        });
        let Some(sf) = soundfield else {
            output_track_index += stream.channels;
            continue;
        };
        let symbols = sf.channel_symbols();
        if output_track_index + symbols.len() > output_track_count {
            output_track_index += stream.channels;
            continue;
        }

        let sg_id = format!("sg{soundfield_counter}");
        soundfield_counter += 1;

        for (ch_idx, ch_sym) in symbols.iter().enumerate() {
            if emitted_any {
                lines.push(String::new());
            }
            lines.push(output_track_index.to_string());
            lines.push((*ch_sym).to_string());
            if ch_idx == 0 {
                lines.push(format!("{}, id={sg_id}", sf.soundfield_symbol()));
            } else {
                lines.push(format!(
                    "{}, id={sg_id}, repeat=false",
                    sf.soundfield_symbol()
                ));
            }
            output_track_index += 1;
            emitted_any = true;
        }
    }

    if !emitted_any {
        return None;
    }
    let mut text = lines.join("\n");
    text.push('\n');
    Some(text)
}

/// Renumbers the MPEG-2 picture header `temporal_reference` values of the first GOP in a
/// frame-wrapped MXF file so they start from 0 (ported from Swift
/// `StreamCopyTimingFixes.swift` / `MXFMPEG2LeadingGOPRenumbering`).
///
/// When a Stream Copy start trim drops leading B-frames of an open MPEG-2 GOP, FFmpeg's
/// MXF muxer builds index temporal offsets from `temporal_reference`, causing decoders to
/// observe backwards timestamps. Renumbering the first GOP in-place fixes the index.
///
/// Returns `Ok(true)` when the file was patched, or `Ok(false)` when untouched (not MPEG-2
/// in MXF, or first GOP already starts at 0).
pub fn renumber_mxf_mpeg2_first_gop(path: &Path) -> std::io::Result<bool> {
    const MAX_PICTURE_ELEMENTS: usize = 1024;
    const MAX_ELEMENT_LEN: u64 = 64 * 1024 * 1024;
    const UL_PREFIX: [u8; 4] = [0x06, 0x0E, 0x2B, 0x34];

    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let file_size = file.metadata()?.len();

    let mut pictures: Vec<(u64, u16, u8)> = Vec::new();
    let mut gop_headers = 0usize;
    let mut picture_elements = 0usize;
    let mut offset = 0u64;
    let mut head = [0u8; 25];

    'scan: while offset + 17 <= file_size {
        file.seek(SeekFrom::Start(offset))?;
        let to_read = (file_size - offset).min(25) as usize;
        file.read_exact(&mut head[..to_read])?;

        if !head[..4].starts_with(&UL_PREFIX) {
            return Ok(false);
        }
        let (length, len_size) = if head[16] < 0x80 {
            (head[16] as u64, 1usize)
        } else {
            let count = (head[16] & 0x7F) as usize;
            if count == 0 || count > 8 || to_read < 17 + count {
                return Ok(false);
            }
            let mut v = 0u64;
            for &b in &head[17..17 + count] {
                v = (v << 8) | b as u64;
            }
            (v, 1 + count)
        };

        let value_offset = offset + 16 + len_size as u64;
        if length > file_size.saturating_sub(value_offset) {
            return Ok(false);
        }

        if is_mxf_picture_element(&head[..16]) {
            picture_elements += 1;
            if picture_elements > MAX_PICTURE_ELEMENTS || length > MAX_ELEMENT_LEN {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(value_offset))?;
            let mut value = vec![0u8; length as usize];
            file.read_exact(&mut value)?;

            // Only MPEG-2 starts its first picture with a sequence header (00 00 01 B3)
            if picture_elements == 1 && !value.starts_with(&[0x00, 0x00, 0x01, 0xB3]) {
                return Ok(false);
            }

            let mut idx = 0usize;
            while idx + 5 < value.len() {
                if value[idx] != 0 || value[idx + 1] != 0 || value[idx + 2] != 1 {
                    idx += 1;
                    continue;
                }
                match value[idx + 3] {
                    0xB8 => {
                        gop_headers += 1;
                        if gop_headers > 1 {
                            break 'scan;
                        }
                    }
                    0x00 if gop_headers == 1 => {
                        let reference =
                            ((value[idx + 4] as u16) << 2) | ((value[idx + 5] as u16) >> 6);
                        pictures.push((value_offset + (idx + 4) as u64, reference, value[idx + 5]));
                    }
                    _ => {}
                }
                idx += 3;
            }
            if gop_headers == 0 {
                return Ok(false);
            }
        }

        offset = value_offset + length;
    }

    let Some(min_ref) = pictures.iter().map(|p| p.1).min() else {
        return Ok(false);
    };
    if min_ref == 0 {
        return Ok(false);
    }

    for (pos, reference, trailing) in pictures {
        let new_ref = reference - min_ref;
        let b0 = (new_ref >> 2) as u8;
        let b1 = (((new_ref & 0x03) << 6) as u8) | (trailing & 0x3F);
        file.seek(SeekFrom::Start(pos))?;
        file.write_all(&[b0, b1])?;
    }
    file.flush()?;
    Ok(true)
}

/// Computes signed byte MXF index-table temporal offsets from decode-order presentation times
/// (ported from Swift `MXFIndexTemporalOffsets.temporalOffsets`).
pub fn compute_mxf_temporal_offsets(presentation_times: &[i64]) -> Option<Vec<i8>> {
    let mut display_order: Vec<usize> = (0..presentation_times.len()).collect();
    display_order.sort_by_key(|&i| (presentation_times[i], i));
    let mut offsets = Vec::with_capacity(display_order.len());
    for (display, stored) in display_order.into_iter().enumerate() {
        let diff = (stored as isize) - (display as isize);
        offsets.push(i8::try_from(diff).ok()?);
    }
    Some(offsets)
}

fn is_mxf_picture_element(key: &[u8]) -> bool {
    key.len() >= 16
        && key[4] == 0x01
        && key[5] == 0x02
        && key[6] == 0x01
        && key[8] == 0x0D
        && key[9] == 0x01
        && key[10] == 0x03
        && key[11] == 0x01
        && (key[12] == 0x15 || key[12] == 0x05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_bmx_mca_labels_for_stereo_and_51_tracks() {
        let streams = vec![
            McaInputStream {
                channels: 2,
                channel_layout: Some("stereo".into()),
                explicit_soundfield: None,
            },
            McaInputStream {
                channels: 6,
                channel_layout: Some("5.1(side)".into()),
                explicit_soundfield: None,
            },
        ];
        let text = build_mca_labels_file(&streams, 8).unwrap();
        assert!(text.contains("0\nchL\nsgST, id=sg1\n"));
        assert!(text.contains("1\nchR\nsgST, id=sg1, repeat=false\n"));
        assert!(text.contains("2\nchL\nsg51, id=sg2\n"));
        assert!(text.contains("7\nchRs\nsg51, id=sg2, repeat=false\n"));
    }

    #[test]
    fn renumbers_open_gop_mpeg2_temporal_references_in_mxf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trimmed_mpeg2.mxf");

        let pic_key = [
            0x06, 0x0E, 0x2B, 0x34, 0x01, 0x02, 0x01, 0x01, 0x0D, 0x01, 0x03, 0x01, 0x15, 0x01,
            0x05, 0x01,
        ];
        // MPEG-2 sequence header (00 00 01 B3 ...) + GOP header (00 00 01 B8 ...) +
        // Picture header with temporal_reference = 2 (open GOP with 2 dropped B-frames)
        let mut frame1 = vec![
            0x00, 0x00, 0x01, 0xB3, 0x78, 0x04, 0x38, 0x33, // seq header
            0x00, 0x00, 0x01, 0xB8, 0x00, 0x08, 0x00, 0x00, // GOP 1
            0x00, 0x00, 0x01, 0x00, 0x00, 0x8F, // picture: tref=2 (00000000_10), coding_type=1
        ];
        // Frame 2 in same GOP with temporal_reference = 3
        let frame2 = vec![
            0x00, 0x00, 0x01, 0x00, 0x00, 0xCF, // picture: tref=3 (00000000_11)
        ];

        let mut bytes = Vec::new();
        bytes.extend_from_slice(&pic_key);
        bytes.push(frame1.len() as u8);
        bytes.append(&mut frame1);
        bytes.extend_from_slice(&pic_key);
        bytes.push(frame2.len() as u8);
        bytes.extend_from_slice(&frame2);
        std::fs::write(&path, &bytes).unwrap();

        assert!(renumber_mxf_mpeg2_first_gop(&path).unwrap());
        // Second call should see min_ref == 0 and leave untouched
        assert!(!renumber_mxf_mpeg2_first_gop(&path).unwrap());
    }

    #[test]
    fn computes_mxf_temporal_offsets_for_b_frame_reordering() {
        // Decode order PTS: I(2), B(0), B(1), P(5), B(3), B(4)
        let offsets = compute_mxf_temporal_offsets(&[2, 0, 1, 5, 3, 4]).unwrap();
        assert_eq!(offsets, vec![1, 1, -2, 1, 1, -2]);
    }
}

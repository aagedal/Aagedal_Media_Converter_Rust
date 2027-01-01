use crate::error::{MetadataError, Result};
use crate::mp4::NativeAudioTrack;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_BLOCK_BYTES: u64 = 4 * 1024 * 1024;

/// Parsed native FLAC metadata (`STREAMINFO` + `VORBIS_COMMENT`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlacMetadata {
    pub duration_secs: Option<f64>,
    pub audio_tracks: Vec<NativeAudioTrack>,
    pub vendor: Option<String>,
    pub tags: BTreeMap<String, String>,
}

/// Parses FLAC metadata blocks directly from disk without decoding audio frames.
pub fn read_flac_metadata(path: &Path) -> Result<FlacMetadata> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 4 {
        return Err(MetadataError::InvalidContainer(
            "Truncated FLAC magic".into(),
        ));
    }

    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)?;
    if &magic != b"fLaC" {
        return Err(MetadataError::InvalidContainer("Not a FLAC stream".into()));
    }

    const MAX_FLAC_BLOCKS: usize = 16_384;
    let mut meta = FlacMetadata::default();
    let mut pos: u64 = 4;
    let mut blocks_seen = 0usize;

    while blocks_seen < MAX_FLAC_BLOCKS {
        blocks_seen += 1;
        if pos + 4 > file_len {
            break;
        }
        file.seek(SeekFrom::Start(pos))?;
        let mut bh = [0u8; 4];
        if file.read_exact(&mut bh).is_err() {
            break;
        }
        let is_last = (bh[0] & 0x80) != 0;
        let block_type = bh[0] & 0x7F;
        let block_len = ((bh[1] as u64) << 16) | ((bh[2] as u64) << 8) | (bh[3] as u64);
        let payload_start = pos + 4;
        if payload_start + block_len > file_len {
            break;
        }

        match block_type {
            // STREAMINFO (34 bytes)
            0 if block_len >= 34 => {
                let mut buf = [0u8; 34];
                if file.read_exact(&mut buf).is_ok() {
                    let sr = ((buf[10] as u32) << 12)
                        | ((buf[11] as u32) << 4)
                        | ((buf[12] as u32) >> 4);
                    let channels = (((buf[12] >> 1) & 0x07) + 1) as u32;
                    let bps = ((((buf[12] & 0x01) as u32) << 4) | ((buf[13] >> 4) as u32)) + 1;
                    let total_samples = (((buf[13] & 0x0F) as u64) << 32)
                        | ((buf[14] as u64) << 24)
                        | ((buf[15] as u64) << 16)
                        | ((buf[16] as u64) << 8)
                        | (buf[17] as u64);
                    if sr > 0 && total_samples > 0 {
                        meta.duration_secs = Some(total_samples as f64 / sr as f64);
                    }
                    meta.audio_tracks.push(NativeAudioTrack {
                        codec: "flac".to_string(),
                        channels: Some(channels),
                        channel_layout: None,
                        sample_rate: (sr > 0).then_some(sr),
                        bit_depth: Some(bps),
                        language: None,
                        title: None,
                        ..Default::default()
                    });
                }
            }
            // VORBIS_COMMENT
            4 if (8..=MAX_BLOCK_BYTES).contains(&block_len) => {
                let mut buf = vec![0u8; block_len as usize];
                if file.read_exact(&mut buf).is_ok() {
                    parse_vorbis_comment(&buf, &mut meta.vendor, &mut meta.tags);
                }
            }
            _ => {}
        }

        pos = payload_start + block_len;
        if is_last {
            break;
        }
    }

    Ok(meta)
}

fn parse_vorbis_comment(
    buf: &[u8],
    vendor: &mut Option<String>,
    tags: &mut BTreeMap<String, String>,
) {
    if buf.len() < 4 {
        return;
    }
    let vendor_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let mut off = 4usize;
    let Some(vendor_slice) = buf.get(off..).and_then(|s| s.get(..vendor_len)) else {
        return;
    };
    let v = String::from_utf8_lossy(vendor_slice).trim().to_string();
    if !v.is_empty() {
        *vendor = Some(v);
    }
    off = match off.checked_add(vendor_len) {
        Some(n) => n,
        None => return,
    };
    let Some(count_bytes) = buf.get(off..).and_then(|s| s.get(..4)) else {
        return;
    };
    let count = u32::from_le_bytes([
        count_bytes[0],
        count_bytes[1],
        count_bytes[2],
        count_bytes[3],
    ]) as usize;
    off = match off.checked_add(4) {
        Some(n) => n,
        None => return,
    };
    for _ in 0..count.min(1024) {
        let Some(len_bytes) = buf.get(off..).and_then(|s| s.get(..4)) else {
            break;
        };
        let len = u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]])
            as usize;
        off = match off.checked_add(4) {
            Some(n) => n,
            None => break,
        };
        let Some(comment_bytes) = buf.get(off..).and_then(|s| s.get(..len)) else {
            break;
        };
        let comment = String::from_utf8_lossy(comment_bytes);
        off = match off.checked_add(len) {
            Some(n) => n,
            None => break,
        };
        if let Some((k, v)) = comment.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if !key.is_empty() && !val.is_empty() {
                tags.insert(key, val);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flac_streaminfo_and_vorbis_comments() {
        let mut flac = b"fLaC".to_vec();

        // STREAMINFO block (not last, type 0, len 34)
        flac.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
        let mut si = [0u8; 34];
        // 96_000 Hz (20 bits), 2 channels (stored as 1), 24 bps (stored as 23), 480_000 samples (5.0s)
        let sr: u32 = 96_000;
        let ch: u32 = 2 - 1;
        let bps: u32 = 24 - 1;
        let samples: u64 = 480_000;
        si[10] = ((sr >> 12) & 0xFF) as u8;
        si[11] = ((sr >> 4) & 0xFF) as u8;
        si[12] = (((sr & 0x0F) << 4) | ((ch & 0x07) << 1) | ((bps >> 4) & 0x01)) as u8;
        si[13] = (((bps & 0x0F) as u8) << 4) | (((samples >> 32) & 0x0F) as u8);
        si[14] = ((samples >> 24) & 0xFF) as u8;
        si[15] = ((samples >> 16) & 0xFF) as u8;
        si[16] = ((samples >> 8) & 0xFF) as u8;
        si[17] = (samples & 0xFF) as u8;
        flac.extend_from_slice(&si);

        // VORBIS_COMMENT block (last, type 4)
        let mut vc = Vec::new();
        let vendor = b"reference libFLAC 1.4.3";
        vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        vc.extend_from_slice(vendor);
        vc.extend_from_slice(&2u32.to_le_bytes());
        let c1 = b"TITLE=Master Stereo Mix";
        vc.extend_from_slice(&(c1.len() as u32).to_le_bytes());
        vc.extend_from_slice(c1);
        let c2 = b"ARTIST=Aagedal Studio";
        vc.extend_from_slice(&(c2.len() as u32).to_le_bytes());
        vc.extend_from_slice(c2);

        let vc_len = vc.len() as u32;
        flac.extend_from_slice(&[
            0x80 | 4,
            ((vc_len >> 16) & 0xFF) as u8,
            ((vc_len >> 8) & 0xFF) as u8,
            (vc_len & 0xFF) as u8,
        ]);
        flac.extend_from_slice(&vc);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("master.flac");
        std::fs::write(&path, &flac).unwrap();

        let parsed = read_flac_metadata(&path).unwrap();
        assert!((parsed.duration_secs.unwrap() - 5.0).abs() < 1e-4);
        assert_eq!(parsed.audio_tracks.len(), 1);
        assert_eq!(parsed.audio_tracks[0].sample_rate, Some(96_000));
        assert_eq!(parsed.audio_tracks[0].channels, Some(2));
        assert_eq!(parsed.audio_tracks[0].bit_depth, Some(24));
        assert_eq!(
            parsed.tags.get("title").map(String::as_str),
            Some("Master Stereo Mix")
        );
        assert_eq!(
            parsed.tags.get("artist").map(String::as_str),
            Some("Aagedal Studio")
        );
    }
}

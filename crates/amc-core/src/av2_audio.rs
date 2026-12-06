//! Pure-Rust AV2 audio packetizers, timing restoration, memory budget policy, and SHA-256
//! hashing (ported from Swift `AV2AACParser.swift`, `AV2AudioPacketTiming.swift`, and
//! `AV2ResourcePolicy.swift`, plus an RFC 6716 / RFC 3533 Ogg Opus packetizer).

use crate::av2::{MatroskaAudioFrame, MatroskaAudioTrack, MatroskaAudioTrackInfo};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256 (zero external dependencies)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    const H0: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    pub fn new() -> Self {
        Self {
            state: Self::H0,
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(input.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while input.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&input[..64]);
            Self::compress(&mut self.state, &block);
            input = &input[64..];
        }
        if !input.is_empty() {
            self.buf[..input.len()].copy_from_slice(input);
            self.buf_len = input.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.state, &block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub fn finalize_hex(self) -> String {
        let digest = self.finalize();
        let mut s = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (&k_i, &w_i) in Self::K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k_i)
                .wrapping_add(w_i);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256Hasher::new();
    h.update(data);
    h.finalize_hex()
}

pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

// ---------------------------------------------------------------------------
// ADTS AAC-LC Parser (ported from Swift AV2AACParser.swift)
// ---------------------------------------------------------------------------

const AAC_SAMPLE_RATES: [f64; 13] = [
    96_000.0, 88_200.0, 64_000.0, 48_000.0, 44_100.0, 32_000.0, 24_000.0, 22_050.0, 16_000.0,
    12_000.0, 11_025.0, 8_000.0, 7_350.0,
];

#[derive(Debug, Clone, PartialEq)]
pub struct AacAdtsTrack {
    pub frames: Vec<Vec<u8>>,
    pub audio_specific_config: Vec<u8>,
    pub sample_rate: f64,
    pub channels: u32,
}

impl AacAdtsTrack {
    pub fn to_matroska_track(&self) -> MatroskaAudioTrack {
        MatroskaAudioTrack {
            info: MatroskaAudioTrackInfo {
                codec_id: "A_AAC".to_string(),
                codec_private: Some(self.audio_specific_config.clone()),
                sample_rate: self.sample_rate,
                channels: self.channels,
                codec_delay_ns: None,
                seek_pre_roll_ns: None,
            },
            frames: self
                .frames
                .iter()
                .map(|payload| MatroskaAudioFrame {
                    data: payload.clone(),
                    duration_samples: 1024,
                    presentation_timestamp_ms: None,
                    discard_padding_ns: 0,
                })
                .collect(),
        }
    }
}

pub fn aac_channel_count(configuration: u8) -> Option<u32> {
    match configuration {
        1..=6 => Some(configuration as u32),
        7 => Some(8),
        _ => None,
    }
}

/// Packetizes an ADTS AAC-LC stream into raw access units and builds MPEG-4
/// `AudioSpecificConfig` (including ISO/IEC 14496-3 Program Config Element when
/// `channel_configuration == 0`).
pub fn parse_aac_adts(bytes: &[u8]) -> Option<AacAdtsTrack> {
    let mut pos = 0usize;
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut config: Option<[u8; 3]> = None;
    let mut asc: Vec<u8> = Vec::new();
    let mut pce_bytes: Option<Vec<u8>> = None;
    let mut channels: u32 = 0;
    let mut sample_rate: f64 = 0.0;

    while pos < bytes.len() {
        if bytes.len() - pos < 7 {
            return None;
        }
        if bytes[pos] != 0xFF
            || (bytes[pos + 1] & 0xF6) != 0xF0
            || (bytes[pos + 6] & 0x03) != 0
        {
            return None;
        }
        let header_len = if (bytes[pos + 1] & 1) == 1 { 7 } else { 9 };
        let profile = bytes[pos + 2] >> 6;
        let rate_index = (bytes[pos + 2] >> 2) & 0x0F;
        let channel_cfg = ((bytes[pos + 2] & 1) << 2) | (bytes[pos + 3] >> 6);
        let frame_len = (((bytes[pos + 3] & 0x03) as usize) << 11)
            | ((bytes[pos + 4] as usize) << 3)
            | ((bytes[pos + 5] >> 5) as usize);

        if (rate_index as usize) >= AAC_SAMPLE_RATES.len()
            || frame_len <= header_len
            || frame_len > bytes.len() - pos
        {
            return None;
        }

        let current_cfg = [profile, rate_index, channel_cfg];
        if let Some(prev) = config {
            if prev != current_cfg {
                return None;
            }
        } else {
            let object_type = profile + 1;
            asc = vec![
                (object_type << 3) | (rate_index >> 1),
                ((rate_index & 1) << 7) | (channel_cfg << 3),
            ];
            sample_rate = AAC_SAMPLE_RATES[rate_index as usize];
            if channel_cfg != 0 {
                channels = aac_channel_count(channel_cfg)?;
            }
        }

        let mut payload = bytes[pos + header_len..pos + frame_len].to_vec();
        if channel_cfg == 0 {
            let starts_with_pce = (payload[0] >> 5) == 5;
            if config.is_none() && !starts_with_pce {
                return None;
            }
            if starts_with_pce {
                let (pce_data, pce_ch, consumed) =
                    read_program_config(&payload, profile, rate_index)?;
                if let Some(ref existing) = pce_bytes {
                    if existing != &pce_data {
                        return None;
                    }
                } else {
                    asc.extend_from_slice(&pce_data);
                    pce_bytes = Some(pce_data);
                    channels = pce_ch;
                }
                if consumed >= payload.len() {
                    return None;
                }
                payload.drain(..consumed);
            }
        }

        config = Some(current_cfg);
        frames.push(payload);
        pos += frame_len;
    }

    if frames.is_empty() || channels == 0 {
        return None;
    }
    Some(AacAdtsTrack {
        frames,
        audio_specific_config: asc,
        sample_rate,
        channels,
    })
}

struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn read(&mut self, width: usize) -> Option<usize> {
        if width > self.bytes.len() * 8 - self.pos {
            return None;
        }
        let mut value = 0usize;
        for _ in 0..width {
            let bit = ((self.bytes[self.pos / 8] >> (7 - (self.pos % 8))) & 1) as usize;
            value = (value << 1) | bit;
            self.pos += 1;
        }
        Some(value)
    }

    fn align(&mut self) -> Option<()> {
        let rem = (8 - (self.pos % 8)) % 8;
        self.read(rem)?;
        Some(())
    }
}

struct BitWriter {
    bytes: Vec<u8>,
    pos: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            pos: 0,
        }
    }

    fn append(&mut self, value: usize, width: usize) {
        for bit in (0..width).rev() {
            if self.pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let b = ((value >> bit) & 1) as u8;
            self.bytes[self.pos / 8] |= b << (7 - (self.pos % 8));
            self.pos += 1;
        }
    }

    fn align(&mut self) {
        let rem = (8 - (self.pos % 8)) % 8;
        self.append(0, rem);
    }
}

fn read_program_config(
    bytes: &[u8],
    profile: u8,
    rate_index: u8,
) -> Option<(Vec<u8>, u32, usize)> {
    let mut reader = BitReader { bytes, pos: 0 };
    let mut writer = BitWriter::new();
    if reader.read(3)? != 5 {
        return None;
    }
    let field = |w: usize, r: &mut BitReader<'_>, wr: &mut BitWriter| -> Option<usize> {
        let v = r.read(w)?;
        wr.append(v, w);
        Some(v)
    };

    field(4, &mut reader, &mut writer)?; // element instance tag
    if field(2, &mut reader, &mut writer)? != profile as usize
        || field(4, &mut reader, &mut writer)? != rate_index as usize
    {
        return None;
    }
    let front = field(4, &mut reader, &mut writer)?;
    let side = field(4, &mut reader, &mut writer)?;
    let back = field(4, &mut reader, &mut writer)?;
    let lfe = field(2, &mut reader, &mut writer)?;
    let assoc = field(3, &mut reader, &mut writer)?;
    let coupling = field(4, &mut reader, &mut writer)?;
    if field(1, &mut reader, &mut writer)? != 0 {
        field(4, &mut reader, &mut writer)?;
    }
    if field(1, &mut reader, &mut writer)? != 0 {
        field(4, &mut reader, &mut writer)?;
    }
    if field(1, &mut reader, &mut writer)? != 0 {
        field(3, &mut reader, &mut writer)?;
    }

    let mut channels = 0u32;
    let mut tags: HashSet<usize> = HashSet::new();
    for _ in 0..(front + side + back) {
        let pair = field(1, &mut reader, &mut writer)?;
        let tag = field(4, &mut reader, &mut writer)?;
        if !tags.insert(pair * 16 + tag) {
            return None;
        }
        channels += if pair == 1 { 2 } else { 1 };
    }
    for _ in 0..lfe {
        let tag = field(4, &mut reader, &mut writer)?;
        if !tags.insert(32 + tag) {
            return None;
        }
        channels += 1;
    }
    for _ in 0..assoc {
        field(4, &mut reader, &mut writer)?;
    }
    for _ in 0..coupling {
        field(5, &mut reader, &mut writer)?;
    }
    if channels == 0 {
        return None;
    }
    reader.align()?;
    writer.align();
    let comment_len = field(8, &mut reader, &mut writer)?;
    for _ in 0..comment_len {
        field(8, &mut reader, &mut writer)?;
    }
    Some((writer.bytes, channels, reader.pos / 8))
}

// ---------------------------------------------------------------------------
// Ogg Opus Parser (RFC 3533 + RFC 7845 + RFC 6716 TOC frame duration)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct OggOpusTrack {
    pub opus_head: Vec<u8>,
    pub channels: u32,
    pub pre_skip: u16,
    pub frames: Vec<(Vec<u8>, u32)>, // (payload, duration_samples_at_48khz)
}

impl OggOpusTrack {
    pub fn to_matroska_track(&self) -> MatroskaAudioTrack {
        let codec_delay_ns = ((self.pre_skip as i64) * 1_000_000_000) / 48_000;
        MatroskaAudioTrack {
            info: MatroskaAudioTrackInfo {
                codec_id: "A_OPUS".to_string(),
                codec_private: Some(self.opus_head.clone()),
                sample_rate: 48_000.0,
                channels: self.channels,
                codec_delay_ns: Some(codec_delay_ns),
                seek_pre_roll_ns: Some(80_000_000),
            },
            frames: self
                .frames
                .iter()
                .map(|(data, samples)| MatroskaAudioFrame {
                    data: data.clone(),
                    duration_samples: *samples,
                    presentation_timestamp_ms: None,
                    discard_padding_ns: 0,
                })
                .collect(),
        }
    }
}

/// Computes the total 48 kHz sample duration of an Opus packet from its RFC 6716 TOC header.
pub fn opus_packet_duration_samples(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let frame_samples: u32 = match config {
        0 | 4 | 8 | 12 | 14 => 480,      // 10 ms
        1 | 5 | 9 | 13 | 15 => 960,      // 20 ms
        2 | 6 | 10 => 1920,              // 40 ms
        3 | 7 | 11 => 2880,              // 60 ms
        16 | 20 | 24 | 28 => 120,        // 2.5 ms
        17 | 21 | 25 | 29 => 240,        // 5 ms
        18 | 22 | 26 | 30 => 480,        // 10 ms
        19 | 23 | 27 | 31 => 960,        // 20 ms
        _ => return None,
    };
    let frame_count: u32 = match toc & 0x03 {
        0 => 1,
        1 | 2 => 2,
        3 => {
            let count_byte = *packet.get(1)?;
            let m = (count_byte & 0x3F) as u32;
            if m == 0 {
                return None;
            }
            m
        }
        _ => unreachable!(),
    };
    let total = frame_samples.checked_mul(frame_count)?;
    // RFC 6716 limits a single Opus packet to at most 120 ms (5760 samples at 48 kHz).
    if total == 0 || total > 5760 {
        return None;
    }
    Some(total)
}

/// Parses a single-stream Ogg Opus file into `OpusHead` + Opus packets with 48 kHz durations.
pub fn parse_ogg_opus(bytes: &[u8]) -> Option<OggOpusTrack> {
    let mut pos = 0usize;
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut current_packet: Vec<u8> = Vec::new();
    let mut stream_serial: Option<u32> = None;

    while pos < bytes.len() {
        if bytes.len() - pos < 27 || &bytes[pos..pos + 4] != b"OggS" || bytes[pos + 4] != 0 {
            return None;
        }
        let header_type = bytes[pos + 5];
        let serial = u32::from_le_bytes([
            bytes[pos + 14],
            bytes[pos + 15],
            bytes[pos + 16],
            bytes[pos + 17],
        ]);
        if let Some(expected) = stream_serial {
            if serial != expected {
                // Skip foreign logical stream pages if chained/multiplexed.
                let nsegs = bytes[pos + 26] as usize;
                if bytes.len() - pos < 27 + nsegs {
                    return None;
                }
                let body_len: usize = bytes[pos + 27..pos + 27 + nsegs]
                    .iter()
                    .map(|&b| b as usize)
                    .sum();
                if bytes.len() - pos < 27 + nsegs + body_len {
                    return None;
                }
                pos += 27 + nsegs + body_len;
                continue;
            }
        } else {
            stream_serial = Some(serial);
        }

        let nsegs = bytes[pos + 26] as usize;
        if bytes.len() - pos < 27 + nsegs {
            return None;
        }
        let seg_table = &bytes[pos + 27..pos + 27 + nsegs];
        let mut body_pos = pos + 27 + nsegs;
        let body_len: usize = seg_table.iter().map(|&b| b as usize).sum();
        if body_pos + body_len > bytes.len() {
            return None;
        }

        if (header_type & 0x01) == 0 && !current_packet.is_empty() {
            // Unterminated previous packet on non-continued page -> malformed.
            return None;
        }

        for &seg_len in seg_table {
            let len = seg_len as usize;
            current_packet.extend_from_slice(&bytes[body_pos..body_pos + len]);
            body_pos += len;
            if seg_len < 255 {
                packets.push(std::mem::take(&mut current_packet));
            }
        }
        pos = body_pos;
    }

    if !current_packet.is_empty() || packets.len() < 3 {
        return None;
    }
    let opus_head = packets[0].clone();
    if opus_head.len() < 19 || &opus_head[..8] != b"OpusHead" {
        return None;
    }
    if packets[1].len() < 8 || &packets[1][..8] != b"OpusTags" {
        return None;
    }
    let channels = opus_head[9] as u32;
    if channels == 0 {
        return None;
    }
    let pre_skip = u16::from_le_bytes([opus_head[10], opus_head[11]]);

    let mut frames = Vec::with_capacity(packets.len() - 2);
    for pkt in packets.into_iter().skip(2) {
        if pkt.is_empty() {
            continue;
        }
        let samples = opus_packet_duration_samples(&pkt)?;
        frames.push((pkt, samples));
    }
    if frames.is_empty() {
        return None;
    }

    Some(OggOpusTrack {
        opus_head,
        channels,
        pre_skip,
        frames,
    })
}

// ---------------------------------------------------------------------------
// AV2 Audio Packet Timing & Matroska DiscardPadding (AV2AudioPacketTiming.swift)
// ---------------------------------------------------------------------------

/// Restores routed Matroska packet timestamps from an FFmpeg `framecrc` manifest and attaches
/// optional per-packet `DiscardPadding` values (in nanoseconds).
pub fn apply_audio_packet_timing(
    manifest: &str,
    track: &MatroskaAudioTrack,
    discard_padding_ns: Option<&[i64]>,
) -> Option<MatroskaAudioTrack> {
    if let Some(paddings) = discard_padding_ns
        && paddings.len() != track.frames.len()
    {
        return None;
    }
    let mut timebase: Option<f64> = None;
    let mut timestamps: Vec<i64> = Vec::with_capacity(track.frames.len());
    let codec_delay_ms = track.info.codec_delay_ns.unwrap_or(0) as f64 / 1_000_000.0;

    for raw_line in manifest.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#tb 0:") {
            let mut parts = rest.split('/');
            let num: f64 = parts.next()?.trim().parse().ok()?;
            let den: f64 = parts.next()?.trim().parse().ok()?;
            if parts.next().is_some()
                || !num.is_finite()
                || !den.is_finite()
                || num <= 0.0
                || den <= 0.0
            {
                return None;
            }
            timebase = Some(num / den);
        } else if !line.starts_with('#') {
            let fields: Vec<&str> = line.split(',').collect();
            if fields.len() < 6 || fields[0].trim() != "0" {
                return None;
            }
            let tb = timebase?;
            let pts: f64 = fields[2].trim().parse().ok()?;
            // Ties-to-even restores 0 ms when demux quantization reports -7 ms with 6.5 ms Opus delay.
            let ms = (pts * tb * 1000.0 + codec_delay_ms).round_ties_even();
            if !ms.is_finite() || !(-32_768.0..9e15).contains(&ms) {
                return None;
            }
            let ms_i64 = ms as i64;
            if let Some(&prev) = timestamps.last()
                && ms_i64 < prev
            {
                return None;
            }
            timestamps.push(ms_i64);
        }
    }

    if timestamps.len() != track.frames.len() || timestamps.is_empty() {
        return None;
    }

    let mut frames = Vec::with_capacity(track.frames.len());
    for (idx, (frame, ts)) in track.frames.iter().zip(timestamps).enumerate() {
        let padding = discard_padding_ns
            .map(|p| p[idx])
            .unwrap_or(frame.discard_padding_ns);
        let duration_ns = (frame.duration_samples as f64) * 1_000_000_000.0 / track.info.sample_rate;
        if padding < 0 || !duration_ns.is_finite() || (padding as f64) > duration_ns.round() {
            return None;
        }
        frames.push(MatroskaAudioFrame {
            data: frame.data.clone(),
            duration_samples: frame.duration_samples,
            presentation_timestamp_ms: Some(ts),
            discard_padding_ns: padding,
        });
    }

    Some(MatroskaAudioTrack {
        info: track.info.clone(),
        frames,
    })
}

/// Reads per-block `DiscardPadding` (EBML `0x75A2`) values for every audio track in an
/// un-laced Matroska file, returned in audio `TrackEntry` order.
pub fn extract_matroska_discard_padding(data: &[u8]) -> Option<Vec<Vec<i64>>> {
    let roots = ebml_elements(data, 0..data.len())?;
    let segments: Vec<_> = roots.into_iter().filter(|e| e.id == 0x1853_8067).collect();
    if segments.len() != 1 {
        return None;
    }
    let children = ebml_elements(data, segments[0].start..segments[0].end)?;

    let mut audio_tracks: Vec<u64> = Vec::new();
    for tracks_el in children.iter().filter(|e| e.id == 0x1654_AE6B) {
        for entry in ebml_elements(data, tracks_el.start..tracks_el.end)?
            .into_iter()
            .filter(|e| e.id == 0xAE)
        {
            let fields = ebml_elements(data, entry.start..entry.end)?;
            let track_type_el = fields.iter().find(|e| e.id == 0x83)?;
            let track_num_el = fields.iter().find(|e| e.id == 0xD7)?;
            if ebml_uint(data, track_type_el.start..track_type_el.end)? == 2 {
                let tn = ebml_uint(data, track_num_el.start..track_num_el.end)?;
                if tn == 0 || audio_tracks.contains(&tn) {
                    return None;
                }
                audio_tracks.push(tn);
            }
        }
    }
    if audio_tracks.is_empty() {
        return None;
    }

    let mut by_track: HashMap<u64, Vec<i64>> =
        audio_tracks.iter().map(|&tn| (tn, Vec::new())).collect();

    for cluster in children.iter().filter(|e| e.id == 0x1F43_B675) {
        for el in ebml_elements(data, cluster.start..cluster.end)? {
            let (block, padding) = match el.id {
                0xA3 => (el, 0i64),
                0xA0 => {
                    let group = ebml_elements(data, el.start..el.end)?;
                    let blocks: Vec<_> = group.iter().filter(|g| g.id == 0xA1).collect();
                    let paddings: Vec<_> = group.iter().filter(|g| g.id == 0x75A2).collect();
                    if blocks.len() != 1 || paddings.len() > 1 {
                        return None;
                    }
                    let pad = if let Some(p) = paddings.first() {
                        let v = ebml_sint(data, p.start..p.end)?;
                        if v < 0 {
                            return None;
                        }
                        v
                    } else {
                        0
                    };
                    (blocks[0].clone(), pad)
                }
                _ => continue,
            };

            let mut pos = block.start;
            let (track_num, _) = ebml_vint(data, &mut pos, block.end, false)?;
            if block.end.saturating_sub(pos) < 4 {
                return None;
            }
            if let Some(vec) = by_track.get_mut(&track_num) {
                // Reject laced blocks (bits 1..2 of flags byte at pos + 2).
                if (data[pos + 2] & 0x06) != 0 {
                    return None;
                }
                vec.push(padding);
            }
        }
    }

    Some(
        audio_tracks
            .into_iter()
            .map(|tn| by_track.remove(&tn).unwrap_or_default())
            .collect(),
    )
}

#[derive(Clone)]
struct EbmlElem {
    id: u64,
    start: usize,
    end: usize,
}

fn ebml_elements(data: &[u8], range: std::ops::Range<usize>) -> Option<Vec<EbmlElem>> {
    let mut pos = range.start;
    let mut out = Vec::new();
    while pos < range.end {
        let (id, _) = ebml_vint(data, &mut pos, range.end, true)?;
        let (size, is_unknown) = ebml_vint(data, &mut pos, range.end, false)?;
        let end = if is_unknown {
            if id != 0x1853_8067 {
                return None;
            }
            range.end
        } else {
            let sz = usize::try_from(size).ok()?;
            if sz > range.end - pos {
                return None;
            }
            pos + sz
        };
        out.push(EbmlElem {
            id,
            start: pos,
            end,
        });
        pos = end;
    }
    Some(out)
}

fn ebml_vint(
    data: &[u8],
    pos: &mut usize,
    limit: usize,
    preserve_marker: bool,
) -> Option<(u64, bool)> {
    if *pos >= limit {
        return None;
    }
    let first = data[*pos];
    if first == 0 {
        return None;
    }
    let width = first.leading_zeros() as usize + 1;
    let max_width = if preserve_marker { 4 } else { 8 };
    if width > max_width || width > limit - *pos {
        return None;
    }
    let marker = 0x80u8 >> (width - 1);
    let mut value = if preserve_marker {
        first as u64
    } else {
        (first & (marker - 1)) as u64
    };
    for offset in 1..width {
        value = (value << 8) | (data[*pos + offset] as u64);
    }
    *pos += width;
    let is_unknown = !preserve_marker && value == ((1u64 << (7 * width)) - 1);
    Some((value, is_unknown))
}

fn ebml_uint(data: &[u8], range: std::ops::Range<usize>) -> Option<u64> {
    let len = range.end.checked_sub(range.start)?;
    if len == 0 || len > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in &data[range] {
        v = (v << 8) | (b as u64);
    }
    Some(v)
}

fn ebml_sint(data: &[u8], range: std::ops::Range<usize>) -> Option<i64> {
    let len = range.end.checked_sub(range.start)?;
    let mut bits = ebml_uint(data, range.clone())?;
    if len < 8 && (data[range.start] & 0x80) != 0 {
        bits |= u64::MAX << (len * 8);
    }
    Some(bits as i64)
}

// ---------------------------------------------------------------------------
// AV2 Memory Resource Policy (ported from Swift AV2ResourcePolicy.swift)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Av2MemoryPressure {
    Normal,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av2MemorySnapshot {
    pub physical_bytes: u64,
    pub available_bytes: u64,
    pub pressure: Av2MemoryPressure,
}

impl Av2MemorySnapshot {
    /// Conservative per-worker RAM estimate covering decoder, lookahead frames, and encoder scratch.
    pub fn estimated_worker_bytes(width: u32, height: u32, bit_depth: u32) -> u64 {
        let pixels = (width.max(1) as f64) * (height.max(1) as f64);
        let bytes_per_pixel = if bit_depth > 8 { 3.0 } else { 1.5 };
        let estimate = (512.0 * 1024.0 * 1024.0) + pixels * bytes_per_pixel * 128.0;
        estimate.min((u64::MAX / 2) as f64) as u64
    }

    /// Computes how many concurrent `avmenc` chunk workers may run safely under current memory pressure.
    pub fn worker_limit(
        &self,
        width: u32,
        height: u32,
        bit_depth: u32,
        planned: usize,
        running: usize,
    ) -> usize {
        if self.pressure == Av2MemoryPressure::Critical {
            return 0;
        }
        let estimate = Self::estimated_worker_bytes(width, height, bit_depth).max(1);
        let physical_budget = (self.physical_bytes / 5).saturating_mul(3);
        let reserve = (1024u64 * 1024 * 1024).max(self.physical_bytes / 8);
        let headroom = self.available_bytes.saturating_sub(reserve);
        let additional = usize::try_from(headroom / estimate).unwrap_or(usize::MAX);
        let physical_limit = usize::try_from(physical_budget / estimate)
            .unwrap_or(usize::MAX)
            .max(1);
        let limit = planned
            .max(1)
            .min(physical_limit)
            .min(running.saturating_add(additional).max(1));
        if self.pressure == Av2MemoryPressure::Warning {
            limit.min(1)
        } else {
            limit
        }
    }

    /// Parses Linux `/proc/meminfo` contents into an `Av2MemorySnapshot`.
    pub fn from_linux_meminfo(meminfo: &str) -> Option<Self> {
        let mut total_kib: Option<u64> = None;
        let mut avail_kib: Option<u64> = None;
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kib = rest.split_whitespace().next().and_then(|v| v.parse().ok());
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kib = rest.split_whitespace().next().and_then(|v| v.parse().ok());
            }
        }
        let physical_bytes = total_kib?.saturating_mul(1024);
        let available_bytes = avail_kib.unwrap_or(0).saturating_mul(1024);
        if physical_bytes == 0 {
            return None;
        }
        let avail_ratio = available_bytes as f64 / physical_bytes as f64;
        let pressure = if avail_ratio < 0.04 {
            Av2MemoryPressure::Critical
        } else if avail_ratio < 0.12 {
            Av2MemoryPressure::Warning
        } else {
            Av2MemoryPressure::Normal
        };
        Some(Self {
            physical_bytes,
            available_bytes,
            pressure,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::av2::{MatroskaVideoFrame, MatroskaVideoTrack, write_matroska_from_frames};

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn build_adts_frame(profile: u8, rate_idx: u8, ch_cfg: u8, payload: &[u8]) -> Vec<u8> {
        let total_len = 7 + payload.len();
        let mut out = Vec::with_capacity(total_len);
        out.push(0xFF);
        out.push(0xF1); // MPEG-4, no CRC
        out.push((profile << 6) | ((rate_idx & 0x0F) << 2) | ((ch_cfg >> 2) & 1));
        out.push(((ch_cfg & 0x03) << 6) | (((total_len >> 11) & 0x03) as u8));
        out.push(((total_len >> 3) & 0xFF) as u8);
        out.push((((total_len & 0x07) as u8) << 5) | 0x1F);
        out.push(0xFC); // 0 additional raw data blocks
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn parses_standard_adts_aac_and_channel_config_zero_pce() {
        // Stereo 48 kHz AAC-LC (profile 1 => object type 2, rate_idx 3 => 48000, ch 2)
        let mut stream = build_adts_frame(1, 3, 2, &[0x21, 0x10, 0x04, 0x60]);
        stream.extend(build_adts_frame(1, 3, 2, &[0x21, 0x10, 0x05, 0x70]));
        let track = parse_aac_adts(&stream).expect("valid ADTS");
        assert_eq!(track.sample_rate, 48_000.0);
        assert_eq!(track.channels, 2);
        assert_eq!(track.frames.len(), 2);
        assert_eq!(track.audio_specific_config, vec![0x11, 0x90]);

        // Channel config 0 with PCE declaring 1 front stereo pair (2 channels)
        let mut bw = BitWriter::new();
        bw.append(5, 3); // ID_PCE
        bw.append(0, 4); // instance tag
        bw.append(1, 2); // profile = AAC-LC
        bw.append(3, 4); // 48 kHz
        bw.append(1, 4); // 1 front element
        bw.append(0, 4); // 0 side
        bw.append(0, 4); // 0 back
        bw.append(0, 2); // 0 lfe
        bw.append(0, 3); // 0 assoc
        bw.append(0, 4); // 0 coupling
        bw.append(0, 1); // no mono mixdown
        bw.append(0, 1); // no stereo mixdown
        bw.append(0, 1); // no matrix mixdown
        bw.append(1, 1); // CPE (stereo pair)
        bw.append(0, 4); // tag 0
        bw.align();
        bw.append(0, 8); // comment len = 0
        let mut payload = bw.bytes;
        payload.extend_from_slice(&[0xAA, 0xBB]);
        let pce_adts = build_adts_frame(1, 3, 0, &payload);
        let pce_track = parse_aac_adts(&pce_adts).expect("valid PCE ADTS");
        assert_eq!(pce_track.channels, 2);
        assert_eq!(pce_track.frames, vec![vec![0xAA, 0xBB]]);
        assert!(pce_track.audio_specific_config.len() > 2);
    }

    #[test]
    fn parses_ogg_opus_and_applies_framecrc_timing_and_discard_padding() {
        fn ogg_page(serial: u32, seq: u32, payload: &[u8]) -> Vec<u8> {
            let mut p = Vec::new();
            p.extend_from_slice(b"OggS");
            p.push(0); // version
            p.push(if seq == 0 { 0x02 } else { 0x00 });
            p.extend_from_slice(&0u64.to_le_bytes()); // granule
            p.extend_from_slice(&serial.to_le_bytes());
            p.extend_from_slice(&seq.to_le_bytes());
            p.extend_from_slice(&0u32.to_le_bytes()); // crc (not verified by parser)
            p.push(1); // 1 segment
            p.push(payload.len() as u8);
            p.extend_from_slice(payload);
            p
        }

        let mut head = b"OpusHead".to_vec();
        head.push(1); // version
        head.push(2); // stereo
        head.extend_from_slice(&312u16.to_le_bytes()); // 6.5 ms pre-skip
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);

        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&4u32.to_le_bytes());
        tags.extend_from_slice(b"test");
        tags.extend_from_slice(&0u32.to_le_bytes());

        // TOC 0xFC => config 31 (20ms = 960 samples), stereo, 1 frame
        let pkt1 = vec![0xFC, 0x11, 0x22];
        let pkt2 = vec![0xFC, 0x33, 0x44];

        let mut ogg = Vec::new();
        ogg.extend(ogg_page(42, 0, &head));
        ogg.extend(ogg_page(42, 1, &tags));
        ogg.extend(ogg_page(42, 2, &pkt1));
        ogg.extend(ogg_page(42, 3, &pkt2));

        let parsed = parse_ogg_opus(&ogg).expect("valid Ogg Opus");
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.pre_skip, 312);
        assert_eq!(parsed.frames.len(), 2);
        assert_eq!(parsed.frames[0].1, 960);

        let mkv_track = parsed.to_matroska_track();
        assert_eq!(mkv_track.info.codec_delay_ns, Some(6_500_000));

        // Ties-to-even: -7 ms + 6.5 ms = -0.5 ms -> rounds to 0 ms (not -1 ms).
        let manifest = "#tb 0: 1/1000\n0, -7, -7, 20, 3, 0x1111\n0, 13, 13, 20, 3, 0x2222\n";
        let timed = apply_audio_packet_timing(manifest, &mkv_track, Some(&[0, 5_000_000]))
            .expect("valid timing");
        assert_eq!(timed.frames[0].presentation_timestamp_ms, Some(0));
        assert_eq!(timed.frames[1].presentation_timestamp_ms, Some(20));
        assert_eq!(timed.frames[1].discard_padding_ns, 5_000_000);

        // Round-trip through our Matroska muxer and verify extract_matroska_discard_padding reads it back!
        let tmp = tempfile::tempdir().unwrap();
        let out_mkv = tmp.path().join("timed.mkv");
        let vtrack = MatroskaVideoTrack::av2(16, 16, 24, 1, None);
        write_matroska_from_frames(
            &out_mkv,
            &vtrack,
            &[MatroskaVideoFrame {
                data: vec![0x12, 0x00, 0x0A],
                is_keyframe: true,
            }],
            &[timed],
            None,
        )
        .unwrap();
        let bytes = std::fs::read(&out_mkv).unwrap();
        let paddings = extract_matroska_discard_padding(&bytes).expect("extract discard padding");
        assert_eq!(paddings, vec![vec![0, 5_000_000]]);
    }

    #[test]
    fn memory_policy_bounds_workers_under_pressure_and_parses_meminfo() {
        let snap = Av2MemorySnapshot::from_linux_meminfo(
            "MemTotal:       16777216 kB\nMemFree:         2000000 kB\nMemAvailable:    8388608 kB\n",
        )
        .expect("parse meminfo");
        assert_eq!(snap.pressure, Av2MemoryPressure::Normal);
        let limit_1080p = snap.worker_limit(1920, 1080, 10, 8, 0);
        assert!((1..=8).contains(&limit_1080p));

        let warn = Av2MemorySnapshot {
            physical_bytes: 16 * 1024 * 1024 * 1024,
            available_bytes: 1024 * 1024 * 1024,
            pressure: Av2MemoryPressure::Warning,
        };
        assert_eq!(warn.worker_limit(1920, 1080, 10, 4, 0), 1);

        let crit = Av2MemorySnapshot {
            pressure: Av2MemoryPressure::Critical,
            ..warn
        };
        assert_eq!(crit.worker_limit(1920, 1080, 10, 4, 0), 0);
    }
}

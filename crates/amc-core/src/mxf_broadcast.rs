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
    DualMono,
    LtRt,
    Surround51,
    Surround71,
}

impl McaStandardSoundfield {
    pub const ALL: &'static [Self] = &[
        Self::Mono,
        Self::Stereo,
        Self::DualMono,
        Self::LtRt,
        Self::Surround51,
        Self::Surround71,
    ];

    pub fn channel_count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo | Self::DualMono | Self::LtRt => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mono => "Mono (M)",
            Self::Stereo => "Stereo (L, R)",
            Self::DualMono => "Dual Mono (M1, M2)",
            Self::LtRt => "Lt-Rt (Lt, Rt)",
            Self::Surround51 => "5.1 Surround (L, R, C, LFE, Ls, Rs)",
            Self::Surround71 => "7.1 Surround (L, R, C, LFE, Ls, Rs, Lss, Rss)",
        }
    }

    pub fn soundfield_symbol(self) -> &'static str {
        match self {
            Self::Mono => "sgM",
            Self::Stereo => "sgST",
            Self::DualMono => "sgDM",
            Self::LtRt => "sgLtRt",
            Self::Surround51 => "sg51",
            Self::Surround71 => "sg71DS",
        }
    }

    pub fn channel_symbols(self) -> &'static [&'static str] {
        match self {
            Self::Mono => &["chM1"],
            Self::Stereo => &["chL", "chR"],
            Self::DualMono => &["chM1", "chM2"],
            Self::LtRt => &["chLt", "chRt"],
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
        if (lower.contains("dual") && lower.contains("mono")) && channels == 2 {
            return Some(Self::DualMono);
        }
        if (lower.contains("ltrt") || lower.contains("lt-rt")) && channels == 2 {
            return Some(Self::LtRt);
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

/// SMPTE ST 377-4 / BBC bmx Audio Element (Group of Soundfield Groups, GOSG) labels
/// (ported from Swift `MCAStandardAudioElement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum McaStandardAudioElement {
    MainProgram,
    MusicAndEffects,
    Dialog,
    AudioDescription,
    DescriptiveVideoService,
}

impl McaStandardAudioElement {
    pub const ALL: &'static [Self] = &[
        Self::MainProgram,
        Self::MusicAndEffects,
        Self::Dialog,
        Self::AudioDescription,
        Self::DescriptiveVideoService,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::MainProgram => "Main Program",
            Self::MusicAndEffects => "Music & Effects",
            Self::Dialog => "Dialog",
            Self::AudioDescription => "Audio Description",
            Self::DescriptiveVideoService => "Descriptive Video Service",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::MainProgram => "MP",
            Self::MusicAndEffects => "M&E",
            Self::Dialog => "DX",
            Self::AudioDescription => "AD",
            Self::DescriptiveVideoService => "DVS",
        }
    }

    pub fn bmx_symbol(self) -> &'static str {
        match self {
            Self::MainProgram => "ggMPg",
            Self::MusicAndEffects => "ggME",
            Self::Dialog => "ggDcm",
            Self::AudioDescription => "ggAD",
            Self::DescriptiveVideoService => "ggDVS",
        }
    }

    pub fn from_label(raw: &str) -> Option<Self> {
        let norm: String = raw
            .to_ascii_lowercase()
            .replace('&', "and")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        match norm.as_str() {
            "mainprogram" | "mp" | "mpg" => Some(Self::MainProgram),
            "musicandeffects" | "me" => Some(Self::MusicAndEffects),
            "dialogcentricmix" | "dialog" | "dialogue" | "dx" | "dcm" => Some(Self::Dialog),
            "audiodescription" | "ad" => Some(Self::AudioDescription),
            "descriptivevideoservice" | "dvs" | "vin" => Some(Self::DescriptiveVideoService),
            _ => None,
        }
    }
}

/// Opt-in per-channel-count default MCA soundfields for broadcast MXF exports
/// (ported from Swift `AVCIntraMCADefaults`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McaChannelDefaults {
    pub ch1: Option<McaStandardSoundfield>,
    pub ch2: Option<McaStandardSoundfield>,
    pub ch6: Option<McaStandardSoundfield>,
    pub ch8: Option<McaStandardSoundfield>,
}

impl McaChannelDefaults {
    pub fn soundfield_for_channels(&self, channels: usize) -> Option<McaStandardSoundfield> {
        let candidate = match channels {
            1 => self.ch1,
            2 => self.ch2,
            6 => self.ch6,
            8 => self.ch8,
            _ => None,
        };
        candidate.filter(|sf| sf.channel_count() == channels)
    }
}

/// Per-input-stream descriptor used to generate `bmxtranswrap --track-mca-labels`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McaInputStream {
    pub channels: usize,
    pub channel_layout: Option<String>,
    pub explicit_soundfield: Option<McaStandardSoundfield>,
    pub audio_element: Option<McaStandardAudioElement>,
}

/// Builds the text file consumed by `bmxtranswrap --track-mca-labels` for broadcast MXF
/// exports (e.g. TV AVC-Intra MXF / XDCAM HD422).
///
/// Each mono output audio track receives its SMPTE ST 377-4 channel label, soundfield
/// group ID (`sg1`, `sg2`, ...), and optional audio element group-of-groups (`gosg1`, ...).
pub fn build_mca_labels_file(
    input_streams: &[McaInputStream],
    output_track_count: usize,
) -> Option<String> {
    build_mca_labels_file_with_defaults(input_streams, output_track_count, None)
}

/// Builds the `--track-mca-labels` file honoring optional per-channel-count user defaults.
pub fn build_mca_labels_file_with_defaults(
    input_streams: &[McaInputStream],
    output_track_count: usize,
    mca_defaults: Option<&McaChannelDefaults>,
) -> Option<String> {
    if output_track_count == 0 || input_streams.is_empty() {
        return None;
    }

    let mut lines: Vec<String> = Vec::new();
    let mut output_track_index = 0usize;
    let mut soundfield_counter = 1usize;
    let mut gosg_counter = 1usize;
    let mut emitted_any = false;

    for stream in input_streams {
        if output_track_index >= output_track_count {
            break;
        }
        let soundfield = stream
            .explicit_soundfield
            .filter(|sf| sf.channel_count() == stream.channels)
            .or_else(|| {
                mca_defaults.and_then(|d| d.soundfield_for_channels(stream.channels))
            })
            .or_else(|| {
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
        let gosg = stream.audio_element.map(|elem| {
            let id = format!("gosg{gosg_counter}");
            gosg_counter += 1;
            (elem.bmx_symbol(), id)
        });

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
            if let Some((sym, ref gid)) = gosg {
                if ch_idx == 0 {
                    lines.push(format!("{sym}, id={gid}"));
                } else {
                    lines.push(format!("{sym}, id={gid}, repeat=false"));
                }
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
    // Skip optional SMPTE ST 377-1 run-in up to 64 KiB (matching `write_mxf_index_temporal_offsets`).
    let mut offset = 0u64;
    let probe_len = file_size.min(64 * 1024) as usize;
    if probe_len >= 16 {
        let mut probe = vec![0u8; probe_len];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut probe)?;
        if let Some(pos) = probe.windows(4).position(|w| w == UL_PREFIX) {
            offset = pos as u64;
        }
    }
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

/// Writes `offsets` into every `TemporalOffset` byte of the file's MXF picture index table
/// segments (ported from Swift `MXFIndexTemporalOffsets.write`).
///
/// Returns `Ok(false)`, leaving the file untouched, unless the index entries cover exactly
/// `0..offsets.len()`.
pub fn write_mxf_index_temporal_offsets(path: &Path, offsets: &[i8]) -> std::io::Result<bool> {
    const UL_PREFIX: [u8; 4] = [0x06, 0x0E, 0x2B, 0x34];
    const MAX_SEGMENT_LEN: u64 = 64 * 1024 * 1024;
    let is_index_table_segment = |key: &[u8]| -> bool {
        key.len() >= 16
            && key[0..7] == [0x06, 0x0E, 0x2B, 0x34, 0x02, 0x53, 0x01]
            && (0x01..=0x0D).contains(&key[7])
            && key[8..16] == [0x0D, 0x01, 0x02, 0x01, 0x01, 0x10, 0x01, 0x00]
    };

    if offsets.is_empty() {
        return Ok(false);
    }

    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let file_size = file.metadata()?.len();
    let mut entry_offsets: std::collections::HashMap<usize, Vec<u64>> =
        std::collections::HashMap::new();
    // Skip optional SMPTE ST 377-1 run-in up to 64 KiB
    let mut offset = 0u64;
    let probe_len = file_size.min(64 * 1024) as usize;
    if probe_len >= 16 {
        let mut probe = vec![0u8; probe_len];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut probe)?;
        if let Some(pos) = probe.windows(4).position(|w| w == UL_PREFIX) {
            offset = pos as u64;
        }
    }
    let mut head = [0u8; 25];

    while offset + 17 <= file_size {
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

        if is_index_table_segment(&head[..16]) {
            if length > MAX_SEGMENT_LEN {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(value_offset))?;
            let mut data = vec![0u8; length as usize];
            file.read_exact(&mut data)?;
            if !read_index_segment_entries(&data, value_offset, &mut entry_offsets) {
                return Ok(false);
            }
        }
        offset = value_offset + length;
    }

    if entry_offsets.len() != offsets.len()
        || !entry_offsets.keys().all(|&k| k < offsets.len())
    {
        return Ok(false);
    }

    for (edit_unit, file_offsets) in entry_offsets {
        let byte = [offsets[edit_unit] as u8];
        for pos in file_offsets {
            file.seek(SeekFrom::Start(pos))?;
            file.write_all(&byte)?;
        }
    }
    file.flush()?;
    Ok(true)
}

fn read_index_segment_entries(
    value: &[u8],
    value_offset: u64,
    entry_offsets: &mut std::collections::HashMap<usize, Vec<u64>>,
) -> bool {
    let mut start_position: Option<i64> = None;
    let mut entry_array: Option<(usize, usize, usize)> = None;
    let mut idx = 0usize;

    while idx + 4 <= value.len() {
        let tag = u16::from_be_bytes([value[idx], value[idx + 1]]);
        let length = u16::from_be_bytes([value[idx + 2], value[idx + 3]]) as usize;
        let item = idx + 4;
        if item + length > value.len() {
            return false;
        }
        match tag {
            0x3F0C if length == 8 => {
                // IndexStartPosition
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(&value[item..item + 8]);
                start_position = Some(i64::from_be_bytes(bytes));
            }
            0x3F0A if length >= 8 => {
                // IndexEntryArray: count (u32), entry_length (u32), entries...
                let count = u32::from_be_bytes([
                    value[item],
                    value[item + 1],
                    value[item + 2],
                    value[item + 3],
                ]) as usize;
                let entry_len = u32::from_be_bytes([
                    value[item + 4],
                    value[item + 5],
                    value[item + 6],
                    value[item + 7],
                ]) as usize;
                if entry_len < 11 || count.saturating_mul(entry_len) != length - 8 {
                    return false;
                }
                entry_array = Some((item + 8, count, entry_len));
            }
            _ => {}
        }
        idx = item + length;
    }

    let Some((array_off, count, entry_len)) = entry_array else {
        // Constant-byte-count segments have no entry array to patch.
        return true;
    };
    let Some(start) = start_position else {
        return false;
    };
    if start < 0 {
        return false;
    }
    let start_u = start as usize;
    for entry in 0..count {
        let Some(index_key) = start_u.checked_add(entry) else {
            return false;
        };
        let Some(byte_off) = entry.checked_mul(entry_len).and_then(|o| array_off.checked_add(o)) else {
            return false;
        };
        let Some(pos) = value_offset.checked_add(byte_off as u64) else {
            return false;
        };
        entry_offsets.entry(index_key).or_default().push(pos);
    }
    true
}

/// Video packet timestamps listed by FFmpeg's `framecrc` muxer (ported from Swift `FrameCRC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameCrcPacket {
    pub dts: i64,
    pub pts: i64,
}

/// Parses FFmpeg `-f framecrc` stdout into `(time_base_seconds, packets)` for stream `0`.
pub fn parse_framecrc_packets(text: &str) -> Option<(f64, Vec<FrameCrcPacket>)> {
    let mut time_base: Option<f64> = None;
    let mut packets = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("#tb 0:") {
            let mut parts = rest.trim().split('/');
            let num: f64 = parts.next()?.trim().parse().ok()?;
            let den: f64 = parts.next()?.trim().parse().ok()?;
            if parts.next().is_some() || den <= 0.0 || !num.is_finite() || !den.is_finite() {
                return None;
            }
            time_base = Some(num / den);
            continue;
        }
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        if fields.len() < 3 || fields[0] != "0" {
            continue;
        }
        let dts: i64 = fields[1].parse().ok()?;
        let pts: i64 = fields[2].parse().ok()?;
        packets.push(FrameCrcPacket { dts, pts });
    }
    let tb = time_base?;
    if packets.is_empty() {
        return None;
    }
    Some((tb, packets))
}

/// Clean end-cut decision for Stream Copy trims with B-frame reordering
/// (ported from Swift `StreamCopyEndCut`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StreamCopyEndCut {
    /// Video shown at or after `end` is dropped via BSF `noise` filter; `frame` is the picture interval.
    At { end: f64, frame: f64 },
    /// No clean cut point before source EOF; keep the remainder of the file.
    EndOfFile,
    /// Could not analyze packet listing; fall back to FFmpeg's standard `-t`.
    Unknown,
}

impl StreamCopyEndCut {
    pub const LOOKAHEAD_SECS: f64 = 3.0;

    /// Seconds of the trim's timeline to pass as `-t`, or `None` to keep until EOF.
    pub fn duration(self, requested: f64) -> Option<f64> {
        match self {
            Self::At { end, .. } => Some(end),
            Self::EndOfFile => None,
            Self::Unknown => Some(requested),
        }
    }

    /// FFmpeg `-bsf:v noise=drop=<expr>` expression dropping reference pictures shown at or after `end`.
    pub fn dropped_video_noise_expr(self) -> Option<String> {
        match self {
            Self::At { end, frame } => {
                Some(format!("not(eq(pts,nopts))*gte(pts*tb,{:.9})", end - frame / 2.0))
            }
            Self::EndOfFile | Self::Unknown => None,
        }
    }

    /// FFmpeg arguments to inspect video packets around `requested_end` via `framecrc`.
    pub fn listing_arguments(
        input: &Path,
        seek_args: &[String],
        requested_end: f64,
    ) -> Vec<String> {
        let mut args = vec!["-hide_banner".to_string(), "-loglevel".to_string(), "error".to_string(), "-nostdin".to_string()];
        args.extend(seek_args.iter().cloned());
        args.extend([
            "-i".to_string(),
            input.to_string_lossy().into_owned(),
            "-map".to_string(),
            "0:v:0".to_string(),
            "-c".to_string(),
            "copy".to_string(),
            "-t".to_string(),
            format!("{:.6}", requested_end + Self::LOOKAHEAD_SECS),
            "-f".to_string(),
            "framecrc".to_string(),
            "-".to_string(),
        ]);
        args
    }

    /// Computes the first clean cut point at or after `requested_end` from `framecrc` output.
    pub fn from_listing(text: &str, requested_end: f64) -> Self {
        let Some((time_base, packets)) = parse_framecrc_packets(text) else {
            return Self::Unknown;
        };
        if let Some(cut_pts) = find_clean_stream_copy_end_cut(&packets, time_base, requested_end) {
            let mut picture_times: Vec<i64> = packets.iter().map(|p| p.pts).collect();
            picture_times.sort_unstable();
            picture_times.dedup();
            let interval = picture_times
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|&d| d > 0)
                .min()
                .unwrap_or(1);
            return Self::At {
                end: cut_pts as f64 * time_base,
                frame: interval.max(1) as f64 * time_base,
            };
        }

        let last_shown = packets.iter().map(|p| p.pts).max().unwrap_or(0) as f64 * time_base;
        if packets.len() <= 1 || last_shown < requested_end {
            return Self::Unknown;
        }
        let last_decode = packets.iter().map(|p| p.dts).max().unwrap_or(0) as f64 * time_base;
        if last_decode < requested_end + Self::LOOKAHEAD_SECS - 1.0 {
            Self::EndOfFile
        } else {
            Self::Unknown
        }
    }
}

/// Finds the earliest presentation timestamp at or after `requested_end` (seconds) where every
/// packet decoded before that index is also displayed before it (no dangling B-frame dependency).
pub fn find_clean_stream_copy_end_cut(
    packets: &[FrameCrcPacket],
    time_base: f64,
    requested_end: f64,
) -> Option<i64> {
    if packets.len() <= 1 {
        return None;
    }
    let mut suffix_min = vec![i64::MAX; packets.len() + 1];
    for i in (0..packets.len()).rev() {
        suffix_min[i] = packets[i].pts.min(suffix_min[i + 1]);
    }
    let mut prefix_max = i64::MIN;
    for i in 0..packets.len() - 1 {
        prefix_max = prefix_max.max(packets[i].pts);
        let next = suffix_min[i + 1];
        if prefix_max < next && (next as f64) * time_base >= requested_end - 1e-9 {
            return Some(next);
        }
    }
    None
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
                audio_element: Some(McaStandardAudioElement::MainProgram),
            },
            McaInputStream {
                channels: 6,
                channel_layout: Some("5.1(side)".into()),
                explicit_soundfield: None,
                audio_element: None,
            },
        ];
        let text = build_mca_labels_file(&streams, 8).unwrap();
        assert!(text.contains("0\nchL\nsgST, id=sg1\nggMPg, id=gosg1\n"));
        assert!(text.contains("1\nchR\nsgST, id=sg1, repeat=false\nggMPg, id=gosg1, repeat=false\n"));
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

    #[test]
    fn writes_mxf_index_table_temporal_offsets_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("indexed.mxf");
        let seg_key: [u8; 16] = [
            0x06, 0x0E, 0x2B, 0x34, 0x02, 0x53, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x10,
            0x01, 0x00,
        ];
        // Build IndexStartPosition (0x3F0C) = 0 + IndexEntryArray (0x3F0A) with 3 11-byte entries
        let mut value = Vec::new();
        value.extend_from_slice(&0x3F0Cu16.to_be_bytes());
        value.extend_from_slice(&8u16.to_be_bytes());
        value.extend_from_slice(&0i64.to_be_bytes());

        value.extend_from_slice(&0x3F0Au16.to_be_bytes());
        let array_len = (8 + 3 * 11) as u16;
        value.extend_from_slice(&array_len.to_be_bytes());
        value.extend_from_slice(&3u32.to_be_bytes());
        value.extend_from_slice(&11u32.to_be_bytes());
        for _ in 0..3 {
            value.extend_from_slice(&[0u8; 11]);
        }

        let mut bytes = Vec::new();
        bytes.extend_from_slice(&seg_key);
        bytes.push(value.len() as u8);
        bytes.extend_from_slice(&value);
        std::fs::write(&path, &bytes).unwrap();

        let offsets = [1i8, 1i8, -2i8];
        assert!(write_mxf_index_temporal_offsets(&path, &offsets).unwrap());

        let patched = std::fs::read(&path).unwrap();
        // KLV header (17) + 3F0C tag/len/val (12) + 3F0A tag/len/count/entry_len (12) = 41
        assert_eq!(patched[41] as i8, 1);
        assert_eq!(patched[41 + 11] as i8, 1);
        assert_eq!(patched[41 + 22] as i8, -2);
    }

    #[test]
    fn parses_framecrc_and_finds_clean_b_frame_stream_copy_cut() {
        let crc = "\
#tb 0: 1/25
#media_type 0: video
0, 0, 2, 1, 1000, 0x1111
0, 1, 0, 1, 500, 0x2222
0, 2, 1, 1, 500, 0x3333
0, 3, 5, 1, 900, 0x4444
0, 4, 3, 1, 400, 0x5555
0, 5, 4, 1, 400, 0x6666
0, 6, 6, 1, 800, 0x7777
";
        let (tb, pkts) = parse_framecrc_packets(crc).unwrap();
        assert!((tb - 0.04).abs() < 1e-6);
        assert_eq!(pkts.len(), 7);
        // Requesting end at 0.08s (pts 2): clean cut is at pts=3 (0.12s) where {2,0,1} are all < {5,3,4,6}
        let cut = StreamCopyEndCut::from_listing(crc, 0.08);
        match cut {
            StreamCopyEndCut::At { end, frame } => {
                assert!((end - 0.12).abs() < 1e-6);
                assert!((frame - 0.04).abs() < 1e-6);
            }
            other => panic!("unexpected cut: {other:?}"),
        }
        assert!(cut.dropped_video_noise_expr().unwrap().contains("gte(pts*tb,"));
    }
}

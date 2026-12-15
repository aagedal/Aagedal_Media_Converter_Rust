use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BitmapSubtitleFormat {
    Pgs,
    VobSub,
}

impl BitmapSubtitleFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pgs => "PGS (Blu-ray .sup)",
            Self::VobSub => "VOBSUB (DVD .idx/.sub)",
        }
    }

    pub fn from_codec_name(codec: &str) -> Option<Self> {
        match codec.to_ascii_lowercase().as_str() {
            "hdmv_pgs_subtitle" | "pgssub" | "pgs" => Some(Self::Pgs),
            "dvd_subtitle" | "dvdsub" | "vobsub" => Some(Self::VobSub),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitmapSubtitleTrack {
    /// Absolute FFmpeg stream index (e.g. `0:3` -> `3`).
    pub stream_index: usize,
    /// Relative subtitle stream index (e.g. `0:s:0` -> `0`).
    pub subtitle_index: usize,
    pub codec_name: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub format: BitmapSubtitleFormat,
}

impl BitmapSubtitleTrack {
    pub fn display_label(&self) -> String {
        let mut parts = vec![format!("s:{}", self.subtitle_index)];
        if let Some(lang) = &self.language
            && !lang.trim().is_empty()
        {
            parts.push(lang.to_uppercase());
        }
        if let Some(title) = &self.title
            && !title.trim().is_empty()
        {
            parts.push(title.clone());
        }
        parts.push(self.format.label().to_string());
        parts.join(" · ")
    }
}

/// Returns a human-readable display name for a Tesseract `.traineddata` language code
/// (ported from Swift `TesseractSettingsView.tesseractLanguageDisplayName`).
pub fn tesseract_language_display_name(code: &str) -> String {
    let trimmed = code.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "eng" => "English (eng)".into(),
        "nor" | "nob" => "Norwegian (nor)".into(),
        "nno" => "Norwegian Nynorsk (nno)".into(),
        "swe" => "Swedish (swe)".into(),
        "dan" => "Danish (dan)".into(),
        "fin" => "Finnish (fin)".into(),
        "deu" => "German (deu)".into(),
        "fra" => "French (fra)".into(),
        "spa" => "Spanish (spa)".into(),
        "ita" => "Italian (ita)".into(),
        "por" => "Portuguese (por)".into(),
        "nld" => "Dutch (nld)".into(),
        "pol" => "Polish (pol)".into(),
        "rus" => "Russian (rus)".into(),
        "ukr" => "Ukrainian (ukr)".into(),
        "ces" => "Czech (ces)".into(),
        "slk" => "Slovak (slk)".into(),
        "hun" => "Hungarian (hun)".into(),
        "ron" => "Romanian (ron)".into(),
        "ell" => "Greek (ell)".into(),
        "tur" => "Turkish (tur)".into(),
        "ara" => "Arabic (ara)".into(),
        "heb" => "Hebrew (heb)".into(),
        "hin" => "Hindi (hin)".into(),
        "jpn" => "Japanese (jpn)".into(),
        "kor" => "Korean (kor)".into(),
        "chi_sim" => "Chinese Simplified (chi_sim)".into(),
        "chi_tra" => "Chinese Traditional (chi_tra)".into(),
        "vie" => "Vietnamese (vie)".into(),
        "tha" => "Thai (tha)".into(),
        "ind" => "Indonesian (ind)".into(),
        "osd" => "Orientation & Script Detection (osd)".into(),
        "snum" => "Serial Numbers (snum)".into(),
        "equ" => "Math / Equations (equ)".into(),
        _ => trimmed.to_string(),
    }
}

/// Returns true for utility Tesseract traineddata models (`osd`, `snum`, `equ`) that should not be
/// used as primary subtitle OCR text languages.
pub fn is_non_text_tesseract_model(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "osd" | "snum" | "equ"
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleOcrConfig {
    /// Tesseract language code (e.g. `"eng"`, `"nor"`, `"deu"`, `"eng+nor"`).
    pub language: String,
    /// Optional trim range start (seconds) to clip OCR output and rebase timestamps to 0.
    pub trim_start: Option<f64>,
    /// Optional trim range end (seconds).
    pub trim_end: Option<f64>,
}

impl Default for SubtitleOcrConfig {
    fn default() -> Self {
        Self {
            language: "eng".to_string(),
            trim_start: None,
            trim_end: None,
        }
    }
}

/// A decoded bitmap subtitle cue with timing and tightly cropped RGBA8 image data.
#[derive(Debug, Clone, PartialEq)]
pub struct BitmapSubtitleFrame {
    pub start_secs: f64,
    pub end_secs: f64,
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl BitmapSubtitleFrame {
    /// Intersects frame timing with `[range_start, range_end]` and rebases to `0.0`.
    pub fn clipped(&self, range_start: f64, range_end: Option<f64>) -> Option<Self> {
        if !self.start_secs.is_finite() || !self.end_secs.is_finite() {
            return None;
        }
        let rs = range_start.max(0.0);
        let start = self.start_secs.max(rs);
        let end = match range_end {
            Some(re) if re.is_finite() => self.end_secs.min(re),
            _ => self.end_secs,
        };
        if end <= start + 0.01 {
            return None;
        }
        Some(Self {
            start_secs: start - rs,
            end_secs: end - rs,
            width: self.width,
            height: self.height,
            rgba: self.rgba.clone(),
        })
    }

    /// Converts a typically light-text-on-transparent subtitle bitmap into a high-contrast
    /// dark-text-on-white 8-bit grayscale image with `padding` pixels of white border for Tesseract.
    pub fn to_ocr_luma_padded(&self, padding: u32) -> (u32, u32, Vec<u8>) {
        let out_w = self.width.saturating_add(padding.saturating_mul(2)).max(1);
        let out_h = self.height.saturating_add(padding.saturating_mul(2)).max(1);
        let mut out = vec![255u8; (out_w as usize) * (out_h as usize)];

        // Determine if opaque foreground pixels are mostly bright (typical Blu-ray/DVD subtitles).
        let mut luma_sum: u64 = 0;
        let mut fg_count: u64 = 0;
        for px in self.rgba.as_chunks::<4>().0 {
            if px[3] >= 64 {
                let y = (u32::from(px[0]) * 77 + u32::from(px[1]) * 150 + u32::from(px[2]) * 29)
                    >> 8;
                luma_sum += u64::from(y);
                fg_count += 1;
            }
        }
        let invert_bright_text = fg_count == 0 || (luma_sum / fg_count) >= 110;

        for y in 0..self.height {
            for x in 0..self.width {
                let src_idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
                if src_idx + 4 > self.rgba.len() {
                    continue;
                }
                let r = u32::from(self.rgba[src_idx]);
                let g = u32::from(self.rgba[src_idx + 1]);
                let b = u32::from(self.rgba[src_idx + 2]);
                let a = u32::from(self.rgba[src_idx + 3]);

                let luma = (r * 77 + g * 150 + b * 29) >> 8;
                let ink = if invert_bright_text {
                    // Bright opaque pixels become dark ink; transparent pixels stay white.
                    let fg = 255u32.saturating_sub(luma);
                    255u32.saturating_sub(((255u32.saturating_sub(fg)) * a) / 255)
                } else {
                    // Dark opaque pixels stay dark on white background.
                    (luma * a + 255 * (255 - a)) / 255
                };

                let dst_x = (x + padding) as usize;
                let dst_y = (y + padding) as usize;
                out[dst_y * (out_w as usize) + dst_x] = ink.min(255) as u8;
            }
        }
        (out_w, out_h, out)
    }
}

#[derive(Debug, Error)]
pub enum SubtitleOcrParseError {
    #[error("No valid bitmap subtitle frames found")]
    NoFrames,
    #[error("Invalid subtitle stream: {0}")]
    InvalidStream(String),
}

// ============================================================================
// Blu-ray PGS (.sup) Parser
// ============================================================================

const PGS_MAGIC: u16 = 0x5047; // "PG"
const PGS_SEG_PDS: u8 = 0x14;
const PGS_SEG_ODS: u8 = 0x15;
const PGS_SEG_PCS: u8 = 0x16;
const PGS_SEG_WDS: u8 = 0x17;
const PGS_SEG_END: u8 = 0x80;

const PGS_EPOCH_START: u8 = 0x80;
const PGS_ODS_FIRST: u8 = 0x80;
const PGS_ODS_LAST: u8 = 0x40;

const DEFAULT_FALLBACK_CUE_DURATION: f64 = 3.0;

#[derive(Debug, Clone)]
struct PgsPendingCue {
    start_secs: f64,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Parses a binary Blu-ray PGS (`.sup`) stream into timed RGBA subtitle bitmaps.
pub fn parse_pgs_sup(data: &[u8]) -> Result<Vec<BitmapSubtitleFrame>, SubtitleOcrParseError> {
    let mut frames = Vec::new();
    let mut offset = 0usize;

    struct PgsObject {
        width: u32,
        height: u32,
        rle: Vec<u8>,
        complete: bool,
    }

    let mut current_pts: f64 = 0.0;
    let mut current_object_count: u8 = 0;
    let mut palette: HashMap<u8, [u8; 4]> = HashMap::new();
    let mut objects: std::collections::BTreeMap<u16, PgsObject> = std::collections::BTreeMap::new();
    let mut display_set_object_ids: Vec<u16> = Vec::new();
    let mut active_cue: Option<PgsPendingCue> = None;

    while offset + 13 <= data.len() {
        let magic = u16::from_be_bytes([data[offset], data[offset + 1]]);
        if magic != PGS_MAGIC {
            offset += 1;
            continue;
        }
        let pts_ticks = u32::from_be_bytes([
            data[offset + 2],
            data[offset + 3],
            data[offset + 4],
            data[offset + 5],
        ]);
        let seg_type = data[offset + 10];
        let seg_size = u16::from_be_bytes([data[offset + 11], data[offset + 12]]) as usize;
        let payload_start = offset + 13;
        let payload_end = payload_start.saturating_add(seg_size);
        if payload_end > data.len() {
            break;
        }
        let payload = &data[payload_start..payload_end];
        let pts_secs = f64::from(pts_ticks) / 90_000.0;

        match seg_type {
            PGS_SEG_PCS => {
                current_pts = pts_secs;
                display_set_object_ids.clear();
                if payload.len() >= 11 {
                    let comp_state = payload[7];
                    if comp_state == PGS_EPOCH_START {
                        palette.clear();
                        objects.clear();
                    }
                    current_object_count = payload[10];
                    let mut pos = 11usize;
                    for _ in 0..current_object_count {
                        if pos + 8 > payload.len() {
                            break;
                        }
                        let obj_id = u16::from_be_bytes([payload[pos], payload[pos + 1]]);
                        let cropped_flag = payload[pos + 3];
                        if !display_set_object_ids.contains(&obj_id) {
                            display_set_object_ids.push(obj_id);
                        }
                        pos += if (cropped_flag & 0x80) != 0 { 16 } else { 8 };
                    }
                } else {
                    current_object_count = 0;
                }
            }
            PGS_SEG_WDS => {
                // Window definitions are not needed for cropped OCR bitmaps.
            }
            PGS_SEG_PDS => {
                // 2-byte header (palette_id, palette_version) + N * 5-byte entries (id, Y, Cr, Cb, A)
                if payload.len() >= 2 {
                    for entry in payload[2..].as_chunks::<5>().0 {
                        let id = entry[0];
                        let rgba = ycbcr_bt709_to_rgba(entry[1], entry[2], entry[3], entry[4]);
                        palette.insert(id, rgba);
                    }
                }
            }
            PGS_SEG_ODS => {
                // Header: object_id(2), version(1), sequence_flag(1)
                if payload.len() >= 4 {
                    let object_id = u16::from_be_bytes([payload[0], payload[1]]);
                    let seq_flag = payload[3];
                    if (seq_flag & PGS_ODS_FIRST) != 0 {
                        if payload.len() >= 11 {
                            let width = u16::from_be_bytes([payload[7], payload[8]]) as u32;
                            let height = u16::from_be_bytes([payload[9], payload[10]]) as u32;
                            objects.insert(
                                object_id,
                                PgsObject {
                                    width,
                                    height,
                                    rle: payload[11..].to_vec(),
                                    complete: (seq_flag & PGS_ODS_LAST) != 0,
                                },
                            );
                            if !display_set_object_ids.contains(&object_id) {
                                display_set_object_ids.push(object_id);
                            }
                        }
                    } else if let Some(obj) = objects.get_mut(&object_id) {
                        obj.rle.extend_from_slice(&payload[4..]);
                        if (seq_flag & PGS_ODS_LAST) != 0 {
                            obj.complete = true;
                        }
                        if !display_set_object_ids.contains(&object_id) {
                            display_set_object_ids.push(object_id);
                        }
                    }
                }
            }
            PGS_SEG_END => {
                // Close any currently visible cue at this display set's PTS.
                if let Some(prev) = active_cue.take() {
                    let end = if current_pts > prev.start_secs + 0.02 {
                        current_pts
                    } else {
                        prev.start_secs + DEFAULT_FALLBACK_CUE_DURATION
                    };
                    frames.push(BitmapSubtitleFrame {
                        start_secs: prev.start_secs,
                        end_secs: end,
                        width: prev.width,
                        height: prev.height,
                        rgba: prev.rgba,
                    });
                }

                // Open a new cue if this display set has visible composition objects.
                if current_object_count > 0 && !display_set_object_ids.is_empty() {
                    let mut decoded_parts: Vec<(u32, u32, Vec<u8>)> = Vec::new();
                    for obj_id in &display_set_object_ids {
                        if let Some(obj) = objects.get(obj_id)
                            && obj.complete
                            && obj.width > 0
                            && obj.height > 0
                            && obj.width <= 4096
                            && obj.height <= 2160
                        {
                            let rgba = decode_pgs_rle(&obj.rle, obj.width, obj.height, &palette);
                            if has_visible_pixels(&rgba) {
                                decoded_parts.push((obj.width, obj.height, rgba));
                            }
                        }
                    }
                    if decoded_parts.len() == 1 {
                        let (w, h, rgba) = decoded_parts.pop().unwrap();
                        active_cue = Some(PgsPendingCue {
                            start_secs: current_pts,
                            width: w,
                            height: h,
                            rgba,
                        });
                    } else if decoded_parts.len() > 1 {
                        // Composite multi-object display sets (e.g. simultaneous top + bottom captions)
                        // stacked vertically with an 8px transparent gap for clean OCR reading order.
                        let gap = 8u32;
                        let total_w = decoded_parts.iter().map(|(w, _, _)| *w).max().unwrap_or(0);
                        let total_h: u32 = decoded_parts
                            .iter()
                            .map(|(_, h, _)| *h)
                            .fold(0u32, |acc, h| acc.saturating_add(h))
                            .saturating_add(gap.saturating_mul((decoded_parts.len() - 1) as u32));
                        if total_w > 0 && total_h > 0 && total_w <= 4096 && total_h <= 4320 {
                            let mut combined =
                                vec![0u8; (total_w as usize) * (total_h as usize) * 4];
                            let mut cur_y = 0u32;
                            for (w, h, rgba) in decoded_parts {
                                let x_off = (total_w - w) / 2;
                                for row in 0..h {
                                    let src_start = (row as usize) * (w as usize) * 4;
                                    let dst_start = ((cur_y + row) as usize * total_w as usize
                                        + x_off as usize)
                                        * 4;
                                    let row_bytes = (w as usize) * 4;
                                    combined[dst_start..dst_start + row_bytes]
                                        .copy_from_slice(&rgba[src_start..src_start + row_bytes]);
                                }
                                cur_y = cur_y.saturating_add(h).saturating_add(gap);
                            }
                            active_cue = Some(PgsPendingCue {
                                start_secs: current_pts,
                                width: total_w,
                                height: total_h,
                                rgba: combined,
                            });
                        }
                    }
                }
            }
            _ => {}
        }

        offset = payload_end;
    }

    if let Some(last) = active_cue {
        frames.push(BitmapSubtitleFrame {
            start_secs: last.start_secs,
            end_secs: last.start_secs + DEFAULT_FALLBACK_CUE_DURATION,
            width: last.width,
            height: last.height,
            rgba: last.rgba,
        });
    }

    if frames.is_empty() {
        return Err(SubtitleOcrParseError::NoFrames);
    }
    Ok(frames)
}

fn ycbcr_bt709_to_rgba(y: u8, cr: u8, cb: u8, alpha: u8) -> [u8; 4] {
    let yf = f64::from(y) - 16.0;
    let cbf = f64::from(cb) - 128.0;
    let crf = f64::from(cr) - 128.0;
    let r = (1.164 * yf + 1.793 * crf).round().clamp(0.0, 255.0) as u8;
    let g = (1.164 * yf - 0.213 * cbf - 0.533 * crf)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = (1.164 * yf + 2.112 * cbf).round().clamp(0.0, 255.0) as u8;
    [r, g, b, alpha]
}

fn decode_pgs_rle(
    rle: &[u8],
    width: u32,
    height: u32,
    palette: &HashMap<u8, [u8; 4]>,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut rgba = vec![0u8; w * h * 4];
    let mut x = 0usize;
    let mut y = 0usize;
    let mut i = 0usize;

    let plot = |rgba: &mut [u8], x: &mut usize, y: usize, color_idx: u8, count: usize| {
        if y >= h {
            return;
        }
        let color = palette.get(&color_idx).copied().unwrap_or([0, 0, 0, 0]);
        for _ in 0..count {
            if *x >= w {
                break;
            }
            let pos = (y * w + *x) * 4;
            rgba[pos..pos + 4].copy_from_slice(&color);
            *x += 1;
        }
    };

    while i < rle.len() && y < h {
        let byte = rle[i];
        i += 1;
        if byte != 0 {
            plot(&mut rgba, &mut x, y, byte, 1);
            continue;
        }
        if i >= rle.len() {
            break;
        }
        let flag = rle[i];
        i += 1;
        if flag == 0 {
            // End of line
            x = 0;
            y += 1;
        } else {
            let is_long = (flag & 0x40) != 0;
            let has_color = (flag & 0x80) != 0;
            let mut len = usize::from(flag & 0x3F);
            if is_long {
                if i >= rle.len() {
                    break;
                }
                len = (len << 8) | usize::from(rle[i]);
                i += 1;
            }
            let color_idx = if has_color {
                if i >= rle.len() {
                    break;
                }
                let c = rle[i];
                i += 1;
                c
            } else {
                0
            };
            plot(&mut rgba, &mut x, y, color_idx, len);
        }
    }
    rgba
}

// ============================================================================
// DVD VOBSUB (.idx + .sub) Parser
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct VobSubEntry {
    start_secs: f64,
    filepos: usize,
}

/// Parses a DVD VOBSUB `.idx` + `.sub` pair into timed RGBA subtitle bitmaps.
pub fn parse_vobsub_idx_sub(
    idx_text: &str,
    sub_data: &[u8],
) -> Result<Vec<BitmapSubtitleFrame>, SubtitleOcrParseError> {
    let palette = parse_vobsub_palette(idx_text);
    let entries = parse_vobsub_idx_entries(idx_text);
    if entries.is_empty() {
        return Err(SubtitleOcrParseError::InvalidStream(
            "No timestamp/filepos entries found in .idx".into(),
        ));
    }

    let mut frames = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let end_bound = entries
            .get(idx + 1)
            .map(|next| next.filepos)
            .unwrap_or(sub_data.len())
            .min(sub_data.len());
        if entry.filepos >= end_bound {
            continue;
        }
        let spu = extract_mpeg_ps_spu(&sub_data[entry.filepos..end_bound]);
        if spu.len() < 4 {
            continue;
        }
        if let Some((width, height, rgba, stop_delay_secs)) = decode_dvd_spu(&spu, &palette)
            && has_visible_pixels(&rgba)
        {
            let next_start = entries.get(idx + 1).map(|n| n.start_secs);
            let end_secs = match (stop_delay_secs, next_start) {
                (Some(delay), Some(ns)) if delay > 0.05 => {
                    (entry.start_secs + delay).min(ns)
                }
                (Some(delay), None) if delay > 0.05 => entry.start_secs + delay,
                (_, Some(ns)) if ns > entry.start_secs + 0.05 => {
                    ns.min(entry.start_secs + DEFAULT_FALLBACK_CUE_DURATION)
                }
                _ => entry.start_secs + DEFAULT_FALLBACK_CUE_DURATION,
            };
            frames.push(BitmapSubtitleFrame {
                start_secs: entry.start_secs,
                end_secs: end_secs.max(entry.start_secs + 0.1),
                width,
                height,
                rgba,
            });
        }
    }

    if frames.is_empty() {
        return Err(SubtitleOcrParseError::NoFrames);
    }
    Ok(frames)
}

fn parse_vobsub_palette(idx_text: &str) -> [[u8; 3]; 16] {
    let mut pal = [[0u8; 3]; 16];
    for (i, slot) in pal.iter_mut().enumerate() {
        let v = (i * 17) as u8;
        *slot = [v, v, v];
    }
    for line in idx_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("palette:")
            .or_else(|| trimmed.strip_prefix("Palette:"))
        {
            for (idx, token) in rest.split(',').take(16).enumerate() {
                let hex = token.trim().trim_start_matches('#');
                if hex.len() == 6
                    && let Ok(val) = u32::from_str_radix(hex, 16)
                {
                    pal[idx] = [
                        ((val >> 16) & 0xFF) as u8,
                        ((val >> 8) & 0xFF) as u8,
                        (val & 0xFF) as u8,
                    ];
                }
            }
            break;
        }
    }
    pal
}

fn parse_vobsub_idx_entries(idx_text: &str) -> Vec<VobSubEntry> {
    // Multi-language VobSub `.idx` files contain multiple `id: <lang>, index: <n>` sections whose
    // `filepos` offsets restart per track. Group entries by track section and select the first
    // non-empty track so distinct languages are never merged or dropped at track boundaries.
    let mut tracks: Vec<Vec<VobSubEntry>> = Vec::new();
    let mut current: Vec<VobSubEntry> = Vec::new();
    for line in idx_text.lines() {
        let trimmed = line.trim();
        if trimmed
            .as_bytes()
            .get(..3)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"id:"))
        {
            if !current.is_empty() {
                tracks.push(std::mem::take(&mut current));
            }
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("timestamp:") else {
            continue;
        };
        let mut parts = rest.split(',');
        let Some(ts_part) = parts.next() else {
            continue;
        };
        let Some(pos_part) = parts.next() else {
            continue;
        };
        let Some(start_secs) = parse_idx_timestamp(ts_part.trim()) else {
            continue;
        };
        let pos_hex = pos_part
            .trim()
            .trim_start_matches("filepos:")
            .trim()
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        let Ok(filepos) = usize::from_str_radix(pos_hex, 16) else {
            continue;
        };
        current.push(VobSubEntry {
            start_secs,
            filepos,
        });
    }
    if !current.is_empty() {
        tracks.push(current);
    }
    tracks.into_iter().next().unwrap_or_default()
}

fn parse_idx_timestamp(s: &str) -> Option<f64> {
    let neg = s.starts_with('-');
    let clean = s.trim_start_matches(['+', '-']);
    let parts: Vec<&str> = clean.split(':').collect();
    if parts.len() != 4 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let sec: f64 = parts[2].parse().ok()?;
    let ms: f64 = parts[3].parse().ok()?;
    let total = h * 3600.0 + m * 60.0 + sec + ms / 1000.0;
    Some(if neg { 0.0 } else { total })
}

/// Extracts reassembled SPU bytes from one or more MPEG-2 PS packs containing Private Stream 1 (`0xBD`).
fn extract_mpeg_ps_spu(slice: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut expected_spu_size: Option<usize> = None;
    let mut locked_substream: Option<u8> = None;

    while i + 6 <= slice.len() {
        if slice[i] == 0x00 && slice[i + 1] == 0x00 && slice[i + 2] == 0x01 && slice[i + 3] == 0xBD
        {
            let pes_len = u16::from_be_bytes([slice[i + 4], slice[i + 5]]) as usize;
            let pes_end = (i + 6 + pes_len).min(slice.len());
            if i + 9 <= pes_end {
                let hdr_data_len = usize::from(slice[i + 8]);
                // After PES header comes 1-byte DVD substream ID (`0x20..=0x3F` for SPU).
                // Skip non-SPU `0xBD` packets (e.g. AC-3 `0x80`) and other subtitle tracks.
                let payload_start = i + 9 + hdr_data_len;
                if payload_start < pes_end {
                    let substream_id = slice[payload_start];
                    if (0x20..=0x3F).contains(&substream_id) {
                        let target_substream = *locked_substream.get_or_insert(substream_id);
                        let data_start = payload_start + 1;
                        if substream_id == target_substream && data_start < pes_end {
                            out.extend_from_slice(&slice[data_start..pes_end]);
                            if expected_spu_size.is_none() && out.len() >= 2 {
                                let sz = u16::from_be_bytes([out[0], out[1]]) as usize;
                                if sz >= 4 {
                                    expected_spu_size = Some(sz);
                                }
                            }
                            if let Some(target) = expected_spu_size
                                && out.len() >= target
                            {
                                out.truncate(target);
                                break;
                            }
                        }
                    }
                }
            }
            i = pes_end;
        } else {
            i += 1;
        }
    }

    // If the input was already raw SPU bytes (no PS headers), accept directly.
    if out.is_empty() && slice.len() >= 4 {
        let sz = u16::from_be_bytes([slice[0], slice[1]]) as usize;
        if sz >= 4 && sz <= slice.len() {
            return slice[..sz].to_vec();
        }
    }
    out
}

fn decode_dvd_spu(
    spu: &[u8],
    palette: &[[u8; 3]; 16],
) -> Option<(u32, u32, Vec<u8>, Option<f64>)> {
    if spu.len() < 4 {
        return None;
    }
    let ctrl_start = u16::from_be_bytes([spu[2], spu[3]]) as usize;
    if ctrl_start >= spu.len() || ctrl_start < 4 {
        return None;
    }

    let mut color_idx = [0usize; 4];
    let mut alpha = [0u8, 255, 255, 255];
    let mut best_alpha: Option<[u8; 4]> = None;
    let mut best_alpha_sum: u32 = 0;
    let mut x1 = 0u32;
    let mut x2 = 0u32;
    let mut y1 = 0u32;
    let mut y2 = 0u32;
    let mut field_offsets = [0usize; 2];
    let mut stop_delay_secs: Option<f64> = None;

    let mut seq = ctrl_start;
    let mut visited = 0usize;
    while seq + 4 <= spu.len() && visited < 32 {
        visited += 1;
        let delay_ticks = u16::from_be_bytes([spu[seq], spu[seq + 1]]);
        let next_seq = u16::from_be_bytes([spu[seq + 2], spu[seq + 3]]) as usize;
        let mut p = seq + 4;
        while p < spu.len() {
            let cmd = spu[p];
            p += 1;
            match cmd {
                0x00 | 0x01 => {} // Forced start / start display
                0x02 => {
                    // Stop display (delay is in STM ticks: delay * 1024 / 90000 seconds)
                    stop_delay_secs = Some(f64::from(delay_ticks) * 1024.0 / 90_000.0);
                }
                0x03 => {
                    if p + 2 <= spu.len() {
                        color_idx[3] = usize::from((spu[p] >> 4) & 0x0F);
                        color_idx[2] = usize::from(spu[p] & 0x0F);
                        color_idx[1] = usize::from((spu[p + 1] >> 4) & 0x0F);
                        color_idx[0] = usize::from(spu[p + 1] & 0x0F);
                    }
                    p += 2;
                }
                0x04 => {
                    if p + 2 <= spu.len() {
                        let candidate = [
                            (spu[p + 1] & 0x0F) * 17,
                            ((spu[p + 1] >> 4) & 0x0F) * 17,
                            (spu[p] & 0x0F) * 17,
                            ((spu[p] >> 4) & 0x0F) * 17,
                        ];
                        let sum: u32 = candidate.iter().map(|&a| u32::from(a)).sum();
                        if best_alpha.is_none() || sum > best_alpha_sum {
                            best_alpha = Some(candidate);
                            best_alpha_sum = sum;
                        }
                    }
                    p += 2;
                }
                0x05 => {
                    if p + 6 <= spu.len() {
                        x1 = (u32::from(spu[p]) << 4) | u32::from((spu[p + 1] >> 4) & 0x0F);
                        x2 = (u32::from(spu[p + 1] & 0x0F) << 8) | u32::from(spu[p + 2]);
                        y1 = (u32::from(spu[p + 3]) << 4) | u32::from((spu[p + 4] >> 4) & 0x0F);
                        y2 = (u32::from(spu[p + 4] & 0x0F) << 8) | u32::from(spu[p + 5]);
                    }
                    p += 6;
                }
                0x06 => {
                    if p + 4 <= spu.len() {
                        field_offsets[0] = u16::from_be_bytes([spu[p], spu[p + 1]]) as usize;
                        field_offsets[1] = u16::from_be_bytes([spu[p + 2], spu[p + 3]]) as usize;
                    }
                    p += 4;
                }
                0x07 => {
                    // CHG_COLCON: 2-byte big-endian parameter length (inclusive of the 2 length bytes)
                    if p + 2 > spu.len() {
                        break;
                    }
                    let len = u16::from_be_bytes([spu[p], spu[p + 1]]) as usize;
                    if len < 2 || p + len > spu.len() {
                        break;
                    }
                    p += len;
                }
                0xFF => break,
                _ => break,
            }
        }
        if next_seq == seq || next_seq >= spu.len() {
            break;
        }
        seq = next_seq;
    }

    if let Some(peak) = best_alpha {
        alpha = peak;
    }

    if x2 < x1 || y2 < y1 {
        return None;
    }
    let width = x2 - x1 + 1;
    let height = y2 - y1 + 1;
    if width == 0 || height == 0 || width > 2048 || height > 1200 {
        return None;
    }

    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    let mut lut = [[0u8; 4]; 4];
    for c in 0..4 {
        let rgb = palette[color_idx[c].min(15)];
        lut[c] = [rgb[0], rgb[1], rgb[2], alpha[c]];
    }

    // Decode even (field 0) and odd (field 1) scanlines using DVD 2-bit RLE nibbles
    for (field, &start_off) in field_offsets.iter().enumerate() {
        if start_off == 0 || start_off >= ctrl_start {
            continue;
        }
        let end_off = if field == 0 && field_offsets[1] > start_off && field_offsets[1] <= ctrl_start
        {
            field_offsets[1]
        } else {
            ctrl_start
        };
        let mut nibs = NibbleReader::new(&spu[start_off..end_off]);
        let mut row = field as u32;
        while row < height && !nibs.is_eof() {
            let mut col = 0u32;
            while col < width && !nibs.is_eof() {
                let Some((run_len, color)) = nibs.read_dvd_rle() else {
                    break;
                };
                let count = if run_len == 0 {
                    width - col
                } else {
                    run_len.min(width - col)
                };
                let px = lut[(color & 3) as usize];
                for _ in 0..count {
                    let pos = ((row as usize) * (width as usize) + (col as usize)) * 4;
                    rgba[pos..pos + 4].copy_from_slice(&px);
                    col += 1;
                }
            }
            nibs.align_byte();
            row += 2;
        }
    }

    Some((width, height, rgba, stop_delay_secs))
}

struct NibbleReader<'a> {
    data: &'a [u8],
    nibble_pos: usize,
}

impl<'a> NibbleReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            nibble_pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.nibble_pos / 2 >= self.data.len()
    }

    fn next_nibble(&mut self) -> Option<u16> {
        let byte_idx = self.nibble_pos / 2;
        if byte_idx >= self.data.len() {
            return None;
        }
        let byte = self.data[byte_idx];
        let val = if self.nibble_pos.is_multiple_of(2) {
            (byte >> 4) & 0x0F
        } else {
            byte & 0x0F
        };
        self.nibble_pos += 1;
        Some(u16::from(val))
    }

    fn align_byte(&mut self) {
        if !self.nibble_pos.is_multiple_of(2) {
            self.nibble_pos += 1;
        }
    }

    /// Reads a DVD SPU variable-length RLE code (1..4 nibbles) -> `(run_length, color_2bit)`.
    /// `run_length == 0` means fill to end of line.
    fn read_dvd_rle(&mut self) -> Option<(u32, u8)> {
        let n1 = self.next_nibble()?;
        if n1 >= 4 {
            return Some((u32::from(n1 >> 2), (n1 & 3) as u8));
        }
        let n2 = self.next_nibble()?;
        let v2 = (n1 << 4) | n2;
        if v2 >= 16 {
            return Some((u32::from(v2 >> 2), (v2 & 3) as u8));
        }
        let n3 = self.next_nibble()?;
        let v3 = (v2 << 4) | n3;
        if v3 >= 64 {
            return Some((u32::from(v3 >> 2), (v3 & 3) as u8));
        }
        let n4 = self.next_nibble()?;
        let v4 = (v3 << 4) | n4;
        Some((u32::from(v4 >> 2), (v4 & 3) as u8))
    }
}

fn has_visible_pixels(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 16)
}

/// Cleans raw Tesseract stdout output into tidy subtitle cue text.
pub fn cleanup_ocr_text(raw: &str) -> String {
    let lines: Vec<String> = raw
        .lines()
        .map(|l| {
            l.replace('\u{000C}', "")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_pgs_segment(buf: &mut Vec<u8>, pts_secs: f64, seg_type: u8, payload: &[u8]) {
        buf.extend_from_slice(&PGS_MAGIC.to_be_bytes());
        let pts = (pts_secs * 90_000.0).round() as u32;
        buf.extend_from_slice(&pts.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes()); // dts
        buf.push(seg_type);
        buf.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        buf.extend_from_slice(payload);
    }

    #[test]
    fn parses_synthetic_pgs_sup_with_rle_and_timing() {
        let mut sup = Vec::new();

        // Display Set 1 at t = 1.5s: 4x2 white-on-transparent block
        let mut pcs1 = vec![0u8; 11];
        pcs1[7] = PGS_EPOCH_START;
        pcs1[10] = 1; // 1 composition object
        push_pgs_segment(&mut sup, 1.5, PGS_SEG_PCS, &pcs1);

        // PDS: palette entry 1 = bright white (Y=235, Cr=128, Cb=128, A=255)
        let pds = vec![0, 0, 1, 235, 128, 128, 255];
        push_pgs_segment(&mut sup, 1.5, PGS_SEG_PDS, &pds);

        // ODS: 4x2, row 0 = [0, 1, 1, 0], row 1 = [1, 1, 1, 1]
        let mut ods = vec![
            0, 0, // object_id
            0, // version
            PGS_ODS_FIRST | PGS_ODS_LAST,
            0, 0, 0, // data len placeholder
            0, 4, // width = 4
            0, 2, // height = 2
        ];
        // RLE row 0: 1x transparent (0x00, 0x01), 2x color 1 (0x00, 0x82, 0x01), 1x transparent (0x00, 0x01), EOL (0x00, 0x00)
        ods.extend_from_slice(&[0x00, 0x01, 0x00, 0x82, 0x01, 0x00, 0x01, 0x00, 0x00]);
        // RLE row 1: 4x color 1 (0x00, 0x84, 0x01), EOL (0x00, 0x00)
        ods.extend_from_slice(&[0x00, 0x84, 0x01, 0x00, 0x00]);
        push_pgs_segment(&mut sup, 1.5, PGS_SEG_ODS, &ods);
        push_pgs_segment(&mut sup, 1.5, PGS_SEG_END, &[]);

        // Display Set 2 at t = 4.25s: clear screen (0 objects)
        let pcs2 = vec![0u8; 11];
        push_pgs_segment(&mut sup, 4.25, PGS_SEG_PCS, &pcs2);
        push_pgs_segment(&mut sup, 4.25, PGS_SEG_END, &[]);

        let frames = parse_pgs_sup(&sup).unwrap();
        assert_eq!(frames.len(), 1);
        let f = &frames[0];
        assert!((f.start_secs - 1.5).abs() < 0.001);
        assert!((f.end_secs - 4.25).abs() < 0.001);
        assert_eq!((f.width, f.height), (4, 2));
        // Pixel (0,0) transparent, pixel (1,0) opaque white
        assert_eq!(f.rgba[3], 0);
        assert_eq!(f.rgba[4 + 3], 255);
        assert!(f.rgba[4] >= 250);

        // OCR luma should invert bright white text into dark ink on white background
        let (ow, oh, luma) = f.to_ocr_luma_padded(2);
        assert_eq!((ow, oh), (8, 6));
        assert_eq!(luma[0], 255); // padding is white
        let px_1_0 = luma[2 * (ow as usize) + 3];
        assert!(px_1_0 < 20, "bright white text should become dark ink, got {px_1_0}");
    }

    #[test]
    fn parses_synthetic_vobsub_idx_and_spu() {
        let idx = "\
# VobSub index file, v7
palette: 000000, ffffff, 808080, ff0000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000
timestamp: 00:00:02:500, filepos: 000000000
";
        // Build a raw SPU (4x2) with field 0 at offset 4 (1 byte: 0x00 0x01 => fill EOL color 1)
        // and field 1 at offset 6 (0x00 0x01 => fill EOL color 1), control table at offset 8.
        let mut spu = Vec::new();
        spu.extend_from_slice(&[0x00, 0x00]); // total size placeholder
        spu.extend_from_slice(&[0x00, 0x08]); // ctrl_start = 8
        // Field 0 (offset 4): 4 nibbles 0x0, 0x0, 0x0, 0x1 -> run_len=0 (EOL), color=1
        spu.extend_from_slice(&[0x00, 0x01]);
        // Field 1 (offset 6): fill EOL color 1
        spu.extend_from_slice(&[0x00, 0x01]);
        // Control seq 1 at offset 8 (delay=0, next=27)
        let seq1_start = spu.len();
        assert_eq!(seq1_start, 8);
        let mut ctrl1 = Vec::new();
        ctrl1.extend_from_slice(&[0x00, 0x00]); // delay = 0
        ctrl1.extend_from_slice(&[0x00, 0x00]); // next placeholder
        ctrl1.extend_from_slice(&[0x03, 0x32, 0x10]); // palette: c3=3, c2=2, c1=1 (white), c0=0
        ctrl1.extend_from_slice(&[0x04, 0xFF, 0xF0]); // alpha: c3=F, c2=F, c1=F (255), c0=0
        // Area x1=0, x2=3, y1=0, y2=1 -> (4x2)
        ctrl1.extend_from_slice(&[0x05, 0x00, 0x00, 0x03, 0x00, 0x00, 0x01]);
        // Field offsets: even=4, odd=6
        ctrl1.extend_from_slice(&[0x06, 0x00, 0x04, 0x00, 0x06]);
        ctrl1.push(0x01); // start display
        ctrl1.push(0xFF); // end cmd
        let seq2_start = seq1_start + ctrl1.len();
        ctrl1[2..4].copy_from_slice(&(seq2_start as u16).to_be_bytes());
        spu.extend_from_slice(&ctrl1);

        // Control seq 2: stop display after ~2.0s (176 * 1024 / 90000 = 2.002s)
        spu.extend_from_slice(&176u16.to_be_bytes());
        spu.extend_from_slice(&(seq2_start as u16).to_be_bytes());
        spu.push(0x02); // stop display
        spu.push(0xFF);

        let total = spu.len() as u16;
        spu[0..2].copy_from_slice(&total.to_be_bytes());

        let frames = parse_vobsub_idx_sub(idx, &spu).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].width, frames[0].height), (4, 2));
        assert!((frames[0].start_secs - 2.5).abs() < 0.001);
        assert!((frames[0].end_secs - 4.502).abs() < 0.02);
        assert_eq!(frames[0].rgba[0..4], [255, 255, 255, 255]);
    }

    #[test]
    fn pgs_composites_multi_object_display_sets_vertically() {
        let mut sup = Vec::new();
        let mut pcs = vec![0u8; 11];
        pcs[10] = 2; // 2 simultaneous composition objects
        push_pgs_segment(&mut sup, 1.0, PGS_SEG_PCS, &pcs);
        // Palette entry 1 = bright white
        push_pgs_segment(&mut sup, 1.0, PGS_SEG_PDS, &[0, 0, 1, 235, 128, 128, 255]);

        // Object 0: 4x1 solid white
        let mut ods0 = vec![0, 0, 0, PGS_ODS_FIRST | PGS_ODS_LAST, 0, 0, 0, 0, 4, 0, 1];
        ods0.extend_from_slice(&[0x00, 0x84, 0x01, 0x00, 0x00]);
        push_pgs_segment(&mut sup, 1.0, PGS_SEG_ODS, &ods0);

        // Object 1: 6x2 solid white
        let mut ods1 = vec![0, 1, 0, PGS_ODS_FIRST | PGS_ODS_LAST, 0, 0, 0, 0, 6, 0, 2];
        ods1.extend_from_slice(&[0x00, 0x86, 0x01, 0x00, 0x00, 0x00, 0x86, 0x01, 0x00, 0x00]);
        push_pgs_segment(&mut sup, 1.0, PGS_SEG_ODS, &ods1);
        push_pgs_segment(&mut sup, 1.0, PGS_SEG_END, &[]);

        // Clear screen at t = 3.0s
        push_pgs_segment(&mut sup, 3.0, PGS_SEG_PCS, &[0u8; 11]);
        push_pgs_segment(&mut sup, 3.0, PGS_SEG_END, &[]);

        let frames = parse_pgs_sup(&sup).unwrap();
        assert_eq!(frames.len(), 1);
        // Width = max(4, 6) = 6; height = 1 + 8 (gap) + 2 = 11
        assert_eq!((frames[0].width, frames[0].height), (6, 11));
        // Top object (width 4) is centered in width 6 -> x=1..5 on row 0 is opaque white
        assert_eq!(frames[0].rgba[4 + 3], 255);
        // Bottom object row 9 has opaque white pixels at x=5
        let bottom_px = (9 * 6 + 5) * 4;
        assert_eq!(frames[0].rgba[bottom_px + 3], 255);
    }

    #[test]
    fn vobsub_handles_utf8_comments_and_fadeout_dcsq() {
        // Non-ASCII comment whose byte offset 3 falls inside a multi-byte UTF-8 char must not panic
        let idx = "#日本語コメント\nid: ja, index: 0\ntimestamp: 00:00:01:000, filepos: 000000000\n";
        let entries = parse_vobsub_idx_entries(idx);
        assert_eq!(entries.len(), 1);

        // SPU with 2 DCSQs: seq1 sets visible alpha (0xFFF0), seq2 fades alpha to 0x0000 + stop
        let mut spu = vec![0x00, 0x00]; // total size patched below
        let rle: &[u8] = &[0x11, 0x00, 0x00, 0x11, 0x00, 0x00]; // 4x2 solid color 1
        let ctrl_start = 4 + rle.len();
        spu.extend_from_slice(&(ctrl_start as u16).to_be_bytes());
        spu.extend_from_slice(rle);

        let mut seq1 = vec![0x00, 0x00, 0x00, 0x00]; // delay=0, next patched below
        seq1.extend_from_slice(&[0x03, 0x32, 0x10]); // SET_COLOR
        seq1.extend_from_slice(&[0x04, 0xFF, 0xF0]); // SET_CONTR (visible)
        seq1.extend_from_slice(&[0x05, 0x00, 0x00, 0x03, 0x00, 0x00, 0x01]); // 4x2 box
        seq1.extend_from_slice(&[0x06, 0x00, 0x04, 0x00, 0x07]); // field offsets
        seq1.extend_from_slice(&[0x01, 0xFF]); // STA_DSP, END
        let seq2_off = ctrl_start + seq1.len();
        seq1[2..4].copy_from_slice(&(seq2_off as u16).to_be_bytes());

        let mut seq2 = vec![0x00, 0x5A]; // delay=90 ticks (~1.0s)
        seq2.extend_from_slice(&(seq2_off as u16).to_be_bytes()); // self-loop end
        seq2.extend_from_slice(&[0x04, 0x00, 0x00, 0x02, 0xFF]); // fade to 0 + STP_DSP

        spu.extend_from_slice(&seq1);
        spu.extend_from_slice(&seq2);
        let total_len = spu.len() as u16;
        spu[0..2].copy_from_slice(&total_len.to_be_bytes());

        let mut palette = [[0u8; 3]; 16];
        palette[1] = [255, 255, 255];
        let (w, h, rgba, stop) = decode_dvd_spu(&spu, &palette).expect("fade-out cue must decode");
        assert_eq!((w, h), (4, 2));
        assert!(stop.is_some());
        assert_eq!(rgba[0..4], [255, 255, 255, 255]);
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratio {
    pub numerator: i64,
    pub denominator: i64,
}

impl Ratio {
    pub fn new(numerator: i64, denominator: i64) -> Option<Self> {
        if denominator == 0 {
            return None;
        }
        Some(Self {
            numerator,
            denominator,
        })
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "0:1" || trimmed == "0/0" || trimmed == "N/A" {
            return None;
        }
        for sep in [':', '/'] {
            if let Some((a, b)) = trimmed.split_once(sep)
                && let (Ok(num), Ok(den)) = (a.parse::<i64>(), b.parse::<i64>()) {
                    return Self::new(num, den);
                }
        }
        if let Ok(value) = trimmed.parse::<f64>()
            && value.is_finite() && value > 0.0 {
                return Self::new((value * 10_000.0).round() as i64, 10_000);
            }
        None
    }

    pub fn as_f64(&self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }

    pub fn display(&self) -> String {
        format!("{}:{}", self.numerator, self.denominator)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRate {
    pub numerator: i64,
    pub denominator: i64,
}

impl FrameRate {
    pub fn parse(raw: &str) -> Option<Self> {
        let ratio = Ratio::parse(raw)?;
        if ratio.numerator <= 0 || ratio.denominator <= 0 {
            return None;
        }
        Some(Self {
            numerator: ratio.numerator,
            denominator: ratio.denominator,
        })
    }

    pub fn as_f64(&self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }

    pub fn display(&self) -> String {
        let fps = self.as_f64();
        if (fps - fps.round()).abs() < 0.005 {
            format!("{} fps", fps.round() as i64)
        } else {
            format!("{fps:.2} fps")
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HdrInfo {
    pub mastering_display: Option<String>,
    pub content_light_level: Option<String>,
    pub dolby_vision: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoStream {
    pub index: Option<usize>,
    pub codec: Option<String>,
    pub codec_long_name: Option<String>,
    pub profile: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub pixel_format: Option<String>,
    pub has_alpha: bool,
    pub pixel_aspect_ratio: Option<Ratio>,
    pub display_aspect_ratio: Option<Ratio>,
    pub frame_rate: Option<FrameRate>,
    pub bit_depth: Option<u32>,
    pub bit_rate: Option<u64>,
    pub duration: Option<f64>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_space: Option<String>,
    pub color_range: Option<String>,
    pub field_order: Option<String>,
    pub is_interlaced: Option<bool>,
    pub rotation: Option<i32>,
    pub hdr: Option<HdrInfo>,
}

impl VideoStream {
    pub fn is_quarter_turn_rotated(&self) -> bool {
        self.rotation.map(|r| r.abs() % 180 == 90).unwrap_or(false)
    }

    pub fn oriented_dimensions(&self) -> Option<(u32, u32)> {
        let (w, h) = (self.width?, self.height?);
        if self.is_quarter_turn_rotated() {
            Some((h, w))
        } else {
            Some((w, h))
        }
    }

    pub fn dynamic_range_label(&self) -> Option<&'static str> {
        let has_dv = self
            .hdr
            .as_ref()
            .and_then(|h| h.dolby_vision.as_ref())
            .is_some();
        if has_dv {
            return Some("Dolby Vision");
        }
        match self.color_transfer.as_deref() {
            Some("smpte2084") => Some("HDR10"),
            Some("arib-std-b67") => Some("HLG"),
            Some(_) => Some("SDR"),
            None => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioStream {
    pub index: Option<usize>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub codec_long_name: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub channel_layout: Option<String>,
    pub bit_depth: Option<u32>,
    pub bit_rate: Option<u64>,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubtitleStream {
    pub index: Option<usize>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaMetadata {
    pub duration: Option<f64>,
    pub format_name: Option<String>,
    pub format_long_name: Option<String>,
    pub size_bytes: Option<u64>,
    pub bit_rate: Option<u64>,
    pub timecode: Option<String>,
    pub title: Option<String>,
    pub comment: Option<String>,
    pub video_streams: Vec<VideoStream>,
    pub audio_streams: Vec<AudioStream>,
    pub subtitle_streams: Vec<SubtitleStream>,
}

impl MediaMetadata {
    pub fn primary_video(&self) -> Option<&VideoStream> {
        self.video_streams.first()
    }

    pub fn has_video(&self) -> bool {
        !self.video_streams.is_empty()
    }

    pub fn has_audio(&self) -> bool {
        !self.audio_streams.is_empty()
    }

    /// Compact summary matching Aagedal Media Converter's queue row info line,
    /// e.g. `1920×1080 · 25 fps · h264 · HDR10`.
    pub fn video_format_summary(&self) -> Option<String> {
        let v = self.primary_video()?;
        let mut parts = Vec::new();
        if let Some((w, h)) = v.oriented_dimensions() {
            parts.push(format!("{w}×{h}"));
        }
        if let Some(fps) = &v.frame_rate {
            parts.push(fps.display());
        }
        if let Some(codec) = &v.codec {
            parts.push(codec.to_uppercase());
        }
        if v.is_interlaced == Some(true) {
            parts.push("Interlaced".to_string());
        }
        if let Some(dr) = v.dynamic_range_label()
            && dr != "SDR" {
                parts.push(dr.to_string());
            }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }

    pub fn audio_summary(&self) -> Option<String> {
        let a = self.audio_streams.first()?;
        let mut parts = Vec::new();
        if let Some(codec) = &a.codec {
            parts.push(codec.to_uppercase());
        }
        if let Some(ch) = a.channels {
            parts.push(match ch {
                1 => "Mono".to_string(),
                2 => "Stereo".to_string(),
                n => format!("{n}ch"),
            });
        }
        if let Some(sr) = a.sample_rate {
            parts.push(format!("{:.1} kHz", sr as f64 / 1000.0));
        }
        if self.audio_streams.len() > 1 {
            parts.push(format!("(+{} tracks)", self.audio_streams.len() - 1));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }
}

pub fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "--:--".to_string();
    }
    let total = seconds.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_timecode(seconds: f64, fps: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "00:00:00:00".to_string();
    }
    let rate = if fps.is_finite() && fps > 0.0 {
        fps
    } else {
        25.0
    };
    let total_frames = (seconds * rate).floor() as u64;
    let fps_int = rate.round().max(1.0) as u64;
    let frames = total_frames % fps_int;
    let total_secs = total_frames / fps_int;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02}:{frames:02}")
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_and_framerate_parsing() {
        let r = Ratio::parse("16:9").unwrap();
        assert_eq!(r.numerator, 16);
        assert_eq!(r.denominator, 9);

        let fr = FrameRate::parse("30000/1001").unwrap();
        assert_eq!(fr.display(), "29.97 fps");

        let fr25 = FrameRate::parse("25/1").unwrap();
        assert_eq!(fr25.display(), "25 fps");
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(format_duration(65.0), "01:05");
        assert_eq!(format_duration(3661.0), "01:01:01");
        assert_eq!(format_bytes(1_572_864), "1.5 MB");
        assert_eq!(format_timecode(61.5, 25.0), "00:01:01:12");
    }
}

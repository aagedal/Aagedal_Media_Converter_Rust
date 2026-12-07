use amc_metadata::{C2paData, CameraMetadata, XmpData};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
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

/// Returns `true` when an FFmpeg pixel format name genuinely carries an alpha channel.
/// Avoids false positives on formats containing `'a'` such as `gray`, `pal8`, `vaapi`, or `cuda`.
pub fn pixel_format_has_alpha(pix_fmt: &str) -> bool {
    let pf = pix_fmt.trim().to_ascii_lowercase();
    if pf.is_empty() {
        return false;
    }
    pf.starts_with("rgba")
        || pf.starts_with("bgra")
        || pf.starts_with("argb")
        || pf.starts_with("abgr")
        || pf.starts_with("yuva")
        || pf.starts_with("gbra")
        || pf.starts_with("ya8")
        || pf.starts_with("ya16")
        || pf.starts_with("ayuv")
        || pf.starts_with("vuya")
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
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
}

impl AudioStream {
    pub fn display_label(&self, track_number: usize) -> String {
        let mut parts = vec![format!("Track {track_number}")];
        if let Some(title) = self.title.as_deref().filter(|t| !t.is_empty()) {
            parts.push(title.to_string());
        }
        if let Some(layout) = self.channel_layout.as_deref().filter(|l| !l.is_empty()) {
            parts.push(layout.to_string());
        } else if let Some(ch) = self.channels {
            parts.push(match ch {
                1 => "Mono".to_string(),
                2 => "Stereo".to_string(),
                n => format!("{n} ch"),
            });
        }
        parts.join(" • ")
    }

    pub fn technical_details(&self) -> String {
        let mut parts = Vec::new();
        if let Some(codec) = self.codec.as_deref() {
            parts.push(codec.to_uppercase());
        }
        if let Some(sr) = self.sample_rate {
            parts.push(format!("{:.1} kHz", sr as f64 / 1000.0));
        }
        if let Some(br) = self.bit_rate {
            parts.push(format_bitrate(br));
        }
        if let Some(lang) = self.language.as_deref().filter(|l| !l.is_empty() && *l != "und") {
            parts.push(lang.to_uppercase());
        }
        parts.join(" • ")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub start_time: f64,
    pub end_time: Option<f64>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataStream {
    pub index: Option<usize>,
    pub codec: Option<String>,
    pub codec_tag: Option<String>,
    pub handler_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum C2paStatus {
    #[default]
    Unknown,
    NotFound,
    Present {
        detail: String,
    },
}

impl C2paStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Unknown => "Not checked".to_string(),
            Self::NotFound => "None detected".to_string(),
            Self::Present { detail } => format!("Present ({detail})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetadataDiffRow {
    pub section: &'static str,
    pub label: &'static str,
    pub left: String,
    pub right: String,
    pub differs: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubtitleStream {
    pub index: Option<usize>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentStream {
    pub index: Option<usize>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub description: Option<String>,
    pub size_bytes: Option<u64>,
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
    #[serde(default)]
    pub attachments: Vec<AttachmentStream>,
    #[serde(default)]
    pub data_streams: Vec<DataStream>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    #[serde(default)]
    pub c2pa: C2paStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c2pa_data: Option<C2paData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xmp: Option<XmpData>,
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

    /// Counts how many FFmpeg `0:t:<n>` non-image attachment streams (e.g. Matroska subtitle fonts)
    /// are present in this container, matching `SubtitleAttachmentPlan::ffmpeg_attachment_stream_count`.
    pub fn ffmpeg_attachment_stream_count(&self) -> usize {
        let mimes: Vec<&str> = self
            .attachments
            .iter()
            .map(|a| a.mime_type.as_deref().unwrap_or(""))
            .collect();
        crate::subtitles::SubtitleAttachmentPlan::ffmpeg_attachment_stream_count(&mimes)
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

    pub fn comparison_rows(&self, other: &MediaMetadata) -> Vec<MetadataDiffRow> {
        let mut rows = Vec::new();
        let mut push = |section: &'static str, label: &'static str, l: String, r: String| {
            let differs = l != r;
            rows.push(MetadataDiffRow {
                section,
                label,
                left: l,
                right: r,
                differs,
            });
        };

        let dash = "—".to_string();
        push(
            "Container",
            "Format",
            self.format_long_name.clone().unwrap_or_else(|| dash.clone()),
            other.format_long_name.clone().unwrap_or_else(|| dash.clone()),
        );
        push(
            "Container",
            "Duration",
            self.duration.map(format_duration).unwrap_or_else(|| dash.clone()),
            other.duration.map(format_duration).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Container",
            "File Size",
            self.size_bytes.map(format_bytes).unwrap_or_else(|| dash.clone()),
            other.size_bytes.map(format_bytes).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Container",
            "Overall Bitrate",
            self.bit_rate.map(format_bitrate).unwrap_or_else(|| dash.clone()),
            other.bit_rate.map(format_bitrate).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Container",
            "Timecode",
            self.timecode.clone().unwrap_or_else(|| dash.clone()),
            other.timecode.clone().unwrap_or_else(|| dash.clone()),
        );
        push(
            "Container",
            "C2PA Credentials",
            self.c2pa.label(),
            other.c2pa.label(),
        );

        let lv = self.primary_video();
        let rv = other.primary_video();
        push(
            "Video",
            "Codec",
            lv.and_then(|v| v.codec.clone()).unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.codec.clone()).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Profile",
            lv.and_then(|v| v.profile.clone()).unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.profile.clone()).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Resolution",
            lv.and_then(|v| v.oriented_dimensions())
                .map(|(w, h)| format!("{w}×{h}"))
                .unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.oriented_dimensions())
                .map(|(w, h)| format!("{w}×{h}"))
                .unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Frame Rate",
            lv.and_then(|v| v.frame_rate.as_ref().map(FrameRate::display))
                .unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.frame_rate.as_ref().map(FrameRate::display))
                .unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Pixel Format",
            lv.and_then(|v| v.pixel_format.clone()).unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.pixel_format.clone()).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Dynamic Range",
            lv.and_then(|v| v.dynamic_range_label())
                .map(str::to_string)
                .unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.dynamic_range_label())
                .map(str::to_string)
                .unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Color Space",
            lv.and_then(|v| v.color_space.clone()).unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.color_space.clone()).unwrap_or_else(|| dash.clone()),
        );
        push(
            "Video",
            "Video Bitrate",
            lv.and_then(|v| v.bit_rate).map(format_bitrate).unwrap_or_else(|| dash.clone()),
            rv.and_then(|v| v.bit_rate).map(format_bitrate).unwrap_or_else(|| dash.clone()),
        );

        push(
            "Audio",
            "Track Count",
            self.audio_streams.len().to_string(),
            other.audio_streams.len().to_string(),
        );
        push(
            "Audio",
            "Primary Track",
            self.audio_summary().unwrap_or_else(|| dash.clone()),
            other.audio_summary().unwrap_or_else(|| dash.clone()),
        );
        push(
            "Streams",
            "Subtitles / Chapters",
            format!("{} sub · {} ch", self.subtitle_streams.len(), self.chapters.len()),
            format!("{} sub · {} ch", other.subtitle_streams.len(), other.chapters.len()),
        );

        if self.camera.is_some() || other.camera.is_some() {
            let cam_name = |c: Option<&CameraMetadata>| -> String {
                let Some(cam) = c else { return dash.clone() };
                let parts: Vec<&str> = [cam.make.as_deref(), cam.model.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect();
                if parts.is_empty() {
                    dash.clone()
                } else {
                    parts.join(" ")
                }
            };
            let cam_gamma = |c: Option<&CameraMetadata>| -> String {
                let Some(cam) = c else { return dash.clone() };
                let parts: Vec<&str> = [
                    cam.capture_gamma.as_deref(),
                    cam.capture_color_primaries.as_deref(),
                ]
                .into_iter()
                .flatten()
                .collect();
                if parts.is_empty() {
                    dash.clone()
                } else {
                    parts.join(" / ")
                }
            };
            push(
                "Camera",
                "Make / Model",
                cam_name(self.camera.as_ref()),
                cam_name(other.camera.as_ref()),
            );
            push(
                "Camera",
                "Gamma / Gamut",
                cam_gamma(self.camera.as_ref()),
                cam_gamma(other.camera.as_ref()),
            );
        }

        rows
    }
}

pub fn format_bitrate(bps: u64) -> String {
    if bps >= 1_000_000 {
        format!("{:.2} Mbps", bps as f64 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{:.0} kbps", bps as f64 / 1_000.0)
    } else {
        format!("{bps} bps")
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

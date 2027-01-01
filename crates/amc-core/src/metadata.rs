use amc_metadata::{AscCdl, C2paData, CameraMetadata, XmpData};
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
    /// Chroma sample siting (`left`, `topleft`, …); `None` when unspecified.
    #[serde(default)]
    pub chroma_location: Option<String>,
    /// Embedded CEA-608/708 captions in the video bitstream.
    #[serde(default)]
    pub has_closed_captions: bool,
}

impl VideoStream {
    /// Chroma subsampling read from the pixel format (Swift `chromaSubsampling`): `4:2:0`,
    /// `4:2:2`, `4:4:4`, `4:1:1`, `4:1:0` or `4:0:0`; `None` for RGB and unknown formats.
    pub fn chroma_subsampling(&self) -> Option<&'static str> {
        let pf = self.pixel_format.as_deref()?.to_ascii_lowercase();
        let family = |prefixes: &[&str]| prefixes.iter().any(|p| pf.starts_with(p));
        if family(&["yuv420", "yuva420", "yuvj420", "nv12", "nv21", "p010", "p012", "p016"]) {
            Some("4:2:0")
        } else if family(&["yuv422", "yuva422", "yuvj422", "nv16", "nv20", "p210", "p212", "p216", "uyvy422", "yuyv422", "yvyu422", "v210", "y210", "y212"]) {
            Some("4:2:2")
        } else if family(&["yuv444", "yuva444", "yuvj444", "nv24", "nv42", "p410", "p412", "p416", "ayuv", "vuya", "vuyx", "xv30", "xv36", "v30x", "y410", "y412"]) {
            Some("4:4:4")
        } else if family(&["yuv411", "yuvj411", "uyyvyy411"]) {
            Some("4:1:1")
        } else if family(&["yuv410"]) {
            Some("4:1:0")
        } else if family(&["gray", "ya8", "ya16", "y400"]) {
            Some("4:0:0")
        } else {
            None
        }
    }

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
    /// MXF ST 377-4 channel label(s), as `Name (Symbol)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mca_label: Option<String>,
    /// MXF ST 377-4 soundfield group, as `Name (Symbol)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mca_soundfield_group: Option<String>,
}

impl AudioStream {
    /// Returns `true` if FFmpeg can decode this audio stream.
    /// Skips unsupported codecs such as Apple's `apac` spatial audio (Swift `FFMPEGProbeService`).
    pub fn is_decodable(&self) -> bool {
        let Some(codec) = self.codec.as_deref().map(str::trim) else {
            return true;
        };
        if codec.is_empty() {
            return false;
        }
        !matches!(codec.to_ascii_lowercase().as_str(), "apac")
    }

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

/// Multi-file metadata comparison row supporting 2 or more files side by side
/// (ported from Swift `MetadataTable.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetadataCompareRow {
    pub section: String,
    pub label: String,
    pub values: Vec<String>,
    pub differs: bool,
    /// Stream header ("Audio 2") carrying a per-file summary such as "AAC · 2 ch · NOR"
    /// (Swift `MetadataTableRow.Kind.streamHeader`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_header: bool,
    /// Stream index within the section; a header and its field rows share it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
}

impl MetadataCompareRow {
    /// True for ordinary field rows (headers aren't counted as fields).
    pub fn is_field(&self) -> bool {
        !self.is_header
    }
}

/// Narrows comparison rows to a search query and/or differing values (Swift
/// `MetadataTableFilter.apply`). `query` must already be lowercased. A stream header survives
/// when any field row of its stream does.
pub fn filter_comparison_rows<'a>(
    rows: &'a [MetadataCompareRow],
    query: &str,
    diffs_only: bool,
) -> Vec<&'a MetadataCompareRow> {
    let query = query.trim();
    let keep_field = |r: &MetadataCompareRow| {
        if diffs_only && !r.differs {
            return false;
        }
        query.is_empty()
            || r.section.to_lowercase().contains(query)
            || r.label.to_lowercase().contains(query)
            || r.values.iter().any(|v| v.to_lowercase().contains(query))
    };
    let kept_groups: std::collections::HashSet<(&str, usize)> = rows
        .iter()
        .filter(|r| r.is_field() && keep_field(r))
        .filter_map(|r| r.group.map(|g| (r.section.as_str(), g)))
        .collect();
    rows.iter()
        .filter(|r| {
            if r.is_header {
                r.group
                    .is_some_and(|g| kept_groups.contains(&(r.section.as_str(), g)))
            } else {
                keep_field(r)
            }
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubtitleStream {
    pub index: Option<usize>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_forced: bool,
    /// Marked for the deaf and hard of hearing (SDH).
    #[serde(default)]
    pub is_hearing_impaired: bool,
}

/// "nor" -> "Norwegian (NOR)" (Swift `MetadataTable.languageName`); undetermined and unknown
/// codes stay as written, in upper case.
pub fn language_name(code: &str) -> String {
    let upper = code.trim().to_uppercase();
    if upper.is_empty() || upper == "UND" {
        return upper;
    }
    match crate::subtitle_routing::language_display_name(code) {
        "Undetermined" => upper,
        name => format!("{name} ({upper})"),
    }
}

impl SubtitleStream {
    pub fn is_bitmap(&self) -> bool {
        self.codec
            .as_deref()
            .is_some_and(crate::subtitles::is_bitmap_subtitle_codec)
    }

    pub fn display_label(&self, track_number: usize) -> String {
        let mut parts = vec![format!("Track {track_number}")];
        if let Some(title) = self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            parts.push(title.trim().to_string());
        } else if let Some(lang) = self
            .language
            .as_deref()
            .filter(|l| !l.trim().is_empty() && !l.eq_ignore_ascii_case("und"))
        {
            parts.push(crate::subtitle_routing::language_display_name(lang).to_string());
        }
        if self.is_forced {
            parts.push("Forced".to_string());
        }
        if self.is_default {
            parts.push("Default".to_string());
        }
        parts.join(" • ")
    }

    pub fn technical_details(&self) -> String {
        let mut parts = Vec::new();
        if let Some(codec) = self.codec.as_deref().filter(|c| !c.trim().is_empty()) {
            if self.is_bitmap() {
                parts.push(format!("{} (Bitmap)", codec.to_uppercase()));
            } else {
                parts.push(codec.to_uppercase());
            }
        }
        if let Some(lang) = self
            .language
            .as_deref()
            .filter(|l| !l.trim().is_empty() && !l.eq_ignore_ascii_case("und"))
        {
            parts.push(lang.to_uppercase());
        }
        parts.join(" • ")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentStream {
    pub index: Option<usize>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub description: Option<String>,
    pub size_bytes: Option<u64>,
}

/// Where a start timecode was read from (Swift `TimecodeSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TimecodeSource {
    TmcdTrack,
    QuicktimeUdta,
    XmpDm,
    XmpDmAlt,
    MxfMaterialPackage,
    MxfFilePackage,
    SonyNrt,
    RedR3d,
}

impl TimecodeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::TmcdTrack => "QuickTime Timecode Track",
            Self::QuicktimeUdta => "QuickTime User Data",
            Self::XmpDm => "XMP Start",
            Self::XmpDmAlt => "XMP Alternate",
            Self::MxfMaterialPackage => "MXF Material Package",
            Self::MxfFilePackage => "MXF File Package",
            Self::SonyNrt => "Sony NRT",
            Self::RedR3d => "RED R3D",
        }
    }
}

/// One start timecode and the place it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimecodeEntry {
    pub source: TimecodeSource,
    pub value: String,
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
    /// Every start timecode found, one per source, in [`TimecodeSource`] order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timecodes: Vec<TimecodeEntry>,
    /// MPEG-TS service names, with the provider in brackets when the SDT carries one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broadcast_services: Vec<String>,
    /// Problems the prober reported while reading the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// File system creation time (seconds since 1970), the fallback for "Date Created".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_created_secs: Option<i64>,
    /// File system modification time (seconds since 1970), the fallback for "Date Modified".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_modified_secs: Option<i64>,
}

/// `value` when it's an http(s) URL with a host (Swift `ContainerTextMetadata.webURL`).
fn web_url(value: &str) -> Option<String> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty() && !value.contains(char::is_whitespace)).then(|| value.to_string())
}

/// Seconds since 1970 for an ISO 8601 date such as `2024-05-01T10:20:30.000000Z` or
/// `2024-05-01 10:20:30+02:00`. A date without a zone is read as UTC.
pub fn parse_iso8601_epoch(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let digits = |s: &str| -> Option<i64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
    };
    let year = digits(raw.get(0..4)?)?;
    let month = digits(raw.get(5..7)?)?;
    let day = digits(raw.get(8..10)?)?;
    if raw.get(4..5)? != "-" || raw.get(7..8)? != "-" || !(1..=12).contains(&month) {
        return None;
    }
    let (hour, minute, second, rest) = match raw.get(10..11) {
        Some("T" | "t" | " ") => {
            let hour = digits(raw.get(11..13)?)?;
            let minute = digits(raw.get(14..16)?)?;
            let (second, rest) = match raw.get(16..17) {
                Some(":") => (digits(raw.get(17..19)?)?, raw.get(19..).unwrap_or("")),
                _ => (0, raw.get(16..).unwrap_or("")),
            };
            (hour, minute, second, rest)
        }
        _ => (0, 0, 0, raw.get(10..).unwrap_or("")),
    };
    let rest = match rest.strip_prefix('.') {
        Some(frac) => frac.trim_start_matches(|c: char| c.is_ascii_digit()),
        None => rest,
    }
    .trim();
    let offset = match rest.chars().next() {
        None | Some('Z' | 'z') => 0,
        Some(sign @ ('+' | '-')) => {
            let zone: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
            let hours = digits(zone.get(0..2)?)?;
            let minutes = zone.get(2..4).and_then(digits).unwrap_or(0);
            let secs = hours * 3600 + minutes * 60;
            if sign == '-' { -secs } else { secs }
        }
        Some(_) => return None,
    };
    // Howard Hinnant's days-from-civil algorithm.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// `YYYY-MM-DD HH:MM` for an ISO 8601 date: converted to local time when it names a zone,
/// else shown as the camera's wall-clock time.
fn display_iso8601_date(raw: &str) -> Option<String> {
    let epoch = parse_iso8601_epoch(raw)?;
    if crate::camera_card::iso8601_has_zone(raw) {
        Some(format_local_date_time(epoch))
    } else {
        let (day, time) = crate::camera_card::civil_day_and_time(epoch);
        Some(if raw.trim().len() > 10 { format!("{day} {time}") } else { day })
    }
}

/// `YYYY-MM-DD HH:MM` in the local time zone for seconds since 1970.
pub fn format_local_date_time(epoch_secs: i64) -> String {
    let local = epoch_secs + crate::local_time::local_utc_offset_at(epoch_secs);
    let (day, time) = crate::camera_card::civil_day_and_time(local);
    format!("{day} {time}")
}

impl MediaMetadata {
    fn tag_ci(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|key| {
            self.tags
                .iter()
                .find(|(k, v)| k.eq_ignore_ascii_case(key) && !v.trim().is_empty())
                .map(|(_, v)| v.trim().to_string())
        })
    }

    /// Where the file was downloaded from: a PURL / source URL / webpage URL tag, or a
    /// comment that is only a web link (Swift `ContainerTextMetadata.sourceURL`).
    pub fn source_url(&self) -> Option<String> {
        self.tag_ci(&["purl", "source_url", "webpage_url"])
            .and_then(|v| web_url(&v))
            .or_else(|| self.comment.as_deref().and_then(web_url))
    }

    /// Apple Live Photo pairing identifier.
    pub fn live_photo_id(&self) -> Option<String> {
        self.tag_ci(&["com.apple.quicktime.content.identifier"])
    }

    /// Container or camera creation date, else the file system's (Swift "Date Created").
    pub fn date_created_display(&self) -> Option<String> {
        self.tag_ci(&["creation_time", "com.apple.quicktime.creationdate", "date"])
            .and_then(|v| display_iso8601_date(&v))
            .or_else(|| {
                self.camera
                    .as_ref()
                    .and_then(|c| c.creation_date.as_deref())
                    .and_then(display_iso8601_date)
            })
            .or_else(|| {
                self.xmp
                    .as_ref()
                    .and_then(|x| x.create_date.as_deref())
                    .and_then(display_iso8601_date)
            })
            .or_else(|| self.file_created_secs.map(format_local_date_time))
    }

    /// Container modification date, else the file system's (Swift "Date Modified").
    pub fn date_modified_display(&self) -> Option<String> {
        self.tag_ci(&["modification_time"])
            .and_then(|v| display_iso8601_date(&v))
            .or_else(|| {
                self.xmp
                    .as_ref()
                    .and_then(|x| x.modify_date.as_deref())
                    .and_then(display_iso8601_date)
            })
            .or_else(|| self.file_modified_secs.map(format_local_date_time))
    }

    /// The first timecode by source, else the single probed timecode.
    pub fn primary_timecode(&self) -> Option<String> {
        self.timecodes
            .first()
            .map(|t| t.value.clone())
            .or_else(|| self.timecode.clone())
    }

    /// Timecode rows: one per source when the files carry several, so disagreements stand
    /// out, else a single "Timecode" row (Swift `MetadataTable` general section).
    pub fn timecode_rows(files: &[&MediaMetadata]) -> Vec<(String, Vec<Option<String>>)> {
        let max_sources = files.iter().map(|m| m.timecodes.len()).max().unwrap_or(0);
        if max_sources <= 1 {
            return vec![(
                "Timecode".to_string(),
                files.iter().map(|m| m.primary_timecode()).collect(),
            )];
        }
        let mut sources: Vec<TimecodeSource> = Vec::new();
        for entry in files.iter().flat_map(|m| m.timecodes.iter()) {
            if !sources.contains(&entry.source) {
                sources.push(entry.source);
            }
        }
        sources
            .into_iter()
            .map(|source| {
                let values = files
                    .iter()
                    .map(|m| {
                        m.timecodes
                            .iter()
                            .find(|t| t.source == source)
                            .map(|t| t.value.clone())
                    })
                    .collect();
                (format!("Timecode ({})", source.label()), values)
            })
            .collect()
    }

    /// Adds `value` from `source` unless that source already has one; keeps source order.
    pub fn add_timecode(&mut self, source: TimecodeSource, value: &str) {
        let value = value.trim();
        if value.is_empty() || self.timecodes.iter().any(|t| t.source == source) {
            return;
        }
        self.timecodes.push(TimecodeEntry {
            source,
            value: value.to_string(),
        });
        self.timecodes.sort_by_key(|t| t.source);
    }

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

    /// Builds a comprehensive multi-file comparison table across all sections & streams
    /// (General, all Video/Audio/Subtitle streams, Chapters, Camera, and C2PA Content Credentials).
    pub fn comparison_table(files: &[&MediaMetadata]) -> Vec<MetadataCompareRow> {
        if files.is_empty() {
            return Vec::new();
        }
        let rows = std::cell::RefCell::new(Vec::new());
        let group: std::cell::Cell<Option<usize>> = std::cell::Cell::new(None);
        let dash = "—";
        let push = |section: &str, label: &str, values: Vec<String>| {
            if values.iter().all(|v| v == dash) {
                return;
            }
            let differs = values.len() > 1 && values.windows(2).any(|w| w[0] != w[1]);
            rows.borrow_mut().push(MetadataCompareRow {
                section: section.to_string(),
                label: label.to_string(),
                values,
                differs,
                is_header: false,
                group: group.get(),
            });
        };
        // Stream header rows (Swift `RowCollector.header`), shown when a section has several streams.
        let push_header = |section: &str, label: String, idx: usize, values: Vec<String>| {
            let differs = values.len() > 1 && values.windows(2).any(|w| w[0] != w[1]);
            rows.borrow_mut().push(MetadataCompareRow {
                section: section.to_string(),
                label,
                values,
                differs,
                is_header: true,
                group: Some(idx),
            });
        };
        let get_tag = |m: &MediaMetadata, keys: &[&str]| -> String {
            for k in keys {
                if let Some(v) = m.tags.get(*k)
                    && !v.trim().is_empty()
                {
                    return v.trim().to_string();
                }
                // Case-insensitive fallback
                if let Some((_, v)) = m
                    .tags
                    .iter()
                    .find(|(tk, tv)| tk.eq_ignore_ascii_case(k) && !tv.trim().is_empty())
                {
                    return v.trim().to_string();
                }
            }
            dash.to_string()
        };

        // General / Container
        push(
            "General",
            "Format",
            files
                .iter()
                .map(|m| {
                    m.format_long_name
                        .clone()
                        .or_else(|| m.format_name.clone())
                        .or_else(|| m.native_format.clone())
                        .unwrap_or_else(|| dash.to_string())
                })
                .collect(),
        );
        push(
            "General",
            "Duration",
            files
                .iter()
                .map(|m| m.duration.map(format_duration).unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        push(
            "General",
            "File Size",
            files
                .iter()
                .map(|m| m.size_bytes.map(format_bytes).unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        push(
            "General",
            "Overall Bitrate",
            files
                .iter()
                .map(|m| m.bit_rate.map(format_bitrate).unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        for (label, values) in Self::timecode_rows(files) {
            push(
                "General",
                &label,
                values
                    .into_iter()
                    .map(|v| v.unwrap_or_else(|| dash.to_string()))
                    .collect(),
            );
        }
        push(
            "General",
            "Title",
            files
                .iter()
                .map(|m| {
                    m.title
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| get_tag(m, &["title"]))
                })
                .collect(),
        );
        push(
            "General",
            "Comment",
            files
                .iter()
                .map(|m| {
                    m.comment
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| get_tag(m, &["comment", "description"]))
                })
                .collect(),
        );
        push(
            "General",
            "Artist / Author",
            files
                .iter()
                .map(|m| get_tag(m, &["artist", "author", "com.apple.quicktime.author"]))
                .collect(),
        );
        push(
            "General",
            "Source URL",
            files
                .iter()
                .map(|m| m.source_url().unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        push(
            "General",
            "Date Created",
            files
                .iter()
                .map(|m| m.date_created_display().unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        push(
            "General",
            "Date Modified",
            files
                .iter()
                .map(|m| m.date_modified_display().unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        push(
            "General",
            "Encoder",
            files
                .iter()
                .map(|m| get_tag(m, &["encoder", "writing_application"]))
                .collect(),
        );
        push(
            "General",
            "Attachments",
            files
                .iter()
                .map(|m| {
                    if m.attachments.is_empty() {
                        dash.to_string()
                    } else {
                        format!("{} file(s)", m.attachments.len())
                    }
                })
                .collect(),
        );
        push(
            "General",
            "Data Tracks",
            files
                .iter()
                .map(|m| {
                    if m.data_streams.is_empty() {
                        dash.to_string()
                    } else {
                        m.data_streams
                            .iter()
                            .map(|d| {
                                d.codec
                                    .as_deref()
                                    .or(d.handler_name.as_deref())
                                    .unwrap_or("data")
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                })
                .collect(),
        );
        push(
            "General",
            "Broadcast Service",
            files
                .iter()
                .map(|m| {
                    if m.broadcast_services.is_empty() {
                        dash.to_string()
                    } else {
                        m.broadcast_services.join("\n")
                    }
                })
                .collect(),
        );
        push(
            "General",
            "Live Photo ID",
            files
                .iter()
                .map(|m| m.live_photo_id().unwrap_or_else(|| dash.to_string()))
                .collect(),
        );
        // One row per distinct warning, labelled once (Swift `MetadataTable`).
        let mut warnings: Vec<&str> = Vec::new();
        for w in files.iter().flat_map(|m| m.warnings.iter()) {
            if !warnings.contains(&w.as_str()) {
                warnings.push(w);
            }
        }
        for (i, warning) in warnings.into_iter().enumerate() {
            push(
                "General",
                if i == 0 { "Warnings" } else { "" },
                files
                    .iter()
                    .map(|m| {
                        if m.warnings.iter().any(|w| w == warning) {
                            warning.to_string()
                        } else {
                            dash.to_string()
                        }
                    })
                    .collect(),
            );
        }
        push(
            "General",
            "C2PA Credentials",
            files.iter().map(|m| m.c2pa.label()).collect(),
        );

        // Video Streams
        let max_video = files.iter().map(|m| m.video_streams.len()).max().unwrap_or(0);
        for idx in 0..max_video {
            let sec = "Video".to_string();
            if max_video > 1 {
                push_header(
                    &sec,
                    format!("Video {}", idx + 1),
                    idx,
                    files
                        .iter()
                        .map(|m| {
                            m.video_streams
                                .get(idx)
                                .map(video_stream_summary)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| dash.to_string())
                        })
                        .collect(),
                );
            }
            group.set(Some(idx));
            let vs = |f: fn(&VideoStream) -> Option<String>| -> Vec<String> {
                files
                    .iter()
                    .map(|m| {
                        m.video_streams
                            .get(idx)
                            .and_then(f)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect()
            };
            push(&sec, "Codec", vs(|v| v.codec.clone()));
            push(&sec, "Codec Long Name", vs(|v| v.codec_long_name.clone()));
            push(&sec, "Profile", vs(|v| v.profile.clone()));
            push(
                &sec,
                "Resolution",
                vs(|v| v.oriented_dimensions().map(|(w, h)| format!("{w}×{h}"))),
            );
            push(
                &sec,
                "Pixel Aspect Ratio",
                vs(|v| v.pixel_aspect_ratio.as_ref().map(Ratio::display)),
            );
            push(
                &sec,
                "Display Aspect Ratio",
                vs(|v| v.display_aspect_ratio.as_ref().map(Ratio::display)),
            );
            push(
                &sec,
                "Frame Rate",
                vs(|v| v.frame_rate.as_ref().map(FrameRate::display)),
            );
            push(&sec, "Pixel Format", vs(|v| v.pixel_format.clone()));
            push(&sec, "Chroma Subsampling", vs(|v| v.chroma_subsampling().map(str::to_string)));
            push(
                &sec,
                "Bit Depth",
                vs(|v| v.bit_depth.map(|b| format!("{b}-bit"))),
            );
            push(
                &sec,
                "Alpha Channel",
                files
                    .iter()
                    .map(|m| match m.video_streams.get(idx) {
                        Some(v) if v.has_alpha => "Yes".to_string(),
                        Some(_) => "No".to_string(),
                        None => dash.to_string(),
                    })
                    .collect(),
            );
            push(
                &sec,
                "Scan Type",
                vs(|v| match (v.is_interlaced, v.field_order.as_deref()) {
                    (Some(true), Some(fo)) => Some(format!("Interlaced ({fo})")),
                    (Some(true), None) => Some("Interlaced".to_string()),
                    (Some(false), _) => Some("Progressive".to_string()),
                    (None, Some(fo)) => Some(fo.to_string()),
                    _ => None,
                }),
            );
            push(
                &sec,
                "Rotation",
                vs(|v| v.rotation.filter(|r| *r != 0).map(|r| format!("{r}°"))),
            );
            push(
                &sec,
                "Dynamic Range",
                vs(|v| v.dynamic_range_label().map(str::to_string)),
            );
            push(&sec, "Color Primaries", vs(|v| v.color_primaries.clone()));
            push(&sec, "Color Transfer", vs(|v| v.color_transfer.clone()));
            push(&sec, "Color Space", vs(|v| v.color_space.clone()));
            push(&sec, "Color Range", vs(|v| v.color_range.clone()));
            push(&sec, "Chroma Location", vs(|v| v.chroma_location.clone()));
            push(
                &sec,
                "Closed Captions",
                vs(|v| v.has_closed_captions.then(|| "Embedded (CEA-608/708)".to_string())),
            );
            push(
                &sec,
                "HDR Mastering Display",
                vs(|v| v.hdr.as_ref().and_then(|h| h.mastering_display.clone())),
            );
            push(
                &sec,
                "HDR Content Light Level",
                vs(|v| v.hdr.as_ref().and_then(|h| h.content_light_level.clone())),
            );
            push(
                &sec,
                "Dolby Vision",
                vs(|v| v.hdr.as_ref().and_then(|h| h.dolby_vision.clone())),
            );
            push(
                &sec,
                "Video Bitrate",
                vs(|v| v.bit_rate.map(format_bitrate)),
            );
        }

        // Audio Streams
        let max_audio = files.iter().map(|m| m.audio_streams.len()).max().unwrap_or(0);
        group.set(None);
        if max_audio > 0 {
            push(
                "Audio",
                "Track Count",
                files.iter().map(|m| m.audio_streams.len().to_string()).collect(),
            );
        }
        for idx in 0..max_audio {
            let sec = "Audio".to_string();
            if max_audio > 1 {
                push_header(
                    &sec,
                    format!("Audio {}", idx + 1),
                    idx,
                    files
                        .iter()
                        .map(|m| {
                            m.audio_streams
                                .get(idx)
                                .map(audio_stream_summary)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| dash.to_string())
                        })
                        .collect(),
                );
            }
            group.set(Some(idx));
            let aud = |f: fn(&AudioStream) -> Option<String>| -> Vec<String> {
                files
                    .iter()
                    .map(|m| {
                        m.audio_streams
                            .get(idx)
                            .and_then(f)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect()
            };
            push(&sec, "Codec", aud(|a| a.codec.clone()));
            push(
                &sec,
                "Channels",
                aud(|a| {
                    a.channels.map(|c| match c {
                        1 => "1 (Mono)".to_string(),
                        2 => "2 (Stereo)".to_string(),
                        n => format!("{n} ch"),
                    })
                }),
            );
            push(&sec, "Channel Layout", aud(|a| a.channel_layout.clone()));
            push(&sec, "Channel Label", aud(|a| a.mca_label.clone()));
            push(&sec, "Soundfield Group", aud(|a| a.mca_soundfield_group.clone()));
            push(
                &sec,
                "Sample Rate",
                aud(|a| a.sample_rate.map(|sr| format!("{:.1} kHz", sr as f64 / 1000.0))),
            );
            push(
                &sec,
                "Bit Depth",
                aud(|a| a.bit_depth.map(|b| format!("{b}-bit"))),
            );
            push(
                &sec,
                "Bitrate",
                aud(|a| a.bit_rate.map(format_bitrate)),
            );
            push(&sec, "Language", aud(|a| a.language.as_deref().map(language_name)));
            push(&sec, "Title", aud(|a| a.title.clone()));
            push(
                &sec,
                "Default",
                files
                    .iter()
                    .map(|m| match m.audio_streams.get(idx) {
                        Some(a) if a.is_default => "Yes".to_string(),
                        Some(_) => "No".to_string(),
                        None => dash.to_string(),
                    })
                    .collect(),
            );
        }

        // Subtitle Streams
        let max_subs = files
            .iter()
            .map(|m| m.subtitle_streams.len())
            .max()
            .unwrap_or(0);
        group.set(None);
        for idx in 0..max_subs {
            let sec = "Subtitles".to_string();
            if max_subs > 1 {
                push_header(
                    &sec,
                    format!("Subtitle {}", idx + 1),
                    idx,
                    files
                        .iter()
                        .map(|m| {
                            m.subtitle_streams
                                .get(idx)
                                .map(subtitle_stream_summary)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| dash.to_string())
                        })
                        .collect(),
                );
            }
            group.set(Some(idx));
            push(
                &sec,
                "Codec",
                files
                    .iter()
                    .map(|m| {
                        m.subtitle_streams
                            .get(idx)
                            .and_then(|s| s.codec.clone())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect(),
            );
            push(
                &sec,
                "Kind",
                files
                    .iter()
                    .map(|m| match m.subtitle_streams.get(idx) {
                        Some(s) => {
                            if s.codec
                                .as_deref()
                                .is_some_and(crate::subtitles::is_bitmap_subtitle_codec)
                            {
                                "Bitmap (OCR)".to_string()
                            } else {
                                "Text".to_string()
                            }
                        }
                        None => dash.to_string(),
                    })
                    .collect(),
            );
            push(
                &sec,
                "Language",
                files
                    .iter()
                    .map(|m| {
                        m.subtitle_streams
                            .get(idx)
                            .and_then(|s| s.language.as_deref().map(language_name))
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect(),
            );
            push(
                &sec,
                "Title",
                files
                    .iter()
                    .map(|m| {
                        m.subtitle_streams
                            .get(idx)
                            .and_then(|s| s.title.clone())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect(),
            );
            push(
                &sec,
                "Hearing Impaired (SDH)",
                files
                    .iter()
                    .map(|m| match m.subtitle_streams.get(idx) {
                        Some(s) if s.is_hearing_impaired => "Yes".to_string(),
                        _ => dash.to_string(),
                    })
                    .collect(),
            );
        }

        group.set(None);
        // Chapters
        if files.iter().any(|m| !m.chapters.is_empty()) {
            push(
                "Chapters",
                "Chapter Count",
                files.iter().map(|m| m.chapters.len().to_string()).collect(),
            );
        }

        // Camera Metadata
        if files.iter().any(|m| m.camera.is_some()) {
            let cam = |f: fn(&CameraMetadata) -> Option<String>| -> Vec<String> {
                files
                    .iter()
                    .map(|m| {
                        m.camera
                            .as_ref()
                            .and_then(f)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect()
            };
            push(
                "Camera",
                "Make / Model",
                cam(|c| {
                    let parts: Vec<&str> = [c.make.as_deref(), c.model.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect();
                    (!parts.is_empty()).then(|| parts.join(" "))
                }),
            );
            push("Camera", "Lens", cam(|c| c.lens_model.clone()));
            push("Camera", "Serial Number", cam(|c| c.serial_number.clone()));
            push(
                "Camera",
                "Gamma / Gamut",
                cam(|c| {
                    let parts: Vec<&str> = [
                        c.capture_gamma.as_deref(),
                        c.capture_color_primaries.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    (!parts.is_empty()).then(|| parts.join(" / "))
                }),
            );
            push(
                "Camera",
                "ISO",
                cam(|c| c.iso.map(|i| format!("ISO {i}"))),
            );
            push(
                "Camera",
                "White Balance",
                cam(|c| c.white_balance_k.map(|k| format!("{k} K"))),
            );
            push("Camera", "Shutter", cam(|c| c.shutter_time.clone()));
            push(
                "Camera",
                "Aperture",
                cam(|c| c.f_number.map(|f| format!("f/{f:.1}"))),
            );
            push("Camera", "Recording Mode", cam(|c| c.recording_mode.clone()));
            push("Camera", "Creation Date", cam(|c| c.creation_date.clone()));
            push(
                "Camera",
                "ASC CDL",
                cam(|c| c.asc_cdl.as_ref().map(AscCdl::summary)),
            );
        }

        // C2PA Content Credentials
        if files
            .iter()
            .any(|m| m.c2pa_data.is_some() || matches!(m.c2pa, C2paStatus::Present { .. }))
        {
            let c2 = |f: fn(&C2paData) -> Option<String>| -> Vec<String> {
                files
                    .iter()
                    .map(|m| {
                        m.c2pa_data
                            .as_ref()
                            .and_then(f)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect()
            };
            push(
                "Content Credentials (C2PA)",
                "Manifests",
                c2(|d| Some(d.manifests.len().to_string())),
            );
            push(
                "Content Credentials (C2PA)",
                "Claim Generator",
                c2(|d| {
                    let g = &d.active_manifest()?.claim.claim_generator;
                    (!g.is_empty()).then(|| g.clone())
                }),
            );
            push(
                "Content Credentials (C2PA)",
                "Signer",
                c2(|d| d.active_manifest()?.signature.signer_name.clone()),
            );
            push(
                "Content Credentials (C2PA)",
                "Algorithm",
                c2(|d| d.active_manifest()?.signature.algorithm.clone()),
            );
            push(
                "Content Credentials (C2PA)",
                "Claim Title",
                c2(|d| d.active_manifest()?.claim.title.clone()),
            );
            push(
                "Content Credentials (C2PA)",
                "Generative AI",
                c2(|d| {
                    let ai = d.manifests.iter().any(|m| m.is_ai_generated);
                    Some(if ai { "Yes" } else { "No" }.to_string())
                }),
            );
            push(
                "Content Credentials (C2PA)",
                "Actions",
                c2(|d| {
                    let actions = d
                        .active_manifest()?
                        .actions
                        .iter()
                        .map(|a| a.action.as_str())
                        .collect::<Vec<_>>();
                    (!actions.is_empty()).then(|| actions.join(", "))
                }),
            );
        }

        // XMP Metadata
        if files
            .iter()
            .any(|m| m.xmp.as_ref().is_some_and(|x| !x.is_empty()))
        {
            let xmp_col = |f: fn(&XmpData) -> Option<String>| -> Vec<String> {
                files
                    .iter()
                    .map(|m| {
                        m.xmp
                            .as_ref()
                            .and_then(f)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect()
            };
            push("XMP Metadata", "Title", xmp_col(|x| x.title.clone()));
            push(
                "XMP Metadata",
                "Description",
                xmp_col(|x| x.description.clone()),
            );
            push(
                "XMP Metadata",
                "Creators",
                xmp_col(|x| (!x.creators.is_empty()).then(|| x.creators.join(", "))),
            );
            push("XMP Metadata", "Rights", xmp_col(|x| x.rights.clone()));
            push(
                "XMP Metadata",
                "Keywords",
                xmp_col(|x| (!x.keywords.is_empty()).then(|| x.keywords.join(", "))),
            );
            push(
                "XMP Metadata",
                "Rating",
                xmp_col(|x| x.rating.map(|r| format!("{r}/5"))),
            );
            push("XMP Metadata", "Label", xmp_col(|x| x.label.clone()));
            push(
                "XMP Metadata",
                "Create Date",
                xmp_col(|x| x.create_date.clone()),
            );
            push(
                "XMP Metadata",
                "Creator Tool",
                xmp_col(|x| x.creator_tool.clone()),
            );
            push(
                "XMP Metadata",
                "Digital Source Type",
                xmp_col(|x| x.digital_source_type.clone()),
            );
            push(
                "XMP Metadata",
                "Make / Model",
                xmp_col(|x| {
                    let parts: Vec<&str> = [x.make.as_deref(), x.model.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect();
                    (!parts.is_empty()).then(|| parts.join(" "))
                }),
            );
            push("XMP Metadata", "Lens", xmp_col(|x| x.lens.clone()));
            push(
                "XMP Metadata",
                "GPS",
                xmp_col(|x| match (x.gps_latitude, x.gps_longitude) {
                    (Some(lat), Some(lon)) => Some(format!("{lat:.6}, {lon:.6}")),
                    _ => None,
                }),
            );
        }

        // Container Tags
        let mut all_tag_keys: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for m in files {
            for k in m.tags.keys() {
                all_tag_keys.insert(k.as_str());
            }
        }
        for key in all_tag_keys {
            push(
                "Container Tags",
                key,
                files
                    .iter()
                    .map(|m| {
                        m.tags
                            .get(key)
                            .filter(|v| !v.trim().is_empty())
                            .cloned()
                            .unwrap_or_else(|| dash.to_string())
                    })
                    .collect(),
            );
        }

        rows.into_inner()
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
            self.primary_timecode().unwrap_or_else(|| dash.clone()),
            other.primary_timecode().unwrap_or_else(|| dash.clone()),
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

/// Stream header summary, e.g. "H264 · 1920×1080 · 25 fps" (Swift `videoSummary`).
pub fn video_stream_summary(v: &VideoStream) -> String {
    let resolution = v.oriented_dimensions().map(|(w, h)| format!("{w}×{h}"));
    let fps = v.frame_rate.as_ref().map(FrameRate::as_f64).filter(|f| f.is_finite() && *f > 0.0).map(|f| {
        let rounded = (f * 1000.0).round() / 1000.0;
        let text = format!("{rounded:.3}");
        format!("{} fps", text.trim_end_matches('0').trim_end_matches('.'))
    });
    [v.codec.as_ref().map(|c| c.to_uppercase()), resolution, fps]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Stream header summary, e.g. "AAC · 2 ch · NOR" (Swift `audioSummary`).
pub fn audio_stream_summary(a: &AudioStream) -> String {
    [
        a.codec.as_ref().map(|c| c.to_uppercase()),
        a.channels.map(|c| format!("{c} ch")),
        a.language.as_ref().filter(|l| !l.trim().is_empty()).map(|l| l.to_uppercase()),
        a.title.clone().filter(|t| !t.trim().is_empty()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// Stream header summary, e.g. "SUBRIP · NOR · Forced" (Swift subtitle header).
pub fn subtitle_stream_summary(s: &SubtitleStream) -> String {
    [
        s.codec.as_ref().map(|c| c.to_uppercase()),
        s.language.as_deref().filter(|l| !l.trim().is_empty()).map(language_name),
        s.title.clone().filter(|t| !t.trim().is_empty()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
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

    #[test]
    fn multi_file_comparison_table_tracks_streams_and_diffs() {
        let a = MediaMetadata {
            format_long_name: Some("QuickTime / MOV".into()),
            duration: Some(12.0),
            video_streams: vec![VideoStream {
                codec: Some("prores".into()),
                width: Some(1920),
                height: Some(1080),
                color_transfer: Some("smpte2084".into()),
                bit_depth: Some(10),
                ..Default::default()
            }],
            audio_streams: vec![AudioStream {
                codec: Some("pcm_s24le".into()),
                channels: Some(2),
                sample_rate: Some(48_000),
                ..Default::default()
            }],
            ..Default::default()
        };
        let b = MediaMetadata {
            format_long_name: Some("MP4".into()),
            duration: Some(12.0),
            video_streams: vec![VideoStream {
                codec: Some("hevc".into()),
                width: Some(3840),
                height: Some(2160),
                color_transfer: Some("bt709".into()),
                bit_depth: Some(10),
                ..Default::default()
            }],
            audio_streams: vec![AudioStream {
                codec: Some("aac".into()),
                channels: Some(2),
                sample_rate: Some(48_000),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rows = MediaMetadata::comparison_table(&[&a, &b]);
        assert!(rows.iter().any(|r| r.section == "Video" && r.label == "Dynamic Range" && r.differs));
        assert!(rows.iter().any(|r| r.section == "Video" && r.label == "Bit Depth" && !r.differs));
        assert!(rows.iter().any(|r| r.section == "Audio" && r.label == "Sample Rate" && !r.differs));
    }

    #[test]
    fn comparison_table_groups_streams_under_header_rows() {
        let stereo = |lang: &str| AudioStream {
            codec: Some("aac".into()),
            channels: Some(2),
            language: Some(lang.into()),
            ..Default::default()
        };
        let a = MediaMetadata {
            audio_streams: vec![stereo("nor"), stereo("eng")],
            ..Default::default()
        };
        let b = MediaMetadata {
            audio_streams: vec![stereo("nor")],
            ..Default::default()
        };
        let rows = MediaMetadata::comparison_table(&[&a, &b]);
        let header = rows
            .iter()
            .find(|r| r.is_header && r.label == "Audio 1")
            .expect("header row");
        assert_eq!(header.section, "Audio");
        assert_eq!(header.group, Some(0));
        assert_eq!(header.values, vec!["AAC · 2 ch · NOR", "AAC · 2 ch · NOR"]);
        let second = rows.iter().find(|r| r.is_header && r.label == "Audio 2").unwrap();
        assert_eq!(second.values[1], "—");
        assert!(rows.iter().any(|r| r.label == "Language" && r.group == Some(1)));
        assert!(!rows.iter().any(|r| r.section.starts_with("Audio Stream")));

        // Filtering keeps a header only when one of its stream's fields survives.
        let diffs = filter_comparison_rows(&rows, "", true);
        assert!(diffs.iter().any(|r| r.is_header && r.label == "Audio 2"));
        assert!(!diffs.iter().any(|r| r.is_header && r.label == "Audio 1"));
        let lang = filter_comparison_rows(&rows, "eng", false);
        assert!(lang.iter().any(|r| r.is_header && r.group == Some(1)));
        assert!(lang.iter().all(|r| r.group == Some(1)));
    }

    #[test]
    fn stream_summaries_match_swift_format() {
        let v = VideoStream {
            codec: Some("h264".into()),
            width: Some(1920),
            height: Some(1080),
            frame_rate: FrameRate::parse("30000/1001"),
            ..Default::default()
        };
        assert_eq!(video_stream_summary(&v), "H264 · 1920×1080 · 29.97 fps");
        let s = SubtitleStream {
            codec: Some("subrip".into()),
            language: Some("nor".into()),
            title: Some("SDH".into()),
            ..Default::default()
        };
        assert_eq!(subtitle_stream_summary(&s), "SUBRIP · Norwegian (NOR) · SDH");
    }

    #[test]
    fn chroma_subsampling_language_names_and_sdh_rows() {
        let with_pf = |pf: &str| VideoStream { pixel_format: Some(pf.into()), ..Default::default() };
        assert_eq!(with_pf("yuv420p10le").chroma_subsampling(), Some("4:2:0"));
        assert_eq!(with_pf("nv12").chroma_subsampling(), Some("4:2:0"));
        assert_eq!(with_pf("yuv422p").chroma_subsampling(), Some("4:2:2"));
        assert_eq!(with_pf("v210").chroma_subsampling(), Some("4:2:2"));
        assert_eq!(with_pf("yuva444p12le").chroma_subsampling(), Some("4:4:4"));
        assert_eq!(with_pf("yuv411p").chroma_subsampling(), Some("4:1:1"));
        assert_eq!(with_pf("gray10le").chroma_subsampling(), Some("4:0:0"));
        assert_eq!(with_pf("rgb24").chroma_subsampling(), None);
        assert_eq!(with_pf("gbrp10le").chroma_subsampling(), None);

        assert_eq!(language_name("nor"), "Norwegian (NOR)");
        assert_eq!(language_name("en"), "English (EN)");
        assert_eq!(language_name("und"), "UND");
        assert_eq!(language_name("qaa"), "QAA");

        let file = MediaMetadata {
            video_streams: vec![VideoStream {
                pixel_format: Some("yuv422p".into()),
                chroma_location: Some("left".into()),
                has_closed_captions: true,
                ..Default::default()
            }],
            subtitle_streams: vec![SubtitleStream {
                language: Some("nor".into()),
                is_hearing_impaired: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let rows = MediaMetadata::comparison_table(&[&file, &MediaMetadata::default()]);
        let value = |label: &str| rows.iter().find(|r| r.label == label).map(|r| r.values[0].clone());
        assert_eq!(value("Chroma Subsampling").as_deref(), Some("4:2:2"));
        assert_eq!(value("Chroma Location").as_deref(), Some("left"));
        assert_eq!(value("Closed Captions").as_deref(), Some("Embedded (CEA-608/708)"));
        assert_eq!(value("Hearing Impaired (SDH)").as_deref(), Some("Yes"));
        assert_eq!(value("Language").as_deref(), Some("Norwegian (NOR)"));
    }

    #[test]
    fn parses_iso8601_dates_with_and_without_zones() {
        assert_eq!(parse_iso8601_epoch("2024-05-01T10:20:30.000000Z"), Some(1_714_558_830));
        assert_eq!(parse_iso8601_epoch("2024-05-01T12:20:30+0200"), Some(1_714_558_830));
        assert_eq!(parse_iso8601_epoch("2024-05-01 05:20:30-05:00"), Some(1_714_558_830));
        assert_eq!(parse_iso8601_epoch("2024-05-01T10:20:30"), Some(1_714_558_830));
        assert_eq!(parse_iso8601_epoch("2024-05-01"), Some(1_714_521_600));
        assert_eq!(parse_iso8601_epoch("not a date"), None);
        // A zone-less camera time is shown as written, not shifted.
        assert_eq!(
            display_iso8601_date("2024-05-01T10:20:30").as_deref(),
            Some("2024-05-01 10:20")
        );
    }

    #[test]
    fn source_url_comes_from_url_tags_or_a_link_only_comment() {
        let mut m = MediaMetadata::default();
        assert_eq!(m.source_url(), None);
        m.comment = Some("https://example.com/watch?v=1".into());
        assert_eq!(m.source_url().as_deref(), Some("https://example.com/watch?v=1"));
        m.comment = Some("Shot on location https://example.com".into());
        assert_eq!(m.source_url(), None);
        m.tags.insert("PURL".into(), "https://video.example/abc".into());
        assert_eq!(m.source_url().as_deref(), Some("https://video.example/abc"));
        m.tags.insert("com.apple.quicktime.content.identifier".into(), "ABC-123".into());
        assert_eq!(m.live_photo_id().as_deref(), Some("ABC-123"));
    }

    #[test]
    fn timecode_rows_split_by_source_only_when_a_file_has_several() {
        let mut a = MediaMetadata::default();
        a.add_timecode(TimecodeSource::MxfFilePackage, "10:00:00:00");
        a.add_timecode(TimecodeSource::MxfMaterialPackage, "01:00:00:00");
        // A second value from the same source is ignored.
        a.add_timecode(TimecodeSource::MxfMaterialPackage, "02:00:00:00");
        assert_eq!(a.timecodes[0].source, TimecodeSource::MxfMaterialPackage);
        assert_eq!(a.primary_timecode().as_deref(), Some("01:00:00:00"));

        let b = MediaMetadata {
            timecode: Some("01:00:00:00".into()),
            ..Default::default()
        };
        let rows = MediaMetadata::timecode_rows(&[&b]);
        assert_eq!(rows, vec![("Timecode".into(), vec![Some("01:00:00:00".into())])]);

        let rows = MediaMetadata::timecode_rows(&[&a, &b]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "Timecode (MXF Material Package)");
        assert_eq!(rows[0].1, vec![Some("01:00:00:00".into()), None]);
        assert_eq!(rows[1].0, "Timecode (MXF File Package)");
    }

    #[test]
    fn comparison_table_lists_services_dates_and_each_warning() {
        let a = MediaMetadata {
            broadcast_services: vec!["NRK1 (NRK)".into()],
            warnings: vec!["moov atom truncated".into(), "bad PPS".into()],
            file_modified_secs: Some(1_714_558_830),
            ..Default::default()
        };
        let b = MediaMetadata {
            warnings: vec!["bad PPS".into()],
            ..Default::default()
        };
        let rows = MediaMetadata::comparison_table(&[&a, &b]);
        let row = |label: &str| rows.iter().find(|r| r.label == label);
        assert_eq!(row("Broadcast Service").unwrap().values, vec!["NRK1 (NRK)", "—"]);
        assert!(row("Date Modified").is_some());
        let warnings: Vec<_> = rows
            .iter()
            .filter(|r| r.section == "General" && (r.label == "Warnings" || r.label.is_empty()))
            .collect();
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0].values, vec!["moov atom truncated", "—"]);
        assert_eq!(warnings[1].values, vec!["bad PPS", "bad PPS"]);
    }
}

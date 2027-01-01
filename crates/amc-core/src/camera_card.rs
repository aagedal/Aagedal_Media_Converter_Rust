use crate::command::TrimPlan;
use crate::merge::{MergeClip, MergeCompatibility, check_stream_copy_compatibility};
use crate::metadata::MediaMetadata;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Recognized camera memory card / media folder structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraCardKind {
    PanasonicP2,
    SonyXavc,
    SonyXdcam,
    CanonCinema,
    RedCinema,
    ArriCinema,
    BlackmagicBraw,
    DcimCard,
    CinemaCard,
    GenericFolder,
}

impl CameraCardKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::PanasonicP2 => "Panasonic P2 Card (OP-Atom MXF)",
            Self::SonyXavc => "Sony XAVC Card",
            Self::SonyXdcam => "Sony XDCAM Card",
            Self::CanonCinema => "Canon XF / Cinema RAW Card",
            Self::RedCinema => "RED Cinema Card (R3D)",
            Self::ArriCinema => "ARRI Cinema Reel",
            Self::BlackmagicBraw => "Blackmagic RAW Card (BRAW)",
            Self::DcimCard => "Camera DCIM Card",
            Self::CinemaCard => "Cinema Camera Card",
            Self::GenericFolder => "Media Folder",
        }
    }
}

/// Detects whether a directory looks like a structured camera memory card.
pub fn detect_camera_card_kind(root: &Path) -> CameraCardKind {
    if !root.is_dir() {
        return CameraCardKind::GenericFolder;
    }
    if root.join("CONTENTS").join("CLIP").is_dir()
        || (root.file_name().is_some_and(|n| n.eq_ignore_ascii_case("CONTENTS"))
            && root.join("CLIP").is_dir())
    {
        return CameraCardKind::PanasonicP2;
    }
    if root.join("CONTENTS").join("CLIPS001").is_dir() || root.join("CANONMSC").is_dir() {
        return CameraCardKind::CanonCinema;
    }
    if root.join("PRIVATE").join("M4ROOT").is_dir() || root.join("M4ROOT").is_dir() {
        return CameraCardKind::SonyXavc;
    }
    if root.join("XDROOT").is_dir() || root.join("BPAV").is_dir() {
        return CameraCardKind::SonyXdcam;
    }
    if root.join("RDC").is_dir() || has_red_subfolder(root) {
        return CameraCardKind::RedCinema;
    }
    if has_extension_in_dir(root, "braw") {
        return CameraCardKind::BlackmagicBraw;
    }
    if has_extension_in_dir(root, "ari") || has_extension_in_dir(root, "ale") {
        return CameraCardKind::ArriCinema;
    }
    if has_extension_in_dir(root, "crm") {
        return CameraCardKind::CanonCinema;
    }
    if root.join("DCIM").is_dir() {
        return CameraCardKind::DcimCard;
    }
    if root.join("PRIVATE").join("AVCHD").is_dir() {
        return CameraCardKind::CinemaCard;
    }
    CameraCardKind::GenericFolder
}

fn has_red_subfolder(root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        if entry.path().is_dir()
            && let Some(name) = entry.file_name().to_str()
            && (name.ends_with(".RDC") || name.ends_with(".RDM"))
        {
            return true;
        }
    }
    false
}

fn has_extension_in_dir(root: &Path, ext_lc: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext_lc))
        {
            return true;
        }
    }
    false
}

/// True if `path` is a known camera card root (used when dropping a folder onto the app).
pub fn is_camera_card_directory(path: &Path) -> bool {
    detect_camera_card_kind(path) != CameraCardKind::GenericFolder
}

/// Heuristic check for removable media mounts on Linux and macOS.
pub fn is_removable_media_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with("/run/media/")
        || s.starts_with("/media/")
        || s.starts_with("/mnt/")
        || s.starts_with("/Volumes/")
}

/// Natural case-insensitive comparison (`C0002.MP4` < `C0010.MP4`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();

    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ac), Some(bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut anum = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        anum.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut bnum = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        bnum.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let atrim = anum.trim_start_matches('0');
                let btrim = bnum.trim_start_matches('0');
                let ord = atrim
                    .len()
                    .cmp(&btrim.len())
                    .then_with(|| atrim.cmp(btrim))
                    .then_with(|| anum.len().cmp(&bnum.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(ac), Some(bc)) => {
                ai.next();
                bi.next();
                let ord = ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Sorts discovered camera card paths by parent directory first (so repeated numbered
/// clips from separate camera folders do not interleave), then naturally by filename.
pub fn sorted_for_import(paths: &mut [PathBuf]) {
    paths.sort_by(|lhs, rhs| {
        let ldir = lhs
            .parent()
            .map(|p| p.to_string_lossy())
            .unwrap_or_default();
        let rdir = rhs
            .parent()
            .map(|p| p.to_string_lossy())
            .unwrap_or_default();
        let dir_ord = natural_cmp(&ldir, &rdir);
        if dir_ord != Ordering::Equal {
            return dir_ord;
        }
        let lname = lhs
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let rname = rhs
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let name_ord = natural_cmp(&lname, &rname);
        if name_ord != Ordering::Equal {
            return name_ord;
        }
        lhs.as_os_str().cmp(rhs.as_os_str())
    });
}

/// Single Panasonic P2 clip parsed from `CONTENTS/CLIP/<name>.XML`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2Clip {
    pub name: String,
    pub global_clip_id: String,
    pub video_path: Option<PathBuf>,
    pub audio_paths: Vec<PathBuf>,
    pub start_timecode: Option<String>,
    pub recording_date: Option<String>,
    pub shot_id: Option<String>,
    pub offset_in_shot: usize,
    pub next_clip_id: Option<String>,
}

/// Logical Panasonic P2 shot (1 or more spanned P2 clips in playback order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2Shot {
    pub clips: Vec<P2Clip>,
}

impl P2Shot {
    pub fn name(&self) -> &str {
        self.clips
            .first()
            .map(|c| c.name.as_str())
            .unwrap_or("P2Clip")
    }

    pub fn cache_key(&self) -> String {
        let first_id = self
            .clips
            .first()
            .map(|c| c.global_clip_id.as_str())
            .unwrap_or("unknown");
        let sanitized: String = first_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(40)
            .collect();
        format!("P2-{sanitized}-{}", self.clips.len())
    }

    pub fn source_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for c in &self.clips {
            if let Some(v) = &c.video_path {
                out.push(v.clone());
            }
            out.extend(c.audio_paths.iter().cloned());
        }
        out
    }

    pub fn is_spanned(&self) -> bool {
        self.clips.len() > 1
    }

    pub fn is_audio_only(&self) -> bool {
        !self.clips.is_empty()
            && self.clips.iter().all(|c| c.video_path.is_none())
            && self.clips.iter().any(|c| !c.audio_paths.is_empty())
    }

    pub fn is_missing_parts(&self) -> bool {
        let Some(first) = self.clips.first() else {
            return false;
        };
        if first.shot_id.is_none() {
            return false;
        }
        if first.offset_in_shot != 0 {
            return true;
        }
        for pair in self.clips.windows(2) {
            if let Some(next_id) = &pair[0].next_clip_id
                && next_id != &pair[1].global_clip_id
            {
                return true;
            }
        }
        self.clips
            .last()
            .and_then(|c| c.next_clip_id.as_ref())
            .is_some()
    }
}

fn extract_xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let open_attr = format!("<{tag} ");
    let close = format!("</{tag}>");
    let start_pos = xml.find(&open).or_else(|| xml.find(&open_attr))?;
    let after_tag = &xml[start_pos..];
    let gt = after_tag.find('>')?;
    let content = &after_tag[gt + 1..];
    let end = content.find(&close)?;
    let val = content[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

/// Parses a Panasonic P2 `CONTENTS/CLIP/<name>.XML` file and resolves its OP-Atom
/// `VIDEO/<name>.MXF` and `AUDIO/<name>00.MXF`..`15.MXF` essence paths.
pub fn parse_p2_clip_xml(xml: &str, contents_dir: &Path) -> Option<P2Clip> {
    let clip_name = extract_xml_tag(xml, "ClipName")?.to_string();
    let global_clip_id = extract_xml_tag(xml, "GlobalClipID")
        .unwrap_or(&clip_name)
        .to_string();
    let start_timecode = extract_xml_tag(xml, "StartTimecode").map(|s| s.to_string());
    let recording_date = extract_xml_tag(xml, "CreationDate")
        .or_else(|| extract_xml_tag(xml, "LastUpdateDate"))
        .map(|s| s.to_string());

    // Spanned recording relation (Top = shot ID, Offset = index, Next = next GlobalClipID)
    let mut shot_id = None;
    let mut offset_in_shot = 0usize;
    let mut next_clip_id = None;
    if let Some(rel) = extract_xml_tag(xml, "Relation") {
        if let Some(conn) = extract_xml_tag(rel, "Connection") {
            if let Some(top) = extract_xml_tag(conn, "Top") {
                shot_id = extract_xml_tag(top, "GlobalClipID").map(|s| s.to_string());
            }
            if let Some(off) = extract_xml_tag(conn, "Offset") {
                offset_in_shot = off.parse::<usize>().unwrap_or(0);
            }
            if let Some(next) = extract_xml_tag(conn, "Next") {
                next_clip_id = extract_xml_tag(next, "GlobalClipID").map(|s| s.to_string());
            }
        }
        if shot_id.is_none()
            && let Some(off) = extract_xml_tag(rel, "OffsetInShot")
        {
            offset_in_shot = off.parse::<usize>().unwrap_or(0);
        }
    }

    // Resolve OP-Atom video & audio essence files under CONTENTS/VIDEO and CONTENTS/AUDIO
    let video_dir = contents_dir.join("VIDEO");
    let video_path = [format!("{clip_name}.MXF"), format!("{clip_name}.mxf")]
        .into_iter()
        .map(|f| video_dir.join(f))
        .find(|p| p.is_file());

    let audio_dir = contents_dir.join("AUDIO");
    let mut audio_paths = Vec::new();
    for ch in 0..16 {
        let candidate = [
            format!("{clip_name}{ch:02}.MXF"),
            format!("{clip_name}{ch:02}.mxf"),
        ]
        .into_iter()
        .map(|f| audio_dir.join(f))
        .find(|p| p.is_file());
        if let Some(p) = candidate {
            audio_paths.push(p);
        }
    }

    Some(P2Clip {
        name: clip_name,
        global_clip_id,
        video_path,
        audio_paths,
        start_timecode,
        recording_date,
        shot_id,
        offset_in_shot,
        next_clip_id,
    })
}

/// Groups individual P2 clips into logical shots (merging spanned parts in offset order).
pub fn group_p2_clips_into_shots(clips: Vec<P2Clip>) -> Vec<P2Shot> {
    let mut by_shot: BTreeMap<String, Vec<P2Clip>> = BTreeMap::new();
    let mut singles: Vec<P2Shot> = Vec::new();

    for clip in clips {
        if let Some(sid) = clip.shot_id.clone() {
            by_shot.entry(sid).or_default().push(clip);
        } else {
            singles.push(P2Shot { clips: vec![clip] });
        }
    }

    let mut shots: Vec<P2Shot> = singles;
    for (_, mut group) in by_shot {
        group.sort_by(|a, b| {
            a.offset_in_shot
                .cmp(&b.offset_in_shot)
                .then_with(|| natural_cmp(&a.name, &b.name))
        });
        shots.push(P2Shot { clips: group });
    }

    shots.sort_by(|a, b| natural_cmp(a.name(), b.name()));
    shots
}

/// Grouping strategy for camera card imports (mirrors Swift's `CameraCardRecordingGrouping`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CardGroupingMode {
    #[default]
    SingleTimeline,
    RecordingDay,
    RecordingDayAndGaps,
    FolderReel,
    /// Clips that can be stream-copy merged together, wherever they are on the card
    /// (Swift's camera card Auto-Split).
    Format,
}

impl CardGroupingMode {
    pub const ALL: &'static [Self] = &[
        Self::SingleTimeline,
        Self::RecordingDay,
        Self::RecordingDayAndGaps,
        Self::FolderReel,
        Self::Format,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SingleTimeline => "Single Timeline",
            Self::RecordingDay => "Split by Recording Day",
            Self::RecordingDayAndGaps => "Split by Day & Gaps (>2h)",
            Self::FolderReel => "Split by Folder / Reel",
            Self::Format => "Split by Format",
        }
    }
}

/// A discovered clip (either standard file or P2 shot) in the Camera Card Import view.
#[derive(Debug, Clone)]
pub struct CardClipEntry {
    pub id: Uuid,
    pub display_name: String,
    /// Direct video file path (or primary OP-Atom video path for unrewrapped P2 shots).
    pub source_path: PathBuf,
    pub p2_shot: Option<P2Shot>,
    pub metadata: Option<MediaMetadata>,
    /// Extracted `YYYY-MM-DD` recording date (from camera/XMP/container metadata).
    pub recording_day: Option<String>,
    /// Extracted UTC unix timestamp in seconds (used for >2h gap splitting).
    pub recording_epoch_secs: Option<i64>,
    /// Optional human-readable recording time (`HH:MM`) for review UI.
    pub recording_time_display: Option<String>,
    /// User-marked spanned recording continuation (`Continues previous recording`).
    pub continues_previous: bool,
    pub selected: bool,
}

impl CardClipEntry {
    pub fn to_merge_clip(&self, resolved_path: PathBuf) -> MergeClip {
        MergeClip::from_metadata(self.id, resolved_path, TrimPlan::default(), self.metadata.as_ref())
    }

    pub fn duration(&self) -> Option<f64> {
        self.metadata.as_ref().and_then(|m| m.duration)
    }

    pub fn format_summary(&self) -> String {
        if let Some(meta) = &self.metadata
            && let Some(v) = meta.video_format_summary()
        {
            return v;
        }
        if let Some(shot) = &self.p2_shot {
            if shot.is_spanned() {
                return format!("P2 Spanned Shot ({} parts)", shot.clips.len());
            }
            return "P2 OP-Atom Clip".to_string();
        }
        "Media Clip".to_string()
    }
}

/// A proposed logical group of clips produced by `propose_card_groups`.
#[derive(Debug, Clone)]
pub struct ProposedCardGroup {
    pub label: String,
    pub clips: Vec<CardClipEntry>,
    pub compatibility: MergeCompatibility,
    /// True if a user-marked `continues_previous` spanned recording inside this group has
    /// incompatible or unknown stream metadata (blocking safe automatic concatenation).
    pub has_unmergeable_span: bool,
}

impl ProposedCardGroup {
    pub fn total_duration(&self) -> f64 {
        self.clips
            .iter()
            .map(|c| c.duration().unwrap_or(0.0))
            .sum()
    }

    pub fn requires_review(&self) -> bool {
        !matches!(self.compatibility, MergeCompatibility::Compatible) || self.has_unmergeable_span
    }
}

/// Validates a user-entered Camera Card import name (rejecting empty or path-separator names).
pub fn validate_card_name(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a card or shoot name before importing.");
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains(':') || trimmed.contains('\0') {
        return Err("Card name cannot contain '/', '\\', or ':' characters.");
    }
    Ok(trimmed.to_string())
}

/// Generates a live preview of the output filenames that will be produced by a card import.
pub fn preview_card_output_names(
    card_name: &str,
    clip_count: usize,
    concat_enabled: bool,
    extension: &str,
) -> String {
    let clean = card_name.trim();
    let stem = if clean.is_empty() { "CameraCard" } else { clean };
    let ext = extension.trim_start_matches('.');
    if concat_enabled || clip_count <= 1 {
        format!("{stem}.{ext}")
    } else if clip_count == 2 {
        format!("{stem}_001.{ext}, {stem}_002.{ext}")
    } else {
        format!("{stem}_001.{ext}, {stem}_002.{ext}, … ({clip_count} files)")
    }
}

/// Parses an ISO-8601 (`2026-04-12T14:30:05Z`, `2026-04-12T14:30:05+02:00`, `2026-04-12 14:30:05`)
/// or EXIF (`2026:04:12 14:30:05`) date/time string into `(YYYY-MM-DD, unix_utc_seconds)`.
pub fn parse_iso8601_date(raw: &str) -> Option<(String, i64)> {
    let trimmed = raw.trim();
    let date_part = trimmed.get(..10)?;
    if !date_part.is_ascii() {
        return None;
    }
    let sep = if date_part.as_bytes()[4] == b':' {
        ':'
    } else {
        '-'
    };
    let mut parts = date_part.split(sep);
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if !(1970..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (hour, min, sec) = if let Some(t) = trimmed.get(11..19).filter(|s| s.is_ascii()) {
        let mut tp = t.split(':');
        let h = tp.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let m = tp.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let s = tp.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        (h.clamp(0, 23), m.clamp(0, 59), s.clamp(0, 59))
    } else {
        (0, 0, 0)
    };

    // Parse optional timezone suffix (+HH:MM, -HH:MM, +HHMM, -HHMM) to normalize epoch to UTC
    let tz_offset_secs: i64 = if let Some(rest) = trimmed.get(19..) {
        let rest = rest.trim();
        // Skip fractional seconds like ".123"
        let tz_part = if let Some(stripped) = rest.strip_prefix('.') {
            stripped.trim_start_matches(|c: char| c.is_ascii_digit())
        } else {
            rest
        };
        if let Some(sign) = tz_part.chars().next().filter(|&c| c == '+' || c == '-') {
            let digits: String = tz_part[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() >= 4 {
                let tz_h = digits[0..2].parse::<i64>().unwrap_or(0).min(14);
                let tz_m = digits[2..4].parse::<i64>().unwrap_or(0).min(59);
                let total = tz_h * 3600 + tz_m * 60;
                if sign == '+' { total } else { -total }
            } else {
                0
            }
        } else {
            0
        }
    } else {
        0
    };

    // Civil date to days since 1970-01-01 (Howard Hinnant's algorithm)
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + hour * 3600 + min * 60 + sec - tz_offset_secs;

    Some((format!("{year:04}-{month:02}-{day:02}"), secs))
}

/// Extracts a human-readable `HH:MM` local recording time from an ISO-8601/EXIF timestamp string.
pub fn parse_iso8601_time_display(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let t = trimmed.get(11..16).filter(|s| s.is_ascii())?;
    let mut parts = t.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if h < 24 && m < 60 {
        Some(format!("{h:02}:{m:02}"))
    } else {
        None
    }
}

/// Extracts recording day & timestamp from probed `MediaMetadata`.
pub fn extract_recording_timestamp(meta: &MediaMetadata) -> Option<(String, i64)> {
    if let Some(cam) = &meta.camera
        && let Some(date) = &cam.creation_date
        && let Some(parsed) = parse_iso8601_date(date)
    {
        return Some(parsed);
    }
    if let Some(xmp) = &meta.xmp
        && let Some(date) = &xmp.create_date
        && let Some(parsed) = parse_iso8601_date(date)
    {
        return Some(parsed);
    }
    for key in ["creation_time", "com.apple.quicktime.creationdate", "date"] {
        if let Some(val) = meta.tags.get(key)
            && let Some(parsed) = parse_iso8601_date(val)
        {
            return Some(parsed);
        }
    }
    None
}

/// Extracts the formatted `HH:MM` recording time string from `MediaMetadata`.
pub fn extract_recording_time_display(meta: &MediaMetadata) -> Option<String> {
    if let Some(cam) = &meta.camera
        && let Some(date) = &cam.creation_date
        && let Some(t) = parse_iso8601_time_display(date)
    {
        return Some(t);
    }
    if let Some(xmp) = &meta.xmp
        && let Some(date) = &xmp.create_date
        && let Some(t) = parse_iso8601_time_display(date)
    {
        return Some(t);
    }
    for key in ["creation_time", "com.apple.quicktime.creationdate", "date"] {
        if let Some(val) = meta.tags.get(key)
            && let Some(t) = parse_iso8601_time_display(val)
        {
            return Some(t);
        }
    }
    None
}

/// True when an ISO-8601 timestamp names its zone (`Z`, `+02:00`, `-0500`). Without one the
/// text is camera wall-clock time.
pub fn iso8601_has_zone(raw: &str) -> bool {
    let Some(rest) = raw.trim().get(19..) else {
        return false;
    };
    let rest = rest.trim();
    let rest = match rest.strip_prefix('.') {
        Some(frac) => frac.trim_start_matches(|c: char| c.is_ascii_digit()),
        None => rest,
    };
    let rest = rest.trim_start();
    rest.starts_with(['Z', 'z', '+', '-'])
}

/// Civil `(YYYY-MM-DD, HH:MM)` for seconds since 1970-01-01 (no zone applied).
pub fn civil_day_and_time(secs: i64) -> (String, String) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{year:04}-{month:02}-{day:02}"),
        format!("{:02}:{:02}", rem / 3600, rem % 3600 / 60),
    )
}

/// A recording start resolved in the import's local time zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingStamp {
    /// Local `YYYY-MM-DD` used for recording-day grouping.
    pub day: String,
    /// UTC seconds since 1970, used for the two-hour gap.
    pub epoch_secs: i64,
    /// Local `HH:MM` for the review list.
    pub time_display: String,
}

/// Resolves a camera/container timestamp in the local time zone. `utc_offset_at` gives the
/// local offset east of UTC, in seconds, at a UTC instant (so daylight saving applies per
/// recording). Zoned timestamps are converted to local time, so a `23:30Z` recording lands
/// on the next day east of UTC; zoneless ones are already camera wall-clock time. Swift groups
/// recording days in one chosen time zone (`CameraCardRecordingGrouping.groups`).
pub fn local_recording_stamp(raw: &str, utc_offset_at: &dyn Fn(i64) -> i64) -> Option<RecordingStamp> {
    let (naive_day, epoch) = parse_iso8601_date(raw)?;
    if iso8601_has_zone(raw) {
        let (day, time_display) = civil_day_and_time(epoch + utc_offset_at(epoch));
        return Some(RecordingStamp {
            day,
            epoch_secs: epoch,
            time_display,
        });
    }
    // `epoch` read the wall-clock text as UTC; shift it to the real instant.
    let guess = epoch - utc_offset_at(epoch);
    let epoch_secs = epoch - utc_offset_at(guess);
    let time_display = parse_iso8601_time_display(raw).unwrap_or_else(|| civil_day_and_time(epoch).1);
    Some(RecordingStamp {
        day: naive_day,
        epoch_secs,
        time_display,
    })
}

/// `local_recording_stamp` for probed metadata: camera dates take precedence over XMP and
/// container dates (Swift `CameraCardRecordingGrouping.Recording`).
pub fn extract_local_recording_stamp(
    meta: &MediaMetadata,
    utc_offset_at: &dyn Fn(i64) -> i64,
) -> Option<RecordingStamp> {
    let camera = meta.camera.as_ref().and_then(|c| c.creation_date.as_deref());
    let xmp = meta.xmp.as_ref().and_then(|x| x.create_date.as_deref());
    let tags = ["creation_time", "com.apple.quicktime.creationdate", "date"]
        .into_iter()
        .filter_map(|key| meta.tags.get(key).map(String::as_str));
    camera
        .into_iter()
        .chain(xmp)
        .chain(tags)
        .find_map(|raw| local_recording_stamp(raw, utc_offset_at))
}

/// Gap-splitting threshold matching Swift `CameraCardRecordingGrouping.swift` (2 hours).
const LONG_GAP_SECONDS: i64 = 2 * 60 * 60;

/// Checks whether a contiguous list of clips contains any user-marked spanned recording
/// (`continues_previous == true`) whose clips are not stream-copy compatible.
fn span_has_unmergeable_segments(clips: &[CardClipEntry]) -> bool {
    let mut i = 0;
    while i < clips.len() {
        let mut end = i + 1;
        while end < clips.len() && clips[end].continues_previous {
            end += 1;
        }
        if end - i > 1 {
            let merge_clips: Vec<MergeClip> = clips[i..end]
                .iter()
                .map(|c| c.to_merge_clip(c.source_path.clone()))
                .collect();
            if !matches!(
                check_stream_copy_compatibility(&merge_clips),
                MergeCompatibility::Compatible
            ) {
                return true;
            }
        }
        i = end;
    }
    false
}

/// Partitions selected camera card clips into proposed groups based on spanned-recording
/// continuations (`continues_previous`), recording day, optional >2h gaps, and stream-copy compatibility.
pub fn propose_card_groups(
    clips: &[CardClipEntry],
    mode: CardGroupingMode,
    master_name: &str,
) -> Vec<ProposedCardGroup> {
    let selected: Vec<CardClipEntry> = clips.iter().filter(|c| c.selected).cloned().collect();
    if selected.is_empty() {
        return Vec::new();
    }

    let base_name = {
        let t = master_name.trim();
        if t.is_empty() { "CameraCard" } else { t }
    };

    if mode == CardGroupingMode::SingleTimeline {
        let merge_clips: Vec<MergeClip> = selected
            .iter()
            .map(|c| c.to_merge_clip(c.source_path.clone()))
            .collect();
        let compat = check_stream_copy_compatibility(&merge_clips);
        let unmergeable = span_has_unmergeable_segments(&selected);
        return vec![ProposedCardGroup {
            label: base_name.to_string(),
            clips: selected,
            compatibility: compat,
            has_unmergeable_span: unmergeable,
        }];
    }

    if mode == CardGroupingMode::FolderReel {
        let mut by_folder: BTreeMap<String, Vec<CardClipEntry>> = BTreeMap::new();
        for clip in selected {
            let folder_key = clip
                .source_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("Root")
                .to_string();
            by_folder.entry(folder_key).or_default().push(clip);
        }
        return by_folder
            .into_iter()
            .map(|(folder, folder_clips)| {
                let merge_clips: Vec<MergeClip> = folder_clips
                    .iter()
                    .map(|c| c.to_merge_clip(c.source_path.clone()))
                    .collect();
                let compat = check_stream_copy_compatibility(&merge_clips);
                let unmergeable = span_has_unmergeable_segments(&folder_clips);
                ProposedCardGroup {
                    label: format!("{base_name}_{folder}"),
                    clips: folder_clips,
                    compatibility: compat,
                    has_unmergeable_span: unmergeable,
                }
            })
            .collect();
    }

    // 0. Bind user-marked `continues_previous` clips into indivisible logical recording spans
    let mut logical_spans: Vec<Vec<CardClipEntry>> = Vec::new();
    for clip in selected {
        if clip.continues_previous
            && let Some(prev_span) = logical_spans.last_mut()
        {
            prev_span.push(clip);
        } else {
            logical_spans.push(vec![clip]);
        }
    }

    if mode == CardGroupingMode::Format {
        return propose_format_groups(logical_spans, base_name);
    }

    let split_on_gaps = mode == CardGroupingMode::RecordingDayAndGaps;

    // 1. Split logical spans by recording day (and optional >2h gaps), keeping spans indivisible
    let mut dated_buckets: Vec<(Option<String>, Vec<Vec<CardClipEntry>>)> = Vec::new();
    for span in logical_spans {
        let first_clip = &span[0];
        let should_split = if let Some((prev_day, prev_spans)) = dated_buckets.last() {
            let day_changed = *prev_day != first_clip.recording_day;
            let gap_too_long = if split_on_gaps
                && !day_changed
                && let Some(last_clip) = prev_spans.last().and_then(|s| s.last())
                && let (Some(prev_ts), Some(cur_ts)) =
                    (last_clip.recording_epoch_secs, first_clip.recording_epoch_secs)
            {
                let prev_end = prev_ts + last_clip.duration().unwrap_or(0.0).round() as i64;
                cur_ts - prev_end > LONG_GAP_SECONDS
            } else {
                false
            };
            day_changed || gap_too_long
        } else {
            true
        };

        if should_split {
            dated_buckets.push((first_clip.recording_day.clone(), vec![span]));
        } else if let Some((_, bucket)) = dated_buckets.last_mut() {
            bucket.push(span);
        }
    }

    // 2. Partition each bucket contiguously by stream-copy compatibility (never splitting a span)
    let mut groups: Vec<ProposedCardGroup> = Vec::new();
    let mut day_counts: HashMap<String, usize> = HashMap::new();

    for (day_opt, bucket) in dated_buckets {
        let mut current: Vec<CardClipEntry> = Vec::new();
        for span in bucket {
            if current.is_empty() {
                current.extend(span);
                continue;
            }
            let mut candidate: Vec<MergeClip> = current
                .iter()
                .map(|c| c.to_merge_clip(c.source_path.clone()))
                .collect();
            candidate.extend(span.iter().map(|c| c.to_merge_clip(c.source_path.clone())));
            let compat = check_stream_copy_compatibility(&candidate);
            if matches!(compat, MergeCompatibility::Incompatible { .. }) {
                let flushed = std::mem::take(&mut current);
                push_proposed_group(&mut groups, &mut day_counts, base_name, &day_opt, flushed);
                current.extend(span);
            } else {
                current.extend(span);
            }
        }
        if !current.is_empty() {
            push_proposed_group(&mut groups, &mut day_counts, base_name, &day_opt, current);
        }
    }

    groups
}

/// Groups recording spans by format across the whole card (Swift
/// `MergeCompatibilityPolicy.groupByCompatibility`): each span joins the first group whose
/// first clip it can be stream-copy merged with, or starts a new group. Clips without
/// video metadata stay on their own. Spans are never split.
fn propose_format_groups(spans: Vec<Vec<CardClipEntry>>, base_name: &str) -> Vec<ProposedCardGroup> {
    let has_video = |c: &CardClipEntry| c.metadata.as_ref().is_some_and(|m| !m.video_streams.is_empty());
    let mut buckets: Vec<Vec<CardClipEntry>> = Vec::new();
    for span in spans {
        let joinable = has_video(&span[0]);
        let target = joinable
            .then(|| {
                buckets.iter().position(|bucket| {
                    let first = &bucket[0];
                    if !has_video(first) {
                        return false;
                    }
                    let mut pair = vec![first.to_merge_clip(first.source_path.clone())];
                    pair.extend(span.iter().map(|c| c.to_merge_clip(c.source_path.clone())));
                    matches!(check_stream_copy_compatibility(&pair), MergeCompatibility::Compatible)
                })
            })
            .flatten();
        match target {
            Some(idx) => buckets[idx].extend(span),
            None => buckets.push(span),
        }
    }
    let labels: Vec<String> = if buckets.len() > 1 {
        buckets
            .iter()
            .map(|b| format_group_label(base_name, b[0].metadata.as_ref()))
            .collect()
    } else {
        vec![base_name.to_string(); buckets.len()]
    };
    dedupe_group_labels(labels)
        .into_iter()
        .zip(buckets)
        .map(|(label, clips)| {
            let merge_clips: Vec<MergeClip> = clips
                .iter()
                .map(|c| c.to_merge_clip(c.source_path.clone()))
                .collect();
            ProposedCardGroup {
                label,
                compatibility: check_stream_copy_compatibility(&merge_clips),
                has_unmergeable_span: span_has_unmergeable_segments(&clips),
                clips,
            }
        })
        .collect()
}

/// `{base}_{height}{p|i}{fps}_{channels}ch_{codec}`, e.g. `Shoot_1080i25_2ch_h264`: the
/// format a group's first clip was recorded in. Unknown parts are left out.
pub fn format_group_label(base_name: &str, meta: Option<&MediaMetadata>) -> String {
    let mut parts = Vec::new();
    let video = meta.and_then(|m| m.primary_video());
    if let Some(v) = video
        && let Some(h) = v.height
    {
        let scan = if v.is_interlaced == Some(true) { "i" } else { "p" };
        let fps = v
            .frame_rate
            .as_ref()
            .map(|r| r.as_f64())
            .filter(|f| f.is_finite() && *f > 0.0)
            .map(|f| (f.round() as i64).to_string())
            .unwrap_or_default();
        parts.push(format!("{h}{scan}{fps}"));
    }
    if let Some(ch) = meta.and_then(|m| m.audio_streams.first()).and_then(|a| a.channels) {
        parts.push(format!("{ch}ch"));
    }
    if let Some(codec) = video
        .and_then(|v| v.codec.as_deref())
        .map(str::to_lowercase)
        .filter(|c| !c.is_empty())
    {
        parts.push(codec);
    }
    if parts.is_empty() {
        base_name.to_string()
    } else {
        format!("{base_name}_{}", parts.join("_"))
    }
}

/// Repeated labels get `_g2`, `_g3`, … in order; the first keeps the clean name.
pub fn dedupe_group_labels(labels: Vec<String>) -> Vec<String> {
    let mut totals: HashMap<String, usize> = HashMap::new();
    for l in &labels {
        *totals.entry(l.clone()).or_insert(0) += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    labels
        .into_iter()
        .map(|l| {
            if totals.get(&l).copied().unwrap_or(0) < 2 {
                return l;
            }
            let n = seen.entry(l.clone()).or_insert(0);
            *n += 1;
            if *n > 1 { format!("{l}_g{n}") } else { l }
        })
        .collect()
}

fn push_proposed_group(
    groups: &mut Vec<ProposedCardGroup>,
    day_counts: &mut HashMap<String, usize>,
    base_name: &str,
    day_opt: &Option<String>,
    clips: Vec<CardClipEntry>,
) {
    let day_key = day_opt
        .clone()
        .unwrap_or_else(|| "Undated".to_string());
    let count = day_counts.entry(day_key.clone()).or_insert(0);
    *count += 1;
    let label = if *count == 1 {
        format!("{base_name}_{day_key}")
    } else {
        format!("{base_name}_{day_key}_part{}", *count)
    };
    let merge_clips: Vec<MergeClip> = clips
        .iter()
        .map(|c| c.to_merge_clip(c.source_path.clone()))
        .collect();
    let compatibility = check_stream_copy_compatibility(&merge_clips);
    let has_unmergeable_span = span_has_unmergeable_segments(&clips);
    groups.push(ProposedCardGroup {
        label,
        clips,
        compatibility,
        has_unmergeable_span,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{AudioStream, FrameRate, VideoStream};

    #[test]
    fn recording_days_use_local_time_for_zoned_timestamps() {
        let oslo_summer = |_: i64| 2 * 3600;
        // 23:30 UTC is 01:30 the next day in Oslo.
        let stamp = local_recording_stamp("2026-04-12T23:30:00Z", &oslo_summer).unwrap();
        assert_eq!(stamp.day, "2026-04-13");
        assert_eq!(stamp.time_display, "01:30");
        assert_eq!(stamp.epoch_secs, parse_iso8601_date("2026-04-12T23:30:00Z").unwrap().1);
        // An explicit camera offset is honoured before converting to local time.
        let stamp = local_recording_stamp("2026-04-12T20:15:00-05:00", &oslo_summer).unwrap();
        assert_eq!(stamp.day, "2026-04-13");
        assert_eq!(stamp.time_display, "03:15");
        // Zoneless text is wall-clock time: the day is kept, the instant moves to UTC.
        let stamp = local_recording_stamp("2026:04:12 23:30:00", &oslo_summer).unwrap();
        assert_eq!(stamp.day, "2026-04-12");
        assert_eq!(stamp.time_display, "23:30");
        assert_eq!(stamp.epoch_secs, parse_iso8601_date("2026-04-12T21:30:00Z").unwrap().1);
        // West of UTC an early-morning UTC recording belongs to the previous local day.
        let new_york = |_: i64| -4 * 3600;
        let stamp = local_recording_stamp("2026-04-13T02:00:00.500Z", &new_york).unwrap();
        assert_eq!(stamp.day, "2026-04-12");
        assert_eq!(stamp.time_display, "22:00");
        assert!(iso8601_has_zone("2026-04-12T10:00:00+0200"));
        assert!(!iso8601_has_zone("2026-04-12T10:00:00"));
        assert!(!iso8601_has_zone("2026-04-12"));
        assert_eq!(civil_day_and_time(0), ("1970-01-01".to_string(), "00:00".to_string()));
        assert_eq!(civil_day_and_time(951_825_600).0, "2000-02-29");
    }

    #[test]
    fn local_recording_stamp_prefers_camera_dates() {
        let mut meta = MediaMetadata::default();
        meta.tags
            .insert("creation_time".into(), "2026-05-01T22:00:00Z".into());
        let utc = |_: i64| 0;
        assert_eq!(extract_local_recording_stamp(&meta, &utc).unwrap().day, "2026-05-01");
        let plus3 = |_: i64| 3 * 3600;
        assert_eq!(extract_local_recording_stamp(&meta, &plus3).unwrap().day, "2026-05-02");
        meta.camera = Some(amc_metadata::CameraMetadata {
            creation_date: Some("2026-05-03T08:00:00Z".into()),
            ..Default::default()
        });
        assert_eq!(extract_local_recording_stamp(&meta, &utc).unwrap().day, "2026-05-03");
    }

    #[test]
    fn sorts_camera_clips_naturally_by_directory() {
        let mut paths = vec![
            PathBuf::from("/card/DCIM/101/C0010.MP4"),
            PathBuf::from("/card/DCIM/100/C0002.MP4"),
            PathBuf::from("/card/DCIM/100/C0010.MP4"),
            PathBuf::from("/card/DCIM/100/C0001.MP4"),
        ];
        sorted_for_import(&mut paths);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/card/DCIM/100/C0001.MP4"),
                PathBuf::from("/card/DCIM/100/C0002.MP4"),
                PathBuf::from("/card/DCIM/100/C0010.MP4"),
                PathBuf::from("/card/DCIM/101/C0010.MP4"),
            ]
        );
    }

    #[test]
    fn parses_p2_clip_xml_and_links_spanned_shots() {
        let dir = tempfile::tempdir().unwrap();
        let contents = dir.path().join("CONTENTS");
        std::fs::create_dir_all(contents.join("VIDEO")).unwrap();
        std::fs::create_dir_all(contents.join("AUDIO")).unwrap();
        std::fs::write(contents.join("VIDEO/0001AB.MXF"), b"v1").unwrap();
        std::fs::write(contents.join("AUDIO/0001AB00.MXF"), b"a1").unwrap();
        std::fs::write(contents.join("AUDIO/0001AB01.MXF"), b"a2").unwrap();
        std::fs::write(contents.join("VIDEO/0002CD.MXF"), b"v2").unwrap();

        let xml1 = r#"
        <P2Main><ClipContent>
            <ClipName>0001AB</ClipName>
            <GlobalClipID>060A2B340101010501010D4313000000A1</GlobalClipID>
            <StartTimecode>01:00:00:00</StartTimecode>
            <CreationDate>2026-05-01T10:00:00+00:00</CreationDate>
            <Relation><Connection>
                <Top><GlobalClipID>SHOT-001</GlobalClipID></Top>
                <Offset>0</Offset>
                <Next><GlobalClipID>060A2B340101010501010D4313000000B2</GlobalClipID></Next>
            </Connection></Relation>
        </ClipContent></P2Main>"#;

        let xml2 = r#"
        <P2Main><ClipContent>
            <ClipName>0002CD</ClipName>
            <GlobalClipID>060A2B340101010501010D4313000000B2</GlobalClipID>
            <Relation><Connection>
                <Top><GlobalClipID>SHOT-001</GlobalClipID></Top>
                <Offset>1</Offset>
            </Connection></Relation>
        </ClipContent></P2Main>"#;

        let c1 = parse_p2_clip_xml(xml1, &contents).expect("should parse clip 1");
        let c2 = parse_p2_clip_xml(xml2, &contents).expect("should parse clip 2");
        assert!(c1.video_path.is_some());
        assert_eq!(c1.audio_paths.len(), 2);

        let shots = group_p2_clips_into_shots(vec![c2, c1]);
        assert_eq!(shots.len(), 1);
        assert!(shots[0].is_spanned());
        assert!(!shots[0].is_missing_parts());
        assert_eq!(shots[0].clips[0].name, "0001AB");
        assert_eq!(shots[0].clips[1].name, "0002CD");
    }

    fn make_entry(name: &str, day: &str, ts: i64, width: u32, height: u32) -> CardClipEntry {
        CardClipEntry {
            id: Uuid::new_v4(),
            display_name: name.into(),
            source_path: PathBuf::from(format!("/card/{name}")),
            p2_shot: None,
            metadata: Some(MediaMetadata {
                duration: Some(10.0),
                video_streams: vec![VideoStream {
                    codec: Some("h264".into()),
                    width: Some(width),
                    height: Some(height),
                    pixel_format: Some("yuv420p".into()),
                    frame_rate: FrameRate::parse("25/1"),
                    ..Default::default()
                }],
                audio_streams: vec![AudioStream {
                    codec: Some("pcm_s16le".into()),
                    sample_rate: Some(48000),
                    channels: Some(2),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            recording_day: Some(day.into()),
            recording_epoch_secs: Some(ts),
            recording_time_display: Some("10:00".into()),
            continues_previous: false,
            selected: true,
        }
    }

    #[test]
    fn format_split_groups_matching_clips_across_the_card_and_names_them_by_format() {
        let mut clips = vec![
            make_entry("C0001.MP4", "2026-05-01", 1_777_620_000, 1920, 1080),
            make_entry("C0002.MP4", "2026-05-01", 1_777_620_020, 3840, 2160),
            // Back to HD: joins the first group even though a UHD clip sits in between.
            make_entry("C0003.MP4", "2026-05-02", 1_777_706_400, 1920, 1080),
            make_entry("C0004.MP4", "2026-05-02", 1_777_706_420, 3840, 2160),
        ];
        // A spanned continuation stays with the clip it continues.
        clips[3].continues_previous = true;

        let groups = propose_card_groups(&clips, CardGroupingMode::Format, "Shoot");
        let names: Vec<Vec<&str>> = groups
            .iter()
            .map(|g| g.clips.iter().map(|c| c.display_name.as_str()).collect())
            .collect();
        assert_eq!(names, vec![vec!["C0001.MP4"], vec!["C0002.MP4"], vec!["C0003.MP4", "C0004.MP4"]]);
        assert_eq!(groups[0].label, "Shoot_1080p25_2ch_h264");
        assert_eq!(groups[1].label, "Shoot_2160p25_2ch_h264");
        // C0003 can't join group 1 on its own: its span includes the UHD C0004.
        assert_eq!(groups[2].label, "Shoot_1080p25_2ch_h264_g2");

        // Without the span both HD clips merge into one group.
        clips[3].continues_previous = false;
        let groups = propose_card_groups(&clips, CardGroupingMode::Format, "Shoot");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].clips.len(), 2);
        assert!(groups.iter().all(|g| g.compatibility.is_compatible()));

        // One format on the whole card keeps the plain name.
        let same = vec![clips[0].clone(), clips[2].clone()];
        let groups = propose_card_groups(&same, CardGroupingMode::Format, "Shoot");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].label, "Shoot");
    }

    #[test]
    fn format_split_keeps_clips_without_video_metadata_alone() {
        let mut unknown = make_entry("C0002.MP4", "2026-05-01", 1_777_620_020, 1920, 1080);
        unknown.metadata = None;
        let clips = vec![
            make_entry("C0001.MP4", "2026-05-01", 1_777_620_000, 1920, 1080),
            unknown.clone(),
            unknown,
            make_entry("C0003.MP4", "2026-05-01", 1_777_620_040, 1920, 1080),
        ];
        let groups = propose_card_groups(&clips, CardGroupingMode::Format, "Shoot");
        let sizes: Vec<usize> = groups.iter().map(|g| g.clips.len()).collect();
        assert_eq!(sizes, vec![2, 1, 1]);
        // No format to name them by, so the tie-breaker tells them apart.
        assert_eq!(groups[1].label, "Shoot");
        assert_eq!(groups[2].label, "Shoot_g2");
    }

    #[test]
    fn format_label_marks_interlaced_video_and_skips_unknown_parts() {
        let mut meta = make_entry("C.MXF", "2026-05-01", 0, 1920, 1080).metadata.unwrap();
        meta.video_streams[0].is_interlaced = Some(true);
        meta.video_streams[0].codec = Some("MPEG2VIDEO".into());
        assert_eq!(format_group_label("Card", Some(&meta)), "Card_1080i25_2ch_mpeg2video");
        meta.audio_streams.clear();
        meta.video_streams[0].frame_rate = None;
        assert_eq!(format_group_label("Card", Some(&meta)), "Card_1080i_mpeg2video");
        assert_eq!(format_group_label("Card", None), "Card");
        assert_eq!(
            dedupe_group_labels(vec!["A".into(), "B".into(), "A".into(), "A".into()]),
            vec!["A", "B", "A_g2", "A_g3"]
        );
    }

    #[test]
    fn proposes_groups_by_day_gap_and_compatibility() {
        let clips = vec![
            make_entry("C0001.MP4", "2026-05-01", 1_777_620_000, 1920, 1080),
            make_entry("C0002.MP4", "2026-05-01", 1_777_620_020, 1920, 1080),
            // Resolution change on same day -> separate compatible group
            make_entry("C0003.MP4", "2026-05-01", 1_777_620_040, 3840, 2160),
            // Next day -> new group
            make_entry("C0004.MP4", "2026-05-02", 1_777_706_400, 3840, 2160),
        ];

        let groups = propose_card_groups(&clips, CardGroupingMode::RecordingDay, "ShootA");
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].clips.len(), 2);
        assert_eq!(groups[0].compatibility, MergeCompatibility::Compatible);
        assert_eq!(groups[1].clips.len(), 1);
        assert_eq!(groups[2].clips.len(), 1);
    }

    #[test]
    fn parse_iso8601_date_handles_exif_and_utf8_safely() {
        assert!(parse_iso8601_date("🎉🎉🎉🎉🎉🎉🎉🎉").is_none());
        let (day, secs) = parse_iso8601_date("2026:05:14 09:15:30").unwrap();
        assert_eq!(day, "2026-05-14");
        assert!(secs > 1_700_000_000);
        // Timezone offset adjustment (+02:00 is 2h earlier in UTC than Z)
        let (_, utc_z) = parse_iso8601_date("2026-05-14T12:00:00Z").unwrap();
        let (_, utc_plus2) = parse_iso8601_date("2026-05-14T14:00:00+02:00").unwrap();
        assert_eq!(utc_z, utc_plus2);
        assert_eq!(
            parse_iso8601_time_display("2026-05-14T14:35:00+02:00").as_deref(),
            Some("14:35")
        );
    }

    #[test]
    fn spans_stay_indivisible_and_flag_unmergeable_mismatches() {
        let mut c1 = make_entry("A001.MP4", "2026-05-01", 1_777_620_000, 1920, 1080);
        let mut c2 = make_entry("A002.MP4", "2026-05-01", 1_777_625_000, 1920, 1080);
        // 1.4h gap is under 2h threshold, and continues_previous binds them together
        c2.continues_previous = true;
        let groups = propose_card_groups(&[c1.clone(), c2], CardGroupingMode::RecordingDayAndGaps, "Card");
        assert_eq!(groups.len(), 1);
        assert!(!groups[0].has_unmergeable_span);

        // Incompatible resolution marked as continuation -> unmergeable span flagged
        let mut bad_span = make_entry("A003.MP4", "2026-05-01", 1_777_620_020, 3840, 2160);
        bad_span.continues_previous = true;
        c1.continues_previous = false;
        let groups2 = propose_card_groups(&[c1, bad_span], CardGroupingMode::RecordingDay, "Card");
        assert_eq!(groups2.len(), 1);
        assert!(groups2[0].has_unmergeable_span);
        assert!(validate_card_name("Shoot/1").is_err());
        assert!(validate_card_name("Shoot_A").is_ok());
        assert_eq!(
            preview_card_output_names("Shoot_A", 3, false, "mov"),
            "Shoot_A_001.mov, Shoot_A_002.mov, … (3 files)"
        );
    }
}

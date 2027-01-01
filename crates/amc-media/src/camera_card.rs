use crate::binaries::MediaBinaries;
use crate::converter::CancelFlag;
use crate::probe::probe_file;
use crate::watch_folder::is_supported_media_file;
use amc_core::camera_card::{RecordingStamp, extract_local_recording_stamp, local_recording_stamp};
use amc_core::{
    CameraCardKind, CardClipEntry, P2Shot, detect_camera_card_kind, group_p2_clips_into_shots,
    is_removable_media_path, natural_cmp, parse_p2_clip_xml, sorted_for_import,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum CameraCardError {
    #[error("FFmpeg binary not found")]
    FfmpegMissing,
    #[error("P2 shot `{0}` has no video or audio essence files")]
    NoEssence(String),
    #[error("P2 preparation cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Failed to prepare P2 shot `{name}`: {detail}")]
    PrepareFailed { name: String, detail: String },
    #[error(
        "Not enough free disk space to prepare the P2 clips ({} needed, {} free).",
        amc_core::format_bytes(*needed),
        amc_core::format_bytes(*available)
    )]
    InsufficientSpace { needed: u64, available: u64 },
}

/// Directory names on camera cards that contain low-res proxies or thumbnails rather
/// than primary full-resolution recordings.
const PROXY_OR_THUMB_DIRS: &[&str] = &[
    "thmbnl",
    "thumb",
    "thumbs",
    "thumbnail",
    "sub",
    "proxy",
    "proxies",
    "icon",
    "voice",
    "meta",
    "general",
    "avf_info",
    "cueup",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountedCardVolume {
    pub path: PathBuf,
    pub name: String,
    pub kind: CameraCardKind,
    pub is_camera_card: bool,
}

fn is_system_volume_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with('.')
        || matches!(
            lower.as_str(),
            "preboot" | "vm" | "recovery" | "update" | "timemachine"
        )
        || lower.starts_with("com.apple.timemachine")
}

/// Scans the given mount root directories (e.g. `/Volumes`, `/run/media/$USER`) for mounted
/// memory cards and removable volumes. Recognized camera cards (Sony XAVC/XDCAM, Panasonic P2,
/// Canon, RED, ARRI, BRAW, DCIM, AVCHD) are sorted first, followed by other mounted volumes.
pub fn detect_mounted_cards_in_roots(roots: &[PathBuf]) -> Vec<MountedCardVolume> {
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();

    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if is_system_volume_name(&name) {
                continue;
            }
            // Skip symlinks pointing to the root filesystem (e.g. macOS `/Volumes/Macintosh HD -> /`)
            if let Ok(target) = std::fs::read_link(&path)
                && target == Path::new("/")
            {
                continue;
            }
            if !path.is_dir() {
                continue;
            }
            let dedup_key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if dedup_key == Path::new("/") || !seen.insert(dedup_key) {
                continue;
            }
            let kind = detect_camera_card_kind(&path);
            let is_camera_card = kind != CameraCardKind::GenericFolder;
            found.push(MountedCardVolume {
                path,
                name,
                kind,
                is_camera_card,
            });
        }
    }

    found.sort_by(|a, b| {
        b.is_camera_card
            .cmp(&a.is_camera_card)
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    found
}

/// Detects mounted removable volumes / camera memory cards on macOS (`/Volumes`) and
/// Linux (`/run/media/$USER`, `/media/$USER`, `/media`, `/mnt`).
pub fn detect_mounted_camera_cards() -> Vec<MountedCardVolume> {
    let mut roots: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        roots.push(PathBuf::from("/Volumes"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(user) = std::env::var("USER")
            && !user.trim().is_empty()
        {
            let run_user = PathBuf::from("/run/media").join(&user);
            if run_user.is_dir() {
                roots.push(run_user);
            }
            let media_user = PathBuf::from("/media").join(&user);
            if media_user.is_dir() {
                roots.push(media_user);
            }
        }
        let media = PathBuf::from("/media");
        if media.is_dir() && roots.iter().all(|r| !r.starts_with(&media)) {
            roots.push(media);
        }
        let mnt = PathBuf::from("/mnt");
        if mnt.is_dir() {
            roots.push(mnt);
        }
    }
    detect_mounted_cards_in_roots(&roots)
}

#[derive(Debug, Clone)]
pub struct CameraCardScanResult {
    pub root: PathBuf,
    pub folder_name: String,
    pub kind: CameraCardKind,
    pub removable: bool,
    pub p2_shots: Vec<P2Shot>,
    pub media_files: Vec<PathBuf>,
}

impl CameraCardScanResult {
    pub fn total_clip_count(&self) -> usize {
        if !self.p2_shots.is_empty() {
            self.p2_shots.len()
        } else {
            self.media_files.len()
        }
    }
}

/// Recursively scans a camera memory card or folder for recordings.
/// Automatically detects Panasonic P2 OP-Atom cards (`CONTENTS/CLIP/*.XML`) as well
/// as Sony XAVC/XDCAM, DCIM, and nested cinema camera folders.
pub fn scan_camera_card(root: &Path) -> CameraCardScanResult {
    let kind = detect_camera_card_kind(root);
    let removable = is_removable_media_path(root);
    let folder_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Camera Card")
        .to_string();

    if kind == CameraCardKind::PanasonicP2 {
        let contents_dir = if root.join("CONTENTS").is_dir() {
            root.join("CONTENTS")
        } else {
            root.to_path_buf()
        };
        let p2_shots = scan_p2_contents(&contents_dir);
        return CameraCardScanResult {
            root: root.to_path_buf(),
            folder_name,
            kind,
            removable,
            p2_shots,
            media_files: Vec::new(),
        };
    }

    let mut primary = Vec::new();
    let mut fallback_proxies = Vec::new();
    collect_recursive(root, false, &mut primary, &mut fallback_proxies);
    let mut media_files = if primary.is_empty() {
        fallback_proxies
    } else {
        primary
    };
    sorted_for_import(&mut media_files);

    CameraCardScanResult {
        root: root.to_path_buf(),
        folder_name,
        kind,
        removable,
        p2_shots: Vec::new(),
        media_files,
    }
}

fn scan_p2_contents(contents_dir: &Path) -> Vec<P2Shot> {
    group_p2_clips_into_shots(read_p2_card_clips(contents_dir))
}

/// Every clip described in a card's `CONTENTS/CLIP` folder that has essence files.
fn read_p2_card_clips(contents_dir: &Path) -> Vec<amc_core::P2Clip> {
    let clip_dir = contents_dir.join("CLIP");
    let Ok(entries) = std::fs::read_dir(&clip_dir) else {
        return Vec::new();
    };
    let mut clips = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_xml = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("xml"));
        if !is_xml {
            continue;
        }
        if let Ok(xml) = std::fs::read_to_string(&path)
            && let Some(clip) = parse_p2_clip_xml(&xml, contents_dir)
            && (clip.video_path.is_some() || !clip.audio_paths.is_empty())
        {
            clips.push(clip);
        }
    }
    clips
}

/// Whether `dir` is a P2 card: `CONTENTS/CLIP` beside `CONTENTS/VIDEO` or `CONTENTS/AUDIO`
/// (Swift `P2CardImporter.isCardRoot`).
pub fn is_p2_card_root(dir: &Path) -> bool {
    let contents = dir.join("CONTENTS");
    contents.join("CLIP").is_dir()
        && (contents.join("VIDEO").is_dir() || contents.join("AUDIO").is_dir())
}

/// The P2 card `path` is on: the card folder itself, its `CONTENTS` folder or anything in
/// it. Files beside `CONTENTS`, like other media next to a copied card, aren't on the card.
pub fn p2_card_root_for(path: &Path) -> Option<PathBuf> {
    let mut candidate = path.to_path_buf();
    // A card file is at most three levels below the root (CONTENTS/VIDEO/file).
    for _ in 0..4 {
        if is_p2_card_root(&candidate) {
            let on_card = path == candidate || path.starts_with(candidate.join("CONTENTS"));
            return on_card.then_some(candidate);
        }
        candidate = candidate.parent()?.to_path_buf();
    }
    None
}

/// The clip a card file belongs to. Audio and voice-memo files add a two-digit channel or
/// memo number to the clip name.
pub fn p2_clip_name_for_file(path: &Path) -> String {
    let base = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let folder = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_uppercase();
    if matches!(folder.as_str(), "AUDIO" | "VOICE") && base.chars().count() > 2 {
        base.chars().take(base.chars().count() - 2).collect()
    } else {
        base
    }
}

#[derive(Debug, Clone, PartialEq)]
enum P2DropEntry {
    File(PathBuf),
    Card(PathBuf),
}

/// A drop holding P2 card files, planned so each card's files give way to one rewrapped
/// file per shot (Swift `P2CardImporter.resolveCards`).
#[derive(Debug, Clone, Default)]
pub struct P2DropPlan {
    entries: Vec<P2DropEntry>,
    /// Shots to rewrap, each with the card it's placed with (the card of its first clip).
    pub shots: Vec<(PathBuf, P2Shot)>,
    /// Card files whose clip metadata couldn't be read; they're added as they are.
    unread: std::collections::HashMap<PathBuf, Vec<PathBuf>>,
    /// Shots missing part of a spanned recording that's on a card not in the drop.
    pub incomplete: Vec<String>,
}

impl P2DropPlan {
    /// Whether some card files had no readable clip metadata.
    pub fn has_unread_files(&self) -> bool {
        self.unread.values().any(|files| !files.is_empty())
    }

    /// The paths to add, in drop order: each card's rewrapped shots (then its unread files)
    /// where the card's first file was. `rewrapped[i]` is the file for `shots[i]`, or `None`
    /// when it failed or was cancelled.
    pub fn resolve(&self, rewrapped: &[Option<PathBuf>]) -> Vec<PathBuf> {
        let mut by_card: std::collections::HashMap<&Path, Vec<PathBuf>> = Default::default();
        for ((root, _), file) in self.shots.iter().zip(rewrapped) {
            if let Some(file) = file {
                by_card.entry(root.as_path()).or_default().push(file.clone());
            }
        }
        self.entries
            .iter()
            .flat_map(|entry| match entry {
                P2DropEntry::File(path) => vec![path.clone()],
                P2DropEntry::Card(root) => {
                    let mut out = by_card.remove(root.as_path()).unwrap_or_default();
                    out.extend(self.unread.get(root).cloned().unwrap_or_default());
                    out
                }
            })
            .collect()
    }
}

/// Plans a drop whose files include P2 card files: only shots with a dropped file are
/// rewrapped, so dropping one clip doesn't import the whole card; a shot spanned over
/// several dropped cards is joined; other paths pass through. `None` when no path is on
/// a P2 card.
pub fn plan_p2_drop(paths: &[PathBuf]) -> Option<P2DropPlan> {
    use std::collections::{HashMap, HashSet};
    let mut entries = Vec::new();
    let mut requested: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut requested_files: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    let mut root_by_folder: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    for path in paths {
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let root = root_by_folder
            .entry(folder)
            .or_insert_with(|| p2_card_root_for(path))
            .clone();
        let Some(root) = root else {
            entries.push(P2DropEntry::File(path.clone()));
            continue;
        };
        if !requested.contains_key(&root) {
            entries.push(P2DropEntry::Card(root.clone()));
        }
        requested
            .entry(root.clone())
            .or_default()
            .insert(p2_clip_name_for_file(path).to_ascii_uppercase());
        requested_files.entry(root).or_default().push(path.clone());
    }
    if requested.is_empty() {
        return None;
    }

    let mut unread = HashMap::new();
    let mut clips_by_card = Vec::new();
    for entry in &entries {
        let P2DropEntry::Card(root) = entry else {
            continue;
        };
        let card_clips = read_p2_card_clips(&root.join("CONTENTS"));
        let names: HashSet<String> = card_clips.iter().map(|c| c.name.to_ascii_uppercase()).collect();
        let files: Vec<PathBuf> = requested_files
            .get(root)
            .into_iter()
            .flatten()
            .filter(|f| !names.contains(&p2_clip_name_for_file(f).to_ascii_uppercase()))
            .cloned()
            .collect();
        unread.insert(root.clone(), files);
        clips_by_card.push((root.clone(), card_clips));
    }
    let (all_clips, card_by_clip) = assign_p2_cards(clips_by_card, &requested);
    let shots: Vec<(PathBuf, P2Shot)> = group_p2_clips_into_shots(all_clips)
        .into_iter()
        .filter(|shot| {
            shot.clips.iter().any(|clip| {
                card_by_clip
                    .get(&clip.global_clip_id)
                    .and_then(|root| requested.get(root))
                    .is_some_and(|names| names.contains(&clip.name.to_ascii_uppercase()))
            })
        })
        .filter_map(|shot| {
            let root = card_by_clip.get(&shot.clips.first()?.global_clip_id)?.clone();
            Some((root, shot))
        })
        .collect();
    let incomplete = shots
        .iter()
        .filter(|(_, s)| s.is_missing_parts())
        .map(|(_, s)| s.name().to_string())
        .collect();
    Some(P2DropPlan {
        entries,
        shots,
        unread,
        incomplete,
    })
}

/// Picks one card per clip by global clip ID (Swift `assignCards`). A clip on several
/// cards (a card and its copy) goes with a card it was picked from, so picking different
/// clips from each card keeps them all. `requested` holds upper-cased clip names per card.
fn assign_p2_cards(
    clips_by_card: Vec<(PathBuf, Vec<amc_core::P2Clip>)>,
    requested: &std::collections::HashMap<PathBuf, std::collections::HashSet<String>>,
) -> (Vec<amc_core::P2Clip>, std::collections::HashMap<String, PathBuf>) {
    let mut all = Vec::new();
    let mut card_by_clip = std::collections::HashMap::new();
    for picked in [true, false] {
        for (root, clips) in &clips_by_card {
            for clip in clips {
                let was_picked = requested
                    .get(root)
                    .is_some_and(|names| names.contains(&clip.name.to_ascii_uppercase()));
                if was_picked == picked && !card_by_clip.contains_key(&clip.global_clip_id) {
                    card_by_clip.insert(clip.global_clip_id.clone(), root.clone());
                    all.push(clip.clone());
                }
            }
        }
    }
    (all, card_by_clip)
}

const MAX_CARD_SCAN_DEPTH: usize = 16;

fn collect_recursive(
    dir: &Path,
    in_proxy_dir: bool,
    primary: &mut Vec<PathBuf>,
    fallback_proxies: &mut Vec<PathBuf>,
) {
    collect_recursive_depth(dir, in_proxy_dir, 0, primary, fallback_proxies);
}

fn collect_recursive_depth(
    dir: &Path,
    in_proxy_dir: bool,
    depth: usize,
    primary: &mut Vec<PathBuf>,
    fallback_proxies: &mut Vec<PathBuf>,
) {
    if depth > MAX_CARD_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Skip hidden files and macOS AppleDouble resource forks
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            // Avoid infinite symlink loops while still allowing direct symlinked media files.
            if path.is_file() && is_supported_media_file(&path) {
                if in_proxy_dir {
                    fallback_proxies.push(path);
                } else {
                    primary.push(path);
                }
            }
            continue;
        }
        if file_type.is_dir() {
            let lower = name.to_ascii_lowercase();
            let is_proxy = in_proxy_dir || PROXY_OR_THUMB_DIRS.contains(&lower.as_str());
            collect_recursive_depth(&path, is_proxy, depth + 1, primary, fallback_proxies);
        } else if file_type.is_file() && is_supported_media_file(&path) {
            if in_proxy_dir {
                fallback_proxies.push(path);
            } else {
                primary.push(path);
            }
        }
    }
}

/// Local offset east of UTC, in seconds, at the UTC instant `epoch_secs` (daylight saving
/// included), from the shared core helper, which also covers Windows.
pub fn local_utc_offset_at(epoch_secs: i64) -> i64 {
    amc_core::local_utc_offset_at(epoch_secs)
}

/// Name of the time zone recording days are grouped in (`Europe/Oslo`), or `UTC+02:00`
/// when the zone has no name.
pub fn local_time_zone_name() -> String {
    let from_env = std::env::var("TZ")
        .ok()
        .map(|tz| tz.trim().trim_start_matches(':').to_string())
        .filter(|tz| !tz.is_empty() && !tz.starts_with('/'));
    let from_etc = || {
        std::fs::read_to_string("/etc/timezone")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let from_link = || {
        std::fs::read_link("/etc/localtime").ok().and_then(|target| {
            let text = target.to_string_lossy().into_owned();
            text.split_once("zoneinfo/")
                .map(|(_, zone)| zone.to_string())
                .filter(|zone| !zone.is_empty())
        })
    };
    from_env.or_else(from_etc).or_else(from_link).unwrap_or_else(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let offset = local_utc_offset_at(now);
        let sign = if offset < 0 { '-' } else { '+' };
        let abs = offset.abs();
        format!("UTC{sign}{:02}:{:02}", abs / 3600, abs % 3600 / 60)
    })
}

fn split_stamp(stamp: Option<RecordingStamp>) -> (Option<String>, Option<i64>, Option<String>) {
    match stamp {
        Some(s) => (Some(s.day), Some(s.epoch_secs), Some(s.time_display)),
        None => (None, None, None),
    }
}

/// Probes discovered clips (files or P2 shots) and builds `CardClipEntry` records
/// ready for grouping and compatibility checking. Recording days are local days.
pub fn probe_card_entries(
    scan: &CameraCardScanResult,
    binaries: &MediaBinaries,
) -> Vec<CardClipEntry> {
    if !scan.p2_shots.is_empty() {
        return scan
            .p2_shots
            .iter()
            .map(|shot| {
                let first_video = shot
                    .clips
                    .first()
                    .and_then(|c| c.video_path.clone())
                    .or_else(|| shot.source_paths().into_iter().next())
                    .unwrap_or_else(|| scan.root.clone());
                let meta = binaries
                    .ffprobe
                    .as_deref()
                    .and_then(|p| probe_file(p, &first_video).ok());
                let (recording_day, recording_epoch_secs, recording_time_display) =
                    split_stamp(
                        shot.clips
                            .first()
                            .and_then(|c| c.recording_date.as_deref())
                            .and_then(|raw| local_recording_stamp(raw, &local_utc_offset_at))
                            .or_else(|| {
                                meta.as_ref().and_then(|m| {
                                    extract_local_recording_stamp(m, &local_utc_offset_at)
                                })
                            }),
                    );
                CardClipEntry {
                    id: Uuid::new_v4(),
                    display_name: shot.name().to_string(),
                    source_path: first_video,
                    p2_shot: Some(shot.clone()),
                    metadata: meta,
                    recording_day,
                    recording_epoch_secs,
                    recording_time_display,
                    continues_previous: false,
                    selected: true,
                }
            })
            .collect();
    }

    scan.media_files
        .iter()
        .map(|path| {
            let meta = binaries
                .ffprobe
                .as_deref()
                .and_then(|p| probe_file(p, path).ok());
            let (recording_day, recording_epoch_secs, recording_time_display) = split_stamp(
                meta.as_ref()
                    .and_then(|m| extract_local_recording_stamp(m, &local_utc_offset_at)),
            );
            let display_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Clip")
                .to_string();
            CardClipEntry {
                id: Uuid::new_v4(),
                display_name,
                source_path: path.clone(),
                p2_shot: None,
                metadata: meta,
                recording_day,
                recording_epoch_secs,
                recording_time_display,
                continues_previous: false,
                selected: true,
            }
        })
        .collect()
}

const P2_MKV_FALLBACK_MARKER_EXT: &str = "mkv.amc-fallback";

/// How long an unused P2 rewrap stays cached: Swift keeps rewraps for
/// `max(7 days, LastSessionStore.pendingLifetime)`, which is 14 days.
pub const P2_REWRAP_RETENTION: std::time::Duration = std::time::Duration::from_secs(14 * 86_400);

/// Free space kept beyond the rewraps themselves (Swift `P2ClipRewrapper.spaceMargin`).
pub const P2_REWRAP_SPACE_MARGIN: u64 = 512 * 1024 * 1024;

/// The cached rewrap `prepare_p2_shot` would reuse for `shot`, if any.
fn cached_p2_rewrap(shot: &P2Shot, cache_dir: &Path, binaries: &MediaBinaries) -> Option<PathBuf> {
    let non_empty = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0);
    let cache_key = shot.cache_key();
    let mxf_out = cache_dir.join(format!("{cache_key}.mxf"));
    if non_empty(&mxf_out) {
        return Some(mxf_out);
    }
    let mkv_out = cache_dir.join(format!("{cache_key}.mkv"));
    let reusable = non_empty(&mkv_out)
        && (p2_fallback_marker_path(cache_dir, &cache_key).is_file()
            || shot.is_audio_only()
            || binaries.bmxtranswrap.is_none());
    reusable.then_some(mkv_out)
}

/// Marks a reused rewrap and its markers as just imported, so pruning keeps it.
fn touch_p2_rewrap(cache_dir: &Path, cache_key: &str) {
    let now = std::time::SystemTime::now();
    let prefix = format!("{cache_key}.");
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.starts_with(&prefix))
            && let Ok(file) = std::fs::File::options().append(true).open(entry.path())
        {
            let _ = file.set_modified(now);
        }
    }
}

/// Checks up front that the volume holding `cache_dir` can take every shot that still
/// needs rewrapping, so a large card doesn't fill the disk shot by shot (Swift
/// `rewrapWithProgress`). Shots with a reusable rewrap need no space.
pub fn check_p2_rewrap_space(
    shots: &[&P2Shot],
    cache_dir: &Path,
    binaries: &MediaBinaries,
) -> Result<(), CameraCardError> {
    let needed: u64 = shots
        .iter()
        .filter(|shot| cached_p2_rewrap(shot, cache_dir, binaries).is_none())
        .flat_map(|shot| shot.source_paths())
        .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
        .sum();
    if needed == 0 {
        return Ok(());
    }
    std::fs::create_dir_all(cache_dir)?;
    match crate::diagnostics::available_disk_bytes(cache_dir) {
        Some(available) if available < needed.saturating_add(P2_REWRAP_SPACE_MARGIN) => {
            Err(CameraCardError::InsufficientSpace { needed, available })
        }
        _ => Ok(()),
    }
}

/// Cache keys of the P2 shots being prepared, with how many preparations use each. The cache
/// prune leaves them alone (Swift keeps `P2ClipRewrapper`'s in-flight keys).
static P2_REWRAPS_IN_FLIGHT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, usize>>,
> = std::sync::LazyLock::new(Default::default);

fn p2_rewraps_in_flight() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, usize>> {
    P2_REWRAPS_IN_FLIGHT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Marks a shot as being prepared until dropped.
struct InFlightP2Rewrap(String);

impl InFlightP2Rewrap {
    fn register(cache_key: &str) -> Self {
        *p2_rewraps_in_flight().entry(cache_key.to_string()).or_default() += 1;
        Self(cache_key.to_string())
    }
}

impl Drop for InFlightP2Rewrap {
    fn drop(&mut self) {
        let mut in_flight = p2_rewraps_in_flight();
        if let Some(count) = in_flight.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                in_flight.remove(&self.0);
            }
        }
    }
}

/// Removes P2 rewraps not imported for `retention` (Swift `P2ClipRewrapper.removeStale`,
/// run at launch): every file of a shot whose newest file is that old, abandoned partial
/// rewraps and segment folders, and Matroska rewraps an MXF rewrap has superseded.
/// Shots with a file in `in_use` (the queue, its groups or the saved session) are kept
/// whole, since the card they came from may be gone, and so are shots being prepared, which
/// may be reusing an old rewrap. Returns how many entries were removed.
pub fn prune_p2_rewrap_cache(
    cache_dir: &Path,
    now: std::time::SystemTime,
    retention: std::time::Duration,
    in_use: &std::collections::HashSet<PathBuf>,
) -> usize {
    use std::collections::{HashMap, HashSet};
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return 0;
    };
    let shot_key = |name: &str| name.split('.').next().unwrap_or(name).to_string();
    // Match in-use files by shot key alone, not by parent folder: the saved session may spell
    // the cache folder differently (a symlinked home or cache dir), and a stray match only
    // keeps an extra shot.
    let used_keys: HashSet<String> = in_use
        .iter()
        .filter_map(|p| p.file_name()?.to_str().map(shot_key))
        .collect();
    let is_stale = |modified: Option<std::time::SystemTime>| {
        modified.is_some_and(|m| now.duration_since(m).is_ok_and(|age| age >= retention))
    };
    // Shot files share the cache key before the first dot (keys hold no dots).
    let mut shots: HashMap<String, Vec<(PathBuf, Option<std::time::SystemTime>)>> = HashMap::new();
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().ok();
        if meta.is_dir() {
            // Segment scratch folders from a rewrap that never finished.
            if is_stale(modified) && std::fs::remove_dir_all(&path).is_ok() {
                removed += 1;
            }
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.contains(".tmp.") {
            if is_stale(modified) && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
            continue;
        }
        let key = shot_key(name);
        if used_keys.contains(&key) {
            continue;
        }
        shots.entry(key).or_default().push((path, modified));
    }
    for (key, files) in shots {
        // Held while this shot's files are checked and removed, so an import can't start
        // reusing them in between.
        let in_flight = p2_rewraps_in_flight();
        if in_flight.contains_key(&key) {
            continue;
        }
        // An import may have reused (touched) the shot since the folder was read.
        let files: Vec<(PathBuf, Option<std::time::SystemTime>)> = files
            .into_iter()
            .map(|(path, _)| {
                let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                (path, modified)
            })
            .collect();
        let newest = files.iter().filter_map(|(_, m)| *m).max();
        if is_stale(newest) {
            for (path, _) in &files {
                if std::fs::remove_file(path).is_ok() {
                    removed += 1;
                }
            }
            continue;
        }
        let mxf = cache_dir.join(format!("{key}.mxf"));
        let mkv = cache_dir.join(format!("{key}.mkv"));
        let mkv_modified = files.iter().find(|(p, _)| *p == mkv).and_then(|(_, m)| *m);
        if files.iter().any(|(p, _)| *p == mxf) && is_stale(mkv_modified) {
            for path in [mkv.clone(), p2_fallback_marker_path(cache_dir, &key)] {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
            let mut marker = mkv.into_os_string();
            marker.push(".");
            marker.push(amc_core::OutputDestinationSettings::P2_CARD_ROOT_MARKER_EXT);
            if std::fs::remove_file(PathBuf::from(marker)).is_ok() {
                removed += 1;
            }
        }
        drop(in_flight);
    }
    removed
}

fn p2_fallback_marker_path(cache_dir: &Path, cache_key: &str) -> PathBuf {
    cache_dir.join(format!("{cache_key}.{P2_MKV_FALLBACK_MARKER_EXT}"))
}

fn write_p2_card_root_marker(rewrap_path: &Path, sources: &[PathBuf]) {
    let Some(first) = sources.first() else {
        return;
    };
    // Typical P2 layout: <card_root>/CONTENTS/{VIDEO,AUDIO}/<file>.MXF
    let card_root = first
        .parent() // VIDEO or AUDIO
        .and_then(|p| p.parent()) // CONTENTS
        .and_then(|p| {
            let is_contents = p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("CONTENTS"));
            if is_contents { p.parent() } else { Some(p) }
        });
    if let Some(root) = card_root {
        let mut marker_os = rewrap_path.as_os_str().to_os_string();
        marker_os.push(".");
        marker_os.push(amc_core::OutputDestinationSettings::P2_CARD_ROOT_MARKER_EXT);
        let _ = std::fs::write(PathBuf::from(marker_os), format!("{}\n", root.display()));
    }
}

/// Rewraps a Panasonic P2 OP-Atom shot (video + per-channel audio MXFs, including
/// spanned multi-clip shots) into a single OP1a MXF using `bmxtranswrap`, with an
/// FFmpeg Matroska stream-copy fallback when `bmxtranswrap` is unavailable or fails.
/// Writes a fallback marker so deliberate Matroska fallbacks and audio-only shots are
/// reused on subsequent imports, while legacy unmarked MKVs upgrade cleanly to MXF
/// once `bmxtranswrap` is available (Swift 4.8 `P2CardImporter`).
pub fn prepare_p2_shot(
    shot: &P2Shot,
    cache_dir: &Path,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<PathBuf, CameraCardError> {
    let sources = shot.source_paths();
    if sources.is_empty() {
        return Err(CameraCardError::NoEssence(shot.name().to_string()));
    }
    std::fs::create_dir_all(cache_dir)?;

    let cache_key = shot.cache_key();
    // Keeps the launch cache prune from removing a rewrap this reuses or writes.
    let _in_flight = InFlightP2Rewrap::register(&cache_key);
    if let Some(cached) = cached_p2_rewrap(shot, cache_dir, binaries) {
        touch_p2_rewrap(cache_dir, &cache_key);
        return Ok(cached);
    }
    let mxf_out = cache_dir.join(format!("{cache_key}.mxf"));
    let mkv_out = cache_dir.join(format!("{cache_key}.mkv"));
    let fallback_marker = p2_fallback_marker_path(cache_dir, &cache_key);
    let audio_only = shot.is_audio_only();

    if cancel.load(Ordering::Relaxed) {
        return Err(CameraCardError::Cancelled);
    }

    // 1. Prefer bmxtranswrap OP1a rewrap for video shots (preserves AVC-Intra labels, field order, timecode).
    // BBC `bmxtranswrap` interprets multiple inputs as sequential segments unless `--group` is passed.
    // For single-clip OP-Atom shots, pass `--group`. For spanned multi-clip shots, group each clip
    // into a temporary OP1a segment first, then concatenate those OP1a segments sequentially.
    if !audio_only
        && let Some(bmx) = binaries.bmxtranswrap.as_deref()
    {
        let mxf_tmp = cache_dir.join(format!(
            "{cache_key}.tmp.{}.mxf",
            uuid::Uuid::new_v4()
        ));
        let run_bmx_step = |args: &[std::ffi::OsString]| -> Result<bool, CameraCardError> {
            let mut cmd = Command::new(bmx);
            cmd.args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            let Ok(mut child) = cmd.spawn() else {
                return Ok(false);
            };
            let stderr = child.stderr.take();
            let stderr_handle = std::thread::spawn(move || {
                let mut buf = String::new();
                if let Some(mut err) = stderr {
                    use std::io::Read as _;
                    let _ = err.read_to_string(&mut buf);
                }
                buf
            });
            let wait_res = crate::converter::wait_child_cancellable(&mut child, &cancel);
            let _ = stderr_handle.join();
            if cancel.load(Ordering::Relaxed) {
                return Err(CameraCardError::Cancelled);
            }
            Ok(wait_res.is_ok_and(|s| s.success()))
        };

        let bmx_ok: Result<bool, CameraCardError> = if shot.clips.len() <= 1 {
            let mut args: Vec<std::ffi::OsString> = vec![
                "-t".into(),
                "op1a".into(),
                "--group".into(),
                "-o".into(),
                mxf_tmp.as_os_str().to_os_string(),
            ];
            for src in &sources {
                args.push(src.as_os_str().to_os_string());
            }
            run_bmx_step(&args)
        } else {
            let seg_dir = tempfile::tempdir_in(cache_dir).ok();
            if let Some(seg_dir) = seg_dir {
                let mut seg_paths = Vec::with_capacity(shot.clips.len());
                let mut all_ok = true;
                let mut cancelled_err = None;
                for (i, clip) in shot.clips.iter().enumerate() {
                    let seg_out = seg_dir.path().join(format!("seg_{i:03}.mxf"));
                    let mut args: Vec<std::ffi::OsString> = vec![
                        "-t".into(),
                        "op1a".into(),
                        "--group".into(),
                        "-o".into(),
                        seg_out.as_os_str().to_os_string(),
                    ];
                    if let Some(v) = &clip.video_path {
                        args.push(v.as_os_str().to_os_string());
                    }
                    for a in &clip.audio_paths {
                        args.push(a.as_os_str().to_os_string());
                    }
                    match run_bmx_step(&args) {
                        Ok(true) if seg_out.is_file() => seg_paths.push(seg_out),
                        Ok(_) => {
                            all_ok = false;
                            break;
                        }
                        Err(e) => {
                            cancelled_err = Some(e);
                            break;
                        }
                    }
                }
                if let Some(e) = cancelled_err {
                    Err(e)
                } else if all_ok && !seg_paths.is_empty() {
                    let mut concat_args: Vec<std::ffi::OsString> = vec![
                        "-t".into(),
                        "op1a".into(),
                        "-o".into(),
                        mxf_tmp.as_os_str().to_os_string(),
                    ];
                    for seg in &seg_paths {
                        concat_args.push(seg.as_os_str().to_os_string());
                    }
                    run_bmx_step(&concat_args)
                } else {
                    Ok(false)
                }
            } else {
                Ok(false)
            }
        };

        match bmx_ok {
            Err(CameraCardError::Cancelled) => {
                let _ = std::fs::remove_file(&mxf_tmp);
                return Err(CameraCardError::Cancelled);
            }
            Ok(true)
                if mxf_tmp.is_file()
                    && std::fs::metadata(&mxf_tmp).is_ok_and(|m| m.len() > 0)
                    && std::fs::rename(&mxf_tmp, &mxf_out).is_ok() =>
            {
                // Retire superseded legacy MKV cache + marker if present.
                let _ = std::fs::remove_file(&mkv_out);
                let _ = std::fs::remove_file(&fallback_marker);
                write_p2_card_root_marker(&mxf_out, &sources);
                return Ok(mxf_out);
            }
            _ => {}
        }
        let _ = std::fs::remove_file(&mxf_tmp);
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(CameraCardError::Cancelled);
    }

    // If an unmarked legacy MKV already exists and bmxtranswrap just failed on it,
    // mark and reuse it instead of re-muxing needlessly.
    if mkv_out.is_file() && std::fs::metadata(&mkv_out).is_ok_and(|m| m.len() > 0) {
        let _ = std::fs::write(&fallback_marker, b"fallback\n");
        return Ok(mkv_out);
    }

    // 2. Fallback: stream-copy into MKV via FFmpeg (preserves H.264/AVC-Intra field order).
    // For multi-clip spanned P2 shots, concatenate each essence track sequentially via concat
    // demuxer lists instead of mapping spanned segments as parallel tracks.
    let ffmpeg = binaries
        .ffmpeg
        .as_deref()
        .ok_or(CameraCardError::FfmpegMissing)?;
    let _temp_lists_dir = if shot.clips.len() > 1 {
        Some(tempfile::tempdir()?)
    } else {
        None
    };

    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-y", "-nostdin"]);
    let mapped_inputs: usize = if let Some(list_dir) = &_temp_lists_dir {
        let mut count = 0usize;
        let video_segments: Vec<&PathBuf> = shot
            .clips
            .iter()
            .filter_map(|c| c.video_path.as_ref())
            .collect();
        if !video_segments.is_empty() {
            let vlist = list_dir.path().join("video.txt");
            write_concat_list(&vlist, &video_segments)?;
            cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(&vlist);
            count += 1;
        }
        let max_audio_channels = shot
            .clips
            .iter()
            .map(|c| c.audio_paths.len())
            .max()
            .unwrap_or(0);
        for ch in 0..max_audio_channels {
            let segs: Vec<&PathBuf> = shot
                .clips
                .iter()
                .filter_map(|c| c.audio_paths.get(ch))
                .collect();
            if !segs.is_empty() {
                let alist = list_dir.path().join(format!("audio_{ch}.txt"));
                write_concat_list(&alist, &segs)?;
                cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(&alist);
                count += 1;
            }
        }
        count
    } else {
        for src in &sources {
            cmd.arg("-i").arg(src);
        }
        sources.len()
    };
    for idx in 0..mapped_inputs {
        cmd.arg("-map").arg(idx.to_string());
    }
    let mkv_tmp = cache_dir.join(format!("{cache_key}.tmp.{}.mkv", uuid::Uuid::new_v4()));
    cmd.args(["-c", "copy"])
        .arg(&mkv_tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stderr = child.stderr.take();
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            use std::io::Read as _;
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });
    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&mkv_tmp);
        return Err(CameraCardError::Cancelled);
    }
    if status.success()
        && mkv_tmp.is_file()
        && std::fs::metadata(&mkv_tmp).is_ok_and(|m| m.len() > 0)
    {
        if let Err(e) = std::fs::rename(&mkv_tmp, &mkv_out) {
            let _ = std::fs::remove_file(&mkv_tmp);
            return Err(e.into());
        }
        let _ = std::fs::write(&fallback_marker, b"fallback\n");
        write_p2_card_root_marker(&mkv_out, &sources);
        Ok(mkv_out)
    } else {
        let _ = std::fs::remove_file(&mkv_tmp);
        Err(CameraCardError::PrepareFailed {
            name: shot.name().to_string(),
            detail: amc_core::extract_ffmpeg_error_reason(&stderr_text, status.code()),
        })
    }
}

fn write_concat_list(list_path: &Path, segments: &[&PathBuf]) -> std::io::Result<()> {
    let mut body = String::new();
    for seg in segments {
        let escaped = seg.to_string_lossy().replace('\'', "'\\''");
        body.push_str(&format!("file '{escaped}'\n"));
    }
    std::fs::write(list_path, body)
}

/// One queue entry found by `expand_dropped_paths`.
#[derive(Debug, Clone, PartialEq)]
pub struct DroppedMediaEntry {
    pub path: PathBuf,
    /// Set when `path` is the first frame of a numbered image sequence.
    pub image_sequence: Option<amc_core::ImageSequenceImport>,
    /// Output stem override (IMF virtual track names).
    pub custom_stem: Option<String>,
}

/// What a drop of files and folders adds to the queue or a group.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DroppedMedia {
    pub entries: Vec<DroppedMediaEntry>,
    /// One note per auto-imported IMF package.
    pub imf_notes: Vec<String>,
}

/// Folder depth searched below a dropped folder.
const DROP_SCAN_MAX_DEPTH: usize = 6;

fn is_hidden_or_package(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return true;
    }
    if path.is_dir() {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".app")
            || lower.ends_with(".bundle")
            || lower.ends_with(".photoslibrary")
            || lower.ends_with(".fcpbundle")
        {
            return true;
        }
    }
    false
}

/// True when `file` is a frame of the sequence whose ffmpeg pattern is `pattern_name`
/// (`shot_%04d.png` or `shot_%d.png`).
fn is_sequence_frame(file: &Path, pattern_name: &str) -> bool {
    let (Some((prefix, rest)), Some(name)) = (
        pattern_name.split_once('%'),
        file.file_name().and_then(|n| n.to_str()),
    ) else {
        return false;
    };
    let Some(ext) = rest.split_once('.').map(|(_, ext)| ext) else {
        return false;
    };
    let Some(stem) = name.strip_prefix(prefix).and_then(|r| r.strip_suffix(ext)) else {
        return false;
    };
    let digits = stem.strip_suffix('.').unwrap_or(stem);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

fn collect_dropped_folder(dir: &Path, depth: usize, out: &mut DroppedMedia) {
    if depth > 0 && is_hidden_or_package(dir) {
        return;
    }
    if depth >= DROP_SCAN_MAX_DEPTH {
        return;
    }
    // Auto-detect SMPTE IMF package folders (ASSETMAP + CPL) and name essences after
    // their CPL virtual tracks (Swift IMFPackageImporter).
    if let Ok(imf) = amc_core::parse_imf_package(dir)
        && !imf.essence_files.is_empty()
    {
        let title_clean =
            amc_core::sanitize_output_stem(&imf.title).unwrap_or_else(|| "IMF".to_string());
        let mut track_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut track_names_by_path: std::collections::HashMap<PathBuf, String> =
            std::collections::HashMap::new();
        for trk in &imf.tracks {
            let count = track_counts.entry(trk.kind.clone()).or_insert(0);
            *count += 1;
            let label = format!("{title_clean}_{}_{}", trk.kind, *count);
            track_names_by_path
                .entry(trk.file_path.clone())
                .or_insert(label);
        }
        let count = imf.essence_files.len();
        for ess in imf.essence_files {
            let custom_stem = track_names_by_path.get(&ess).cloned();
            out.entries.push(DroppedMediaEntry {
                path: ess,
                image_sequence: None,
                custom_stem,
            });
        }
        out.imf_notes
            .push(format!("Imported IMF \"{}\" ({count} essence track(s))", imf.title));
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let (mut dirs, mut files): (Vec<PathBuf>, Vec<PathBuf>) = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| !is_hidden_or_package(p))
        .partition(|p| p.is_dir());
    // Same order as camera cards and Swift's folder import: natural file names, a
    // folder's own files before its subfolders.
    sorted_for_import(&mut files);
    sorted_for_import(&mut dirs);

    // Numbered stills form image sequences; other media beside them is still imported.
    let mut sequence_patterns: Vec<String> = Vec::new();
    let mut soundtracks: Vec<PathBuf> = Vec::new();
    for file in files.iter().filter(|f| f.is_file()) {
        if sequence_patterns.iter().any(|pat| is_sequence_frame(file, pat)) {
            continue;
        }
        let Some(seq) = amc_core::detect_image_sequence(file) else {
            continue;
        };
        if seq.frame_count < 2 {
            continue;
        }
        let Some(pattern) = seq
            .pattern_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        // Audio a gap-free sequence uses as its soundtrack isn't queued on its own.
        if !seq.has_gaps
            && let Some(audio) = &seq.associated_audio_path
        {
            soundtracks.push(audio.clone());
        }
        sequence_patterns.push(pattern);
        out.entries.push(DroppedMediaEntry {
            path: file.clone(),
            image_sequence: Some(seq),
            custom_stem: None,
        });
    }
    for file in files {
        if !file.is_file()
            || !is_supported_media_file(&file)
            || soundtracks.contains(&file)
            || sequence_patterns.iter().any(|pat| is_sequence_frame(&file, pat))
        {
            continue;
        }
        out.entries.push(DroppedMediaEntry {
            path: file,
            image_sequence: None,
            custom_stem: None,
        });
    }
    for sub in dirs {
        collect_dropped_folder(&sub, depth + 1, out);
    }
}

/// Expands dropped files and folders into queue entries (Swift `FolderImportScanner`).
///
/// Files pass through (a numbered still becomes its image sequence). Folders are searched
/// up to six levels deep, skipping hidden entries and packages, in `sorted_for_import`
/// order. Numbered stills become image sequences without hiding the videos and audio
/// beside them, and IMF packages expand to their essence tracks.
pub fn expand_dropped_paths(paths: &[PathBuf]) -> DroppedMedia {
    let mut out = DroppedMedia::default();
    for path in paths {
        if path.is_file() {
            out.entries.push(DroppedMediaEntry {
                path: path.clone(),
                image_sequence: amc_core::detect_image_sequence(path),
                custom_stem: None,
            });
        } else if path.is_dir() {
            collect_dropped_folder(path, 0, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a P2 clip (XML, video, two audio channels) onto the card at `root`.
    fn write_p2_clip(root: &Path, name: &str, global_id: &str, relation: &str) {
        let contents = root.join("CONTENTS");
        for dir in ["CLIP", "VIDEO", "AUDIO"] {
            std::fs::create_dir_all(contents.join(dir)).unwrap();
        }
        std::fs::write(
            contents.join("CLIP").join(format!("{name}.XML")),
            format!(
                "<P2Main><ClipContent><ClipName>{name}</ClipName>\
                 <GlobalClipID>{global_id}</GlobalClipID>{relation}</ClipContent></P2Main>"
            ),
        )
        .unwrap();
        std::fs::write(contents.join("VIDEO").join(format!("{name}.MXF")), b"v").unwrap();
        for ch in 0..2 {
            std::fs::write(contents.join("AUDIO").join(format!("{name}{ch:02}.MXF")), b"a").unwrap();
        }
    }

    #[test]
    fn p2_drop_rewraps_only_dropped_shots_in_place_of_their_card_files() {
        let dir = tempfile::tempdir().unwrap();
        let card = dir.path().join("CARD1");
        write_p2_clip(&card, "0001AB", "GID-1", "");
        write_p2_clip(&card, "0002CD", "GID-2", "");
        let beside = dir.path().join("beside.mp4");
        std::fs::write(&beside, b"v").unwrap();
        let contents = card.join("CONTENTS");

        assert_eq!(p2_card_root_for(&contents.join("VIDEO/0001AB.MXF")), Some(card.clone()));
        assert_eq!(p2_card_root_for(&card), Some(card.clone()));
        assert_eq!(p2_card_root_for(&beside), None);
        assert_eq!(p2_clip_name_for_file(&contents.join("AUDIO/0001AB01.MXF")), "0001AB");
        assert_eq!(p2_clip_name_for_file(&contents.join("VIDEO/0001AB.MXF")), "0001AB");
        assert!(plan_p2_drop(std::slice::from_ref(&beside)).is_none());

        // The video and an audio file of the first clip, between two ordinary files.
        let before = dir.path().join("before.mov");
        let plan = plan_p2_drop(&[
            before.clone(),
            contents.join("VIDEO/0001AB.MXF"),
            contents.join("AUDIO/0001AB00.MXF"),
            beside.clone(),
        ])
        .unwrap();
        assert_eq!(plan.shots.len(), 1);
        assert_eq!(plan.shots[0].1.name(), "0001AB");
        assert!(!plan.has_unread_files());
        assert!(plan.incomplete.is_empty());
        let rewrap = PathBuf::from("/cache/0001AB.mxf");
        assert_eq!(plan.resolve(&[Some(rewrap.clone())]), vec![before.clone(), rewrap, beside.clone()]);
        // A failed rewrap drops the shot and keeps the rest.
        assert_eq!(plan.resolve(&[None]), vec![before, beside]);
    }

    #[test]
    fn p2_drop_joins_shots_spanned_over_cards_and_keeps_unreadable_files() {
        let dir = tempfile::tempdir().unwrap();
        let (card1, card2) = (dir.path().join("CARD1"), dir.path().join("CARD2"));
        write_p2_clip(
            &card1,
            "0001AB",
            "GID-A",
            "<Relation><Connection><Top><GlobalClipID>SHOT</GlobalClipID></Top>\
             <Offset>0</Offset><Next><GlobalClipID>GID-B</GlobalClipID></Next></Connection></Relation>",
        );
        write_p2_clip(
            &card2,
            "0002CD",
            "GID-B",
            "<Relation><Connection><Top><GlobalClipID>SHOT</GlobalClipID></Top>\
             <Offset>1</Offset></Connection></Relation>",
        );
        // A card file whose clip has no metadata.
        let stray = card2.join("CONTENTS/VIDEO/0009ZZ.MXF");
        std::fs::write(&stray, b"v").unwrap();

        let plan = plan_p2_drop(&[
            card1.join("CONTENTS/VIDEO/0001AB.MXF"),
            card2.join("CONTENTS/VIDEO/0002CD.MXF"),
            stray.clone(),
        ])
        .unwrap();
        assert_eq!(plan.shots.len(), 1);
        let (root, shot) = &plan.shots[0];
        assert_eq!(root, &card1);
        assert!(shot.is_spanned());
        assert!(plan.has_unread_files());
        let rewrap = PathBuf::from("/cache/shot.mxf");
        // The shot goes with its first card; the second card contributes its stray file.
        assert_eq!(plan.resolve(&[Some(rewrap.clone())]), vec![rewrap, stray]);

        // Only the second half dropped: the shot is reported as missing a part.
        let half = plan_p2_drop(&[card2.join("CONTENTS/VIDEO/0002CD.MXF")]).unwrap();
        assert_eq!(half.incomplete, vec!["0002CD".to_string()]);
    }

    #[test]
    fn dropped_folders_keep_media_beside_image_sequences_and_sort_naturally() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Shoot");
        let sub = root.join("B-Cam");
        let hidden = root.join(".cache");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&hidden).unwrap();
        for name in ["frame_0001.png", "frame_0002.png", "frame_0003.png"] {
            std::fs::write(root.join(name), b"png").unwrap();
        }
        std::fs::write(root.join("C0010.MP4"), b"v").unwrap();
        std::fs::write(root.join("C0002.MP4"), b"v").unwrap();
        std::fs::write(root.join("soundtrack.wav"), b"a").unwrap();
        std::fs::write(root.join("notes.txt"), b"t").unwrap();
        std::fs::write(sub.join("B0001.MOV"), b"v").unwrap();
        std::fs::write(hidden.join("skip.mp4"), b"v").unwrap();

        let dropped = expand_dropped_paths(std::slice::from_ref(&root));
        let names: Vec<String> = dropped
            .entries
            .iter()
            .map(|e| e.path.strip_prefix(&root).unwrap().display().to_string())
            .collect();
        // The gap-free sequence owns the WAV as its soundtrack; videos beside it stay.
        assert_eq!(names, ["frame_0001.png", "C0002.MP4", "C0010.MP4", "B-Cam/B0001.MOV"]);
        let seq = dropped.entries[0].image_sequence.as_ref().unwrap();
        assert_eq!(seq.frame_count, 3);
        assert!(dropped.entries[1..].iter().all(|e| e.image_sequence.is_none()));
    }

    #[test]
    fn dropped_folders_detect_every_sequence_and_keep_audio_of_gapped_stills() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in ["a_001.jpg", "a_002.jpg", "b_010.jpg", "b_014.jpg"] {
            std::fs::write(root.join(name), b"jpg").unwrap();
        }
        std::fs::write(root.join("voice.wav"), b"a").unwrap();
        let dropped = expand_dropped_paths(&[root.to_path_buf()]);
        let seqs: Vec<_> = dropped
            .entries
            .iter()
            .filter_map(|e| e.image_sequence.as_ref())
            .collect();
        assert_eq!(seqs.len(), 2);
        // `a` is gap-free and claims the WAV; a dropped file still passes through.
        assert!(!dropped.entries.iter().any(|e| e.path.ends_with("voice.wav")));
        assert!(is_sequence_frame(Path::new("/x/a_002.jpg"), "a_%03d.jpg"));
        assert!(!is_sequence_frame(Path::new("/x/ab_002.jpg"), "a_%03d.jpg"));
        assert!(!is_sequence_frame(Path::new("/x/a_002.png"), "a_%03d.jpg"));
        let single = expand_dropped_paths(&[root.join("voice.wav")]);
        assert_eq!(single.entries.len(), 1);
    }

    #[test]
    fn local_time_zone_is_named_and_offsets_are_bounded() {
        assert!(!local_time_zone_name().is_empty());
        for epoch in [0, 1_750_000_000, 1_767_225_600] {
            assert!(local_utc_offset_at(epoch).abs() <= 14 * 3600);
        }
    }

    #[test]
    fn scans_sony_xavc_card_and_skips_proxy_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let clip_dir = dir.path().join("PRIVATE/M4ROOT/CLIP");
        let sub_dir = dir.path().join("PRIVATE/M4ROOT/SUB");
        std::fs::create_dir_all(&clip_dir).unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::write(clip_dir.join("C0010.MP4"), b"full10").unwrap();
        std::fs::write(clip_dir.join("C0002.MP4"), b"full2").unwrap();
        std::fs::write(sub_dir.join("C0002S01.MP4"), b"proxy").unwrap();

        let scan = scan_camera_card(dir.path());
        assert_eq!(scan.kind, CameraCardKind::SonyXavc);
        assert_eq!(scan.media_files.len(), 2);
        assert!(scan.media_files[0].ends_with("C0002.MP4"));
        assert!(scan.media_files[1].ends_with("C0010.MP4"));
    }

    #[test]
    fn prunes_unused_p2_rewraps_and_keeps_recent_ones() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().expect("tempdir");
        let now = SystemTime::now();
        let old = now - Duration::from_secs(20 * 86_400);
        let write = |name: &str, modified: SystemTime| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").expect("write");
            std::fs::File::options()
                .append(true)
                .open(&path)
                .and_then(|f| f.set_modified(modified))
                .expect("set mtime");
        };
        // A shot last imported 20 days ago, with its markers.
        write("P2-OLD-1.mxf", old);
        write("P2-OLD-1.mxf.amc-p2-card-root", old);
        // A recent shot whose Matroska rewrap an MXF rewrap superseded long ago.
        write("P2-NEW-2.mxf", now);
        write("P2-NEW-2.mkv", old);
        write("P2-NEW-2.mkv.amc-fallback", old);
        // A recent Matroska-only shot, and an abandoned partial rewrap.
        write("P2-MKV-1.mkv", now);
        write("P2-MKV-1.mkv.amc-fallback", now);
        write("P2-MKV-1.tmp.1234.mkv", old);

        // An old shot the queue or saved session still uses, whose card may be gone.
        write("P2-USED-1.mxf", old);
        write("P2-USED-1.mxf.amc-p2-card-root", old);
        write("P2-USED-1.mkv", old);
        // The saved session may spell the cache folder differently (a symlinked home).
        let in_use: std::collections::HashSet<PathBuf> =
            [PathBuf::from("/var/home/u/.cache/aagedal-media-converter/p2-rewraps/P2-USED-1.mxf")].into();

        let removed = prune_p2_rewrap_cache(dir.path(), now, P2_REWRAP_RETENTION, &in_use);
        assert_eq!(removed, 5);
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "P2-MKV-1.mkv",
                "P2-MKV-1.mkv.amc-fallback",
                "P2-NEW-2.mxf",
                "P2-USED-1.mkv",
                "P2-USED-1.mxf",
                "P2-USED-1.mxf.amc-p2-card-root",
            ]
        );
        let missing = dir.path().join("missing");
        assert_eq!(prune_p2_rewrap_cache(&missing, now, P2_REWRAP_RETENTION, &Default::default()), 0);
    }

    #[test]
    fn prune_keeps_p2_rewraps_an_import_is_preparing() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().expect("tempdir");
        let now = SystemTime::now();
        let path = dir.path().join("P2-INFLIGHT-1.mxf");
        std::fs::write(&path, b"x").expect("write");
        std::fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|f| f.set_modified(now - Duration::from_secs(20 * 86_400)))
            .expect("set mtime");
        let none = Default::default();
        let first = InFlightP2Rewrap::register("P2-INFLIGHT-1");
        let second = InFlightP2Rewrap::register("P2-INFLIGHT-1");
        assert_eq!(prune_p2_rewrap_cache(dir.path(), now, P2_REWRAP_RETENTION, &none), 0);
        drop(first);
        assert_eq!(prune_p2_rewrap_cache(dir.path(), now, P2_REWRAP_RETENTION, &none), 0);
        assert!(path.exists(), "kept while any import still prepares it");
        drop(second);
        assert_eq!(prune_p2_rewrap_cache(dir.path(), now, P2_REWRAP_RETENTION, &none), 1);
    }

    #[test]
    fn insufficient_p2_space_reports_needed_and_free_bytes() {
        let err = CameraCardError::InsufficientSpace {
            needed: 3 * 1024 * 1024 * 1024,
            available: 1024 * 1024 * 1024,
        };
        let text = err.to_string();
        assert!(text.starts_with("Not enough free disk space to prepare the P2 clips ("));
        assert!(text.contains("needed") && text.contains("free"));
    }

    #[test]
    fn scans_panasonic_p2_card_structure() {
        let dir = tempfile::tempdir().unwrap();
        let contents = dir.path().join("CONTENTS");
        std::fs::create_dir_all(contents.join("CLIP")).unwrap();
        std::fs::create_dir_all(contents.join("VIDEO")).unwrap();
        std::fs::create_dir_all(contents.join("AUDIO")).unwrap();
        std::fs::write(contents.join("VIDEO/0001AA.MXF"), b"video").unwrap();
        std::fs::write(contents.join("AUDIO/0001AA00.MXF"), b"audio0").unwrap();
        std::fs::write(
            contents.join("CLIP/0001AA.XML"),
            "<P2Main><ClipContent><ClipName>0001AA</ClipName><GlobalClipID>ID1</GlobalClipID></ClipContent></P2Main>",
        )
        .unwrap();

        let scan = scan_camera_card(dir.path());
        assert_eq!(scan.kind, CameraCardKind::PanasonicP2);
        assert_eq!(scan.p2_shots.len(), 1);
        assert_eq!(scan.p2_shots[0].name(), "0001AA");

        // Marked MKV fallback is reused immediately without invoking bmxtranswrap or ffmpeg
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let shot = &scan.p2_shots[0];
        let mkv = cache.join(format!("{}.mkv", shot.cache_key()));
        let marker = p2_fallback_marker_path(&cache, &shot.cache_key());
        std::fs::write(&mkv, b"cached-mkv-bytes").unwrap();
        std::fs::write(&marker, b"fallback\n").unwrap();
        let empty_bins = MediaBinaries::default();
        let reused = prepare_p2_shot(
            shot,
            &cache,
            &empty_bins,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(reused, mkv);
    }

    #[test]
    fn detects_mounted_camera_cards_before_generic_volumes() {
        let volumes = tempfile::tempdir().unwrap();
        let generic = volumes.path().join("BackupDrive");
        let sony = volumes.path().join("SONY_A7S");
        let p2 = volumes.path().join("P2_CARD_01");
        let hidden = volumes.path().join(".Spotlight-V100");
        let preboot = volumes.path().join("Preboot");
        std::fs::create_dir_all(&generic).unwrap();
        std::fs::create_dir_all(sony.join("PRIVATE/M4ROOT/CLIP")).unwrap();
        std::fs::create_dir_all(p2.join("CONTENTS/CLIP")).unwrap();
        std::fs::create_dir_all(&hidden).unwrap();
        std::fs::create_dir_all(&preboot).unwrap();

        let detected = detect_mounted_cards_in_roots(&[volumes.path().to_path_buf()]);
        assert_eq!(detected.len(), 3);
        assert_eq!(detected[0].name, "P2_CARD_01");
        assert_eq!(detected[0].kind, CameraCardKind::PanasonicP2);
        assert!(detected[0].is_camera_card);
        assert_eq!(detected[1].name, "SONY_A7S");
        assert_eq!(detected[1].kind, CameraCardKind::SonyXavc);
        assert!(detected[1].is_camera_card);
        assert_eq!(detected[2].name, "BackupDrive");
        assert_eq!(detected[2].kind, CameraCardKind::GenericFolder);
        assert!(!detected[2].is_camera_card);
    }
}

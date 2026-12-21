use crate::binaries::MediaBinaries;
use crate::converter::CancelFlag;
use crate::probe::probe_file;
use crate::watch_folder::is_supported_media_file;
use amc_core::{
    CameraCardKind, CardClipEntry, P2Shot, detect_camera_card_kind, extract_recording_time_display,
    extract_recording_timestamp, group_p2_clips_into_shots, is_removable_media_path, natural_cmp,
    parse_iso8601_date, parse_iso8601_time_display, parse_p2_clip_xml, sorted_for_import,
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
    group_p2_clips_into_shots(clips)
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

/// Probes discovered clips (files or P2 shots) and builds `CardClipEntry` records
/// ready for grouping and compatibility checking.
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
                let (recording_day, recording_epoch_secs) = shot
                    .clips
                    .first()
                    .and_then(|c| c.recording_date.as_deref())
                    .and_then(parse_iso8601_date)
                    .or_else(|| meta.as_ref().and_then(extract_recording_timestamp))
                    .map(|(d, ts)| (Some(d), Some(ts)))
                    .unwrap_or((None, None));
                let recording_time_display = shot
                    .clips
                    .first()
                    .and_then(|c| c.recording_date.as_deref())
                    .and_then(parse_iso8601_time_display)
                    .or_else(|| meta.as_ref().and_then(extract_recording_time_display));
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
            let (recording_day, recording_epoch_secs) = meta
                .as_ref()
                .and_then(extract_recording_timestamp)
                .map(|(d, ts)| (Some(d), Some(ts)))
                .unwrap_or((None, None));
            let recording_time_display = meta.as_ref().and_then(extract_recording_time_display);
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
    let mxf_out = cache_dir.join(format!("{cache_key}.mxf"));
    if mxf_out.is_file() && std::fs::metadata(&mxf_out).is_ok_and(|m| m.len() > 0) {
        return Ok(mxf_out);
    }
    let mkv_out = cache_dir.join(format!("{cache_key}.mkv"));
    let fallback_marker = p2_fallback_marker_path(cache_dir, &cache_key);
    let audio_only = shot.is_audio_only();
    let can_reuse_mkv = mkv_out.is_file()
        && std::fs::metadata(&mkv_out).is_ok_and(|m| m.len() > 0)
        && (fallback_marker.is_file() || audio_only || binaries.bmxtranswrap.is_none());
    if can_reuse_mkv {
        return Ok(mkv_out);
    }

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

#[cfg(test)]
mod tests {
    use super::*;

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

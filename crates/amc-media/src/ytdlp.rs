use crate::converter::CancelFlag;
use amc_core::{YtDlpCookieSource, YtDlpQuality};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use thiserror::Error;

const FILEPATH_MARKER: &str = "AMC_FILEPATH:";

/// Single playlist item returned by `yt-dlp --dump-single-json --flat-playlist`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YtDlpPlaylistEntry {
    pub title: String,
    pub url: String,
    pub duration_secs: Option<f64>,
    pub uploader: Option<String>,
}

/// Preview metadata for a URL (single clip, live/upcoming stream, or playlist) before downloading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YtDlpInspectResult {
    pub url: String,
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<f64>,
    pub resolution: Option<String>,
    pub live_status: Option<String>,
    pub release_timestamp_utc: Option<u64>,
    pub is_playlist: bool,
    pub entries: Vec<YtDlpPlaylistEntry>,
}

impl YtDlpInspectResult {
    pub fn is_upcoming_or_live(&self) -> bool {
        matches!(
            self.live_status.as_deref(),
            Some("is_live" | "is_upcoming")
        )
    }
}

/// Parses `yt-dlp --dump-single-json --flat-playlist` JSON output into a `YtDlpInspectResult`.
pub fn parse_ytdlp_inspect_json(
    original_url: &str,
    raw_json: &str,
) -> Result<YtDlpInspectResult, YtDlpError> {
    let v: Value = serde_json::from_str(raw_json).map_err(|e| YtDlpError::Failed {
        code: None,
        stderr: format!("Failed to parse yt-dlp metadata JSON: {e}"),
    })?;

    let title = v
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Untitled")
        .to_string();
    let uploader = v
        .get("uploader")
        .or_else(|| v.get("channel"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let duration_secs = v.get("duration").and_then(Value::as_f64);
    let resolution = v
        .get("resolution")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            let w = v.get("width").and_then(Value::as_u64)?;
            let h = v.get("height").and_then(Value::as_u64)?;
            Some(format!("{w}x{h}"))
        });
    let live_status = v
        .get("live_status")
        .and_then(Value::as_str)
        .map(str::to_string);
    let release_timestamp_utc = v.get("release_timestamp").and_then(Value::as_u64);

    let mut entries = Vec::new();
    if let Some(arr) = v.get("entries").and_then(Value::as_array) {
        for item in arr {
            let item_url = item
                .get("webpage_url")
                .or_else(|| item.get("url"))
                .and_then(Value::as_str)
                .map(|u| {
                    if u.starts_with("http://") || u.starts_with("https://") {
                        u.to_string()
                    } else if original_url.contains("youtu") {
                        format!("https://www.youtube.com/watch?v={u}")
                    } else {
                        u.to_string()
                    }
                });
            let Some(url) = item_url else { continue };
            let item_title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&url)
                .to_string();
            entries.push(YtDlpPlaylistEntry {
                title: item_title,
                url,
                duration_secs: item.get("duration").and_then(Value::as_f64),
                uploader: item
                    .get("uploader")
                    .or_else(|| item.get("channel"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }

    let is_playlist = v.get("_type").and_then(Value::as_str) == Some("playlist") || !entries.is_empty();

    Ok(YtDlpInspectResult {
        url: original_url.trim().to_string(),
        title,
        uploader,
        duration_secs,
        resolution,
        live_status,
        release_timestamp_utc,
        is_playlist,
        entries,
    })
}

/// Inspects a URL (single media item, live stream/premiere, or playlist) without downloading media bytes.
pub fn inspect_ytdlp_url(
    ytdlp_path: &Path,
    url: &str,
    cookie_source: YtDlpCookieSource,
) -> Result<YtDlpInspectResult, YtDlpError> {
    let clean_url = url.trim();
    let lower = clean_url.to_ascii_lowercase();
    if clean_url.is_empty() || (!lower.starts_with("http://") && !lower.starts_with("https://")) {
        return Err(YtDlpError::InvalidUrl);
    }

    let mut args = vec![
        "--dump-single-json".to_string(),
        "--flat-playlist".to_string(),
        "--no-warnings".to_string(),
        "--no-color".to_string(),
    ];
    if let Some(browser) = cookie_source.ytdlp_arg() {
        args.push("--cookies-from-browser".to_string());
        args.push(browser.to_string());
    }
    args.push("--".to_string());
    args.push(clean_url.to_string());

    let output = Command::new(ytdlp_path)
        .args(&args)
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() {
        return Err(YtDlpError::Failed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ytdlp_inspect_json(clean_url, &stdout)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct YtDlpProgress {
    pub fraction: f64,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub stage: String,
}

#[derive(Debug, Error)]
pub enum YtDlpError {
    #[error("yt-dlp binary not found")]
    MissingBinary,
    #[error("Invalid or empty URL")]
    InvalidUrl,
    #[error("Failed to start yt-dlp: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Download cancelled")]
    Cancelled,
    #[error("yt-dlp exited with code {code:?}: {stderr}")]
    Failed { code: Option<i32>, stderr: String },
    #[error("Download finished, but output file path could not be determined")]
    MissingOutputPath,
}

pub fn build_ytdlp_args(
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    ffmpeg_path: Option<&Path>,
) -> Vec<String> {
    build_ytdlp_args_with_cookies(
        url,
        download_dir,
        quality,
        YtDlpCookieSource::None,
        ffmpeg_path,
    )
}

pub fn build_ytdlp_args_with_cookies(
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    ffmpeg_path: Option<&Path>,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--newline".into(),
        "--no-color".into(),
        "--no-quiet".into(),
        "--progress".into(),
        "--no-playlist".into(),
        "--restrict-filenames".into(),
        "--print".into(),
        format!("after_move:{FILEPATH_MARKER}%(filepath)s"),
        "-P".into(),
        download_dir.to_string_lossy().into_owned(),
        "-o".into(),
        "%(title).120s [%(id)s].%(ext)s".into(),
    ];

    if let Some(browser) = cookie_source.ytdlp_arg() {
        args.push("--cookies-from-browser".into());
        args.push(browser.into());
    }

    if let Some(ffmpeg) = ffmpeg_path
        && let Some(parent) = ffmpeg.parent()
        && !parent.as_os_str().is_empty()
    {
        args.push("--ffmpeg-location".into());
        args.push(parent.to_string_lossy().into_owned());
    }

    match quality {
        YtDlpQuality::Best => {
            args.extend([
                "-f".into(),
                "bv*+ba/b".into(),
                "--merge-output-format".into(),
                "mp4/mkv".into(),
            ]);
        }
        YtDlpQuality::Best1080p => {
            args.extend([
                "-f".into(),
                "bv*[height<=1080]+ba/b[height<=1080]/bv*+ba/b".into(),
                "--merge-output-format".into(),
                "mp4/mkv".into(),
            ]);
        }
        YtDlpQuality::Best720p => {
            args.extend([
                "-f".into(),
                "bv*[height<=720]+ba/b[height<=720]/bv*+ba/b".into(),
                "--merge-output-format".into(),
                "mp4/mkv".into(),
            ]);
        }
        YtDlpQuality::AudioMp3 => {
            args.extend([
                "-x".into(),
                "--audio-format".into(),
                "mp3".into(),
                "--audio-quality".into(),
                "0".into(),
            ]);
        }
        YtDlpQuality::AudioM4a => {
            args.extend(["-x".into(), "--audio-format".into(), "m4a".into()]);
        }
        YtDlpQuality::AudioOpus => {
            args.extend(["-x".into(), "--audio-format".into(), "opus".into()]);
        }
    }

    args.push("--".into());
    args.push(url.trim().to_string());
    args
}

/// Parses a single stdout line from `yt-dlp --newline --progress`.
pub fn parse_ytdlp_progress_line(line: &str) -> Option<YtDlpProgress> {
    let trimmed = line.trim();
    if trimmed.starts_with("[Merger]") {
        return Some(YtDlpProgress {
            fraction: 0.99,
            speed: None,
            eta: None,
            stage: "Merging streams...".to_string(),
        });
    }
    if trimmed.starts_with("[ExtractAudio]") {
        return Some(YtDlpProgress {
            fraction: 0.99,
            speed: None,
            eta: None,
            stage: "Extracting audio...".to_string(),
        });
    }
    if !trimmed.starts_with("[download]") {
        return None;
    }

    let rest = trimmed.trim_start_matches("[download]").trim();
    let pct_token = rest.split_whitespace().next()?;
    let pct_str = pct_token.strip_suffix('%')?;
    let pct = pct_str.parse::<f64>().ok()?;
    let fraction = (pct / 100.0).clamp(0.0, 1.0);

    let speed = rest
        .split(" at ")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .filter(|s| *s != "Unknown")
        .map(str::to_string);

    let eta = rest
        .split(" ETA ")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .filter(|s| *s != "Unknown")
        .map(|s| format!("ETA {s}"));

    Some(YtDlpProgress {
        fraction,
        speed,
        eta,
        stage: format!("Downloading {:.1}%", fraction * 100.0),
    })
}

pub fn run_download<F>(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_with_cookies(
        ytdlp_path,
        ffmpeg_path,
        url,
        download_dir,
        quality,
        YtDlpCookieSource::None,
        cancel,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_download_with_cookies<F>(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<PathBuf, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    let clean_url = url.trim();
    let lower = clean_url.to_ascii_lowercase();
    if clean_url.is_empty() || (!lower.starts_with("http://") && !lower.starts_with("https://")) {
        return Err(YtDlpError::InvalidUrl);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(YtDlpError::Cancelled);
    }

    std::fs::create_dir_all(download_dir)?;
    let args = build_ytdlp_args_with_cookies(
        clean_url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
    );

    let mut child = Command::new(ytdlp_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let child_id = child.id();
    let cancel_watch = Arc::clone(&cancel);
    let finished_flag = Arc::new(AtomicBool::new(false));
    let finished_watch = Arc::clone(&finished_flag);

    let watchdog = thread::spawn(move || {
        while !finished_watch.load(Ordering::Relaxed) {
            if cancel_watch.load(Ordering::Relaxed) {
                terminate_pid(child_id);
                break;
            }
            thread::sleep(std::time::Duration::from_millis(60));
        }
    });

    let mut output_path: Option<PathBuf> = None;
    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            let Ok(line) = line else { break };
            if let Some(fp) = line.trim().strip_prefix(FILEPATH_MARKER) {
                let p = PathBuf::from(fp.trim());
                if !fp.trim().is_empty() {
                    output_path = Some(p);
                }
                continue;
            }
            if let Some(progress) = parse_ytdlp_progress_line(&line) {
                on_progress(progress);
            }
        }
    }

    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(YtDlpError::Cancelled);
    }

    if !status.success() {
        let tail: String = stderr_text
            .lines()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(YtDlpError::Failed {
            code: status.code(),
            stderr: tail,
        });
    }

    output_path.ok_or(YtDlpError::MissingOutputPath)
}

#[cfg(unix)]
fn terminate_pid(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    unsafe {
        let _ = kill(pid as i32, SIGTERM);
    }
}

#[cfg(not(unix))]
fn terminate_pid(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ytdlp_download_and_merger_lines() {
        let p = parse_ytdlp_progress_line(
            "[download]  42.5% of   18.40MiB at    3.21MiB/s ETA 00:04",
        )
        .unwrap();
        assert!((p.fraction - 0.425).abs() < 1e-4);
        assert_eq!(p.speed.as_deref(), Some("3.21MiB/s"));
        assert_eq!(p.eta.as_deref(), Some("ETA 00:04"));

        let m = parse_ytdlp_progress_line("[Merger] Merging formats into \"clip.mp4\"").unwrap();
        assert!((m.fraction - 0.99).abs() < 1e-4);
        assert_eq!(m.stage, "Merging streams...");
    }

    #[test]
    fn builds_audio_and_video_ytdlp_args() {
        let args = build_ytdlp_args(
            "https://example.com/watch?v=1",
            Path::new("/tmp/dl"),
            YtDlpQuality::Best1080p,
            Some(Path::new("/usr/bin/ffmpeg")),
        );
        assert!(args.contains(&"--ffmpeg-location".to_string()));
        assert!(args.contains(&"/usr/bin".to_string()));
        assert!(args.iter().any(|a| a.contains("height<=1080")));
    }

    #[test]
    fn parses_ytdlp_single_video_and_playlist_inspect_json() {
        let single = r#"{
            "title": "Camera Test 4K",
            "uploader": "Studio Lab",
            "duration": 124.5,
            "width": 3840,
            "height": 2160,
            "live_status": "is_upcoming",
            "release_timestamp": 1790000000
        }"#;
        let parsed = parse_ytdlp_inspect_json("https://youtube.com/watch?v=abc", single).unwrap();
        assert!(!parsed.is_playlist);
        assert_eq!(parsed.title, "Camera Test 4K");
        assert_eq!(parsed.resolution.as_deref(), Some("3840x2160"));
        assert!(parsed.is_upcoming_or_live());
        assert_eq!(parsed.release_timestamp_utc, Some(1790000000));

        let playlist = r#"{
            "_type": "playlist",
            "title": "Deliverables",
            "entries": [
                { "title": "Reel 1", "url": "vid1", "duration": 60.0 },
                { "title": "Reel 2", "webpage_url": "https://vimeo.com/123", "duration": 90.0 }
            ]
        }"#;
        let pl = parse_ytdlp_inspect_json("https://youtube.com/playlist?list=1", playlist).unwrap();
        assert!(pl.is_playlist);
        assert_eq!(pl.entries.len(), 2);
        assert_eq!(pl.entries[0].url, "https://www.youtube.com/watch?v=vid1");
        assert_eq!(pl.entries[1].url, "https://vimeo.com/123");
    }
}

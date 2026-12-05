use crate::converter::CancelFlag;
use amc_core::{YtDlpCookieSource, YtDlpQuality};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use thiserror::Error;

const FILEPATH_MARKER: &str = "AMC_FILEPATH:";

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
}

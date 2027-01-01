use crate::binaries::probe_tool_version;
use crate::converter::CancelFlag;
use amc_core::{
    DownloadRequestOptions, YtDlpCookieSource, YtDlpDownloadOptions, YtDlpEngine,
    YtDlpEngineFailureMemory, YtDlpOperation, YtDlpPreviewStream, YtDlpQuality,
    decide_ytdlp_engine, ytdlp_leftover_stem,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use thiserror::Error;

static YTDLP_RS_FAILURE_MEMORY: OnceLock<YtDlpEngineFailureMemory> = OnceLock::new();

pub fn ytdlp_rs_failure_memory() -> &'static YtDlpEngineFailureMemory {
    YTDLP_RS_FAILURE_MEMORY.get_or_init(YtDlpEngineFailureMemory::default)
}

const FILEPATH_MARKER: &str = "AMC_FILEPATH:";
/// `--print before_dl:` marker carrying `%(live_status)s` (Swift `liveStatusPrefix`).
const LIVE_STATUS_MARKER: &str = "__AMC_LIVE_STATUS__=";
/// yt-dlp-rs with `--keep-partial-on-stop`; older versions reject it (exit 2).
const YTDLP_RS_KEEP_PARTIAL_MIN_VERSION: &str = "0.8.0-beta.1";

/// Reason a playlist entry cannot be downloaded (ported from Swift `YTDLPPlaylistEntry.Unavailability`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaylistEntryUnavailability {
    Private,
    Deleted,
    MembersOnly,
    PremiumOnly,
    NeedsAuth,
}

impl PlaylistEntryUnavailability {
    pub fn label(self) -> &'static str {
        match self {
            Self::Private => "Private",
            Self::Deleted => "Deleted",
            Self::MembersOnly => "Members Only",
            Self::PremiumOnly => "Premium",
            Self::NeedsAuth => "Sign-in Required",
        }
    }

    pub fn detect(title: &str, availability: Option<&str>) -> Option<Self> {
        let title_lc = title.trim().to_ascii_lowercase();
        if title_lc == "[private video]" || title_lc.contains("private video") {
            return Some(Self::Private);
        }
        if title_lc == "[deleted video]" || title_lc.contains("deleted video") {
            return Some(Self::Deleted);
        }
        match availability.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("private") => Some(Self::Private),
            Some("subscriber_only" | "members_only") => Some(Self::MembersOnly),
            Some("premium_only") => Some(Self::PremiumOnly),
            Some("needs_auth") => Some(Self::NeedsAuth),
            _ => None,
        }
    }
}

/// Single playlist item returned by `yt-dlp --dump-single-json --flat-playlist`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YtDlpPlaylistEntry {
    pub title: String,
    pub url: String,
    pub duration_secs: Option<f64>,
    pub uploader: Option<String>,
    #[serde(default)]
    pub unavailability: Option<PlaylistEntryUnavailability>,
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
    /// Remote thumbnail URL reported by `yt-dlp` (if available).
    #[serde(default)]
    pub thumbnail: Option<String>,
    /// Ordered `<= 720p` direct HTTP/HLS preview stream candidates extracted from `formats`.
    #[serde(default)]
    pub preview_streams: Vec<YtDlpPreviewStream>,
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
            let availability = item.get("availability").and_then(Value::as_str);
            let unavailability = PlaylistEntryUnavailability::detect(&item_title, availability);
            entries.push(YtDlpPlaylistEntry {
                title: item_title,
                url,
                duration_secs: item.get("duration").and_then(Value::as_f64),
                uploader: item
                    .get("uploader")
                    .or_else(|| item.get("channel"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                unavailability,
            });
        }
    }

    let is_playlist = v.get("_type").and_then(Value::as_str) == Some("playlist") || !entries.is_empty();
    let thumbnail = v
        .get("thumbnail")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| {
            v.get("thumbnails")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .rev()
                        .filter_map(|t| t.get("url").and_then(Value::as_str))
                        .find(|u| u.starts_with("http://") || u.starts_with("https://"))
                        .map(str::to_string)
                })
        });
    let preview_streams = if is_playlist {
        Vec::new()
    } else {
        YtDlpPreviewStream::candidates_from_metadata(&v, 4)
    };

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
        thumbnail,
        preview_streams,
    })
}

/// Inspects a URL (single media item, live stream/premiere, or playlist) without downloading media bytes.
/// Blocks loopback/private/LAN URLs by default; use `inspect_ytdlp_url_routed_with_policy` to opt in.
pub fn inspect_ytdlp_url(
    ytdlp_path: &Path,
    url: &str,
    cookie_source: YtDlpCookieSource,
) -> Result<YtDlpInspectResult, YtDlpError> {
    inspect_ytdlp_url_inner(ytdlp_path, url, cookie_source, None, None, false)
}

fn is_non_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || (a == 100 && (64..=127).contains(&b)) // RFC 6598 CGNAT
                || (a == 0)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_non_public_ip(std::net::IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg0 & 0xffc0) == 0xfe80 // link-local fe80::/10
        }
    }
}

fn parse_url_host_port(url: &str) -> Option<(String, u16)> {
    let lower = url.to_ascii_lowercase();
    let (default_port, rest) = if let Some(r) = lower.strip_prefix("https://") {
        (443u16, &url[url.len() - r.len()..])
    } else {
        let r = lower.strip_prefix("http://")?;
        (80u16, &url[url.len() - r.len()..])
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }
    if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (host, tail) = after_bracket.split_once(']')?;
        let port = tail
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        Some((host.to_string(), port))
    } else if let Some((h, p)) = host_port.rsplit_once(':')
        && !h.contains(':')
        && let Ok(port) = p.parse::<u16>()
    {
        Some((h.to_string(), port))
    } else {
        Some((host_port.to_string(), default_port))
    }
}

/// Validates a URL against both syntactic private-network checks and live DNS resolution to
/// prevent SSRF via hostnames resolving to loopback/RFC1918/link-local addresses.
/// Returns `Ok(Some((host, port, ip)))` with a validated public IP for `curl --resolve` pinning
/// when local DNS resolution succeeds, `Ok(None)` if DNS could not resolve (e.g. proxy-only),
/// or `Err(())` when blocked.
fn resolve_public_url_target(url: &str) -> Result<Option<(String, u16, std::net::IpAddr)>, ()> {
    if amc_core::is_private_or_local_url(url) {
        return Err(());
    }
    let Some((host, port)) = parse_url_host_port(url) else {
        return Err(());
    };
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return if is_non_public_ip(ip) {
            Err(())
        } else {
            Ok(Some((host, port, ip)))
        };
    }
    use std::net::ToSocketAddrs;
    if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
        let mut chosen: Option<std::net::IpAddr> = None;
        for addr in addrs {
            let ip = addr.ip();
            if is_non_public_ip(ip) {
                return Err(());
            }
            if chosen.is_none() {
                chosen = Some(ip);
            }
        }
        return Ok(chosen.map(|ip| (host, port, ip)));
    }
    Ok(None)
}

fn inspect_ytdlp_url_inner(
    ytdlp_path: &Path,
    url: &str,
    cookie_source: YtDlpCookieSource,
    cookie_profile: Option<&str>,
    deno_path: Option<&Path>,
    allow_private_network: bool,
) -> Result<YtDlpInspectResult, YtDlpError> {
    let clean_url = url.trim();
    let lower = clean_url.to_ascii_lowercase();
    if clean_url.is_empty() || (!lower.starts_with("http://") && !lower.starts_with("https://")) {
        return Err(YtDlpError::InvalidUrl);
    }
    if !allow_private_network && resolve_public_url_target(clean_url).is_err() {
        return Err(YtDlpError::PrivateNetworkBlocked(clean_url.to_string()));
    }

    let mut args = vec![
        "--dump-single-json".to_string(),
        "--flat-playlist".to_string(),
        "--no-warnings".to_string(),
        "--no-color".to_string(),
    ];
    if let Some(browser) = cookie_source.ytdlp_arg_with_profile(cookie_profile) {
        args.push("--cookies-from-browser".to_string());
        args.push(browser);
    }
    if let Some(deno) = deno_path
        && !deno.as_os_str().is_empty()
    {
        args.push("--js-runtimes".to_string());
        args.push(format!("deno:{}", deno.display()));
    }
    args.push("--".to_string());
    args.push(clean_url.to_string());

    let mut child = Command::new(ytdlp_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe.take() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let never_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let status = match crate::converter::wait_child_cancellable_with_timeout(
        &mut child,
        &never_cancel,
        Some(std::time::Duration::from_secs(45)),
    ) {
        Ok((_, true)) => {
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(YtDlpError::Failed {
                code: None,
                stderr: "Timed out inspecting URL after 45s".to_string(),
            });
        }
        Ok((st, false)) => st,
        Err(e) => {
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(e.into());
        }
    };
    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();

    if !status.success() {
        return Err(YtDlpError::Failed {
            code: status.code(),
            stderr: String::from_utf8_lossy(&stderr_bytes).trim().to_string(),
        });
    }

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    parse_ytdlp_inspect_json(clean_url, &stdout)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct YtDlpProgress {
    pub fraction: f64,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub stage: String,
    pub filename: Option<String>,
    pub engine: Option<YtDlpEngine>,
    /// Sent once when `yt-dlp-rs` failed and `yt-dlp` takes over: why `yt-dlp-rs` failed.
    pub fallback_reason: Option<String>,
    /// From the `live_status` print: `Some(true)` while a live stream is being recorded.
    pub is_live: Option<bool>,
    /// Recorded duration of a live recording (ffmpeg stats or yt-dlp-rs growing-file progress).
    pub recorded_secs: Option<f64>,
    /// Bytes a live recording has written so far.
    pub recorded_bytes: Option<u64>,
    /// The yt-dlp-rs `--growing-file` recording, once it is being written.
    pub growing_file: Option<PathBuf>,
    /// `Some(true)` while waiting for a scheduled stream or premiere, `Some(false)` once it started.
    pub waiting_for_stream: Option<bool>,
}

/// Graceful stop for a running download, separate from the cancel flag (Swift
/// `YTDLPDownloadControl.stopLiveRecording`). The first request asks the downloader to finish
/// the way Ctrl-C does (SIGINT to its process group: ffmpeg finalizes, yt-dlp merges and exits);
/// a second one forces it. Either way the file written so far is kept.
#[derive(Debug, Clone, Default)]
pub struct YtDlpStopSignal(Arc<AtomicU8>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YtDlpStopLevel {
    None,
    Graceful,
    Force,
}

impl YtDlpStopSignal {
    pub fn new() -> Self {
        Self::default()
    }

    /// Escalates the stop request and returns the new level.
    pub fn request(&self) -> YtDlpStopLevel {
        let mut cur = self.0.load(Ordering::Acquire);
        loop {
            let next = cur.saturating_add(1).min(2);
            match self
                .0
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Self::level_of(next),
                Err(actual) => cur = actual,
            }
        }
    }

    pub fn level(&self) -> YtDlpStopLevel {
        Self::level_of(self.0.load(Ordering::Acquire))
    }

    pub fn is_requested(&self) -> bool {
        self.level() != YtDlpStopLevel::None
    }

    fn level_of(v: u8) -> YtDlpStopLevel {
        match v {
            0 => YtDlpStopLevel::None,
            1 => YtDlpStopLevel::Graceful,
            _ => YtDlpStopLevel::Force,
        }
    }
}

/// Result of a routed download.
#[derive(Debug, Clone, PartialEq)]
pub struct YtDlpDownloadOutcome {
    pub path: PathBuf,
    pub engine: YtDlpEngine,
    /// `yt-dlp-rs` failed first and `yt-dlp` finished the download: why `yt-dlp-rs` failed.
    pub fallback_reason: Option<String>,
    /// The user stopped the download and this is the partial file recovered from disk
    /// (the downloader could not finalize it).
    pub recovered_partial: bool,
}

/// Fetches a remote thumbnail image (`http://` or `https://`, capped at 5 MiB) via `curl`.
/// Validates every redirect hop against `is_private_or_local_url` to prevent SSRF via 30x
/// redirects and streams stdout with a strict byte cap so chunked responses cannot OOM.
pub fn fetch_remote_thumbnail_bytes(url: &str) -> Option<Vec<u8>> {
    const MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
    const MAX_HEADER_BYTES: usize = 32 * 1024;
    const MAX_REDIRECTS: usize = 3;

    let mut current_url = url.trim().to_string();
    let has_proxy = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .any(|k| std::env::var(k).ok().is_some_and(|v| !v.trim().is_empty()));
    for _hop in 0..=MAX_REDIRECTS {
        if !current_url.starts_with("http://") && !current_url.starts_with("https://") {
            return None;
        }
        let Ok(resolved_target) = resolve_public_url_target(&current_url) else {
            return None;
        };
        let mut curl_cmd = Command::new("curl");
        curl_cmd.args([
            "-sS",
            "-i",
            "--proto",
            "=http,https",
            "--max-time",
            "8",
            "--max-filesize",
            "5242880",
        ]);
        // Pin DNS resolution to the validated public IP when not routing through an HTTP proxy
        // to eliminate TOCTOU DNS rebinding between our check and curl's connection.
        if !has_proxy
            && let Some((ref host, port, ip)) = resolved_target
        {
            let ip_fmt = match ip {
                std::net::IpAddr::V6(v6) => format!("[{v6}]"),
                std::net::IpAddr::V4(v4) => v4.to_string(),
            };
            curl_cmd.args(["--resolve", &format!("{host}:{port}:{ip_fmt}")]);
        }
        let mut child = curl_cmd
            .args(["--", &current_url])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;

        let mut stdout = child.stdout.take()?;
        let read_limit = MAX_BODY_BYTES + MAX_HEADER_BYTES + 1;
        let mut raw = Vec::new();
        let read_res = stdout.by_ref().take(read_limit as u64).read_to_end(&mut raw);
        let overflowed = raw.len() > MAX_BODY_BYTES + MAX_HEADER_BYTES;
        if overflowed || read_res.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let status = child.wait().ok()?;
        if !status.success() || raw.is_empty() {
            return None;
        }

        // Skip interim `1xx` header blocks (e.g. `100 Continue`) AND `HTTP/1.1 200 Connection established`
        // proxy tunnel preludes emitted by `curl -i` over `HTTPS_PROXY`.
        let mut slice = raw.as_slice();
        let (headers_str, body) = loop {
            let sep = slice
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| (p, 4usize))
                .or_else(|| slice.windows(2).position(|w| w == b"\n\n").map(|p| (p, 2usize)))?;
            let head = std::str::from_utf8(&slice[..sep.0]).ok()?;
            let rest = &slice[sep.0 + sep.1..];
            let status_line = head.lines().next().unwrap_or("");
            let code = status_line
                .split_whitespace()
                .nth(1)
                .and_then(|c| c.parse::<u16>().ok())?;
            let is_proxy_tunnel = code == 200
                && status_line
                    .to_ascii_lowercase()
                    .contains("connection established")
                && rest.starts_with(b"HTTP/");
            if (100..200).contains(&code) || is_proxy_tunnel {
                slice = rest;
                continue;
            }
            break (head, rest);
        };

        let status_code = headers_str
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())?;

        if (200..300).contains(&status_code) {
            if body.is_empty() || body.len() > MAX_BODY_BYTES {
                return None;
            }
            return Some(body.to_vec());
        }
        if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            let location = headers_str.lines().skip(1).find_map(|line| {
                let (k, v) = line.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("location") {
                    Some(v.trim())
                } else {
                    None
                }
            })?;
            if location.starts_with("http://") || location.starts_with("https://") {
                current_url = location.to_string();
                continue;
            }
            // Resolve scheme-relative or origin-relative redirects against current_url.
            if location.starts_with("//") {
                let scheme = current_url.split_once("://")?.0;
                current_url = format!("{scheme}:{location}");
                continue;
            }
            if location.starts_with('/') {
                let scheme_end = current_url.find("://")? + 3;
                let origin_end = current_url[scheme_end..]
                    .find('/')
                    .map(|p| scheme_end + p)
                    .unwrap_or(current_url.len());
                current_url = format!("{}{location}", &current_url[..origin_end]);
                continue;
            }
            return None;
        }
        return None;
    }
    None
}

#[derive(Debug, Error)]
pub enum YtDlpError {
    #[error("yt-dlp binary not found")]
    MissingBinary,
    #[error("Invalid or empty URL")]
    InvalidUrl,
    #[error("Private/local network URL blocked: {0} (enable 'Allow private network downloads' in Settings → Integrations)")]
    PrivateNetworkBlocked(String),
    #[error("Failed to start yt-dlp: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Download cancelled")]
    Cancelled,
    #[error("yt-dlp exited with code {code:?}: {stderr}")]
    Failed { code: Option<i32>, stderr: String },
    #[error("Download finished, but output file path could not be determined")]
    MissingOutputPath,
    /// `--no-overwrites` found the file already downloaded (Swift `fileAlreadyExists`).
    #[error("File already exists")]
    AlreadyDownloaded { path: PathBuf },
    /// A scheduled live stream or premiere that has not started yet.
    #[error("Stream has not started yet: {0}")]
    StreamNotStarted(String),
    #[error("Stopped - partial file not found")]
    StoppedWithoutFile,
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

/// Builds `yt-dlp` CLI arguments with optional browser cookie extraction,
/// clip section (`--download-sections`), and `--live-from-start`.
pub fn build_ytdlp_args_with_options(
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    ffmpeg_path: Option<&Path>,
    options: &DownloadRequestOptions,
) -> Vec<String> {
    let mut args = build_ytdlp_args_with_cookies(
        url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
    );
    // Replace default `--restrict-filenames` with the configured `filename_restriction` flag.
    if let Some(pos) = args.iter().position(|a| a == "--restrict-filenames") {
        match options.filename_restriction.ytdlp_flag() {
            Some(flag) => args[pos] = flag.to_string(),
            None => {
                args.remove(pos);
            }
        }
    }
    // Apply optional browser cookie profile (`browser:profile`).
    if let Some(profile_arg) = cookie_source.ytdlp_arg_with_profile(options.cookie_profile.as_deref())
        && let Some(pos) = args.iter().position(|a| a == "--cookies-from-browser")
        && pos + 1 < args.len()
    {
        args[pos + 1] = profile_arg;
    }
    // Insert modifiers right before the `"--", url` tail.
    let insert_at = args.len().saturating_sub(2);
    let mut extra: Vec<String> = Vec::new();
    if let Some(section_arg) = options.section.as_ref().and_then(|s| s.ytdlp_section_arg()) {
        extra.push("--download-sections".into());
        extra.push(section_arg);
    }
    if options.live_from_start {
        extra.push("--live-from-start".into());
        extra.push("--no-part".into());
    }
    // Growing-file recording is a yt-dlp-rs flag added per attempt (`rs_attempt_flags`);
    // yt-dlp records as usual, like Swift. `--no-part` here would leave an interrupted
    // ordinary download at its final name, where the next try reports it as downloaded.
    if options.force_overwrite {
        extra.push("--force-overwrites".into());
    }
    if let Some(deno_path) = options.deno_path.as_deref()
        && !deno_path.as_os_str().is_empty()
    {
        extra.push("--js-runtimes".into());
        extra.push(format!("deno:{}", deno_path.display()));
    }
    if !extra.is_empty() {
        args.splice(insert_at..insert_at, extra);
    }
    args
}

/// Parses a single stdout line from `yt-dlp --newline --progress`.
pub fn parse_ytdlp_progress_line(line: &str) -> Option<YtDlpProgress> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("[Merger] Merging formats into ") {
        let cleaned = rest.trim().trim_matches('"');
        let fname = Path::new(cleaned)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string);
        return Some(YtDlpProgress {
            fraction: 0.99,
            speed: None,
            eta: None,
            stage: "Merging streams...".to_string(),
            filename: fname,
            engine: None,
            ..Default::default()
        });
    }
    if trimmed.starts_with("[Merger]") {
        return Some(YtDlpProgress {
            fraction: 0.99,
            speed: None,
            eta: None,
            stage: "Merging streams...".to_string(),
            filename: None,
            engine: None,
            ..Default::default()
        });
    }
    if trimmed.starts_with("[ExtractAudio]") {
        return Some(YtDlpProgress {
            fraction: 0.99,
            speed: None,
            eta: None,
            stage: "Extracting audio...".to_string(),
            filename: None,
            engine: None,
            ..Default::default()
        });
    }
    if let Some(dest) = trimmed.strip_prefix("[download] Destination:") {
        let cleaned = dest.trim();
        let fname = Path::new(cleaned)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string);
        return Some(YtDlpProgress {
            fraction: 0.0,
            speed: None,
            eta: None,
            stage: "Starting download...".to_string(),
            filename: fname,
            engine: None,
            ..Default::default()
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
        filename: None,
        engine: None,
        ..Default::default()
    })
}

/// Parses the `live_status` marker printed before each download. A recording is live only
/// while yt-dlp reports `is_live`; archived and post-live videos are finite downloads.
pub fn parse_live_status_marker(line: &str) -> Option<bool> {
    match line.trim().strip_prefix(LIVE_STATUS_MARKER)?.trim() {
        "is_live" => Some(true),
        "not_live" | "is_upcoming" | "was_live" | "post_live" => Some(false),
        _ => None,
    }
}

/// The file name in `[download] NAME has already been downloaded` (`--no-overwrites`),
/// relative to the download folder unless absolute.
pub fn parse_already_downloaded(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("[download] ")?;
    let name = rest.strip_suffix(" has already been downloaded")?;
    (!name.is_empty()).then(|| name.to_string())
}

/// "5632KiB", "24.79 MiB", "512B" → bytes.
fn parse_byte_count(text: &str) -> Option<u64> {
    let value = text.trim();
    let digits_len = value
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || *c == '.'))
        .map(|(i, _)| i)
        .unwrap_or(value.len());
    let number: f64 = value[..digits_len].parse().ok()?;
    let multiplier: f64 = match value[digits_len..].trim().to_ascii_lowercase().as_str() {
        "b" => 1.0,
        "kib" | "kb" => 1024.0,
        "mib" | "mb" => 1024.0 * 1024.0,
        "gib" | "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((number * multiplier) as u64)
}

fn parse_hms(text: &str) -> Option<f64> {
    let mut parts = text.trim().split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(h * 3600.0 + m * 60.0 + s)
}

/// Recorded duration and output size from an ffmpeg stats line
/// (`frame= 1499 fps= 42 q=-1.0 size=    5632KiB time=00:00:49.99 bitrate=… speed=1.39x`).
/// Pre-roll is reported as negative time and clamps to zero.
pub fn parse_ffmpeg_stats(line: &str) -> Option<(Option<f64>, Option<u64>)> {
    if !line.contains("speed=") {
        return None;
    }
    let time = line.split_once("time=").and_then(|(_, rest)| {
        let token = rest.split_whitespace().next()?;
        if token.starts_with('-') {
            Some(0.0)
        } else {
            parse_hms(token)
        }
    });
    let bytes = line
        .split_once("size=")
        .and_then(|(_, rest)| parse_byte_count(rest.split_whitespace().next()?));
    (time.is_some() || bytes.is_some()).then_some((time, bytes))
}

/// Recorded duration and downloaded size from a yt-dlp-rs `--growing-file` progress line
/// (`[download]   24.79MiB at  122.26KiB/s (00:03:27), recorded 00:03:40`).
pub fn parse_growing_file_progress(line: &str) -> Option<(f64, Option<u64>)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("[download]")?;
    let (_, recorded) = rest.rsplit_once(", recorded ")?;
    let secs = parse_hms(recorded)?;
    let bytes = rest.split_whitespace().next().and_then(parse_byte_count);
    Some((secs, bytes))
}

/// Whether a yt-dlp error means the stream exists but has not started (a scheduled live
/// event or premiere, or a channel that is not live yet), so the download can wait for it
/// with `--wait-for-video`.
pub fn is_stream_not_started_error(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    [
        "live event will begin",
        "premieres in",
        "premiere will begin",
        "is not currently live",
    ]
    .iter()
    .any(|needle| lowered.contains(needle))
}

/// The actionable part of a downloader failure for row tooltips: yt-dlp's first `ERROR:`
/// line when there is one, otherwise the error's own text, kept short.
pub fn short_failure_reason(err: &YtDlpError) -> String {
    let text = match err {
        YtDlpError::Failed { stderr, .. } => stderr
            .lines()
            .find_map(|l| l.split_once("ERROR:").map(|(_, rest)| rest.trim().to_string()))
            .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string))
            .unwrap_or_else(|| err.to_string()),
        other => other.to_string(),
    };
    const MAX: usize = 180;
    if text.chars().count() > MAX {
        let cut: String = text.chars().take(MAX).collect();
        format!("{cut}…")
    } else {
        text
    }
}

/// MPEG-TS packets are 188 bytes, each starting with the 0x47 sync byte.
fn is_mpeg_transport_stream(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 188 * 3];
    if f.read_exact(&mut buf).is_err() {
        return false;
    }
    [0usize, 188, 376].iter().all(|&i| buf[i] == 0x47)
}

/// After a stop the downloader could not finalize, finds the file this download was writing
/// and makes it usable: strips `.part` (switching to `.ts` when a cut-off live HLS recording
/// is still MPEG-TS). Only destinations this attempt reported are considered, never files that
/// existed before it started, so another recording in the same folder is never adopted.
pub fn recover_stopped_partial(
    folder: &Path,
    reported_paths: &[String],
    preexisting: &HashSet<String>,
) -> Option<PathBuf> {
    let resolved_folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    for raw in reported_paths.iter().rev() {
        let p = Path::new(raw);
        let dest = if p.is_absolute() {
            p.to_path_buf()
        } else {
            folder.join(p)
        };
        let candidates: Vec<PathBuf> = if raw.ends_with(".part") {
            vec![dest.clone()]
        } else {
            let mut part = dest.clone().into_os_string();
            part.push(".part");
            vec![PathBuf::from(part), dest.clone()]
        };
        for candidate in candidates {
            let Some(name) = candidate.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let in_folder = candidate
                .parent()
                .map(|parent| {
                    fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
                        == resolved_folder
                })
                .unwrap_or(false);
            // A stop before the first fragment leaves an empty file: nothing to recover.
            let usable = fs::symlink_metadata(&candidate)
                .map(|m| m.is_file() && !m.file_type().is_symlink() && m.len() > 0)
                .unwrap_or(false);
            if !in_folder || !usable || preexisting.contains(name) {
                continue;
            }
            let Some(stripped) = name.strip_suffix(".part") else {
                return Some(candidate);
            };
            let mut target = candidate.with_file_name(stripped);
            let ext = target
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if ext.as_deref() != Some("ts") && is_mpeg_transport_stream(&candidate) {
                target.set_extension("ts");
            }
            if target.exists() {
                return Some(candidate);
            }
            return Some(if fs::rename(&candidate, &target).is_ok() {
                target
            } else {
                candidate
            });
        }
    }
    None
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
    on_progress: F,
) -> Result<PathBuf, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_with_options(
        ytdlp_path,
        ffmpeg_path,
        url,
        download_dir,
        quality,
        cookie_source,
        &DownloadRequestOptions::default(),
        cancel,
        on_progress,
    )
}

/// Downloads a URL using `yt-dlp` / `yt-dlp-rs` with optional clip section & live-from-start flags.
/// Blocks loopback/private/LAN URLs by default; use `run_download_routed_with_policy` to opt in.
#[allow(clippy::too_many_arguments)]
pub fn run_download_with_options<F>(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    options: &DownloadRequestOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_with_options_inner(
        ytdlp_path,
        ffmpeg_path,
        url,
        download_dir,
        quality,
        cookie_source,
        options,
        false,
        cancel,
        on_progress,
    )
}

static ACTIVE_DOWNLOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct ActiveDownloadGuard;

impl ActiveDownloadGuard {
    fn enter() -> Self {
        ACTIVE_DOWNLOADS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for ActiveDownloadGuard {
    fn drop(&mut self) {
        ACTIVE_DOWNLOADS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Engine-specific flags for one download attempt.
#[derive(Debug, Clone, Copy, Default)]
struct AttemptFlags {
    /// yt-dlp-rs `--growing-file`: record a live stream into one growing `.mov`.
    growing_file: bool,
    /// yt-dlp-rs `--keep-partial-on-stop`: a stopped download keeps a playable file.
    keep_partial_on_stop: bool,
    /// `--wait-for-video 30-600`, only after a "stream has not started" failure: yt-dlp also
    /// "waits" forever for videos without formats (members-only, DRM).
    wait_for_video: bool,
}

/// What an attempt learned about the recording, kept even when it fails.
#[derive(Debug, Default)]
struct AttemptState {
    is_live: bool,
    growing_file: Option<PathBuf>,
    /// Destinations the downloader reported (`[download] Destination:`, merger, filepath).
    reported_paths: Vec<String>,
}

impl AttemptState {
    /// A live recording that already wrote footage — a growing file, or a reported
    /// destination (or its `.part`) of a live stream — must be kept: retrying with another
    /// engine deletes it and starts over, and the stream's DVR window may have passed
    /// (Swift `hasRecordedLiveOutput`).
    fn has_recorded_live_output(&self, folder: &Path) -> bool {
        if self.growing_file.as_deref().is_some_and(Path::exists) {
            return true;
        }
        self.is_live && has_reported_output(folder, &self.reported_paths)
    }
}

/// Whether any reported destination, or its `.part`, is a non-empty regular file in `folder`
/// (Swift `YTDLPDownloadControl.reportedFiles(in:)`).
fn has_reported_output(folder: &Path, reported_paths: &[String]) -> bool {
    let resolved_folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    reported_paths.iter().any(|raw| {
        let p = Path::new(raw);
        let dest = if p.is_absolute() {
            p.to_path_buf()
        } else {
            folder.join(p)
        };
        let in_folder = dest
            .parent()
            .map(|parent| {
                fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
                    == resolved_folder
            })
            .unwrap_or(false);
        if !in_folder {
            return false;
        }
        let mut candidates = vec![dest.clone()];
        if !raw.ends_with(".part") {
            let mut part = dest.into_os_string();
            part.push(".part");
            candidates.push(PathBuf::from(part));
        }
        candidates.iter().any(|c| {
            fs::symlink_metadata(c)
                .map(|m| m.is_file() && !m.file_type().is_symlink() && m.len() > 0)
                .unwrap_or(false)
        })
    })
}

struct AttemptOutcome {
    path: PathBuf,
    recovered_partial: bool,
}

enum PipeLine {
    Stdout(String),
    Stderr(String),
}

/// Sends SIGINT to the downloader's process group on the first stop request (Ctrl-C: ffmpeg
/// finalizes, yt-dlp merges and exits) and terminates it on a second one.
fn spawn_stop_watchdog(
    pgid: u32,
    stop: YtDlpStopSignal,
    finished: Arc<std::sync::atomic::AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut interrupted = false;
        let mut term_sent_at: Option<std::time::Instant> = None;
        while !finished.load(Ordering::Acquire) {
            match stop.level() {
                YtDlpStopLevel::None => {}
                YtDlpStopLevel::Graceful => {
                    if !interrupted {
                        interrupt_pgroup(pgid);
                        interrupted = true;
                    }
                }
                YtDlpStopLevel::Force => match term_sent_at {
                    None => {
                        crate::converter::terminate_pgroup(pgid);
                        term_sent_at = Some(std::time::Instant::now());
                    }
                    Some(t) if t.elapsed() >= std::time::Duration::from_millis(1500) => {
                        crate::converter::kill_pgroup(pgid);
                        break;
                    }
                    _ => {}
                },
            }
            thread::sleep(std::time::Duration::from_millis(50));
        }
    })
}

#[cfg(unix)]
fn interrupt_pgroup(pgid: u32) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGINT: i32 = 2;
    unsafe {
        let _ = kill(-(pgid as i32), SIGINT);
    }
}

#[cfg(not(unix))]
fn interrupt_pgroup(pgid: u32) {
    crate::converter::terminate_pgroup(pgid);
}

/// Reads a pipe line by line into `tx`. ffmpeg ends its stats lines with `\r`, so both
/// `\r` and `\n` end a line.
fn forward_pipe_lines<R: Read>(reader: R, is_stderr: bool, tx: mpsc::Sender<PipeLine>) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    let mut byte = [0u8; 4096];
    loop {
        let n = match reader.read(&mut byte) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &byte[..n] {
            let ends_line = b == b'\n' || (is_stderr && b == b'\r');
            if ends_line {
                if !buf.is_empty() {
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    let msg = if is_stderr {
                        PipeLine::Stderr(line)
                    } else {
                        PipeLine::Stdout(line)
                    };
                    if tx.send(msg).is_err() {
                        return;
                    }
                }
                buf.clear();
            } else if b != b'\r' {
                buf.push(b);
            }
        }
    }
    if !buf.is_empty() {
        let line = String::from_utf8_lossy(&buf).into_owned();
        let _ = tx.send(if is_stderr {
            PipeLine::Stderr(line)
        } else {
            PipeLine::Stdout(line)
        });
    }
}

/// True for stderr noise that should not end up in an error summary.
fn is_progress_noise(line: &str) -> bool {
    line.contains("speed=") && line.contains("time=")
        || line.starts_with("[wait]")
        || line.starts_with("[download]")
}

#[allow(clippy::too_many_arguments)]
fn run_download_with_options_inner<F>(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    options: &DownloadRequestOptions,
    allow_private_network: bool,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<PathBuf, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_attempt(
        ytdlp_path,
        ffmpeg_path,
        url,
        download_dir,
        quality,
        cookie_source,
        options,
        allow_private_network,
        AttemptFlags::default(),
        &mut AttemptState::default(),
        cancel,
        &YtDlpStopSignal::new(),
        &mut on_progress,
    )
    .map(|o| o.path)
}

#[allow(clippy::too_many_arguments)]
fn run_download_attempt<F>(
    ytdlp_path: &Path,
    ffmpeg_path: Option<&Path>,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    options: &DownloadRequestOptions,
    allow_private_network: bool,
    flags: AttemptFlags,
    state: &mut AttemptState,
    cancel: CancelFlag,
    stop: &YtDlpStopSignal,
    on_progress: &mut F,
) -> Result<AttemptOutcome, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    let _active_guard = ActiveDownloadGuard::enter();
    let clean_url = url.trim();
    let lower = clean_url.to_ascii_lowercase();
    if clean_url.is_empty() || (!lower.starts_with("http://") && !lower.starts_with("https://")) {
        return Err(YtDlpError::InvalidUrl);
    }
    if !allow_private_network && resolve_public_url_target(clean_url).is_err() {
        return Err(YtDlpError::PrivateNetworkBlocked(clean_url.to_string()));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(YtDlpError::Cancelled);
    }

    std::fs::create_dir_all(download_dir)?;
    let preexisting_inner = snapshot_download_dir(download_dir);
    // An Instagram carousel or X post downloads the one video the URL names (Swift
    // `InstagramCarouselSelection` / `TwitterPostSelection`): `--playlist-items`, and X
    // without the app's own selection parameter.
    let mut post_item: Option<usize> = None;
    let mut download_url = clean_url.to_string();
    if amc_core::is_instagram_post_url(clean_url) {
        let json = probe_post_json(
            ytdlp_path,
            clean_url,
            cookie_source,
            options.cookie_profile.as_deref(),
            &cancel,
        )
        .map_err(|stderr| {
            if cancel.load(Ordering::Relaxed) {
                YtDlpError::Cancelled
            } else {
                YtDlpError::Failed { code: None, stderr }
            }
        })?;
        post_item = amc_core::instagram_playlist_index(&json, clean_url)
            .map_err(|stderr| YtDlpError::Failed { code: None, stderr })?;
    } else if amc_core::is_twitter_post_url(clean_url) {
        if !amc_core::twitter_has_attachment_index(clean_url) {
            post_item = Some(
                amc_core::twitter_selected_index(clean_url)
                    .map_err(|stderr| YtDlpError::Failed { code: None, stderr })?,
            );
        }
        download_url = amc_core::twitter_source_url(clean_url);
    }
    let mut args = build_ytdlp_args_with_options(
        &download_url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
        options,
    );
    // Insert attempt flags right before the `"--", url` tail.
    let mut extra: Vec<String> = vec![
        "--print".into(),
        format!("before_dl:{LIVE_STATUS_MARKER}%(live_status)s"),
        // Keep only ffmpeg's stats line: live HLS recordings and section downloads go
        // through ffmpeg and would otherwise report nothing for hours.
        "--downloader-args".into(),
        "ffmpeg:-loglevel error -stats".into(),
    ];
    if flags.growing_file {
        extra.push("--growing-file".into());
    }
    if flags.keep_partial_on_stop {
        extra.push("--keep-partial-on-stop".into());
    }
    if flags.wait_for_video {
        // Re-check at most every 10 minutes before the start (sooner when the announced
        // time is closer), then every 30 s until it is live.
        extra.push("--wait-for-video".into());
        extra.push("30-600".into());
    }
    if let Some(item) = post_item {
        extra.push("--playlist-items".into());
        extra.push(item.to_string());
    }
    let insert_at = args.len().saturating_sub(2);
    args.splice(insert_at..insert_at, extra);

    let mut cmd = Command::new(ytdlp_path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        unsafe extern "C" {
            fn setpgid(pid: i32, pgid: i32) -> i32;
        }
        unsafe {
            cmd.pre_exec(|| {
                let _ = setpgid(0, 0);
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn()?;

    let (line_tx, line_rx) = mpsc::channel::<PipeLine>();
    let stdout_handle = child.stdout.take().map(|out| {
        let tx = line_tx.clone();
        thread::spawn(move || forward_pipe_lines(out, false, tx))
    });
    let stderr_handle = child.stderr.take().map(|err| {
        let tx = line_tx.clone();
        thread::spawn(move || forward_pipe_lines(err, true, tx))
    });
    drop(line_tx);

    let (finished_flag, watchdog) =
        crate::converter::spawn_cancel_watchdog_pgroup(child.id(), Arc::clone(&cancel));
    let stop_watchdog = spawn_stop_watchdog(child.id(), stop.clone(), Arc::clone(&finished_flag));

    let mut output_path: Option<PathBuf> = None;
    let mut seen_paths: Vec<String> = Vec::new();
    let mut already_downloaded: Option<String> = None;
    let mut produced_output = false;
    let mut stderr_tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut waiting_reported = flags.wait_for_video;
    for msg in line_rx {
        // If cancelled, keep draining both pipes to EOF so yt-dlp does not hit SIGPIPE/EPIPE
        // while the cancel watchdog sends SIGTERM and live streams finalize cleanly.
        if cancel.load(Ordering::Relaxed) {
            continue;
        }
        let (line, is_stderr) = match msg {
            PipeLine::Stdout(l) => (l, false),
            PipeLine::Stderr(l) => (l, true),
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(name) = parse_already_downloaded(trimmed) {
            already_downloaded = Some(name);
        }
        if is_stderr {
            if let Some((secs, bytes)) = parse_ffmpeg_stats(trimmed) {
                on_progress(YtDlpProgress {
                    fraction: 0.0,
                    stage: "Recording…".into(),
                    recorded_secs: secs,
                    recorded_bytes: bytes,
                    ..Default::default()
                });
                continue;
            }
            if !is_progress_noise(trimmed) {
                stderr_tail.push_back(trimmed.to_string());
                if stderr_tail.len() > 40 {
                    stderr_tail.pop_front();
                }
            }
            continue;
        }
        if let Some(fp) = trimmed.strip_prefix(FILEPATH_MARKER) {
            let fp_trimmed = fp.trim();
            if !fp_trimmed.is_empty() {
                seen_paths.push(fp_trimmed.to_string());
                output_path = Some(PathBuf::from(fp_trimmed));
            }
            continue;
        }
        if let Some(is_live) = parse_live_status_marker(trimmed) {
            state.is_live = state.is_live || is_live;
            let mut prog = YtDlpProgress {
                fraction: 0.0,
                stage: if is_live {
                    "Recording live stream…".into()
                } else {
                    "Starting download…".into()
                },
                is_live: Some(is_live),
                ..Default::default()
            };
            if waiting_reported {
                prog.waiting_for_stream = Some(false);
                waiting_reported = false;
            }
            on_progress(prog);
            continue;
        }
        if let Some(dest) = trimmed
            .strip_prefix("[download] Destination:")
            .or_else(|| trimmed.strip_prefix("[ExtractAudio] Destination:"))
        {
            let d = dest.trim();
            if !d.is_empty() {
                seen_paths.push(d.to_string());
                produced_output = true;
            }
        } else if let Some(dest) = trimmed.strip_prefix("[Merger] Merging formats into") {
            let d = dest.trim().trim_matches('"');
            if !d.is_empty() {
                seen_paths.push(d.to_string());
                produced_output = true;
            }
        }
        if let Some((secs, bytes)) = parse_growing_file_progress(trimmed) {
            if flags.growing_file && state.growing_file.is_none() {
                let reported = seen_paths.last().map(|p| {
                    let p = Path::new(p);
                    if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        download_dir.join(p)
                    }
                });
                state.growing_file = reported;
            }
            on_progress(YtDlpProgress {
                fraction: 0.0,
                stage: "Recording live stream…".into(),
                is_live: Some(true),
                recorded_secs: Some(secs),
                recorded_bytes: bytes,
                growing_file: state.growing_file.clone(),
                ..Default::default()
            });
            continue;
        }
        if let Some(mut progress) = parse_ytdlp_progress_line(trimmed) {
            if waiting_reported {
                progress.waiting_for_stream = Some(false);
                waiting_reported = false;
            }
            on_progress(progress);
        }
    }
    if let Some(h) = stdout_handle {
        let _ = h.join();
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }

    // Stop and join watchdogs BEFORE reaping child to prevent PID-reuse signals.
    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    let _ = stop_watchdog.join();
    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_tail.iter().cloned().collect::<Vec<_>>().join("\n");
    state.reported_paths.extend(seen_paths.iter().cloned());

    if cancel.load(Ordering::Relaxed) {
        // Cancel discards the download, but a live recording keeps its footage: a growing
        // file may already be in a timeline (Swift `throwCancellation(.userRequested)`).
        if !seen_paths.is_empty() && !state.is_live {
            let _ = cleanup_failed_ytdlp_leftovers(download_dir, &seen_paths, &preexisting_inner);
        }
        return Err(YtDlpError::Cancelled);
    }

    if let Some(name) = already_downloaded.as_deref()
        && !produced_output
        && !options.force_overwrite
    {
        let p = Path::new(name);
        let path = if p.is_absolute() {
            p.to_path_buf()
        } else {
            download_dir.join(p)
        };
        return Err(YtDlpError::AlreadyDownloaded { path });
    }

    if stop.is_requested() {
        // Finalized by the downloader (exit 0), or kept at its final name by
        // `--keep-partial-on-stop` (exit 1 with the after_move path).
        return recover_recorded_output(
            output_path,
            state,
            download_dir,
            &seen_paths,
            &preexisting_inner,
        )
        .ok_or(YtDlpError::StoppedWithoutFile);
    }

    if !status.success() {
        if !flags.wait_for_video && is_stream_not_started_error(&stderr_text) {
            let reason = stderr_text
                .lines()
                .find(|l| is_stream_not_started_error(l))
                .unwrap_or(&stderr_text)
                .trim()
                .trim_start_matches("ERROR:")
                .trim()
                .to_string();
            return Err(YtDlpError::StreamNotStarted(reason));
        }
        // A live recording that ended with an error (e.g. ffmpeg's HTTP 403 once the signed
        // URL expired) keeps what it recorded, as after Stop (Swift `liveRecordingStopped`).
        let recorded_live = state.has_recorded_live_output(download_dir);
        if recorded_live
            && let Some(out) = recover_recorded_output(
                output_path,
                state,
                download_dir,
                &seen_paths,
                &preexisting_inner,
            )
        {
            // Never auto-encoded: the recording did not end the way the user asked.
            return Ok(AttemptOutcome {
                recovered_partial: true,
                ..out
            });
        }
        if !seen_paths.is_empty() && !recorded_live {
            let _ = cleanup_failed_ytdlp_leftovers(download_dir, &seen_paths, &preexisting_inner);
        }
        let tail: String = stderr_tail
            .iter()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(YtDlpError::Failed {
            code: status.code(),
            stderr: tail,
        });
    }

    output_path
        .map(|path| AttemptOutcome {
            path,
            recovered_partial: false,
        })
        .ok_or(YtDlpError::MissingOutputPath)
}

/// The file a stopped or failed live recording leaves behind: the finalized output, the
/// yt-dlp-rs growing file, or else a reported destination's partial file (renamed from
/// `.part`; see [`recover_stopped_partial`]).
fn recover_recorded_output(
    output_path: Option<PathBuf>,
    state: &AttemptState,
    download_dir: &Path,
    reported_paths: &[String],
    preexisting: &HashSet<String>,
) -> Option<AttemptOutcome> {
    if let Some(path) = output_path.filter(|p| p.is_file()) {
        return Some(AttemptOutcome {
            path,
            recovered_partial: false,
        });
    }
    if let Some(path) = state.growing_file.clone().filter(|p| p.is_file()) {
        return Some(AttemptOutcome {
            path,
            recovered_partial: false,
        });
    }
    recover_stopped_partial(download_dir, reported_paths, preexisting).map(|path| AttemptOutcome {
        path,
        recovered_partial: true,
    })
}

/// Snapshots filenames currently present in `folder` before a download attempt.
pub fn snapshot_download_dir(folder: &Path) -> HashSet<String> {
    fs::read_dir(folder)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect()
}

/// Removes newly created leftover partial/format files left behind by a failed `yt-dlp-rs`
/// attempt before falling back to `yt-dlp`.
pub fn cleanup_failed_ytdlp_leftovers(
    folder: &Path,
    reported_paths: &[String],
    preexisting: &HashSet<String>,
) -> Vec<PathBuf> {
    let resolved_folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut stems: HashSet<String> = HashSet::new();
    for raw in reported_paths {
        let p = Path::new(raw);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            folder.join(p)
        };
        if let Some(parent) = full.parent() {
            let parent_canon = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            if parent_canon != resolved_folder {
                continue;
            }
        }
        if let Some(name) = full.file_name().and_then(|n| n.to_str()) {
            let stem = ytdlp_leftover_stem(name);
            if !stem.is_empty() {
                stems.insert(stem);
            }
        }
    }

    let mut removed = Vec::new();
    // Never run the un-scoped wildcard sweep while another download is actively running in the
    // same folder, or a failing sibling job can delete an active download's finished video/audio
    // fragment (e.g. `.f137.mp4`) before FFmpeg muxes it.
    if stems.is_empty() && ACTIVE_DOWNLOADS.load(Ordering::Acquire) > 0 {
        return removed;
    }
    for name in snapshot_download_dir(folder).difference(preexisting) {
        let matches = if stems.is_empty() {
            let base_stem = Path::new(name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(name);
            let stripped = ytdlp_leftover_stem(name);
            let is_format_fragment = !stripped.is_empty() && stripped != base_stem;
            name.ends_with(".part")
                || name.ends_with(".ytdl")
                || name.ends_with(".tmp")
                || is_format_fragment
        } else {
            stems
                .iter()
                .any(|s| name == s || name.starts_with(&format!("{s}.")))
        };
        if !matches {
            continue;
        }
        let candidate = folder.join(name);
        let is_safe_to_remove = if stems.is_empty() {
            // Only apply the 3-second mtime guard when another download is actively running
            // concurrently; otherwise newly created `.part`/fragment files belong strictly to
            // the just-exited failed/cancelled attempt and should be cleaned up immediately.
            let concurrent_active = ACTIVE_DOWNLOADS.load(Ordering::Acquire) > 0;
            fs::symlink_metadata(&candidate)
                .map(|m| {
                    let recent = concurrent_active
                        && m.modified()
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age < std::time::Duration::from_secs(3));
                    m.is_file() && !m.file_type().is_symlink() && !recent
                })
                .unwrap_or(false)
        } else {
            fs::symlink_metadata(&candidate)
                .map(|m| m.is_file() && !m.file_type().is_symlink())
                .unwrap_or(false)
        };
        if is_safe_to_remove && fs::remove_file(&candidate).is_ok() {
            removed.push(candidate);
        }
    }
    removed
}

/// Inspects a URL routing between native `yt-dlp-rs` and upstream `yt-dlp` with automatic fallback.
pub fn inspect_ytdlp_url_routed(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    cookie_source: YtDlpCookieSource,
) -> Result<(YtDlpInspectResult, YtDlpEngine), YtDlpError> {
    inspect_ytdlp_url_routed_with_policy(
        ytdlp_path,
        ytdlp_rs_path,
        prefer_rs,
        url,
        cookie_source,
        false,
    )
}

/// Inspects a URL routing between native `yt-dlp-rs` and upstream `yt-dlp`, enforcing the
/// private-network URL policy when `allow_private_network` is `false`.
pub fn inspect_ytdlp_url_routed_with_policy(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    cookie_source: YtDlpCookieSource,
    allow_private_network: bool,
) -> Result<(YtDlpInspectResult, YtDlpEngine), YtDlpError> {
    inspect_ytdlp_url_routed_with_options(
        ytdlp_path,
        ytdlp_rs_path,
        prefer_rs,
        url,
        cookie_source,
        None,
        None,
        allow_private_network,
    )
}

/// Inspects a URL routing between `yt-dlp-rs` and upstream `yt-dlp`, forwarding browser cookie
/// profile, custom/managed `deno` JS runtime path, and private-network URL policy.
#[allow(clippy::too_many_arguments)]
pub fn inspect_ytdlp_url_routed_with_options(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    cookie_source: YtDlpCookieSource,
    cookie_profile: Option<&str>,
    deno_path: Option<&Path>,
    allow_private_network: bool,
) -> Result<(YtDlpInspectResult, YtDlpEngine), YtDlpError> {
    if !allow_private_network && amc_core::is_private_or_local_url(url) {
        return Err(YtDlpError::PrivateNetworkBlocked(url.trim().to_string()));
    }
    let mem = ytdlp_rs_failure_memory();
    let rs_version = ytdlp_rs_path.and_then(|p| probe_tool_version(p, "--version"));
    let rs_avail = prefer_rs && ytdlp_rs_path.is_some() && !mem.is_disabled();
    let op = if url.contains("list=")
        || url.contains("/playlist")
        || url.contains("/channel/")
        || url.contains("/@")
    {
        YtDlpOperation::PlaylistListing
    } else {
        YtDlpOperation::Metadata
    };
    let decision = decide_ytdlp_engine(
        url,
        op,
        rs_avail,
        rs_version.as_deref(),
        mem.is_skipped(url),
    );

    if decision.engine == YtDlpEngine::YtDlpRs
        && let Some(rs_bin) = ytdlp_rs_path
    {
        match inspect_ytdlp_url_inner(
            rs_bin,
            url,
            cookie_source,
            cookie_profile,
            deno_path,
            allow_private_network,
        ) {
            Ok(res) => return Ok((res, YtDlpEngine::YtDlpRs)),
            Err(err @ YtDlpError::Failed { code: Some(2), .. }) => {
                mem.disable_for_session();
                if ytdlp_path.is_none() {
                    return Err(err);
                }
            }
            Err(err) => {
                mem.record_failure(url);
                if ytdlp_path.is_none() {
                    return Err(err);
                }
            }
        }
    }

    let bin = ytdlp_path
        .or(ytdlp_rs_path)
        .ok_or(YtDlpError::MissingBinary)?;
    let engine = if ytdlp_path.is_some() {
        YtDlpEngine::YtDlp
    } else {
        YtDlpEngine::YtDlpRs
    };
    let res = inspect_ytdlp_url_inner(
        bin,
        url,
        cookie_source,
        cookie_profile,
        deno_path,
        allow_private_network,
    )?;
    Ok((res, engine))
}

/// Runs a download routing between `yt-dlp-rs` and `yt-dlp`, cleaning partial leftovers and
/// falling back to `yt-dlp` if `yt-dlp-rs` fails.
#[allow(clippy::too_many_arguments)]
pub fn run_download_routed<F>(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    ffmpeg_path: Option<&Path>,
    ffprobe_path: Option<&Path>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(PathBuf, YtDlpEngine), YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_routed_with_options(
        ytdlp_path,
        ytdlp_rs_path,
        prefer_rs,
        url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
        ffprobe_path,
        &DownloadRequestOptions::default(),
        cancel,
        on_progress,
    )
}

/// Runs a download with clip-section and live-from-start options, routing between
/// `yt-dlp-rs` and `yt-dlp` and automatically falling back on failure.
#[allow(clippy::too_many_arguments)]
pub fn run_download_routed_with_options<F>(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    ffmpeg_path: Option<&Path>,
    ffprobe_path: Option<&Path>,
    options: &DownloadRequestOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(PathBuf, YtDlpEngine), YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_routed_with_policy(
        ytdlp_path,
        ytdlp_rs_path,
        prefer_rs,
        url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
        ffprobe_path,
        options,
        false,
        cancel,
        on_progress,
    )
}

/// What yt-dlp knows about a scheduled stream before it starts (Swift `YTDLPUpcomingStreamInfo`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct YtDlpUpcomingStream {
    /// Announced start (UTC epoch seconds), when the site publishes one.
    pub starts_at_utc: Option<u64>,
    pub title: Option<String>,
    pub thumbnail: Option<String>,
}

/// Parses `yt-dlp -j --ignore-no-formats-error` output for a scheduled stream.
pub fn parse_upcoming_stream_json(raw_json: &str) -> Option<YtDlpUpcomingStream> {
    let v: Value = serde_json::from_str(raw_json.trim()).ok()?;
    let text = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(YtDlpUpcomingStream {
        starts_at_utc: v
            .get("release_timestamp")
            .and_then(Value::as_u64)
            .filter(|t| *t > 0),
        title: text("title"),
        thumbnail: text("thumbnail").filter(|t| t.starts_with("https://") || t.starts_with("http://")),
    })
}

/// Fetches the announced start time, title and thumbnail of a stream that has not started.
/// Uses upstream `yt-dlp` when installed (older yt-dlp-rs ignores `--ignore-no-formats-error`).
pub fn fetch_upcoming_stream_start(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    url: &str,
    cookie_source: YtDlpCookieSource,
    cookie_profile: Option<&str>,
) -> Option<YtDlpUpcomingStream> {
    let bin = ytdlp_path.or(ytdlp_rs_path)?;
    let mut args: Vec<String> = vec![
        "-j".into(),
        "--no-download".into(),
        "--no-warnings".into(),
        "--ignore-no-formats-error".into(),
        "--no-playlist".into(),
    ];
    if let Some(browser) = cookie_source.ytdlp_arg_with_profile(cookie_profile) {
        args.push("--cookies-from-browser".into());
        args.push(browser);
    }
    args.push("--".into());
    args.push(url.trim().to_string());
    let mut child = Command::new(bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout_pipe = child.stdout.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout_pipe.as_mut() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let never_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (status, timed_out) = crate::converter::wait_child_cancellable_with_timeout(
        &mut child,
        &never_cancel,
        Some(std::time::Duration::from_secs(60)),
    )
    .ok()?;
    let stdout = out_handle.join().unwrap_or_default();
    if timed_out || !status.success() {
        return None;
    }
    parse_upcoming_stream_json(&String::from_utf8_lossy(&stdout))
}

/// `--flat-playlist -J` probe of an Instagram carousel or X post (Swift `probePostJSON`).
fn probe_post_json(
    bin: &Path,
    url: &str,
    cookie_source: YtDlpCookieSource,
    cookie_profile: Option<&str>,
    cancel: &CancelFlag,
) -> Result<serde_json::Value, String> {
    let mut args: Vec<String> = vec![
        "--flat-playlist".into(),
        "--ignore-no-formats-error".into(),
        "-J".into(),
        "--no-warnings".into(),
    ];
    if let Some(browser) = cookie_source.ytdlp_arg_with_profile(cookie_profile) {
        args.push("--cookies-from-browser".into());
        args.push(browser);
    }
    args.push("--".into());
    args.push(url.trim().to_string());
    let mut child = Command::new(bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start yt-dlp: {e}"))?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout_pipe.as_mut() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr_pipe.as_mut() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let (status, timed_out) = crate::converter::wait_child_cancellable_with_timeout(
        &mut child,
        cancel,
        Some(std::time::Duration::from_secs(120)),
    )
    .map_err(|e| e.to_string())?;
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err_handle.join().unwrap_or_default()).into_owned();
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    if timed_out {
        return Err("yt-dlp took too long to list the post's videos.".into());
    }
    if !status.success() {
        let reason = stderr
            .lines()
            .find(|l| l.trim_start().starts_with("ERROR:"))
            .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("Unknown error")
            .trim()
            .to_string();
        return Err(reason);
    }
    serde_json::from_slice(&stdout).map_err(|_| "Failed to parse post metadata".to_string())
}

/// Videos in an Instagram carousel or X post, for the URL overlay's picker (Swift
/// `fetchPostVideos`). Photo slides are left out.
pub fn fetch_post_videos(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    url: &str,
    cookie_source: YtDlpCookieSource,
    cookie_profile: Option<&str>,
) -> Result<Vec<amc_core::PostVideo>, String> {
    if !amc_core::is_instagram_post_url(url) && !amc_core::is_twitter_post_url(url) {
        return Err("Enter an Instagram or Twitter/X post URL.".into());
    }
    let never_cancel: CancelFlag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut last_err = "yt-dlp binary not found".to_string();
    // yt-dlp-rs first when present, then yt-dlp (Swift `withEngineFallback`).
    for bin in [ytdlp_rs_path, ytdlp_path].into_iter().flatten() {
        match probe_post_json(bin, url, cookie_source, cookie_profile, &never_cancel) {
            Ok(json) => return Ok(amc_core::post_videos_from_json(&json, url)),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

/// Runs a download with clip-section, live-from-start, and private-network URL policy enforcement,
/// routing between `yt-dlp-rs` and `yt-dlp` and cleaning leftover `.part`/`.ytdl` files on both
/// failure and cancellation.
#[allow(clippy::too_many_arguments)]
pub fn run_download_routed_with_policy<F>(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    ffmpeg_path: Option<&Path>,
    ffprobe_path: Option<&Path>,
    options: &DownloadRequestOptions,
    allow_private_network: bool,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(PathBuf, YtDlpEngine), YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    run_download_routed_with_control(
        ytdlp_path,
        ytdlp_rs_path,
        prefer_rs,
        url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
        ffprobe_path,
        options,
        allow_private_network,
        cancel,
        YtDlpStopSignal::new(),
        on_progress,
    )
    .map(|o| (o.path, o.engine))
}

/// [`run_download_routed_with_policy`] plus a graceful [`YtDlpStopSignal`] that keeps the file,
/// waiting for scheduled streams (`--wait-for-video` after a "not started yet" failure),
/// yt-dlp-rs growing-file live recordings, and the engine fallback reason in the outcome.
#[allow(clippy::too_many_arguments)]
pub fn run_download_routed_with_control<F>(
    ytdlp_path: Option<&Path>,
    ytdlp_rs_path: Option<&Path>,
    prefer_rs: bool,
    url: &str,
    download_dir: &Path,
    quality: YtDlpQuality,
    cookie_source: YtDlpCookieSource,
    ffmpeg_path: Option<&Path>,
    ffprobe_path: Option<&Path>,
    options: &DownloadRequestOptions,
    allow_private_network: bool,
    cancel: CancelFlag,
    stop: YtDlpStopSignal,
    mut on_progress: F,
) -> Result<YtDlpDownloadOutcome, YtDlpError>
where
    F: FnMut(YtDlpProgress),
{
    if !allow_private_network && amc_core::is_private_or_local_url(url) {
        return Err(YtDlpError::PrivateNetworkBlocked(url.trim().to_string()));
    }
    let mem = ytdlp_rs_failure_memory();
    let rs_version = ytdlp_rs_path.and_then(|p| probe_tool_version(p, "--version"));
    let rs_avail = prefer_rs && ytdlp_rs_path.is_some() && !mem.is_disabled();
    let audio_only = matches!(
        quality,
        YtDlpQuality::AudioMp3 | YtDlpQuality::AudioM4a | YtDlpQuality::AudioOpus
    );
    let has_section = options
        .section
        .as_ref()
        .and_then(|s| s.ytdlp_section_arg())
        .is_some();
    let decision = decide_ytdlp_engine(
        url,
        YtDlpOperation::Download(YtDlpDownloadOptions {
            section: has_section,
            audio_only,
            live_from_start: options.live_from_start,
            has_ffmpeg: ffmpeg_path.is_some(),
            has_ffprobe: ffprobe_path.is_some(),
        }),
        rs_avail,
        rs_version.as_deref(),
        mem.is_skipped(url),
    );
    let rs_flags = rs_attempt_flags(options, has_section, audio_only, rs_version.as_deref());

    // One engine attempt; a "stream has not started" failure waits for the stream with the
    // same engine instead of counting as a failure (Swift `performDownload(waitForStream:)`).
    let attempt = |bin: &Path,
                       engine: YtDlpEngine,
                       flags: AttemptFlags,
                       state: &mut AttemptState,
                       on_progress: &mut F|
     -> Result<AttemptOutcome, YtDlpError> {
        let mut tagged = |mut prog: YtDlpProgress| {
            prog.engine = Some(engine);
            on_progress(prog);
        };
        let first = run_download_attempt(
            bin,
            ffmpeg_path,
            url,
            download_dir,
            quality,
            cookie_source,
            options,
            allow_private_network,
            flags,
            state,
            Arc::clone(&cancel),
            &stop,
            &mut tagged,
        );
        match first {
            Err(YtDlpError::StreamNotStarted(msg))
                if !cancel.load(Ordering::Relaxed) && !stop.is_requested() =>
            {
                tagged(YtDlpProgress {
                    stage: format!("Waiting for the stream to start ({msg})"),
                    waiting_for_stream: Some(true),
                    ..Default::default()
                });
                run_download_attempt(
                    bin,
                    ffmpeg_path,
                    url,
                    download_dir,
                    quality,
                    cookie_source,
                    options,
                    allow_private_network,
                    AttemptFlags {
                        wait_for_video: true,
                        ..flags
                    },
                    state,
                    Arc::clone(&cancel),
                    &stop,
                    &mut tagged,
                )
            }
            other => other,
        }
    };

    let mut fallback_reason: Option<String> = None;
    if decision.engine == YtDlpEngine::YtDlpRs
        && let Some(rs_bin) = ytdlp_rs_path
    {
        let preexisting = snapshot_download_dir(download_dir);
        let mut state = AttemptState::default();
        match attempt(
            rs_bin,
            YtDlpEngine::YtDlpRs,
            rs_flags,
            &mut state,
            &mut on_progress,
        ) {
            Ok(out) => {
                return Ok(YtDlpDownloadOutcome {
                    path: out.path,
                    engine: YtDlpEngine::YtDlpRs,
                    fallback_reason: None,
                    recovered_partial: out.recovered_partial,
                });
            }
            Err(YtDlpError::Cancelled) => {
                if !state.is_live {
                    let _ = cleanup_failed_ytdlp_leftovers(download_dir, &[], &preexisting);
                }
                return Err(YtDlpError::Cancelled);
            }
            // Not yt-dlp-rs's fault, and retrying would not change the outcome; after a stop
            // the user wants what was recorded, not a new download.
            Err(err @ (YtDlpError::AlreadyDownloaded { .. } | YtDlpError::StoppedWithoutFile)) => {
                return Err(err);
            }
            Err(err) if stop.is_requested() || state.has_recorded_live_output(download_dir) => {
                return Err(err);
            }
            Err(err) => {
                if matches!(err, YtDlpError::Failed { code: Some(2), .. }) {
                    mem.disable_for_session();
                } else {
                    mem.record_failure(url);
                }
                let _ = cleanup_failed_ytdlp_leftovers(download_dir, &[], &preexisting);
                if ytdlp_path.is_none() {
                    return Err(err);
                }
                let reason = short_failure_reason(&err);
                on_progress(YtDlpProgress {
                    stage: "Retrying with yt-dlp…".into(),
                    engine: Some(YtDlpEngine::YtDlp),
                    fallback_reason: Some(reason.clone()),
                    ..Default::default()
                });
                fallback_reason = Some(reason);
            }
        }
    }

    let bin = ytdlp_path
        .or(ytdlp_rs_path)
        .ok_or(YtDlpError::MissingBinary)?;
    let engine = if ytdlp_path.is_some() {
        YtDlpEngine::YtDlp
    } else {
        YtDlpEngine::YtDlpRs
    };
    let flags = if engine == YtDlpEngine::YtDlpRs {
        rs_flags
    } else {
        AttemptFlags::default()
    };
    let preexisting = snapshot_download_dir(download_dir);
    let mut state = AttemptState::default();
    match attempt(bin, engine, flags, &mut state, &mut on_progress) {
        Ok(out) => Ok(YtDlpDownloadOutcome {
            path: out.path,
            engine,
            fallback_reason,
            recovered_partial: out.recovered_partial,
        }),
        Err(err) => {
            let keeps_files = matches!(
                err,
                YtDlpError::AlreadyDownloaded { .. } | YtDlpError::StoppedWithoutFile
            ) || state.is_live
                || stop.is_requested();
            if !keeps_files {
                let _ = cleanup_failed_ytdlp_leftovers(download_dir, &[], &preexisting);
            }
            Err(err)
        }
    }
}

/// yt-dlp-rs-only flags for a download (Swift `YTDLPService.download`): `--growing-file`
/// when the setting is on and this is neither a clip nor audio extraction, and
/// `--keep-partial-on-stop` except for `--live-from-start` recordings (which merge their
/// formats on SIGINT without it, and stay unmerged with it; yt-dlp-rs#73).
fn rs_attempt_flags(
    options: &DownloadRequestOptions,
    has_section: bool,
    audio_only: bool,
    rs_version: Option<&str>,
) -> AttemptFlags {
    AttemptFlags {
        growing_file: options.growing_file_recording
            && !has_section
            && !audio_only
            && amc_core::version_is_at_least(
                amc_core::YTDLP_RS_LIVE_RECORDING_MIN_VERSION,
                rs_version,
            ),
        keep_partial_on_stop: !options.live_from_start
            && amc_core::version_is_at_least(YTDLP_RS_KEEP_PARTIAL_MIN_VERSION, rs_version),
        wait_for_video: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_already_downloaded_and_live_markers() {
        assert_eq!(
            parse_already_downloaded("[download] Clip [abc].mp4 has already been downloaded"),
            Some("Clip [abc].mp4".to_string())
        );
        assert_eq!(
            parse_already_downloaded("[download] /dl/Clip.mp4 has already been downloaded"),
            Some("/dl/Clip.mp4".to_string())
        );
        assert_eq!(parse_already_downloaded("[download] Destination: Clip.mp4"), None);
        assert_eq!(parse_already_downloaded("[download]  has already been downloaded"), None);

        assert_eq!(parse_live_status_marker("__AMC_LIVE_STATUS__=is_live"), Some(true));
        assert_eq!(parse_live_status_marker("__AMC_LIVE_STATUS__=was_live"), Some(false));
        assert_eq!(parse_live_status_marker("__AMC_LIVE_STATUS__=NA"), None);
        assert_eq!(parse_live_status_marker("is_live"), None);
    }

    #[test]
    fn parses_ffmpeg_stats_and_growing_file_progress() {
        let (t, b) = parse_ffmpeg_stats(
            "frame= 1499 fps= 42 q=-1.0 size=    5632KiB time=00:00:49.99 bitrate= 922.9kbits/s speed=1.39x",
        )
        .unwrap();
        assert!((t.unwrap() - 49.99).abs() < 1e-6);
        assert_eq!(b, Some(5632 * 1024));
        // Pre-roll reports negative time.
        let (t, _) = parse_ffmpeg_stats("size=0kB time=-00:00:00.05 bitrate=N/A speed=N/A").unwrap();
        assert_eq!(t, Some(0.0));
        assert!(parse_ffmpeg_stats("[hls] Opening 'x.ts' for reading").is_none());

        let (secs, bytes) = parse_growing_file_progress(
            "[download]   24.79MiB at  122.26KiB/s (00:03:27), recorded 00:03:40",
        )
        .unwrap();
        assert!((secs - 220.0).abs() < 1e-6);
        assert_eq!(bytes, Some((24.79 * 1024.0 * 1024.0) as u64));
        assert!(parse_growing_file_progress("[download]  42.5% of 18MiB").is_none());
    }

    #[test]
    fn classifies_stream_not_started_and_failure_reasons() {
        assert!(is_stream_not_started_error(
            "ERROR: [youtube] abc: This live event will begin in 3 hours."
        ));
        assert!(is_stream_not_started_error("ERROR: Premieres in 12 minutes"));
        assert!(is_stream_not_started_error("ERROR: [twitch:stream] foo: The channel is not currently live"));
        assert!(!is_stream_not_started_error("ERROR: Video unavailable"));

        let err = YtDlpError::Failed {
            code: Some(1),
            stderr: "WARNING: something\nERROR: [youtube] abc: Sign in to confirm you're not a bot\nmore".into(),
        };
        assert_eq!(
            short_failure_reason(&err),
            "[youtube] abc: Sign in to confirm you're not a bot"
        );
        assert_eq!(short_failure_reason(&YtDlpError::MissingOutputPath), YtDlpError::MissingOutputPath.to_string());
    }

    #[test]
    fn stop_signal_escalates_from_graceful_to_force() {
        let stop = YtDlpStopSignal::new();
        assert_eq!(stop.level(), YtDlpStopLevel::None);
        assert!(!stop.is_requested());
        assert_eq!(stop.request(), YtDlpStopLevel::Graceful);
        assert_eq!(stop.clone().request(), YtDlpStopLevel::Force);
        assert_eq!(stop.request(), YtDlpStopLevel::Force);
        assert!(stop.is_requested());
    }

    #[test]
    fn recovers_only_this_downloads_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        std::fs::write(folder.join("Older.mp4"), b"keep").unwrap();
        let preexisting = snapshot_download_dir(folder);

        // Nothing reported: never adopt other files.
        assert_eq!(recover_stopped_partial(folder, &[], &preexisting), None);

        // An untouched pre-existing destination is not evidence of a recording.
        let reported = vec!["Older.mp4".to_string()];
        assert_eq!(recover_stopped_partial(folder, &reported, &preexisting), None);

        // An empty .part (stopped before the first fragment) is skipped.
        std::fs::write(folder.join("Live.mp4.part"), b"").unwrap();
        let reported = vec![folder.join("Live.mp4").display().to_string()];
        assert_eq!(recover_stopped_partial(folder, &reported, &preexisting), None);

        // A written .part is renamed to its final name.
        std::fs::write(folder.join("Live.mp4.part"), b"data").unwrap();
        let got = recover_stopped_partial(folder, &reported, &preexisting).unwrap();
        assert_eq!(got, folder.join("Live.mp4"));
        assert!(got.is_file() && !folder.join("Live.mp4.part").exists());

        // A cut-off live HLS recording that is still MPEG-TS becomes .ts.
        let mut ts = vec![0u8; 188 * 3];
        for i in [0, 188, 376] {
            ts[i] = 0x47;
        }
        std::fs::write(folder.join("Stream.mp4.part"), &ts).unwrap();
        let reported = vec!["Stream.mp4.part".to_string()];
        let got = recover_stopped_partial(folder, &reported, &preexisting).unwrap();
        assert_eq!(got, folder.join("Stream.ts"));
    }

    #[test]
    fn live_recording_with_reported_partial_output_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let preexisting = snapshot_download_dir(folder);
        let mut state = AttemptState {
            is_live: true,
            reported_paths: vec!["Title [id].mp4".to_string()],
            ..Default::default()
        };

        // Nothing written yet (or only an empty .part): nothing to keep.
        assert!(!state.has_recorded_live_output(folder));
        std::fs::write(folder.join("Title [id].mp4.part"), b"").unwrap();
        assert!(!state.has_recorded_live_output(folder));

        // Hours of footage in the .part of a live recording are kept.
        std::fs::write(folder.join("Title [id].mp4.part"), b"footage").unwrap();
        assert!(state.has_recorded_live_output(folder));

        // A finite download's leftovers are not.
        state.is_live = false;
        assert!(!state.has_recorded_live_output(folder));

        // Destinations outside the download folder never count.
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("Elsewhere.mp4"), b"x").unwrap();
        let outside = AttemptState {
            is_live: true,
            reported_paths: vec![other.path().join("Elsewhere.mp4").display().to_string()],
            ..Default::default()
        };
        assert!(!outside.has_recorded_live_output(folder));

        // A failed live recording recovers the .part under its final name.
        state.is_live = true;
        let out =
            recover_recorded_output(None, &state, folder, &state.reported_paths, &preexisting)
                .unwrap();
        assert_eq!(out.path, folder.join("Title [id].mp4"));
        assert!(out.recovered_partial);
        assert!(!folder.join("Title [id].mp4.part").exists());
    }

    #[test]
    fn parses_upcoming_stream_probe() {
        let info = parse_upcoming_stream_json(
            r#"{"title":"Launch","release_timestamp":1798790400,"thumbnail":"https://i.ytimg.com/x.jpg","live_status":"is_upcoming"}"#,
        )
        .unwrap();
        assert_eq!(info.starts_at_utc, Some(1_798_790_400));
        assert_eq!(info.title.as_deref(), Some("Launch"));
        assert_eq!(info.thumbnail.as_deref(), Some("https://i.ytimg.com/x.jpg"));
        assert_eq!(parse_upcoming_stream_json(r#"{"title":""}"#).unwrap().title, None);
        assert!(parse_upcoming_stream_json("not json").is_none());
    }

    #[test]
    fn parses_ytdlp_download_and_merger_lines() {
        let p = parse_ytdlp_progress_line(
            "[download]  42.5% of   18.40MiB at    3.21MiB/s ETA 00:04",
        )
        .unwrap();
        assert!((p.fraction - 0.425).abs() < 1e-4);
        assert_eq!(p.speed.as_deref(), Some("3.21MiB/s"));
        assert_eq!(p.eta.as_deref(), Some("ETA 00:04"));

        let m = parse_ytdlp_progress_line("[Merger] Merging formats into \"/tmp/clip.mp4\"").unwrap();
        assert!((m.fraction - 0.99).abs() < 1e-4);
        assert_eq!(m.stage, "Merging streams...");
        assert_eq!(m.filename.as_deref(), Some("clip.mp4"));

        let d = parse_ytdlp_progress_line("[download] Destination: /tmp/Vikinger.f13156.mp4").unwrap();
        assert_eq!(d.filename.as_deref(), Some("Vikinger.f13156.mp4"));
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

        let opts = DownloadRequestOptions {
            section: Some(amc_core::DownloadSection {
                start_secs: Some(30.0),
                end_secs: Some(95.5),
            }),
            live_from_start: true,
            ..Default::default()
        };
        let sec_args = build_ytdlp_args_with_options(
            "https://example.com/watch?v=1",
            Path::new("/tmp/dl"),
            YtDlpQuality::Best,
            YtDlpCookieSource::None,
            None,
            &opts,
        );
        let idx_sec = sec_args
            .iter()
            .position(|a| a == "--download-sections")
            .expect("--download-sections present");
        assert_eq!(sec_args[idx_sec + 1], "*00:00:30-00:01:35.500");
        assert!(sec_args.contains(&"--live-from-start".to_string()));
        assert_eq!(
            sec_args[sec_args.len() - 2..],
            ["--".to_string(), "https://example.com/watch?v=1".to_string()]
        );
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
            "release_timestamp": 1790000000,
            "thumbnail": "https://img.example.com/thumb.webp"
        }"#;
        let parsed = parse_ytdlp_inspect_json("https://youtube.com/watch?v=abc", single).unwrap();
        assert!(!parsed.is_playlist);
        assert_eq!(parsed.title, "Camera Test 4K");
        assert_eq!(parsed.resolution.as_deref(), Some("3840x2160"));
        assert!(parsed.is_upcoming_or_live());
        assert_eq!(parsed.release_timestamp_utc, Some(1790000000));
        assert_eq!(
            parsed.thumbnail.as_deref(),
            Some("https://img.example.com/thumb.webp")
        );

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
        assert!(pl.entries[0].unavailability.is_none());

        // Playlist unavailability detection + extended yt-dlp args (cookie profile, filename restriction, force overwrite)
        let unavail_pl = r#"{
            "_type": "playlist",
            "title": "Mixed",
            "entries": [
                { "title": "[Private video]", "url": "p1" },
                { "title": "[Deleted video]", "url": "d1" },
                { "title": "Members Stream", "url": "m1", "availability": "subscriber_only" }
            ]
        }"#;
        let parsed_u =
            parse_ytdlp_inspect_json("https://youtube.com/playlist?list=2", unavail_pl).unwrap();
        assert_eq!(
            parsed_u.entries[0].unavailability,
            Some(PlaylistEntryUnavailability::Private)
        );
        assert_eq!(
            parsed_u.entries[1].unavailability,
            Some(PlaylistEntryUnavailability::Deleted)
        );
        assert_eq!(
            parsed_u.entries[2].unavailability,
            Some(PlaylistEntryUnavailability::MembersOnly)
        );

        let ext_opts = DownloadRequestOptions {
            force_overwrite: true,
            filename_restriction: amc_core::YtDlpFilenameRestrictionMode::AsciiOnly,
            cookie_profile: Some("Profile 2".into()),
            deno_path: Some(PathBuf::from("/opt/deno/bin/deno")),
            growing_file_recording: true,
            ..Default::default()
        };
        let ext_args = build_ytdlp_args_with_options(
            "https://example.com/watch?v=2",
            Path::new("/tmp/dl"),
            YtDlpQuality::Best,
            YtDlpCookieSource::Chrome,
            None,
            &ext_opts,
        );
        assert!(ext_args.contains(&"--force-overwrites".to_string()));
        assert!(ext_args.contains(&"--restrict-filenames".to_string()));
        assert!(ext_args.contains(&"chrome:Profile 2".to_string()));
        assert!(!ext_args.contains(&"--no-part".to_string()));
        assert!(!ext_args.contains(&"--growing-file".to_string()));
        assert!(ext_args
            .windows(2)
            .any(|w| w[0] == "--js-runtimes" && w[1] == "deno:/opt/deno/bin/deno"));
        let live_args = build_ytdlp_args_with_options(
            "https://example.com/watch?v=3",
            Path::new("/tmp/dl"),
            YtDlpQuality::Best,
            YtDlpCookieSource::None,
            None,
            &DownloadRequestOptions {
                live_from_start: true,
                ..Default::default()
            },
        );
        assert!(live_args.contains(&"--live-from-start".to_string()));
        assert!(live_args.contains(&"--no-part".to_string()));
    }
}

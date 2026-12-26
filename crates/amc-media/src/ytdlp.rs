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
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread;
use thiserror::Error;

static YTDLP_RS_FAILURE_MEMORY: OnceLock<YtDlpEngineFailureMemory> = OnceLock::new();

pub fn ytdlp_rs_failure_memory() -> &'static YtDlpEngineFailureMemory {
    YTDLP_RS_FAILURE_MEMORY.get_or_init(YtDlpEngineFailureMemory::default)
}

const FILEPATH_MARKER: &str = "AMC_FILEPATH:";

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
    }
    if options.growing_file_recording {
        extra.push("--no-part".into());
    }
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
    let args = build_ytdlp_args_with_options(
        clean_url,
        download_dir,
        quality,
        cookie_source,
        ffmpeg_path,
        options,
    );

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

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let (finished_flag, watchdog) =
        crate::converter::spawn_cancel_watchdog_pgroup(child.id(), Arc::clone(&cancel));

    let mut output_path: Option<PathBuf> = None;
    let mut seen_paths: Vec<String> = Vec::new();
    if let Some(out) = stdout {
        let mut reader = BufReader::new(out);
        let mut raw_line = Vec::new();
        loop {
            raw_line.clear();
            match reader.read_until(b'\n', &mut raw_line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            // If cancelled, keep draining stdout to EOF so yt-dlp does not hit SIGPIPE/EPIPE
            // while the cancel watchdog sends SIGTERM and live streams finalize cleanly.
            if cancel.load(Ordering::Relaxed) {
                continue;
            }
            let line = String::from_utf8_lossy(&raw_line);
            let trimmed = line.trim();
            if let Some(fp) = trimmed.strip_prefix(FILEPATH_MARKER) {
                let fp_trimmed = fp.trim();
                if !fp_trimmed.is_empty() {
                    seen_paths.push(fp_trimmed.to_string());
                    output_path = Some(PathBuf::from(fp_trimmed));
                }
                continue;
            }
            if let Some(dest) = trimmed
                .strip_prefix("[download] Destination:")
                .or_else(|| trimmed.strip_prefix("[ExtractAudio] Destination:"))
            {
                let d = dest.trim();
                if !d.is_empty() {
                    seen_paths.push(d.to_string());
                }
            } else if let Some(dest) = trimmed.strip_prefix("[Merger] Merging formats into") {
                let d = dest.trim().trim_matches('"');
                if !d.is_empty() {
                    seen_paths.push(d.to_string());
                }
            }
            if let Some(progress) = parse_ytdlp_progress_line(&line) {
                on_progress(progress);
            }
        }
    }

    // Stop and join watchdog BEFORE reaping child to prevent PID-reuse signals.
    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        if !seen_paths.is_empty() {
            let _ = cleanup_failed_ytdlp_leftovers(download_dir, &seen_paths, &preexisting_inner);
        }
        return Err(YtDlpError::Cancelled);
    }

    if !status.success() {
        if !seen_paths.is_empty() {
            let _ = cleanup_failed_ytdlp_leftovers(download_dir, &seen_paths, &preexisting_inner);
        }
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
    mut on_progress: F,
) -> Result<(PathBuf, YtDlpEngine), YtDlpError>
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

    if decision.engine == YtDlpEngine::YtDlpRs
        && let Some(rs_bin) = ytdlp_rs_path
    {
        let preexisting = snapshot_download_dir(download_dir);
        let mut rs_progress = |mut prog: YtDlpProgress| {
            prog.engine = Some(YtDlpEngine::YtDlpRs);
            on_progress(prog);
        };
        match run_download_with_options_inner(
            rs_bin,
            ffmpeg_path,
            url,
            download_dir,
            quality,
            cookie_source,
            options,
            allow_private_network,
            Arc::clone(&cancel),
            &mut rs_progress,
        ) {
            Ok(path) => return Ok((path, YtDlpEngine::YtDlpRs)),
            Err(YtDlpError::Cancelled) => {
                let _ = cleanup_failed_ytdlp_leftovers(download_dir, &[], &preexisting);
                return Err(YtDlpError::Cancelled);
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
    let preexisting = snapshot_download_dir(download_dir);
    let mut fallback_progress = |mut prog: YtDlpProgress| {
        prog.engine = Some(engine);
        on_progress(prog);
    };
    let path = match run_download_with_options_inner(
        bin,
        ffmpeg_path,
        url,
        download_dir,
        quality,
        cookie_source,
        options,
        allow_private_network,
        cancel,
        &mut fallback_progress,
    ) {
        Ok(path) => path,
        Err(err) => {
            let _ = cleanup_failed_ytdlp_leftovers(download_dir, &[], &preexisting);
            return Err(err);
        }
    };
    Ok((path, engine))
}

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
        assert!(ext_args.contains(&"--no-part".to_string()));
        assert!(ext_args
            .windows(2)
            .any(|w| w[0] == "--js-runtimes" && w[1] == "deno:/opt/deno/bin/deno"));
    }
}

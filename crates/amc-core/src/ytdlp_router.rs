//! Smart `yt-dlp-rs` vs `yt-dlp` engine routing, per-session failure memory, leftover partial
//! stem matching, and `<= 720p` preview stream candidate selection (ported from Swift
//! `YTDLPEngineRouter.swift` and `YTDLPPreviewStream.swift`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Engine Router (YTDLPEngineRouter.swift)
// ---------------------------------------------------------------------------

/// Minimum `yt-dlp-rs` version constants matching upstream compatibility boundaries.
pub const YTDLP_RS_DAILYMOTION_MIN_VERSION: &str = "0.9.0";
pub const YTDLP_RS_LIVE_RECORDING_MIN_VERSION: &str = "0.6.0";
pub const YTDLP_RS_IGNORE_NO_FORMATS_MIN_VERSION: &str = "1.0.0";
pub const YTDLP_RS_AUDIO_NO_FFPROBE_MIN_VERSION: &str = "1.0.0-rc.2";
pub const YTDLP_RS_SESSION_FAILURE_LIMIT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum YtDlpEngine {
    YtDlpRs,
    YtDlp,
}

impl YtDlpEngine {
    pub fn label(self) -> &'static str {
        match self {
            Self::YtDlpRs => "yt-dlp-rs",
            Self::YtDlp => "yt-dlp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct YtDlpDownloadOptions {
    pub section: bool,
    pub audio_only: bool,
    pub live_from_start: bool,
    pub has_ffmpeg: bool,
    pub has_ffprobe: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YtDlpOperation {
    Metadata,
    PlaylistListing,
    PostListing,
    UpcomingStreamInfo,
    Download(YtDlpDownloadOptions),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtDlpEngineDecision {
    pub engine: YtDlpEngine,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YtDlpSite {
    pub id: &'static str,
    pub hosts: &'static [&'static str],
    pub domains: &'static [&'static str],
    pub supports_listing: bool,
    pub minimum_version: Option<&'static str>,
}

pub const SUPPORTED_YTDLP_RS_SITES: &[YtDlpSite] = &[
    YtDlpSite {
        id: "youtube",
        hosts: &["youtu.be"],
        domains: &["youtube.com", "youtube-nocookie.com"],
        supports_listing: true,
        minimum_version: None,
    },
    YtDlpSite {
        id: "instagram",
        hosts: &[],
        domains: &["instagram.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "tiktok",
        hosts: &[],
        domains: &["tiktok.com"],
        supports_listing: true,
        minimum_version: None,
    },
    YtDlpSite {
        id: "twitter",
        hosts: &["t.co"],
        domains: &["x.com", "twitter.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "facebook",
        hosts: &["fb.watch", "www.fb.watch"],
        domains: &["facebook.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "reddit",
        hosts: &["redd.it", "www.redd.it"],
        domains: &["reddit.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "vimeo",
        hosts: &[],
        domains: &["vimeo.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "twitch",
        hosts: &[],
        domains: &["twitch.tv"],
        supports_listing: true,
        minimum_version: None,
    },
    YtDlpSite {
        id: "bluesky",
        hosts: &[],
        domains: &["bsky.app"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "soundcloud",
        hosts: &[],
        domains: &["soundcloud.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "bandcamp",
        hosts: &[],
        domains: &["bandcamp.com"],
        supports_listing: false,
        minimum_version: None,
    },
    YtDlpSite {
        id: "dailymotion",
        hosts: &["dai.ly"],
        domains: &["dailymotion.com"],
        supports_listing: true,
        minimum_version: Some(YTDLP_RS_DAILYMOTION_MIN_VERSION),
    },
];

/// Extracts lowercase `(host, path)` from an `http(s)` URL without external URL crate dependencies.
fn extract_http_host_and_path(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("https://") {
            &trimmed[8..]
        } else if lower.starts_with("http://") {
            &trimmed[7..]
        } else {
            return None;
        }
    };
    let (authority, path_and_query) = match rest.find(['/', '\\', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port.split(']').next()?.trim_start_matches('[')
    } else {
        host_port.split(':').next()?
    };
    let mut host_lower = host.to_ascii_lowercase();
    if host_lower.ends_with('.') {
        host_lower.pop();
    }
    if host_lower.is_empty() {
        return None;
    }
    let path = path_and_query
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_string();
    Some((host_lower, path))
}

fn is_private_ipv4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || (a == 100 && (64..=127).contains(&b)) // RFC 6598 CGNAT
}

/// Parses non-canonical IPv4 literals accepted by POSIX `inet_aton` / Python / curl
/// (e.g. `127.1`, `2130706433`, `0x7f000001`, `0177.0.0.1`).
fn parse_noncanonical_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
    if host.is_empty() {
        return None;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut nums = Vec::with_capacity(parts.len());
    for part in &parts {
        if part.is_empty() {
            return None;
        }
        let val = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            u64::from_str_radix(hex, 16).ok()?
        } else if part.len() > 1 && part.starts_with('0') {
            u64::from_str_radix(&part[1..], 8).ok()?
        } else {
            part.parse::<u64>().ok()?
        };
        nums.push(val);
    }
    let ip_u32: u32 = match nums.as_slice() {
        [a] if *a <= u32::MAX as u64 => *a as u32,
        [a, b] if *a <= 0xff && *b <= 0x00ff_ffff => ((*a as u32) << 24) | (*b as u32),
        [a, b, c] if *a <= 0xff && *b <= 0xff && *c <= 0xffff => {
            ((*a as u32) << 24) | ((*b as u32) << 16) | (*c as u32)
        }
        [a, b, c, d] if *a <= 0xff && *b <= 0xff && *c <= 0xff && *d <= 0xff => {
            ((*a as u32) << 24) | ((*b as u32) << 16) | ((*c as u32) << 8) | (*d as u32)
        }
        _ => return None,
    };
    Some(std::net::Ipv4Addr::from(ip_u32))
}

/// Returns `true` when `url` targets a loopback, private LAN, link-local, or `.local` host.
/// Used to guard against accidental SSRF/LAN downloads unless `allow_private_network` is enabled
/// (ported from Swift 4.8 `Allow private network downloads`).
pub fn is_private_or_local_url(url: &str) -> bool {
    let Some((host, _)) = extract_http_host_and_path(url) else {
        return false;
    };
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".lan")
    {
        return true;
    }
    // Strip IPv6 zone identifier (e.g. `fe80::1%25eth0` or `fe80::1%eth0`) before parsing.
    let host_no_zone = host.split('%').next().unwrap_or(&host);
    if let Ok(ip) = host_no_zone.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => is_private_ipv4(v4),
            std::net::IpAddr::V6(v6) => {
                let segs = v6.segments();
                let seg0 = segs[0];
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 unique local
                    || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 link-local
                    || v6.to_ipv4_mapped().is_some_and(is_private_ipv4)
                    || (segs[0..6] == [0, 0, 0, 0, 0, 0]
                        && (segs[6] != 0 || segs[7] > 1)
                        && is_private_ipv4(std::net::Ipv4Addr::new(
                            (segs[6] >> 8) as u8,
                            segs[6] as u8,
                            (segs[7] >> 8) as u8,
                            segs[7] as u8,
                        )))
                    || (segs[0] == 0x0064
                        && segs[1] == 0xff9b
                        && segs[2..6] == [0, 0, 0, 0]
                        && is_private_ipv4(std::net::Ipv4Addr::new(
                            (segs[6] >> 8) as u8,
                            segs[6] as u8,
                            (segs[7] >> 8) as u8,
                            segs[7] as u8,
                        )))
            }
        };
    }
    if let Some(v4) = parse_noncanonical_ipv4(host_no_zone) {
        return is_private_ipv4(v4);
    }
    false
}

/// Returns the supported `yt-dlp-rs` site matching `url` on exact host or subdomain label boundaries.
pub fn site_for_url(url: &str) -> Option<&'static YtDlpSite> {
    let (host, _) = extract_http_host_and_path(url)?;
    SUPPORTED_YTDLP_RS_SITES.iter().find(|site| {
        site.hosts.contains(&host.as_str())
            || site.domains.iter().any(|domain| {
                host == *domain
                    || (host.len() > domain.len()
                        && host.ends_with(domain)
                        && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
            })
    })
}

/// Compares semantic versions with optional pre-release suffixes (e.g. `1.0.0-rc.2 < 1.0.0`).
pub fn version_is_at_least(minimum: &str, actual: Option<&str>) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    let (Some(min_v), Some(act_v)) = (parse_semver(minimum), parse_semver(actual)) else {
        return false;
    };
    act_v >= min_v
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    nums: Vec<u64>,
    prerelease: Option<Vec<PreIdent>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreIdent {
    Num(u64),
    Text(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Text(_)) => std::cmp::Ordering::Less,
            (Self::Text(_), Self::Num(_)) => std::cmp::Ordering::Greater,
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let len = self.nums.len().max(other.nums.len());
        for i in 0..len {
            let a = self.nums.get(i).copied().unwrap_or(0);
            let b = other.nums.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                std::cmp::Ordering::Equal => continue,
                ord => return ord,
            }
        }
        match (&self.prerelease, &other.prerelease) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(raw: &str) -> Option<ParsedVersion> {
    // Extract first version-like token from strings such as "yt-dlp-rs 1.0.0-rc.2"
    let token = raw
        .split_whitespace()
        .find(|t| t.trim_start_matches('v').chars().next().is_some_and(|c| c.is_ascii_digit()))?
        .trim_start_matches('v');
    let (core, pre) = match token.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (token, None),
    };
    let nums: Option<Vec<u64>> = core.split('.').map(|p| p.parse::<u64>().ok()).collect();
    let nums = nums?;
    if nums.is_empty() {
        return None;
    }
    let prerelease = pre.map(|p| {
        p.split('.')
            .map(|id| match id.parse::<u64>() {
                Ok(n) => PreIdent::Num(n),
                Err(_) => PreIdent::Text(id.to_ascii_lowercase()),
            })
            .collect()
    });
    Some(ParsedVersion { nums, prerelease })
}

fn is_instagram_post(url: &str) -> bool {
    extract_http_host_and_path(url)
        .map(|(_, path)| path.split('/').find(|s| !s.is_empty()) == Some("p"))
        .unwrap_or(false)
}

/// Decides whether an operation should run via native `yt-dlp-rs` or upstream `yt-dlp`.
pub fn decide_ytdlp_engine(
    url: &str,
    operation: YtDlpOperation,
    rs_available: bool,
    rs_version: Option<&str>,
    rs_skipped_for_site: bool,
) -> YtDlpEngineDecision {
    let ytdlp = |reason: String| YtDlpEngineDecision {
        engine: YtDlpEngine::YtDlp,
        reason,
    };

    if !rs_available {
        return ytdlp("yt-dlp-rs is disabled or unavailable".into());
    }
    let Some(site) = site_for_url(url) else {
        return ytdlp("site is not on the yt-dlp-rs supported list".into());
    };
    if rs_skipped_for_site {
        return ytdlp(format!(
            "yt-dlp-rs failed {YTDLP_RS_SESSION_FAILURE_LIMIT}+ times for {} this session",
            site.id
        ));
    }
    if let Some(min_ver) = site.minimum_version
        && !version_is_at_least(min_ver, rs_version)
    {
        return ytdlp(format!("{} needs yt-dlp-rs {min_ver}+", site.id));
    }
    if site.id == "instagram"
        && is_instagram_post(url)
        && !version_is_at_least(YTDLP_RS_IGNORE_NO_FORMATS_MIN_VERSION, rs_version)
    {
        return ytdlp(format!(
            "Instagram posts need yt-dlp-rs {YTDLP_RS_IGNORE_NO_FORMATS_MIN_VERSION}+"
        ));
    }

    match operation {
        YtDlpOperation::Metadata => {}
        YtDlpOperation::PlaylistListing => {
            if !site.supports_listing {
                return ytdlp(format!("listings are not ported for {}", site.id));
            }
        }
        YtDlpOperation::PostListing => {
            if site.id != "twitter" && site.id != "instagram" {
                return ytdlp(format!("post listing is not ported for {}", site.id));
            }
        }
        YtDlpOperation::UpcomingStreamInfo => {
            if !version_is_at_least(YTDLP_RS_IGNORE_NO_FORMATS_MIN_VERSION, rs_version) {
                return ytdlp(format!(
                    "upcoming streams need yt-dlp-rs {YTDLP_RS_IGNORE_NO_FORMATS_MIN_VERSION}+"
                ));
            }
        }
        YtDlpOperation::Download(opts) => {
            if opts.live_from_start
                && !version_is_at_least(YTDLP_RS_LIVE_RECORDING_MIN_VERSION, rs_version)
            {
                return ytdlp(format!(
                    "--live-from-start needs yt-dlp-rs {YTDLP_RS_LIVE_RECORDING_MIN_VERSION}+"
                ));
            }
            if !opts.has_ffmpeg {
                return ytdlp("no ffmpeg available for merging and metadata".into());
            }
            if opts.audio_only
                && !opts.has_ffprobe
                && !version_is_at_least(YTDLP_RS_AUDIO_NO_FFPROBE_MIN_VERSION, rs_version)
            {
                return ytdlp(format!(
                    "audio extraction needs ffprobe before yt-dlp-rs {YTDLP_RS_AUDIO_NO_FFPROBE_MIN_VERSION}"
                ));
            }
        }
    }

    YtDlpEngineDecision {
        engine: YtDlpEngine::YtDlpRs,
        reason: format!("{} is supported by yt-dlp-rs", site.id),
    }
}

/// How long before an announced stream start a waiting download keeps the system awake.
pub const STREAM_WAIT_KEEP_AWAKE_LEAD_SECS: u64 = 60 * 60;

/// Whether a running download should keep the system from idle-sleeping (Swift
/// `DownloadManager.keepsMacAwake`). Unless the user keeps it awake for the whole wait,
/// waiting for a scheduled stream only does so close to its announced start, or when the
/// start is unknown.
pub fn download_keeps_system_awake(
    waiting_for_stream: bool,
    starts_at_utc: Option<u64>,
    now_utc: u64,
    keep_awake_while_waiting: bool,
) -> bool {
    match starts_at_utc {
        Some(start) if waiting_for_stream && !keep_awake_while_waiting => {
            start.saturating_sub(now_utc) <= STREAM_WAIT_KEEP_AWAKE_LEAD_SECS
        }
        _ => true,
    }
}

/// Thread-safe per-session failure counter so flaky sites fall back cleanly to `yt-dlp`.
#[derive(Debug)]
pub struct YtDlpEngineFailureMemory {
    limit: usize,
    inner: Mutex<FailureMemoryState>,
}

#[derive(Debug, Default)]
struct FailureMemoryState {
    disabled: bool,
    failures: HashMap<&'static str, usize>,
}

impl Default for YtDlpEngineFailureMemory {
    fn default() -> Self {
        Self::new(YTDLP_RS_SESSION_FAILURE_LIMIT)
    }
}

impl YtDlpEngineFailureMemory {
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            inner: Mutex::new(FailureMemoryState::default()),
        }
    }

    pub fn disable_for_session(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.disabled = true;
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.inner.lock().map(|g| g.disabled).unwrap_or(false)
    }

    pub fn is_skipped(&self, url: &str) -> bool {
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        if g.disabled {
            return true;
        }
        let Some(site) = site_for_url(url) else {
            return false;
        };
        g.failures.get(site.id).copied().unwrap_or(0) >= self.limit
    }

    pub fn record_failure(&self, url: &str) -> usize {
        let Some(site) = site_for_url(url) else {
            return 0;
        };
        let Ok(mut g) = self.inner.lock() else {
            return 0;
        };
        let entry = g.failures.entry(site.id).or_insert(0);
        *entry += 1;
        *entry
    }
}

/// Normalizes a reported yt-dlp destination filename to its base stem for leftover cleanup:
/// `"Title.f137.mp4.part"` -> `"Title"`, `"Title.mp4"` -> `"Title"`.
pub fn ytdlp_leftover_stem(file_name: &str) -> String {
    let mut name = file_name;
    while let Some(stripped) = name.strip_suffix(".part") {
        name = stripped;
    }
    if let Some((stem, _ext)) = name.rsplit_once('.')
        && !stem.is_empty()
    {
        name = stem;
    }
    if let Some((before_fmt, fmt_part)) = name.rsplit_once(".f")
        && !fmt_part.is_empty()
        && fmt_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        name = before_fmt;
    }
    name.to_string()
}

// ---------------------------------------------------------------------------
// Preview Stream Selector (YTDLPPreviewStream.swift)
// ---------------------------------------------------------------------------

/// A modest-resolution (`<= 720p`) direct HTTP/HLS preview stream chosen directly from a
/// yt-dlp `-j` metadata probe without making an extra downloader request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YtDlpPreviewStream {
    pub video_url: String,
    /// Separate adaptive audio stream URL when video is video-only; `None` if muxed or silent.
    pub audio_url: Option<String>,
    pub http_headers: BTreeMap<String, String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
}

impl YtDlpPreviewStream {
    pub const MAXIMUM_HEIGHT: u32 = 720;

    /// Picks the single best preview stream from yt-dlp JSON metadata, or `None` if unplayable.
    pub fn select_from_metadata(json: &Value) -> Option<Self> {
        Self::candidates_from_metadata(json, 1).into_iter().next()
    }

    /// Returns up to `limit` preview stream candidates ordered by preference with codec/protocol
    /// family diversity so players can fall back on HTTP 403 without re-probing.
    pub fn candidates_from_metadata(json: &Value, limit: usize) -> Vec<Self> {
        if limit == 0 {
            return Vec::new();
        }
        let mut formats: Vec<PreviewFormat> = json
            .get("formats")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(PreviewFormat::from_json).collect())
            .unwrap_or_default();
        if formats.is_empty()
            && let Some(single) = PreviewFormat::from_json(json)
        {
            formats.push(single);
        }

        let playable: Vec<PreviewFormat> = formats
            .into_iter()
            .filter(|f| matches!(f.protocol.as_str(), "https" | "http" | "m3u8" | "m3u8_native"))
            .collect();

        let mut muxed: Vec<&PreviewFormat> = playable
            .iter()
            .filter(|f| f.has_video && f.has_audio)
            .collect();
        muxed.sort_by_key(|a| std::cmp::Reverse(a.video_sort_key()));

        let mut video_only: Vec<&PreviewFormat> = playable
            .iter()
            .filter(|f| f.has_video && !f.has_audio)
            .collect();
        video_only.sort_by_key(|a| std::cmp::Reverse(a.video_sort_key()));

        let audio_only = playable
            .iter()
            .filter(|f| !f.has_video && f.has_audio)
            .max_by(|a, b| a.audio_sort_key().cmp(&b.audio_sort_key()));

        let adaptive: Vec<&PreviewFormat> = if audio_only.is_some() {
            video_only.clone()
        } else {
            Vec::new()
        };

        let first = match (muxed.first().copied(), adaptive.first().copied()) {
            (Some(m), Some(v)) => {
                let adaptive_better = m.video_sort_key() < v.video_sort_key()
                    && v.height.unwrap_or(0) > m.height.unwrap_or(0);
                if adaptive_better { v } else { m }
            }
            (Some(m), None) => m,
            (None, Some(v)) => v,
            (None, None) => match video_only.first().copied() {
                Some(silent) => silent,
                None => return Vec::new(),
            },
        };

        let mut remaining: Vec<&PreviewFormat> = muxed
            .into_iter()
            .chain(adaptive)
            .filter(|f| f.url != first.url)
            .collect();
        remaining.sort_by_key(|a| std::cmp::Reverse(a.video_sort_key()));

        let mut chosen: Vec<&PreviewFormat> = vec![first];
        let mut families: HashSet<(u8, u8)> = HashSet::from([first.family()]);
        for fmt in &remaining {
            if chosen.len() >= limit {
                break;
            }
            if families.insert(fmt.family()) {
                chosen.push(*fmt);
            }
        }
        for fmt in &remaining {
            if chosen.len() >= limit {
                break;
            }
            if !chosen.iter().any(|c| c.url == fmt.url) {
                chosen.push(*fmt);
            }
        }

        let fallback_fps = json.get("fps").and_then(Value::as_f64);
        chosen
            .into_iter()
            .take(limit)
            .map(|v| YtDlpPreviewStream {
                video_url: v.url.clone(),
                audio_url: if v.has_audio {
                    None
                } else {
                    audio_only.map(|a| a.url.clone())
                },
                http_headers: v.headers.clone(),
                width: v.width,
                height: v.height,
                frame_rate: v.fps.or(fallback_fps),
            })
            .collect()
    }
}

struct PreviewFormat {
    url: String,
    protocol: String,
    has_video: bool,
    has_audio: bool,
    video_codec: String,
    audio_codec: String,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<f64>,
    bitrate: f64,
    language_preference: i64,
    is_drc: bool,
    headers: BTreeMap<String, String>,
}

impl PreviewFormat {
    fn from_json(v: &Value) -> Option<Self> {
        let url = v.get("url").and_then(Value::as_str)?.trim();
        let lower_url = url.to_ascii_lowercase();
        let scheme = if lower_url.starts_with("https://") {
            "https"
        } else if lower_url.starts_with("http://") {
            "http"
        } else {
            return None;
        };
        let protocol = v
            .get("protocol")
            .and_then(Value::as_str)
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| scheme.to_string());
        let vcodec = v
            .get("vcodec")
            .and_then(Value::as_str)
            .map(|s| s.to_ascii_lowercase());
        let acodec = v
            .get("acodec")
            .and_then(Value::as_str)
            .map(|s| s.to_ascii_lowercase());
        let width = v.get("width").and_then(Value::as_u64).map(|n| n as u32);
        let height = v.get("height").and_then(Value::as_u64).map(|n| n as u32);
        let has_video = match vcodec.as_deref() {
            Some(c) => c != "none",
            None => height.is_some() || width.is_some(),
        };
        let has_audio = match acodec.as_deref() {
            Some(c) => c != "none",
            None => vcodec.is_none() && has_video,
        };
        if !has_video && !has_audio {
            return None;
        }
        let fps = v.get("fps").and_then(Value::as_f64);
        let bitrate = v
            .get("tbr")
            .or_else(|| v.get("abr"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let language_preference = v
            .get("language_preference")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let is_drc = v
            .get("format_id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.ends_with("-drc"));
        let mut headers = BTreeMap::new();
        if let Some(map) = v.get("http_headers").and_then(Value::as_object) {
            for (k, val) in map {
                if let Some(s) = val.as_str() {
                    headers.insert(k.clone(), s.to_string());
                }
            }
        }
        Some(Self {
            url: url.to_string(),
            protocol,
            has_video,
            has_audio,
            video_codec: vcodec.unwrap_or_default(),
            audio_codec: acodec.unwrap_or_default(),
            width,
            height,
            fps,
            bitrate,
            language_preference,
            is_drc,
            headers,
        })
    }

    fn codec_rank(&self) -> u8 {
        if self.video_codec.starts_with("avc") || self.video_codec.starts_with("h264") {
            3
        } else if self.video_codec.starts_with("hev")
            || self.video_codec.starts_with("hvc")
            || self.video_codec.starts_with("h265")
        {
            2
        } else if self.video_codec.starts_with("vp9") || self.video_codec.starts_with("vp09") {
            1
        } else {
            0
        }
    }

    fn protocol_rank(&self) -> u8 {
        if self.protocol.starts_with("http") {
            1
        } else {
            0
        }
    }

    fn family(&self) -> (u8, u8) {
        (self.codec_rank(), self.protocol_rank())
    }

    fn height_rank(&self) -> i32 {
        match self.height {
            Some(h) if h <= YtDlpPreviewStream::MAXIMUM_HEIGHT => 10_000 + h as i32,
            Some(h) => 10_000 - h as i32,
            None => 0,
        }
    }

    fn video_sort_key(&self) -> (i32, u8, u8, i64) {
        let neg_br = -(self.bitrate * 100.0).round() as i64;
        (self.height_rank(), self.codec_rank(), self.protocol_rank(), neg_br)
    }

    fn audio_sort_key(&self) -> (i64, u8, u8, u8, i64) {
        let aac_rank = u8::from(self.audio_codec.starts_with("mp4a"));
        let non_drc = u8::from(!self.is_drc);
        let dist_128 = -((self.bitrate - 128.0).abs() * 100.0).round() as i64;
        (
            self.language_preference,
            aac_rank,
            non_drc,
            self.protocol_rank(),
            dist_128,
        )
    }
}

// ── Instagram carousel / X multi-video post selection ──────────────────────────────────

/// Host, path and query of an http(s) URL (fragment dropped).
fn split_http_url(url: &str) -> Option<(String, &str, Option<&str>)> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path_query) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let host = authority.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    let (path, query) = match path_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_query, None),
    };
    Some((host, path, query))
}

fn query_value<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| match pair.split_once('=') {
        Some((k, v)) if k == name => Some(v),
        None if pair == name => Some(""),
        _ => None,
    })
}

/// `url` without the `name` query parameter (and without a fragment).
fn without_query_param(url: &str, name: &str) -> String {
    let url = url.trim();
    let url = url.split('#').next().unwrap_or(url);
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty() && *pair != name && !pair.starts_with(&format!("{name}=")))
        .collect();
    if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    }
}

fn with_query_param(url: &str, name: &str, value: &str) -> String {
    let base = without_query_param(url, name);
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{name}={value}")
}

/// Instagram `/p/<id>` post URL (Swift `InstagramCarouselSelection.isPostURL`).
pub fn is_instagram_post_url(url: &str) -> bool {
    let Some((host, path, _)) = split_http_url(url) else {
        return false;
    };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    matches!(host.as_str(), "instagram.com" | "www.instagram.com") && parts.len() == 2 && parts[0] == "p"
}

/// Query parameter that keeps the chosen X video across retries and schedules.
pub const TWITTER_VIDEO_INDEX_QUERY: &str = "amc_video_index";

/// Twitter/X status URL, optionally ending in `/video/N` or `/photo/N` (Swift
/// `TwitterPostSelection.isPostURL`).
pub fn is_twitter_post_url(url: &str) -> bool {
    let Some((host, path, _)) = split_http_url(url) else {
        return false;
    };
    const HOSTS: [&str; 8] = [
        "twitter.com",
        "www.twitter.com",
        "m.twitter.com",
        "mobile.twitter.com",
        "x.com",
        "www.x.com",
        "m.x.com",
        "mobile.x.com",
    ];
    if !HOSTS.contains(&host.as_str()) {
        return false;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let id_pos = if parts.len() >= 4 && parts[0] == "i" && parts[1] == "web" && parts[2] == "status" {
        3
    } else if parts.len() >= 3 && parts[1] == "status" {
        2
    } else if parts.len() >= 2 && parts[0] == "statuses" {
        1
    } else {
        return false;
    };
    if !parts[id_pos].bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let suffix = &parts[id_pos + 1..];
    suffix.is_empty()
        || (suffix.len() == 2
            && matches!(suffix[0], "video" | "photo")
            && suffix[1].parse::<usize>().is_ok_and(|n| n > 0))
}

/// Whether an X URL already names one attachment (`/video/N`, `/photo/N`).
pub fn twitter_has_attachment_index(url: &str) -> bool {
    let Some((_, path, _)) = split_http_url(url) else {
        return false;
    };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    parts.len() >= 2 && matches!(parts[parts.len() - 2], "video" | "photo")
}

/// The video chosen for an X post (1 when none was chosen).
pub fn twitter_selected_index(url: &str) -> Result<usize, String> {
    let query = split_http_url(url).and_then(|(_, _, q)| q);
    match query_value(query, TWITTER_VIDEO_INDEX_QUERY) {
        None => Ok(1),
        Some(v) => v
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| "The selected Twitter/X video number is invalid.".to_string()),
    }
}

/// The X URL yt-dlp should see, without the app's own selection parameter.
pub fn twitter_source_url(url: &str) -> String {
    without_query_param(url, TWITTER_VIDEO_INDEX_QUERY)
}

/// Whether the URL is a multi-video post that needs a video picker (Swift
/// `URLInputOverlay.needsPostPicker`).
pub fn post_needs_picker(url: &str) -> bool {
    if is_instagram_post_url(url) {
        let query = split_http_url(url).and_then(|(_, _, q)| q);
        return query_value(query, "img_index").is_none();
    }
    is_twitter_post_url(url)
        && !twitter_has_attachment_index(url)
        && query_value(split_http_url(url).and_then(|(_, _, q)| q), TWITTER_VIDEO_INDEX_QUERY)
            .is_none()
}

/// One downloadable video in an Instagram carousel or X post (Swift `PostDownloadVideo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostVideo {
    /// Slide (Instagram) or video (X) number, 1-based.
    pub index: usize,
    /// URL that downloads just this video.
    pub url: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
}

/// An entry with formats, or a flat entry whose URL yt-dlp resolves at download time.
fn post_entry_has_video(entry: &Value) -> bool {
    match entry.get("formats").and_then(Value::as_array) {
        Some(formats) => !formats.is_empty(),
        None => entry.get("url").and_then(Value::as_str).is_some(),
    }
}

/// Instagram's GraphQL extractor skips photos but keeps their position in "Video N" titles;
/// `playlist_index` then counts videos, not slides.
fn instagram_original_index(entry: &Value, offset: usize) -> usize {
    if let Some(n) = entry
        .get("title")
        .and_then(Value::as_str)
        .and_then(|t| t.strip_prefix("Video "))
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| *n > 0)
    {
        return n;
    }
    entry
        .get("playlist_index")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(offset + 1)
}

/// Videos of a post from its `--flat-playlist -J` probe (Swift
/// `InstagramCarouselSelection.videos` / `TwitterPostSelection.videos`).
pub fn post_videos_from_json(json: &Value, url: &str) -> Vec<PostVideo> {
    let single = [json.clone()];
    let entries: &[Value] = json
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&single);
    let twitter = is_twitter_post_url(url);
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| post_entry_has_video(e))
        .map(|(offset, entry)| {
            let index = if twitter {
                entry
                    .get("playlist_index")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                    .unwrap_or(offset + 1)
            } else {
                instagram_original_index(entry, offset)
            };
            let entry_url = if twitter {
                with_query_param(&twitter_source_url(url), TWITTER_VIDEO_INDEX_QUERY, &index.to_string())
            } else {
                with_query_param(url, "img_index", &index.to_string())
            };
            let thumbnail_url = entry
                .get("thumbnail")
                .and_then(Value::as_str)
                .or_else(|| {
                    entry
                        .get("thumbnails")
                        .and_then(Value::as_array)
                        .and_then(|t| t.last())
                        .and_then(|t| t.get("url"))
                        .and_then(Value::as_str)
                })
                .map(str::to_string);
            PostVideo {
                index,
                url: entry_url,
                title: entry
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Video")
                    .to_string(),
                thumbnail_url,
            }
        })
        .collect()
}

/// `--playlist-items` for the Instagram slide an `img_index` URL asks for, or the first
/// video without one; `None` for a single-video post (Swift
/// `InstagramCarouselSelection.select`).
pub fn instagram_playlist_index(json: &Value, url: &str) -> Result<Option<usize>, String> {
    let query = split_http_url(url).and_then(|(_, _, q)| q);
    let requested = match query_value(query, "img_index") {
        None => None,
        Some(v) => Some(
            v.parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| "Instagram slide index must be a positive number.".to_string())?,
        ),
    };
    let Some(entries) = json.get("entries").and_then(Value::as_array) else {
        return if requested.is_none_or(|n| n == 1) {
            Ok(None)
        } else {
            Err("The selected Instagram slide was not found.".to_string())
        };
    };
    for (offset, entry) in entries.iter().enumerate() {
        if let Some(n) = requested {
            if instagram_original_index(entry, offset) != n {
                continue;
            }
            if !post_entry_has_video(entry) {
                return Err(format!("Instagram slide {n} is a photo, not a video."));
            }
        } else if !post_entry_has_video(entry) {
            continue;
        }
        let index = entry
            .get("playlist_index")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(offset + 1);
        return Ok(Some(index));
    }
    Err(if requested.is_none() {
        "This Instagram post contains no downloadable videos.".to_string()
    } else {
        "The selected Instagram slide was not found or is not a video.".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_download_keeps_awake_only_near_announced_start() {
        let now = 1_000_000;
        // Actively downloading, or start unknown: always awake.
        assert!(download_keeps_system_awake(false, Some(now + 86_400), now, false));
        assert!(download_keeps_system_awake(true, None, now, false));
        // Waiting far from the start lets the system sleep until an hour before it.
        assert!(!download_keeps_system_awake(true, Some(now + 7200), now, false));
        assert!(download_keeps_system_awake(true, Some(now + 3600), now, false));
        assert!(download_keeps_system_awake(true, Some(now - 60), now, false));
        // "Keep awake while waiting" holds it for the whole wait.
        assert!(download_keeps_system_awake(true, Some(now + 7200), now, true));
    }

    #[test]
    fn routes_supported_sites_respecting_boundaries_versions_and_operations() {
        assert_eq!(site_for_url("https://youtu.be/abc").unwrap().id, "youtube");
        assert_eq!(
            site_for_url("https://music.youtube.com/watch?v=1").unwrap().id,
            "youtube"
        );
        assert!(site_for_url("https://notyoutube.com/watch?v=1").is_none());

        let d = decide_ytdlp_engine(
            "https://www.youtube.com/watch?v=abc",
            YtDlpOperation::Metadata,
            true,
            Some("1.0.0"),
            false,
        );
        assert_eq!(d.engine, YtDlpEngine::YtDlpRs);

        // Dailymotion requires 0.9.0+
        let dm_old = decide_ytdlp_engine(
            "https://www.dailymotion.com/video/x1",
            YtDlpOperation::Metadata,
            true,
            Some("0.8.5"),
            false,
        );
        assert_eq!(dm_old.engine, YtDlpEngine::YtDlp);

        // Instagram /p/ carousel requires 1.0.0+
        let ig_old = decide_ytdlp_engine(
            "https://www.instagram.com/p/ABC/",
            YtDlpOperation::Metadata,
            true,
            Some("1.0.0-rc.2"),
            false,
        );
        assert_eq!(ig_old.engine, YtDlpEngine::YtDlp);
        let ig_new = decide_ytdlp_engine(
            "https://www.instagram.com/p/ABC/",
            YtDlpOperation::Metadata,
            true,
            Some("1.0.0"),
            false,
        );
        assert_eq!(ig_new.engine, YtDlpEngine::YtDlpRs);

        // Vimeo does not support playlist listing in yt-dlp-rs
        let vimeo_pl = decide_ytdlp_engine(
            "https://vimeo.com/channels/staffpicks",
            YtDlpOperation::PlaylistListing,
            true,
            Some("1.0.0"),
            false,
        );
        assert_eq!(vimeo_pl.engine, YtDlpEngine::YtDlp);

        // Failure memory trips after 2 failures for the same site
        let mem = YtDlpEngineFailureMemory::default();
        assert!(!mem.is_skipped("https://youtu.be/1"));
        mem.record_failure("https://youtu.be/1");
        assert!(!mem.is_skipped("https://www.youtube.com/watch?v=2"));
        mem.record_failure("https://www.youtube.com/watch?v=2");
        assert!(mem.is_skipped("https://youtu.be/3"));
        assert!(!mem.is_skipped("https://vimeo.com/123"));

        assert_eq!(ytdlp_leftover_stem("My Clip.f137.mp4.part"), "My Clip");
        assert_eq!(ytdlp_leftover_stem("My Clip.mp4"), "My Clip");
    }

    #[test]
    fn selects_best_720p_preview_stream_with_diverse_fallbacks() {
        let json: Value = serde_json::json!({
            "fps": 30.0,
            "formats": [
                {
                    "url": "https://cdn.example/1080_av1.mp4",
                    "protocol": "https",
                    "vcodec": "av01.0.08M",
                    "acodec": "none",
                    "width": 1920,
                    "height": 1080,
                    "tbr": 3500.0
                },
                {
                    "url": "https://cdn.example/720_h264.mp4",
                    "protocol": "https",
                    "vcodec": "avc1.64001F",
                    "acodec": "none",
                    "width": 1280,
                    "height": 720,
                    "tbr": 1800.0
                },
                {
                    "url": "https://cdn.example/720_vp9.webm",
                    "protocol": "https",
                    "vcodec": "vp09.00.31",
                    "acodec": "none",
                    "width": 1280,
                    "height": 720,
                    "tbr": 1400.0
                },
                {
                    "url": "https://cdn.example/360_muxed.mp4",
                    "protocol": "https",
                    "vcodec": "avc1.42001E",
                    "acodec": "mp4a.40.2",
                    "width": 640,
                    "height": 360,
                    "tbr": 600.0
                },
                {
                    "url": "https://cdn.example/audio_aac.m4a",
                    "protocol": "https",
                    "vcodec": "none",
                    "acodec": "mp4a.40.2",
                    "abr": 128.0
                }
            ]
        });

        let cands = YtDlpPreviewStream::candidates_from_metadata(&json, 3);
        assert_eq!(cands.len(), 3);
        // Adaptive 720p H.264 + AAC beats 360p muxed and 1080p AV1
        assert_eq!(cands[0].video_url, "https://cdn.example/720_h264.mp4");
        assert_eq!(
            cands[0].audio_url.as_deref(),
            Some("https://cdn.example/audio_aac.m4a")
        );
        assert_eq!(cands[0].height, Some(720));
        // Second candidate picks a distinct codec family (VP9) for HTTP 403 resilience
        assert_eq!(cands[1].video_url, "https://cdn.example/720_vp9.webm");
    }

    #[test]
    fn detects_private_and_local_network_urls() {
        assert!(is_private_or_local_url("http://localhost:8096/video.mp4"));
        assert!(is_private_or_local_url("http://127.0.0.1/stream"));
        assert!(is_private_or_local_url("http://192.168.1.50:32400/media"));
        assert!(is_private_or_local_url("http://10.0.0.5/clip"));
        assert!(is_private_or_local_url("http://172.16.4.2/clip"));
        assert!(is_private_or_local_url("http://169.254.169.254/latest/meta-data"));
        assert!(is_private_or_local_url("http://[::1]:8080/live"));
        assert!(is_private_or_local_url("http://nas.local/movies/test.mkv"));
        assert!(!is_private_or_local_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(!is_private_or_local_url("https://vimeo.com/123456"));

        // Non-canonical IPv4 and IPv6 SSRF bypass forms must also be caught
        assert!(is_private_or_local_url("http://127.1/stream"));
        assert!(is_private_or_local_url("http://2130706433/stream"));
        assert!(is_private_or_local_url("http://0x7f000001/stream"));
        assert!(is_private_or_local_url("http://0177.0.0.1/stream"));
        assert!(is_private_or_local_url("http://[fe80::1%25eth0]/stream"));
        assert!(is_private_or_local_url("http://[::ffff:127.0.0.1]/stream"));
        assert!(is_private_or_local_url("http://[::127.0.0.1]/stream"));
        assert!(is_private_or_local_url("http://[64:ff9b::10.0.0.1]/stream"));
        assert!(is_private_or_local_url("http://127.0.0.1\\@youtube.com/watch?v=1"));
        assert!(!is_private_or_local_url("http://8.8.8.8/public"));
    }

    #[test]
    fn recognises_instagram_and_twitter_posts() {
        assert!(is_instagram_post_url("https://www.instagram.com/p/ABC123/"));
        assert!(!is_instagram_post_url("https://www.instagram.com/reel/ABC123/"));
        assert!(post_needs_picker("https://instagram.com/p/ABC123"));
        assert!(!post_needs_picker("https://instagram.com/p/ABC123/?img_index=2"));

        assert!(is_twitter_post_url("https://x.com/user/status/123"));
        assert!(is_twitter_post_url("https://twitter.com/i/web/status/123"));
        assert!(is_twitter_post_url("https://x.com/user/status/123/video/2"));
        assert!(!is_twitter_post_url("https://x.com/user/status/12a"));
        assert!(!is_twitter_post_url("https://x.com/user"));
        assert!(twitter_has_attachment_index("https://x.com/user/status/123/video/2"));
        assert!(post_needs_picker("https://x.com/user/status/123?s=20"));
        assert!(!post_needs_picker("https://x.com/user/status/123?amc_video_index=2"));

        let chosen = "https://x.com/user/status/123?s=20&amc_video_index=2";
        assert_eq!(twitter_selected_index(chosen), Ok(2));
        assert_eq!(twitter_selected_index("https://x.com/u/status/1"), Ok(1));
        assert!(twitter_selected_index("https://x.com/u/status/1?amc_video_index=0").is_err());
        assert_eq!(twitter_source_url(chosen), "https://x.com/user/status/123?s=20");
        assert_eq!(
            twitter_source_url("https://x.com/u/status/1?amc_video_index=3"),
            "https://x.com/u/status/1"
        );
    }

    #[test]
    fn lists_post_videos_and_selects_instagram_slides() {
        let url = "https://www.instagram.com/p/ABC/?igsh=x";
        // GraphQL shape: photos skipped, "Video N" keeps the slide number.
        let json: Value = serde_json::json!({
            "entries": [
                {"title": "Video 2", "playlist_index": 1, "formats": [{"url": "a"}], "thumbnail": "t2"},
                {"title": "Video 4", "playlist_index": 2, "formats": [{"url": "b"}]}
            ]
        });
        let videos = post_videos_from_json(&json, url);
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0].index, 2);
        assert_eq!(videos[0].url, "https://www.instagram.com/p/ABC/?igsh=x&img_index=2");
        assert_eq!(videos[0].thumbnail_url.as_deref(), Some("t2"));
        assert_eq!(
            instagram_playlist_index(&json, "https://www.instagram.com/p/ABC/?img_index=4"),
            Ok(Some(2))
        );
        assert!(instagram_playlist_index(&json, "https://www.instagram.com/p/ABC/?img_index=3").is_err());
        // All slides, photos without formats.
        let mixed: Value = serde_json::json!({
            "entries": [{"title": "p", "formats": []}, {"title": "v", "formats": [{"url": "x"}]}]
        });
        assert_eq!(instagram_playlist_index(&mixed, "https://instagram.com/p/A"), Ok(Some(2)));
        assert!(instagram_playlist_index(&mixed, "https://instagram.com/p/A?img_index=1").is_err());
        // X: video ordinal from playlist_index, selection kept in the URL.
        let tweet: Value = serde_json::json!({
            "entries": [{"title": "a", "playlist_index": 1, "url": "u1"}, {"title": "b", "playlist_index": 2, "url": "u2"}]
        });
        let x = post_videos_from_json(&tweet, "https://x.com/u/status/9?s=1");
        assert_eq!(x[1].url, "https://x.com/u/status/9?s=1&amc_video_index=2");
        // A single-video post without entries.
        assert_eq!(instagram_playlist_index(&serde_json::json!({"formats": [1]}), url), Ok(None));
    }
}

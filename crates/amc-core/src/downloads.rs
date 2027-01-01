use crate::history::now_utc_secs;
use crate::settings::{YtDlpFilenameRestrictionMode, YtDlpQuality};
use crate::ytdlp_router::{YtDlpEngine, site_for_url};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const DOWNLOAD_HISTORY_MAX_ITEMS: usize = 200;

/// Time range for downloading a clip/section of a web video via `--download-sections`
/// (ported from Swift `DownloadSection` in `URLInputOverlay.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadSection {
    pub start_secs: Option<f64>,
    pub end_secs: Option<f64>,
}

impl DownloadSection {
    /// Parses a user-entered timestamp (`SS`, `MM:SS`, or `HH:MM:SS(.ms)`) into seconds.
    pub fn parse_timestamp(raw: &str) -> Option<f64> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parts: Vec<&str> = trimmed.split(':').collect();
        let secs = match parts.len() {
            1 => parts[0].parse::<f64>().ok()?,
            2 => {
                let m = parts[0].parse::<f64>().ok()?;
                let s = parts[1].parse::<f64>().ok()?;
                if m < 0.0 || s < 0.0 {
                    return None;
                }
                m * 60.0 + s
            }
            3 => {
                let h = parts[0].parse::<f64>().ok()?;
                let m = parts[1].parse::<f64>().ok()?;
                let s = parts[2].parse::<f64>().ok()?;
                if h < 0.0 || m < 0.0 || s < 0.0 {
                    return None;
                }
                h * 3600.0 + m * 60.0 + s
            }
            _ => return None,
        };
        (secs.is_finite() && secs >= 0.0).then_some(secs)
    }

    /// Parses start/end text fields into a `DownloadSection` (returns `Ok(None)` if both empty).
    pub fn from_text_fields(start_raw: &str, end_raw: &str) -> Result<Option<Self>, String> {
        let start_trimmed = start_raw.trim();
        let end_trimmed = end_raw.trim();
        if start_trimmed.is_empty() && end_trimmed.is_empty() {
            return Ok(None);
        }
        let start_secs = if start_trimmed.is_empty() {
            None
        } else {
            Some(
                Self::parse_timestamp(start_trimmed)
                    .ok_or_else(|| format!("Invalid clip start timestamp `{start_trimmed}` (use MM:SS or seconds)"))?,
            )
        };
        let end_secs = if end_trimmed.is_empty() {
            None
        } else {
            Some(
                Self::parse_timestamp(end_trimmed)
                    .ok_or_else(|| format!("Invalid clip end timestamp `{end_trimmed}` (use MM:SS or seconds)"))?,
            )
        };
        let sec = Self {
            start_secs,
            end_secs,
        };
        sec.validate(None)?;
        Ok(Some(sec))
    }

    pub fn validate(&self, source_duration: Option<f64>) -> Result<(), String> {
        if self.start_secs.is_none() && self.end_secs.is_none() {
            return Err("Enter a clip start and/or end time.".to_string());
        }
        let start = self.start_secs.unwrap_or(0.0);
        if !start.is_finite() || start < 0.0 {
            return Err("Clip start must be >= 0.".to_string());
        }
        if let Some(end) = self.end_secs
            && (!end.is_finite() || end <= start)
        {
            return Err("Clip end time must be after clip start time.".to_string());
        }
        if let Some(dur) = source_duration
            && dur.is_finite()
            && dur > 0.0
            && start >= dur
        {
            return Err("Clip start time exceeds the source video duration.".to_string());
        }
        Ok(())
    }

    /// Returns a padded download section (adding `padding_secs` before start and after end)
    /// so keyframe-aligned downloads still cover the exact requested clip range
    /// (mirrors Swift `DownloadSection.padding`).
    pub fn with_padding(&self, padding_secs: f64) -> Self {
        let pad = padding_secs.max(0.0);
        Self {
            start_secs: self.start_secs.map(|s| (s - pad).max(0.0)),
            end_secs: self.end_secs.map(|e| e + pad),
        }
    }

    /// Computes the `(trim_start, trim_end)` range relative to the padded downloaded file.
    pub fn relative_trim_after_padding(&self, padding_secs: f64) -> (Option<f64>, Option<f64>) {
        let pad = padding_secs.max(0.0);
        let padded_start = self.start_secs.map(|s| (s - pad).max(0.0)).unwrap_or(0.0);
        let trim_start = self.start_secs.map(|s| (s - padded_start).max(0.0)).filter(|&v| v > 0.05);
        let trim_end = self.end_secs.map(|e| (e - padded_start).max(0.1));
        (trim_start, trim_end)
    }

    /// Formats the yt-dlp `--download-sections` argument (`*start-end`, `*start-inf`, or `*0-end`).
    pub fn ytdlp_section_arg(&self) -> Option<String> {
        if self.start_secs.is_none() && self.end_secs.is_none() {
            return None;
        }
        let start = self
            .start_secs
            .map(format_section_time)
            .unwrap_or_else(|| "0".to_string());
        let end = self
            .end_secs
            .map(format_section_time)
            .unwrap_or_else(|| "inf".to_string());
        Some(format!("*{start}-{end}"))
    }

    /// Returns true when downloading the whole video is usually faster than streaming a section
    /// cut through FFmpeg (matching Swift `URLInputOverlay.isWholeDownloadLikelyFaster`).
    pub fn is_whole_download_likely_faster(
        &self,
        source_duration: f64,
        engine: Option<YtDlpEngine>,
        url: &str,
        audio_only: bool,
    ) -> bool {
        if !source_duration.is_finite() || source_duration <= 0.0 {
            return false;
        }
        // yt-dlp-rs fetches only the YouTube DASH/HLS segments covered by the section.
        let fast_yt_section = engine == Some(YtDlpEngine::YtDlpRs)
            && !audio_only
            && site_for_url(url).is_some_and(|s| s.id == "youtube");
        if fast_yt_section {
            return false;
        }
        let start = self.start_secs.unwrap_or(0.0).clamp(0.0, source_duration);
        let end = self
            .end_secs
            .unwrap_or(source_duration)
            .clamp(start, source_duration);
        let clip_dur = (end - start).max(0.0);
        source_duration <= 600.0 || (clip_dur / source_duration) > 0.5
    }
}

fn format_section_time(secs: f64) -> String {
    let clamped = secs.max(0.0);
    let total_ms = (clamped * 1000.0).round() as u64;
    let h = total_ms / 3_600_000;
    let m = (total_ms % 3_600_000) / 60_000;
    let s = (total_ms % 60_000) / 1000;
    let ms = total_ms % 1000;
    if ms > 0 {
        format!("{h:02}:{m:02}:{s:02}.{ms:03}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}

/// Optional per-download modifiers (clip section, live-from-start, overwrite, automation).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DownloadRequestOptions {
    #[serde(default)]
    pub section: Option<DownloadSection>,
    #[serde(default)]
    pub live_from_start: bool,
    #[serde(default)]
    pub force_overwrite: bool,
    #[serde(default)]
    pub filename_restriction: YtDlpFilenameRestrictionMode,
    #[serde(default)]
    pub cookie_profile: Option<String>,
    #[serde(default)]
    pub auto_encode: bool,
    #[serde(default)]
    pub auto_upload: bool,
    /// Optional Deno binary path forwarded to `yt-dlp --js-runtimes deno:<path>`.
    #[serde(default)]
    pub deno_path: Option<PathBuf>,
    /// Record live streams as one growing `.mov` (yt-dlp-rs `--growing-file`) that can be
    /// edited while it is written.
    #[serde(default)]
    pub growing_file_recording: bool,
}

/// Single persisted yt-dlp download history record (matching Swift `DownloadHistoryService.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadHistoryEntry {
    pub id: Uuid,
    pub url: String,
    pub title: String,
    pub quality: YtDlpQuality,
    pub downloaded_at_utc: u64,
    #[serde(default)]
    pub output_path: Option<PathBuf>,
}

impl DownloadHistoryEntry {
    pub fn new(
        url: String,
        title: String,
        quality: YtDlpQuality,
        output_path: Option<PathBuf>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            url,
            title,
            quality,
            downloaded_at_utc: now_utc_secs(),
            output_path,
        }
    }
}

/// Persistent store of completed yt-dlp downloads (most recent first, deduped by URL).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloadHistoryStore {
    pub entries: Vec<DownloadHistoryEntry>,
}

impl DownloadHistoryStore {
    pub fn default_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|d| d.data_local_dir().join("download_history.json"))
    }

    pub fn load_default() -> Self {
        Self::load_default_checked().0
    }

    /// Loads download history while reporting any corrupt-JSON storage error instead of
    /// silently overwriting the unreadable file on disk (Swift `historyStorageWarning`).
    pub fn load_default_checked() -> (Self, Option<String>) {
        let Some(path) = Self::default_path() else {
            return (Self::default(), None);
        };
        if !path.exists() {
            return (Self::default(), None);
        }
        match Self::load_from_path(&path) {
            Ok(store) => (store, None),
            Err(err) => (
                Self::default(),
                Some(format!(
                    "Download history file at {} could not be read ({err}). Reset storage to recover.",
                    path.display()
                )),
            ),
        }
    }

    pub fn load_from_path(path: &Path) -> std::io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    pub fn save_default(&self) -> std::io::Result<()> {
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::settings::atomic_write_string(path, &json)
    }

    /// Inserts an entry at the front, removing any prior entry for the same URL.
    pub fn record(&mut self, entry: DownloadHistoryEntry) {
        self.entries.retain(|e| e.url != entry.url);
        self.entries.insert(0, entry);
        if self.entries.len() > DOWNLOAD_HISTORY_MAX_ITEMS {
            self.entries.truncate(DOWNLOAD_HISTORY_MAX_ITEMS);
        }
    }

    pub fn remove(&mut self, id: Uuid) {
        self.entries.retain(|e| e.id != id);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// A future download scheduled to start at a specific UTC epoch timestamp
/// (matching Swift `ScheduledDownloadService.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduledDownloadItem {
    pub id: Uuid,
    pub url: String,
    pub quality: YtDlpQuality,
    pub scheduled_at_utc: u64,
    #[serde(default)]
    pub options: DownloadRequestOptions,
}

impl ScheduledDownloadItem {
    pub fn new(url: String, quality: YtDlpQuality, delay_secs: u64) -> Self {
        Self::with_options(url, quality, delay_secs, DownloadRequestOptions::default())
    }

    pub fn with_options(
        url: String,
        quality: YtDlpQuality,
        delay_secs: u64,
        options: DownloadRequestOptions,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            url,
            quality,
            scheduled_at_utc: now_utc_secs().saturating_add(delay_secs),
            options,
        }
    }

    pub fn is_due(&self, now_utc: u64) -> bool {
        now_utc >= self.scheduled_at_utc
    }

    pub fn remaining_secs(&self, now_utc: u64) -> u64 {
        self.scheduled_at_utc.saturating_sub(now_utc)
    }

    pub fn countdown_label(&self, now_utc: u64) -> String {
        let rem = self.remaining_secs(now_utc);
        if rem == 0 {
            return "Due now".to_string();
        }
        let h = rem / 3600;
        let m = (rem % 3600) / 60;
        let s = rem % 60;
        if h > 0 {
            format!("in {h}h {m:02}m {s:02}s")
        } else if m > 0 {
            format!("in {m}m {s:02}s")
        } else {
            format!("in {s}s")
        }
    }
}

/// Sorted queue of scheduled downloads with due-item extraction.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduledDownloadQueue {
    pub items: Vec<ScheduledDownloadItem>,
}

impl ScheduledDownloadQueue {
    pub fn default_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|d| d.data_local_dir().join("scheduled_downloads.json"))
    }

    pub fn load_default() -> Self {
        Self::load_default_checked().0
    }

    /// Loads persisted scheduled downloads while reporting any corrupt storage error
    /// instead of silently discarding them (Swift `ScheduledDownloadStore`).
    pub fn load_default_checked() -> (Self, Option<String>) {
        let Some(path) = Self::default_path() else {
            return (Self::default(), None);
        };
        if !path.exists() {
            return (Self::default(), None);
        }
        match Self::load_from_path(&path) {
            Ok(q) => (q, None),
            Err(err) => (
                Self::default(),
                Some(format!(
                    "Scheduled downloads file at {} could not be read ({err}). Reset storage to recover.",
                    path.display()
                )),
            ),
        }
    }

    pub fn load_from_path(path: &Path) -> std::io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        let mut q: Self = serde_json::from_str(&raw)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        q.items.sort_by_key(|i| i.scheduled_at_utc);
        Ok(q)
    }

    pub fn save_default(&self) -> std::io::Result<()> {
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::settings::atomic_write_string(path, &json)
    }

    pub fn schedule(&mut self, item: ScheduledDownloadItem) {
        self.items.push(item);
        self.items.sort_by_key(|i| i.scheduled_at_utc);
    }

    pub fn cancel(&mut self, id: Uuid) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        self.items.len() != before
    }

    pub fn take_due(&mut self, now_utc: u64) -> Vec<ScheduledDownloadItem> {
        let mut due = Vec::new();
        let mut remaining = Vec::new();
        for item in self.items.drain(..) {
            if item.is_due(now_utc) {
                due.push(item);
            } else {
                remaining.push(item);
            }
        }
        self.items = remaining;
        due
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_history_dedupes_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("download_history.json");

        let mut store = DownloadHistoryStore::default();
        store.record(DownloadHistoryEntry::new(
            "https://example.com/v1".into(),
            "Clip One".into(),
            YtDlpQuality::Best,
            Some(PathBuf::from("/tmp/clip1.mp4")),
        ));
        store.record(DownloadHistoryEntry::new(
            "https://example.com/v2".into(),
            "Clip Two".into(),
            YtDlpQuality::AudioMp3,
            None,
        ));
        // Re-downloading v1 moves it to the top and dedupes
        store.record(DownloadHistoryEntry::new(
            "https://example.com/v1".into(),
            "Clip One (HD)".into(),
            YtDlpQuality::Best1080p,
            Some(PathBuf::from("/tmp/clip1_hd.mp4")),
        ));
        assert_eq!(store.entries.len(), 2);
        assert_eq!(store.entries[0].title, "Clip One (HD)");

        store.save_to_path(&path).unwrap();
        let loaded = DownloadHistoryStore::load_from_path(&path).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries[0].url, "https://example.com/v1");
    }

    #[test]
    fn scheduled_download_queue_sorts_and_pops_due_items() {
        let mut q = ScheduledDownloadQueue::default();
        let a = ScheduledDownloadItem {
            id: Uuid::new_v4(),
            url: "https://example.com/later".into(),
            quality: YtDlpQuality::Best,
            scheduled_at_utc: 2000,
            options: DownloadRequestOptions::default(),
        };
        let b = ScheduledDownloadItem {
            id: Uuid::new_v4(),
            url: "https://example.com/sooner".into(),
            quality: YtDlpQuality::Best720p,
            scheduled_at_utc: 1000,
            options: DownloadRequestOptions::default(),
        };
        q.schedule(a.clone());
        q.schedule(b.clone());
        assert_eq!(q.items[0].id, b.id);
        assert_eq!(q.items[0].countdown_label(935), "in 1m 05s");

        let due = q.take_due(1500);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, b.id);
        assert_eq!(q.items.len(), 1);
        assert!(q.cancel(a.id));
        assert!(q.is_empty());
    }

    #[test]
    fn download_section_parses_formats_and_estimates_speed_hint() {
        assert_eq!(DownloadSection::parse_timestamp("45"), Some(45.0));
        assert_eq!(DownloadSection::parse_timestamp("01:30"), Some(90.0));
        assert_eq!(DownloadSection::parse_timestamp("1:02:03.5"), Some(3723.5));
        assert_eq!(DownloadSection::parse_timestamp("-5"), None);

        let sec = DownloadSection::from_text_fields("00:30", "02:00")
            .unwrap()
            .unwrap();
        assert_eq!(sec.ytdlp_section_arg().as_deref(), Some("*00:00:30-00:02:00"));
        assert!(DownloadSection::from_text_fields("02:00", "01:00").is_err());

        // Short video on yt-dlp hints that full download is likely faster
        assert!(sec.is_whole_download_likely_faster(
            300.0,
            Some(YtDlpEngine::YtDlp),
            "https://www.youtube.com/watch?v=abc",
            false
        ));
        // YouTube with yt-dlp-rs uses fast ranged segment section downloads
        assert!(!sec.is_whole_download_likely_faster(
            300.0,
            Some(YtDlpEngine::YtDlpRs),
            "https://www.youtube.com/watch?v=abc",
            false
        ));
        // Long video with short clip on yt-dlp does not trigger the hint
        assert!(!sec.is_whole_download_likely_faster(
            3600.0,
            Some(YtDlpEngine::YtDlp),
            "https://vimeo.com/123456",
            false
        ));
    }

    #[test]
    fn download_section_padding_and_scheduled_queue_persistence() {
        let sec = DownloadSection {
            start_secs: Some(25.0),
            end_secs: Some(60.0),
        };
        let padded = sec.with_padding(10.0);
        assert_eq!(padded.start_secs, Some(15.0));
        assert_eq!(padded.end_secs, Some(70.0));
        let (rel_s, rel_e) = sec.relative_trim_after_padding(10.0);
        assert!((rel_s.unwrap() - 10.0).abs() < 1e-6);
        assert!((rel_e.unwrap() - 45.0).abs() < 1e-6);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scheduled.json");
        let mut queue = ScheduledDownloadQueue::default();
        queue.schedule(ScheduledDownloadItem::with_options(
            "https://example.com/live".into(),
            YtDlpQuality::Best,
            300,
            DownloadRequestOptions {
                section: Some(sec),
                live_from_start: true,
                auto_encode: true,
                auto_upload: false,
                ..Default::default()
            },
        ));
        queue.save_to_path(&path).unwrap();
        let loaded = ScheduledDownloadQueue::load_from_path(&path).unwrap();
        assert_eq!(loaded.items.len(), 1);
        assert!(loaded.items[0].options.auto_encode);

        // Corrupt JSON returns an InvalidData error without clobbering file
        std::fs::write(&path, "{not valid json").unwrap();
        let corrupt = ScheduledDownloadQueue::load_from_path(&path);
        assert!(corrupt.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not valid json");
    }
}

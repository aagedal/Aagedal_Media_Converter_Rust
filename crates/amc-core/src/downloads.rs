use crate::history::now_utc_secs;
use crate::settings::YtDlpQuality;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const DOWNLOAD_HISTORY_MAX_ITEMS: usize = 200;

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
        Self::default_path()
            .and_then(|p| Self::load_from_path(&p).ok())
            .unwrap_or_default()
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
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledDownloadItem {
    pub id: Uuid,
    pub url: String,
    pub quality: YtDlpQuality,
    pub scheduled_at_utc: u64,
}

impl ScheduledDownloadItem {
    pub fn new(url: String, quality: YtDlpQuality, delay_secs: u64) -> Self {
        Self {
            id: Uuid::new_v4(),
            url,
            quality,
            scheduled_at_utc: now_utc_secs().saturating_add(delay_secs),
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
        };
        let b = ScheduledDownloadItem {
            id: Uuid::new_v4(),
            url: "https://example.com/sooner".into(),
            quality: YtDlpQuality::Best720p,
            scheduled_at_utc: 1000,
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
}

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "mxf", "avi", "webm", "m4v", "ts", "mts", "m2ts", "flv", "wmv", "mpg",
    "mpeg", "wav", "flac", "mp3", "m4a", "aac", "opus", "ogg", "aiff", "aif", "r3d", "braw",
];

const IGNORED_PARTIAL_EXTENSIONS: &[&str] = &["part", "tmp", "crdownload", "download", "partial"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileFingerprint {
    size: u64,
    modified: Option<SystemTime>,
}

/// Stability-checked watch folder scanner.
///
/// Tracks newly appearing media files across consecutive polls and only emits a file
/// once its byte size and modification time remain unchanged across two scans, avoiding
/// picking up active transfers or in-progress downloads.
#[derive(Debug, Default)]
pub struct WatchFolderScanner {
    processed: HashSet<PathBuf>,
    pending: HashMap<PathBuf, FileFingerprint>,
}

impl WatchFolderScanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks all currently present files in `dir` as already seen so enabling watch mode
    /// only processes newly arriving files.
    pub fn seed_existing(&mut self, dir: &Path) {
        self.processed.clear();
        self.pending.clear();
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                self.processed.insert(path);
            }
        }
    }

    pub fn mark_processed(&mut self, path: PathBuf) {
        self.pending.remove(&path);
        self.processed.insert(path);
    }

    /// Returns currently detected files waiting for size/mtime stability across scans.
    pub fn pending_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self.pending.keys().cloned().collect();
        files.sort();
        files
    }

    /// Scans `dir` and returns newly stabilized media files ready to enqueue.
    pub fn poll(&mut self, dir: &Path, output_dir: Option<&Path>) -> Vec<PathBuf> {
        if !dir.is_dir() {
            return Vec::new();
        }
        // Guard against infinite encode loops when watch folder == output folder
        let same_as_output = output_dir
            .and_then(|o| fs::canonicalize(o).ok())
            .zip(fs::canonicalize(dir).ok())
            .map(|(a, b)| a == b)
            .unwrap_or(false);
        if same_as_output {
            return Vec::new();
        }

        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };

        let mut present_files = HashSet::new();
        let mut seen_this_poll = HashSet::new();
        let mut ready = Vec::new();

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_supported_media_file(&path) {
                continue;
            }
            present_files.insert(path.clone());
            if self.processed.contains(&path) {
                continue;
            }
            // Use `fs::metadata` (follows symlinks) rather than `entry.metadata()` (`lstat`)
            // so symlinked active transfers are stability-checked against the real target file.
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let size = meta.len();
            if size == 0 {
                continue;
            }
            let fp = FileFingerprint {
                size,
                modified: meta.modified().ok(),
            };
            seen_this_poll.insert(path.clone());

            match self.pending.get(&path) {
                Some(prev) if *prev == fp => {
                    self.pending.remove(&path);
                    self.processed.insert(path.clone());
                    ready.push(path);
                }
                _ => {
                    self.pending.insert(path, fp);
                }
            }
        }

        // Prune deleted files so re-dropping a file with the same name later is not permanently ignored.
        self.processed.retain(|p| present_files.contains(p));
        self.pending.retain(|p, _| seen_this_poll.contains(p));
        ready.sort();
        ready
    }
}

pub fn is_supported_media_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext_lower = ext.to_ascii_lowercase();
    if IGNORED_PARTIAL_EXTENSIONS.contains(&ext_lower.as_str()) {
        return false;
    }
    MEDIA_EXTENSIONS.contains(&ext_lower.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn waits_for_file_stability_and_skips_preexisting() {
        let dir = tempfile::tempdir().unwrap();
        let old_file = dir.path().join("existing.mp4");
        fs::write(&old_file, b"old-data").unwrap();

        let mut scanner = WatchFolderScanner::new();
        scanner.seed_existing(dir.path());

        // Pre-existing file is never emitted
        assert!(scanner.poll(dir.path(), None).is_empty());

        // Drop a new file + a partial download file
        let new_file = dir.path().join("incoming.mov");
        let part_file = dir.path().join("downloading.mp4.part");
        fs::write(&new_file, b"chunk-1").unwrap();
        fs::write(&part_file, b"partial").unwrap();

        // First poll records fingerprint, does not emit yet
        assert!(scanner.poll(dir.path(), None).is_empty());

        // File still growing -> resets stability
        {
            let mut f = fs::OpenOptions::new().append(true).open(&new_file).unwrap();
            f.write_all(b"chunk-2").unwrap();
        }
        assert!(scanner.poll(dir.path(), None).is_empty());

        // Next poll sees unchanged size & mtime -> emits ready!
        let ready = scanner.poll(dir.path(), None);
        assert_eq!(ready, vec![new_file]);

        // Subsequent poll does not re-emit
        assert!(scanner.poll(dir.path(), None).is_empty());
    }
}

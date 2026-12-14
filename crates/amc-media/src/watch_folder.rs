use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "mxf", "avi", "webm", "m4v", "ts", "mts", "m2ts", "flv", "wmv", "mpg",
    "mpeg", "wav", "flac", "mp3", "m4a", "aac", "opus", "ogg", "aiff", "aif", "r3d", "braw",
    "crm", "ari",
];

const IGNORED_PARTIAL_EXTENSIONS: &[&str] = &["part", "tmp", "crdownload", "download", "partial"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFingerprint {
    pub size: u64,
    pub modified_secs: Option<u64>,
    #[serde(default)]
    pub modified_nanos: Option<u32>,
}

/// Persisted record of a file already imported (or excluded) by Watch Mode.
/// Mirrors Swift `WatchFolderImportLedger.swift`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub size: u64,
    pub modified_secs: Option<u64>,
    #[serde(default)]
    pub modified_nanos: Option<u32>,
    pub imported_at_utc: u64,
    pub missing_since_utc: Option<u64>,
}

/// Live status of a newly detected file in the watch folder waiting for copy/write stability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWatchFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub is_growing: bool,
    pub first_seen_utc: u64,
    pub last_changed_utc: u64,
}

impl PendingWatchFile {
    /// Display path relative to the watch folder root (or filename fallback).
    pub fn relative_display(&self, watch_root: Option<&Path>) -> String {
        if let Some(root) = watch_root
            && let Ok(rel) = self.path.strip_prefix(root)
        {
            let s = rel.to_string_lossy();
            if !s.is_empty() {
                return s.into_owned();
            }
        }
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// Configuration passed into each `WatchFolderScanner::poll_with_options` tick.
#[derive(Debug, Clone, Copy)]
pub struct WatchPollOptions {
    pub include_subfolders: bool,
    pub retention_days: u32,
    /// Minimum seconds a file's size/mtime must remain unchanged before importing.
    pub settling_secs: u64,
    /// Skip files whose modification time is older than this many days (`0` = disabled, legacy).
    pub ignore_older_days: u32,
    /// Skip files whose modification time is older than this many seconds (`0` = fall back to `ignore_older_days`).
    pub ignore_older_secs: u64,
}

impl Default for WatchPollOptions {
    fn default() -> Self {
        Self {
            include_subfolders: false,
            retention_days: 7,
            settling_secs: 0,
            ignore_older_days: 0,
            ignore_older_secs: 0,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedLedger {
    entries: HashMap<PathBuf, LedgerEntry>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn system_time_parts(t: SystemTime) -> Option<(u64, u32)> {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| (d.as_secs(), d.subsec_nanos()))
}

fn system_time_to_secs(t: SystemTime) -> Option<u64> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    // Use `fs::metadata` (follows symlinks) so symlinked transfers are stability-checked against target.
    let meta = fs::metadata(path).ok()?;
    let (modified_secs, modified_nanos) = match meta.modified().ok().and_then(system_time_parts) {
        Some((s, n)) => (Some(s), Some(n)),
        None => (None, None),
    };
    Some(FileFingerprint {
        size: meta.len(),
        modified_secs,
        modified_nanos,
    })
}

fn normalize_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Stability-checked watch folder scanner with persistent import ledger.
///
/// - Tracks newly appearing media files across consecutive polls and only emits a file
///   once its byte size and modification time remain unchanged across two scans.
/// - Persists imported file fingerprints `(size, mtime)` across restarts and Watch Mode toggles
///   so removing a file from the queue never re-imports it, while rewriting/replacing the file does.
/// - Supports optional recursive subfolder scanning while automatically excluding `output_dir`.
#[derive(Debug)]
pub struct WatchFolderScanner {
    ledger: HashMap<PathBuf, LedgerEntry>,
    ledger_path: Option<PathBuf>,
    pending: HashMap<PathBuf, (FileFingerprint, bool, u64, u64)>,
}

impl Default for WatchFolderScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl WatchFolderScanner {
    pub fn new() -> Self {
        Self {
            ledger: HashMap::new(),
            ledger_path: None,
            pending: HashMap::new(),
        }
    }

    /// Creates a scanner backed by the default on-disk watch ledger (`watch_ledger.json`).
    pub fn load_default() -> Self {
        let path = ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|d| d.data_local_dir().join("watch_ledger.json"));
        match path {
            Some(p) => Self::load_from_path(p),
            None => Self::new(),
        }
    }

    /// Creates a scanner backed by a specific ledger file path (useful for tests).
    pub fn load_from_path(path: PathBuf) -> Self {
        let ledger = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedLedger>(&raw).ok())
            .map(|p| p.entries)
            .unwrap_or_default();
        Self {
            ledger,
            ledger_path: Some(path),
            pending: HashMap::new(),
        }
    }

    pub fn ledger_count(&self) -> usize {
        self.ledger.len()
    }

    fn save_ledger(&self) {
        let Some(path) = &self.ledger_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let payload = PersistedLedger {
            entries: self.ledger.clone(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4().simple()));
            if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, path).is_err() {
                let _ = fs::remove_file(&tmp);
                let _ = fs::write(path, json);
            }
        }
    }

    /// Clears the entire persistent ledger ("Forget Imported Files" in Settings).
    pub fn forget_imported(&mut self) {
        self.ledger.clear();
        self.pending.clear();
        self.save_ledger();
    }

    /// Marks currently present files in `dir` as already imported (without wiping entries from other folders).
    pub fn seed_existing(&mut self, dir: &Path) {
        self.seed_existing_with_options(dir, None, WatchPollOptions::default());
    }

    pub fn seed_existing_with_options(
        &mut self,
        dir: &Path,
        output_dir: Option<&Path>,
        options: WatchPollOptions,
    ) {
        self.pending.clear();
        let now = now_unix_secs();
        let mut discovered = Vec::new();
        collect_watch_files(
            dir,
            output_dir.and_then(|o| fs::canonicalize(o).ok()).as_deref(),
            options.include_subfolders,
            0,
            &mut discovered,
        );
        for path in discovered {
            if let Some(fp) = file_fingerprint(&path) {
                let key = normalize_key(&path);
                self.ledger.entry(key).or_insert(LedgerEntry {
                    size: fp.size,
                    modified_secs: fp.modified_secs,
                    modified_nanos: fp.modified_nanos,
                    imported_at_utc: now,
                    missing_since_utc: None,
                });
            }
        }
        self.save_ledger();
    }

    /// Explicitly marks a file (e.g. manually enqueued or written as an encode output) so Watch Mode skips it.
    pub fn mark_processed(&mut self, path: PathBuf) {
        let key = normalize_key(&path);
        self.pending.remove(&path);
        self.pending.remove(&key);
        let fp = file_fingerprint(&path).unwrap_or(FileFingerprint {
            size: 0,
            modified_secs: None,
            modified_nanos: None,
        });
        self.ledger.insert(
            key,
            LedgerEntry {
                size: fp.size,
                modified_secs: fp.modified_secs,
                modified_nanos: fp.modified_nanos,
                imported_at_utc: now_unix_secs(),
                missing_since_utc: None,
            },
        );
        self.save_ledger();
    }

    /// Returns paths of currently settling files.
    pub fn pending_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self.pending.keys().cloned().collect();
        files.sort();
        files
    }

    /// Returns detailed status of each pending/settling file for the Watch Folder drawer & popover.
    pub fn pending_details(&self) -> Vec<PendingWatchFile> {
        let mut items: Vec<PendingWatchFile> = self
            .pending
            .iter()
            .map(|(path, (fp, is_growing, first_seen, last_changed))| PendingWatchFile {
                path: path.clone(),
                size_bytes: fp.size,
                is_growing: *is_growing,
                first_seen_utc: *first_seen,
                last_changed_utc: *last_changed,
            })
            .collect();
        items.sort_by(|a, b| a.path.cmp(&b.path));
        items
    }

    /// Backward-compatible top-level poll helper.
    pub fn poll(&mut self, dir: &Path, output_dir: Option<&Path>) -> Vec<PathBuf> {
        self.poll_with_options(dir, output_dir, WatchPollOptions::default())
    }

    /// Scans `dir` according to `options` and returns newly stabilized media files ready to enqueue.
    /// Automatically skips active growing screen recordings registered in `GrowingRecordingRegistry`.
    pub fn poll_with_options(
        &mut self,
        dir: &Path,
        output_dir: Option<&Path>,
        options: WatchPollOptions,
    ) -> Vec<PathBuf> {
        let reg_path = crate::system::GrowingRecordingRegistry::default_path();
        let active_recordings =
            crate::system::GrowingRecordingRegistry::load_from(&reg_path).active_paths;
        self.poll_with_options_and_active_recordings(dir, output_dir, options, &active_recordings)
    }

    /// Scans `dir` skipping any paths listed in `active_recordings` (active growing captures).
    pub fn poll_with_options_and_active_recordings(
        &mut self,
        dir: &Path,
        output_dir: Option<&Path>,
        options: WatchPollOptions,
        active_recordings: &[PathBuf],
    ) -> Vec<PathBuf> {
        if !dir.is_dir() {
            return Vec::new();
        }
        let canon_dir = fs::canonicalize(dir).ok();
        let canon_output = output_dir.and_then(|o| fs::canonicalize(o).ok());
        // Guard against infinite encode loops when watch folder == output folder
        if canon_dir.is_some() && canon_dir == canon_output {
            return Vec::new();
        }

        let active_keys: HashSet<PathBuf> = active_recordings
            .iter()
            .map(|p| normalize_key(p))
            .collect();

        let mut candidates = Vec::new();
        collect_watch_files(
            dir,
            canon_output.as_deref(),
            options.include_subfolders,
            0,
            &mut candidates,
        );

        let now = now_unix_secs();
        let effective_ignore_secs = if options.ignore_older_secs > 0 {
            options.ignore_older_secs
        } else {
            u64::from(options.ignore_older_days).saturating_mul(86_400)
        };
        let ignore_cutoff = (effective_ignore_secs > 0)
            .then(|| now.saturating_sub(effective_ignore_secs));
        let mut present_keys = HashSet::new();
        let mut seen_this_poll = HashSet::new();
        let mut ready = Vec::new();
        let mut ledger_dirty = false;

        for path in candidates {
            let key = normalize_key(&path);
            present_keys.insert(key.clone());

            // Never import an active growing screen recording until finalized & cleared from registry
            if active_keys.contains(&key) {
                if let Some(fp) = file_fingerprint(&path) {
                    let first_seen = self
                        .pending
                        .get(&path)
                        .map(|(_, _, fs, _)| *fs)
                        .unwrap_or(now);
                    self.pending.insert(path.clone(), (fp, true, first_seen, now));
                    seen_this_poll.insert(path);
                }
                continue;
            }

            let Some(fp) = file_fingerprint(&path) else {
                continue;
            };
            if fp.size == 0 {
                continue;
            }
            if let Some(cutoff) = ignore_cutoff
                && fp.modified_secs.is_some_and(|mtime| mtime < cutoff)
            {
                continue;
            }

            if let Some(entry) = self.ledger.get_mut(&key) {
                if entry.missing_since_utc.is_some() {
                    entry.missing_since_utc = None;
                    ledger_dirty = true;
                }
                // Skip if unchanged since last import; if size or mtime changed (replaced/rewritten), re-import!
                let nanos_match = match (entry.modified_nanos, fp.modified_nanos) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
                if entry.size == fp.size && entry.modified_secs == fp.modified_secs && nanos_match {
                    continue;
                }
            }

            seen_this_poll.insert(path.clone());
            match self.pending.get(&path).copied() {
                Some((prev_fp, _, first_seen, last_changed)) if prev_fp == fp => {
                    if now.saturating_sub(last_changed) >= options.settling_secs {
                        self.pending.remove(&path);
                        self.ledger.insert(
                            key,
                            LedgerEntry {
                                size: fp.size,
                                modified_secs: fp.modified_secs,
                                modified_nanos: fp.modified_nanos,
                                imported_at_utc: now,
                                missing_since_utc: None,
                            },
                        );
                        ledger_dirty = true;
                        ready.push(path);
                    } else {
                        self.pending.insert(path, (fp, false, first_seen, last_changed));
                    }
                }
                Some((_, _, first_seen, _)) => {
                    // Size or mtime still changing -> mark as actively copying/growing
                    self.pending.insert(path, (fp, true, first_seen, now));
                }
                None => {
                    self.pending.insert(path, (fp, false, now, now));
                }
            }
        }

        // Update missing timestamps & expire old missing entries past retention window
        let retention_secs = u64::from(options.retention_days).saturating_mul(86_400);
        let dir_prefix = canon_dir.unwrap_or_else(|| dir.to_path_buf());
        let mut to_remove = Vec::new();
        for (key, entry) in &mut self.ledger {
            if key.starts_with(&dir_prefix) && !present_keys.contains(key) {
                let missing_since = *entry.missing_since_utc.get_or_insert_with(|| {
                    ledger_dirty = true;
                    now
                });
                if retention_secs == 0 || now.saturating_sub(missing_since) >= retention_secs {
                    to_remove.push(key.clone());
                }
            }
        }
        for key in to_remove {
            self.ledger.remove(&key);
            ledger_dirty = true;
        }

        self.pending.retain(|p, _| seen_this_poll.contains(p));
        if ledger_dirty {
            self.save_ledger();
        }
        ready.sort();
        ready
    }

    /// Safely moves watch-folder source files that were already imported into the ledger and
    /// are older than `max_age_days` to the OS Trash, skipping any path in `protected_paths`.
    pub fn cleanup_old_watch_sources(
        &mut self,
        dir: &Path,
        max_age_days: u32,
        protected_paths: &HashSet<PathBuf>,
    ) -> usize {
        self.cleanup_old_watch_sources_secs(
            dir,
            u64::from(max_age_days).saturating_mul(86_400),
            protected_paths,
        )
    }

    /// Safely moves watch-folder source files that were already imported into the ledger and
    /// are older than `max_age_secs` (supporting Minutes/Hours/Days policies) to OS Trash,
    /// strictly skipping any path present in `protected_paths`.
    pub fn cleanup_old_watch_sources_secs(
        &mut self,
        dir: &Path,
        max_age_secs: u64,
        protected_paths: &HashSet<PathBuf>,
    ) -> usize {
        if max_age_secs == 0 || !dir.is_dir() {
            return 0;
        }
        let dir_prefix = normalize_key(dir);
        let protected_canon: HashSet<PathBuf> =
            protected_paths.iter().map(|p| normalize_key(p)).collect();
        let cutoff = now_unix_secs().saturating_sub(max_age_secs);
        let mut to_delete = Vec::new();
        for (key, entry) in &self.ledger {
            if !key.starts_with(&dir_prefix) || protected_canon.contains(key) {
                continue;
            }
            if entry.imported_at_utc <= cutoff
                && key.is_file()
                && let Some(fp) = file_fingerprint(key)
                && fp.size == entry.size
                && fp.modified_secs == entry.modified_secs
                && fp.modified_nanos == entry.modified_nanos
                && fp.modified_secs.is_some_and(|mtime| mtime <= cutoff)
            {
                to_delete.push(key.clone());
            }
        }
        let mut removed = 0usize;
        for key in to_delete {
            if crate::system::move_to_trash(&key).is_ok() {
                self.ledger.remove(&key);
                removed += 1;
            }
        }
        if removed > 0 {
            self.save_ledger();
        }
        removed
    }
}

fn collect_watch_files(
    dir: &Path,
    excluded_canon_dir: Option<&Path>,
    include_subfolders: bool,
    depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > 8 {
        return;
    }
    if let Some(excl) = excluded_canon_dir
        && fs::canonicalize(dir).ok().as_deref() == Some(excl)
    {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.starts_with('.')
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if include_subfolders {
                collect_watch_files(&path, excluded_canon_dir, true, depth + 1, out);
            }
        } else if ft.is_file() && is_supported_media_file(&path) {
            out.push(path);
        }
    }
}

/// Summary of an output folder cleanup run (`OutputFolderCleanupService.swift`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputCleanupReport {
    pub removed_files: usize,
    pub reclaimed_bytes: u64,
    pub skipped_protected: usize,
    pub skipped_unowned: usize,
    pub removed_paths: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Moves media files in `output_dir` older than `max_age_days` that were created by AMC
/// (verified via `CompletedOutputLedger`) to the OS Trash, strictly skipping any file currently
/// referenced in `protected_paths` (queued inputs or outputs) or externally modified/unowned files,
/// and unregisters deleted outputs from the ownership ledger.
pub fn cleanup_old_outputs(
    output_dir: &Path,
    max_age_days: u32,
    protected_paths: &HashSet<PathBuf>,
) -> OutputCleanupReport {
    let ledger_path = crate::system::CompletedOutputLedger::default_path();
    let ledger = crate::system::CompletedOutputLedger::load_from(&ledger_path);
    let mut removed_canon_keys = Vec::new();
    let report = cleanup_old_outputs_with_ledger_inner(
        output_dir,
        max_age_days,
        protected_paths,
        Some(&ledger),
        false,
        Some(&mut removed_canon_keys),
    );
    if !report.removed_paths.is_empty() || !removed_canon_keys.is_empty() {
        crate::system::CompletedOutputLedger::update_default(|live_ledger| {
            for canon_key in &removed_canon_keys {
                live_ledger.entries.remove(canon_key);
            }
            for removed in &report.removed_paths {
                let raw_key = removed.to_string_lossy().into_owned();
                live_ledger.entries.remove(&raw_key);
            }
        });
    }
    report
}

/// Configurable ownership-verified output folder cleanup supporting an explicit
/// `CompletedOutputLedger` and `dry_run` preview mode.
pub fn cleanup_old_outputs_with_ledger(
    output_dir: &Path,
    max_age_days: u32,
    protected_paths: &HashSet<PathBuf>,
    ownership_ledger: Option<&crate::system::CompletedOutputLedger>,
    dry_run: bool,
) -> OutputCleanupReport {
    cleanup_old_outputs_with_ledger_inner(
        output_dir,
        max_age_days,
        protected_paths,
        ownership_ledger,
        dry_run,
        None,
    )
}

fn cleanup_old_outputs_with_ledger_inner(
    output_dir: &Path,
    max_age_days: u32,
    protected_paths: &HashSet<PathBuf>,
    ownership_ledger: Option<&crate::system::CompletedOutputLedger>,
    dry_run: bool,
    removed_canon_keys: Option<&mut Vec<String>>,
) -> OutputCleanupReport {
    let mut report = OutputCleanupReport::default();
    if !output_dir.is_dir() || max_age_days == 0 {
        return report;
    }
    let protected_canon: HashSet<PathBuf> = protected_paths
        .iter()
        .map(|p| normalize_key(p))
        .collect();
    let cutoff_secs = now_unix_secs().saturating_sub(u64::from(max_age_days) * 86_400);

    cleanup_old_outputs_recursive(
        output_dir,
        &protected_canon,
        ownership_ledger,
        cutoff_secs,
        dry_run,
        0,
        &mut report,
        removed_canon_keys,
    );
    report
}

#[allow(clippy::too_many_arguments)]
fn cleanup_old_outputs_recursive(
    dir: &Path,
    protected_canon: &HashSet<PathBuf>,
    ownership_ledger: Option<&crate::system::CompletedOutputLedger>,
    cutoff_secs: u64,
    dry_run: bool,
    depth: usize,
    report: &mut OutputCleanupReport,
    mut removed_canon_keys: Option<&mut Vec<String>>,
) {
    if depth > 8 {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(err) => {
            report
                .errors
                .push(format!("Cannot read {}: {err}", dir.display()));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with('.') {
                cleanup_old_outputs_recursive(
                    &path,
                    protected_canon,
                    ownership_ledger,
                    cutoff_secs,
                    dry_run,
                    depth + 1,
                    report,
                    removed_canon_keys.as_deref_mut(),
                );
            }
            continue;
        }
        if !ft.is_file() || !is_supported_media_file(&path) {
            continue;
        }
        let canon = normalize_key(&path);
        if protected_canon.contains(&canon) {
            report.skipped_protected += 1;
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let Some(mtime) = meta.modified().ok().and_then(system_time_to_secs) else {
            continue;
        };
        if mtime <= cutoff_secs {
            if let Some(ledger) = ownership_ledger
                && !ledger.is_unmodified_owned_output(&path)
                && !ledger.is_unmodified_owned_output(&canon)
            {
                report.skipped_unowned += 1;
                continue;
            }
            let size = meta.len();
            if dry_run {
                report.removed_files += 1;
                report.reclaimed_bytes += size;
                report.removed_paths.push(path);
            } else {
                match crate::system::move_to_trash(&path) {
                    Ok(()) => {
                        report.removed_files += 1;
                        report.reclaimed_bytes += size;
                        if let Some(keys) = removed_canon_keys.as_deref_mut() {
                            keys.push(canon.to_string_lossy().into_owned());
                        }
                        report.removed_paths.push(path);
                    }
                    Err(err) => {
                        report.errors.push(format!(
                            "Failed to trash {}: {err}",
                            path.display()
                        ));
                    }
                }
            }
        }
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
        assert_eq!(scanner.pending_details().len(), 1);
        assert_eq!(scanner.pending_details()[0].size_bytes, 7);

        // File still growing -> resets stability and marks `is_growing`
        {
            let mut f = fs::OpenOptions::new().append(true).open(&new_file).unwrap();
            f.write_all(b"chunk-2").unwrap();
        }
        assert!(scanner.poll(dir.path(), None).is_empty());
        assert!(scanner.pending_details()[0].is_growing);

        // Next poll sees unchanged size & mtime -> emits ready!
        let ready = scanner.poll(dir.path(), None);
        assert_eq!(ready, vec![new_file]);

        // Subsequent poll does not re-emit
        assert!(scanner.poll(dir.path(), None).is_empty());
    }

    #[test]
    fn persistent_ledger_survives_restart_reimports_modified_and_scans_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let watch_dir = dir.path().join("watch");
        let nested_dir = watch_dir.join("card_a");
        let out_inside_watch = watch_dir.join("outputs");
        fs::create_dir_all(&nested_dir).unwrap();
        fs::create_dir_all(&out_inside_watch).unwrap();

        let ledger_file = dir.path().join("ledger.json");
        let clip = nested_dir.join("shot01.mp4");
        let rendered_out = out_inside_watch.join("shot01_h264.mp4");
        fs::write(&clip, b"video-bytes-v1").unwrap();
        fs::write(&rendered_out, b"output-bytes").unwrap();

        let opts = WatchPollOptions {
            include_subfolders: true,
            retention_days: 7,
            ..Default::default()
        };

        // First instance imports clip from subfolder and skips output_dir even though nested
        {
            let mut s1 = WatchFolderScanner::load_from_path(ledger_file.clone());
            assert!(s1.poll_with_options(&watch_dir, Some(&out_inside_watch), opts).is_empty());
            let ready = s1.poll_with_options(&watch_dir, Some(&out_inside_watch), opts);
            assert_eq!(ready, vec![clip.clone()]);
        }

        // Reloaded instance remembers imported clip across relaunch
        {
            let mut s2 = WatchFolderScanner::load_from_path(ledger_file.clone());
            assert_eq!(s2.ledger_count(), 1);
            assert!(s2.poll_with_options(&watch_dir, Some(&out_inside_watch), opts).is_empty());
            assert!(s2.poll_with_options(&watch_dir, Some(&out_inside_watch), opts).is_empty());

            // Rewriting the clip with new size triggers re-import
            fs::write(&clip, b"video-bytes-v2-longer").unwrap();
            assert!(s2.poll_with_options(&watch_dir, Some(&out_inside_watch), opts).is_empty());
            let ready = s2.poll_with_options(&watch_dir, Some(&out_inside_watch), opts);
            assert_eq!(ready, vec![clip.clone()]);

            // Forget Imported Files clears the ledger so next scan re-imports
            s2.forget_imported();
            assert_eq!(s2.ledger_count(), 0);
            assert!(s2.poll_with_options(&watch_dir, Some(&out_inside_watch), opts).is_empty());
            let reimported = s2.poll_with_options(&watch_dir, Some(&out_inside_watch), opts);
            assert_eq!(reimported, vec![clip]);
        }
    }

    #[test]
    fn cleanup_old_outputs_respects_ownership_ledger_and_dry_run() {
        let dir = tempfile::tempdir().unwrap();
        let owned = dir.path().join("owned_encode.mp4");
        let foreign = dir.path().join("user_original.mp4");
        fs::write(&owned, b"owned-bytes").unwrap();
        fs::write(&foreign, b"foreign-bytes").unwrap();

        let mut ledger = crate::system::CompletedOutputLedger::default();
        assert!(ledger.mark_completed(&owned));

        // Force cutoff far into future by using cutoff_secs directly via cleanup_old_outputs_recursive
        let mut dry_report = OutputCleanupReport::default();
        cleanup_old_outputs_recursive(
            dir.path(),
            &HashSet::new(),
            Some(&ledger),
            u64::MAX,
            true,
            0,
            &mut dry_report,
            None,
        );
        assert_eq!(dry_report.removed_files, 1);
        assert_eq!(dry_report.skipped_unowned, 1);
        assert!(owned.is_file(), "dry run must not delete files");
        assert!(foreign.is_file());

        let trash_dir = tempfile::tempdir().unwrap();
        let mut real_report = OutputCleanupReport::default();
        crate::system::with_test_trash_dir(trash_dir.path(), || {
            cleanup_old_outputs_recursive(
                dir.path(),
                &HashSet::new(),
                Some(&ledger),
                u64::MAX,
                false,
                0,
                &mut real_report,
                None,
            );
        });
        assert_eq!(real_report.removed_files, 1);
        assert_eq!(real_report.skipped_unowned, 1);
        assert!(!owned.exists(), "owned old encode should be removed");
        assert!(foreign.is_file(), "unowned user file must NEVER be removed");
    }

    #[test]
    fn respects_settling_secs_and_cleanup_old_watch_sources() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("settle.mp4");
        fs::write(&clip, b"payload").unwrap();

        let mut scanner = WatchFolderScanner::new();
        let opts = WatchPollOptions {
            settling_secs: 60,
            ..Default::default()
        };
        assert!(scanner.poll_with_options(dir.path(), None, opts).is_empty());
        // Still within 60s settling window -> remains pending
        assert!(scanner.poll_with_options(dir.path(), None, opts).is_empty());
        assert_eq!(scanner.pending_files().len(), 1);

        // Zero settling_secs promotes immediately on next poll
        let immediate = WatchPollOptions {
            settling_secs: 0,
            ..Default::default()
        };
        let ready = scanner.poll_with_options(dir.path(), None, immediate);
        assert_eq!(ready, vec![clip.clone()]);

        // Backdate ledger entry and verify a freshly modified file is NOT trashed,
        // then backdate the real file mtime to match and verify protected vs eligible cleanup.
        let key = normalize_key(&clip);
        if let Some(entry) = scanner.ledger.get_mut(&key) {
            entry.imported_at_utc = 1;
            entry.modified_secs = Some(1);
            entry.modified_nanos = Some(0);
        }
        let trash_dir = tempfile::tempdir().unwrap();
        crate::system::with_test_trash_dir(trash_dir.path(), || {
            // File on disk has newer mtime than ledger entry -> must NOT be trashed
            assert_eq!(
                scanner.cleanup_old_watch_sources(dir.path(), 1, &HashSet::new()),
                0
            );
            assert!(clip.exists());

            // Backdate real file mtime to match ledger entry
            let f = std::fs::OpenOptions::new().write(true).open(&clip).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
                .unwrap();
            drop(f);

            let mut protected = HashSet::new();
            protected.insert(clip.clone());
            assert_eq!(
                scanner.cleanup_old_watch_sources(dir.path(), 1, &protected),
                0
            );
            assert!(clip.exists());

            assert_eq!(
                scanner.cleanup_old_watch_sources(dir.path(), 1, &HashSet::new()),
                1
            );
            assert!(!clip.exists());
        });
    }

    #[test]
    fn skips_active_growing_screen_recordings_until_finalized() {
        let dir = tempfile::tempdir().unwrap();
        let growing = dir.path().join("ScreenCapture_live.mov");
        fs::write(&growing, b"moof-growing-bytes").unwrap();

        let mut scanner = WatchFolderScanner::new();
        let opts = WatchPollOptions {
            settling_secs: 0,
            ..Default::default()
        };
        let active = vec![growing.clone()];
        // While listed in active growing recordings, never emit even across multiple polls
        assert!(scanner
            .poll_with_options_and_active_recordings(dir.path(), None, opts, &active)
            .is_empty());
        assert!(scanner
            .poll_with_options_and_active_recordings(dir.path(), None, opts, &active)
            .is_empty());
        assert!(scanner.pending_details()[0].is_growing);

        // Once finalized & cleared from active list, next stable poll emits it
        let ready = scanner.poll_with_options_and_active_recordings(dir.path(), None, opts, &[]);
        assert_eq!(ready, vec![growing]);
        // Subsequent poll does not re-emit
        assert!(scanner
            .poll_with_options_and_active_recordings(dir.path(), None, opts, &[])
            .is_empty());
    }
}

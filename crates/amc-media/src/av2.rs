//! Subprocess runner for experimental AV2 (`avmenc`) encoding via `ffmpeg (y4m) | avmenc (.ivf)`,
//! supporting memory-bounded parallel frame-range chunked encoding, crash-safe SHA-256 chunk
//! recovery (`Av2RecoveryStore`), IVF concatenation, Opus/AAC audio staging with Matroska
//! `DiscardPadding` + `framecrc` packet timing restoration, and streaming Matroska (`.mkv`) muxing
//! (ported from Swift `FFMPEGConverter+AV2*.swift`, `AV2RecoveryStore.swift`, and
//! `AV2ResourcePolicy.swift`).

use crate::converter::{CancelFlag, wait_child_cancellable};
use amc_core::{
    Av2AudioCodec, Av2Container, Av2MemoryPressure, Av2MemorySnapshot, Av2SegmentCommand,
    Av2SegmentPlan, Av2Settings, Av2SourceGeometry, Av2TrimPlan, CropRect, FfmpegProgress,
    MatroskaAudioTrack, MatroskaMetadata, MatroskaVideoTrack, Sha256Hasher,
    apply_audio_packet_timing, build_av2_command, build_av2_segment_plan, concatenate_ivf_segments,
    extract_avmenc_error_reason, extract_ffmpeg_error_reason, extract_matroska_discard_padding,
    parse_aac_adts, parse_ivf_header_file, parse_ogg_opus, scan_ivf_frame_records,
    sha256_file_hex, sha256_hex, write_matroska_from_ivf,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::Ordering,
};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

const RECOVERY_MAX_AGE_SECS: u64 = 7 * 24 * 3600;
const RECOVERY_MAX_BYTES: u64 = 20 * 1024 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum Av2RunError {
    #[error("avmenc binary not found — install AVM/avmenc or configure its path in Settings → Tools")]
    MissingAvmenc,
    #[error("Invalid AV2 plan: {0}")]
    Plan(String),
    #[error("The source file changed during AV2 encoding. Retry to start a compatible encode.")]
    SourceChanged,
    #[error("AV2 conversion cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    ProcessFailed(String),
    #[error("IVF concatenation failed: {0}")]
    Ivf(#[from] amc_core::IvfError),
    #[error("Matroska muxing failed: {0}")]
    Matroska(#[from] amc_core::MatroskaMuxError),
}

// ---------------------------------------------------------------------------
// System Memory Snapshot (AV2ResourcePolicy)
// ---------------------------------------------------------------------------

/// Reads current host physical and available RAM to bound concurrent `avmenc` chunk workers.
pub fn read_system_memory_snapshot() -> Av2MemorySnapshot {
    #[cfg(target_os = "linux")]
    if let Ok(text) = fs::read_to_string("/proc/meminfo")
        && let Some(snap) = Av2MemorySnapshot::from_linux_meminfo(&text)
    {
        return snap;
    }

    #[cfg(target_os = "macos")]
    if let Some(snap) = read_macos_memory_snapshot() {
        return snap;
    }

    // Portable conservative fallback (16 GiB physical, 8 GiB available).
    Av2MemorySnapshot {
        physical_bytes: 16 * 1024 * 1024 * 1024,
        available_bytes: 8 * 1024 * 1024 * 1024,
        pressure: Av2MemoryPressure::Normal,
    }
}

#[cfg(target_os = "macos")]
fn read_macos_memory_snapshot() -> Option<Av2MemorySnapshot> {
    let phys_out = Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let physical_bytes: u64 = String::from_utf8_lossy(&phys_out.stdout)
        .trim()
        .parse()
        .ok()?;
    if physical_bytes == 0 {
        return None;
    }
    let available_bytes = Command::new("vm_stat")
        .stdin(Stdio::null())
        .output()
        .ok()
        .and_then(|out| parse_macos_vm_stat_available(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or(physical_bytes / 2)
        .min(physical_bytes);
    let ratio = available_bytes as f64 / physical_bytes as f64;
    let pressure = if ratio < 0.12 {
        Av2MemoryPressure::Critical
    } else if ratio < 0.25 {
        Av2MemoryPressure::Warning
    } else {
        Av2MemoryPressure::Normal
    };
    Some(Av2MemorySnapshot {
        physical_bytes,
        available_bytes,
        pressure,
    })
}

#[cfg(target_os = "macos")]
fn parse_macos_vm_stat_available(text: &str) -> Option<u64> {
    let mut page_size: u64 = 16_384;
    let mut free_pages: u64 = 0;
    for line in text.lines() {
        if let Some(pos) = line.find("page size of ") {
            let tail = &line[pos + "page size of ".len()..];
            if let Some(num_str) = tail.split_whitespace().next()
                && let Ok(sz) = num_str.parse::<u64>()
                && sz > 0
            {
                page_size = sz;
            }
            continue;
        }
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key_lc = key.trim().to_ascii_lowercase();
        if matches!(
            key_lc.as_str(),
            "pages free" | "pages inactive" | "pages speculative" | "pages purgeable"
        ) && let Ok(n) = val.trim().trim_end_matches('.').parse::<u64>()
        {
            free_pages = free_pages.saturating_add(n);
        }
    }
    (free_pages > 0).then(|| free_pages.saturating_mul(page_size))
}

// ---------------------------------------------------------------------------
// Crash-Safe Chunk Recovery Store (AV2RecoveryStore)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceStamp {
    size: u64,
    modified_nanos: u128,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    dev: u64,
}

impl SourceStamp {
    fn capture(path: &Path) -> std::io::Result<Self> {
        let meta = fs::metadata(path)?;
        let modified_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                size: meta.len(),
                modified_nanos,
                ino: meta.ino(),
                dev: meta.dev(),
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {
                size: meta.len(),
                modified_nanos,
            })
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RecoveryArtifact {
    sha256: String,
    bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RecoveryManifest {
    version: u32,
    identity: String,
    completed: BTreeMap<String, RecoveryArtifact>,
}

#[derive(Debug, Serialize)]
struct RecoveryIdentity {
    version: u32,
    source_path: String,
    source_digest: String,
    ffmpeg_digest: String,
    encoder_digest: String,
    width: u32,
    height: u32,
    bit_depth: u32,
    frames: usize,
    commands: Vec<Vec<String>>,
}

/// Content-addressed, exclusively leased checkpoint directory for chunked AV2 encodes.
/// Completed chunks are validated (IVF header, dimensions, fps, frame count, SHA-256) and
/// installed atomically so crashed or cancelled runs resume without redoing finished work.
pub struct Av2RecoveryStore {
    directory: PathBuf,
    _lease_lock: File,
    manifest: RecoveryManifest,
    source_path: PathBuf,
    source_stamp: SourceStamp,
    output_width: u32,
    output_height: u32,
    fps: f64,
}

impl Av2RecoveryStore {
    pub fn default_root() -> PathBuf {
        if let Some(proj) = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        {
            proj.cache_dir().join("AV2Recovery")
        } else {
            std::env::temp_dir().join("amc-av2-recovery")
        }
    }

    /// Computes total disk usage (in bytes) of the AV2 recovery checkpoint directory.
    pub fn cache_size_bytes(root: &Path) -> u64 {
        fn dir_size(p: &Path) -> u64 {
            let Ok(entries) = fs::read_dir(p) else {
                return 0;
            };
            let mut sum = 0u64;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sum = sum.saturating_add(dir_size(&path));
                } else if let Ok(meta) = entry.metadata() {
                    sum = sum.saturating_add(meta.len());
                }
            }
            sum
        }
        if root.is_dir() { dir_size(root) } else { 0 }
    }

    /// Removes all cached AV2 recovery checkpoints under `root` and returns bytes freed.
    pub fn purge_cache(root: &Path) -> std::io::Result<u64> {
        let bytes = Self::cache_size_bytes(root);
        if root.is_dir() {
            for entry in fs::read_dir(root)?.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                } else {
                    let _ = fs::remove_file(&p);
                }
            }
        }
        Ok(bytes)
    }

    /// Opens or creates an exclusively locked recovery checkpoint for `plan`.
    /// Returns `Ok(None)` if another conversion currently holds the lease for the exact same job.
    pub fn open(
        source: &Path,
        plan: &Av2SegmentPlan,
        ffmpeg_path: &Path,
        avmenc_path: &Path,
        root: &Path,
    ) -> Result<Option<Self>, Av2RunError> {
        let never_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        Self::open_cancellable(source, plan, ffmpeg_path, avmenc_path, root, &never_cancel)
    }

    /// Cancellable variant of [`Self::open`] that checks `cancel` between 256 KiB chunks while
    /// hashing large source masters so cancellation responds promptly during job startup.
    pub fn open_cancellable(
        source: &Path,
        plan: &Av2SegmentPlan,
        ffmpeg_path: &Path,
        avmenc_path: &Path,
        root: &Path,
        cancel: &CancelFlag,
    ) -> Result<Option<Self>, Av2RunError> {
        let stamp = SourceStamp::capture(source)?;
        let mut commands = Vec::with_capacity(plan.segments.len() * 3);
        for seg in &plan.segments {
            let mut av = seg.avmenc_args.clone();
            if let Some(pos) = av.iter().position(|a| a == "-o")
                && pos + 1 < av.len()
            {
                av[pos + 1] = "OUTPUT".to_string();
            }
            commands.push(seg.ffmpeg_args.clone());
            commands.push(av);
            commands.push(vec![seg.index.to_string(), seg.frame_count.to_string()]);
        }

        let canonical_source = fs::canonicalize(source)
            .unwrap_or_else(|_| source.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let identity = RecoveryIdentity {
            version: 1,
            source_path: canonical_source,
            source_digest: sha256_file_hex_cancellable(source, cancel)?,
            ffmpeg_digest: sha256_file_hex_cancellable(ffmpeg_path, cancel)?,
            encoder_digest: sha256_file_hex_cancellable(avmenc_path, cancel)?,
            width: plan.output_width,
            height: plan.output_height,
            bit_depth: plan.bit_depth,
            frames: plan.total_frames,
            commands,
        };
        if SourceStamp::capture(source).ok().as_ref() != Some(&stamp) {
            return Err(Av2RunError::SourceChanged);
        }

        let encoded_id = serde_json::to_vec(&identity)
            .map_err(|e| Av2RunError::Plan(format!("Recovery identity serialization failed: {e}")))?;
        let key = sha256_hex(&encoded_id);

        create_private_dir(root)?;
        let directory = root.join(&key);
        create_private_dir(&directory)?;

        let Some(lease_lock) = acquire_lease(&directory) else {
            return Ok(None);
        };

        let manifest_path = directory.join("manifest.json");
        let mut manifest = RecoveryManifest {
            version: 1,
            identity: key.clone(),
            completed: BTreeMap::new(),
        };

        let expired = fs::metadata(&directory)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .map(|d| d.as_secs() > RECOVERY_MAX_AGE_SECS)
            .unwrap_or(false);

        if !expired
            && is_regular_non_symlink(&manifest_path)
            && fs::metadata(&manifest_path).map(|m| m.len() < 1024 * 1024).unwrap_or(false)
            && let Ok(bytes) = fs::read(&manifest_path)
            && let Ok(existing) = serde_json::from_slice::<RecoveryManifest>(&bytes)
            && existing.version == 1
            && existing.identity == key
        {
            manifest = existing;
        }

        let fps = if plan.fps_denominator == 0 {
            30.0
        } else {
            plan.fps_numerator as f64 / plan.fps_denominator as f64
        };
        let store = Self {
            directory,
            _lease_lock: lease_lock,
            manifest,
            source_path: source.to_path_buf(),
            source_stamp: stamp,
            output_width: plan.output_width,
            output_height: plan.output_height,
            fps,
        };
        store.save_manifest()?;
        store.remove_uncommitted_files();
        Self::prune(root, Some(&store.directory), RECOVERY_MAX_AGE_SECS, RECOVERY_MAX_BYTES);
        Ok(Some(store))
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn validate_source(&self) -> Result<(), Av2RunError> {
        let current = SourceStamp::capture(&self.source_path).map_err(|_| Av2RunError::SourceChanged)?;
        if current != self.source_stamp {
            return Err(Av2RunError::SourceChanged);
        }
        Ok(())
    }

    /// Restores a previously checkpointed segment into `seg.output_ivf` if its IVF structure,
    /// dimensions, frame count, byte size, and SHA-256 all match the manifest.
    pub fn restore(&mut self, seg: &Av2SegmentCommand) -> Result<bool, Av2RunError> {
        self.validate_source()?;
        let key = seg.index.to_string();
        let Some(artifact) = self.manifest.completed.get(&key).cloned() else {
            return Ok(false);
        };
        let file = self.chunk_path(seg.index);
        let accepted = is_regular_non_symlink(&file)
            && self.validate_chunk_ivf(&file, seg.frame_count)
            && fs::metadata(&file).map(|m| m.len() == artifact.bytes).unwrap_or(false)
            && sha256_file_hex(&file).ok().as_deref() == Some(artifact.sha256.as_str());

        if !accepted {
            self.manifest.completed.remove(&key);
            let _ = fs::remove_file(&file);
            let _ = self.save_manifest();
            return Ok(false);
        }

        fs::copy(&file, &seg.output_ivf)?;
        self.validate_source()?;
        Ok(true)
    }

    /// Validates, hashes, and atomically commits a freshly encoded segment into the recovery store.
    pub fn store(&mut self, seg: &Av2SegmentCommand) -> Result<(), Av2RunError> {
        self.validate_source()?;
        if !self.validate_chunk_ivf(&seg.output_ivf, seg.frame_count) {
            return Ok(());
        }
        let bytes = fs::metadata(&seg.output_ivf)?.len();
        let sha = sha256_file_hex(&seg.output_ivf)?;
        let key = seg.index.to_string();
        let retained_bytes: u64 = self
            .manifest
            .completed
            .iter()
            .filter(|(k, _)| k.as_str() != key)
            .map(|(_, a)| a.bytes)
            .sum();
        if bytes > RECOVERY_MAX_BYTES || retained_bytes > RECOVERY_MAX_BYTES - bytes {
            return Ok(());
        }

        let dest = self.chunk_path(seg.index);
        let temp = self
            .directory
            .join(format!("pending_{}", uuid::Uuid::new_v4()));
        let copy_res = fs::copy(&seg.output_ivf, &temp);
        if let Err(e) = copy_res {
            let _ = fs::remove_file(&temp);
            return Err(e.into());
        }
        if let Err(e) = fs::rename(&temp, &dest) {
            let _ = fs::remove_file(&temp);
            return Err(e.into());
        }
        self.validate_source()?;
        self.manifest
            .completed
            .insert(key, RecoveryArtifact { sha256: sha, bytes });
        self.save_manifest()?;
        if let Some(root) = self.directory.parent() {
            Self::prune(root, Some(&self.directory), RECOVERY_MAX_AGE_SECS, RECOVERY_MAX_BYTES);
        }
        Ok(())
    }

    /// Removes the recovery directory while still holding the exclusive lease,
    /// avoiding any drop-and-reacquire window with concurrent processes or forks.
    pub fn discard_owned(self) {
        if is_cache_dir_name(&self.directory) {
            let _ = fs::remove_dir_all(&self.directory);
        }
        // `_lease_lock` is explicitly unlocked and closed on drop.
    }

    /// Removes an idle recovery directory once final IVF/MKV output succeeds.
    pub fn discard(directory: &Path) {
        if !is_cache_dir_name(directory) {
            return;
        }
        if let Some(lock) = acquire_lease(directory) {
            let _ = fs::remove_dir_all(directory);
            let _ = lock.unlock();
        }
    }

    /// Evicts expired or over-budget idle recovery directories (oldest first).
    pub fn prune(root: &Path, excluding: Option<&Path>, max_age_secs: u64, max_bytes: u64) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        let mut jobs: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || !is_cache_dir_name(&path) {
                continue;
            }
            let modified = fs::metadata(&path)
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            let bytes: u64 = fs::read_dir(&path)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|f| {
                    let p = f.path();
                    is_regular_non_symlink(&p)
                        .then(|| fs::metadata(&p).ok().map(|m| m.len()))
                        .flatten()
                })
                .sum();
            jobs.push((path, modified, bytes));
        }

        jobs.sort_by_key(|(_, modified, _)| *modified);
        let mut total: u64 = jobs.iter().map(|(_, _, b)| *b).sum();
        let now = SystemTime::now();

        for (dir, modified, bytes) in jobs {
            if excluding.is_some_and(|ex| ex == dir.as_path()) {
                continue;
            }
            let age_secs = now
                .duration_since(modified)
                .unwrap_or(Duration::ZERO)
                .as_secs();
            if age_secs <= max_age_secs && total <= max_bytes {
                continue;
            }
            if let Some(lock) = acquire_lease(&dir) {
                if fs::remove_dir_all(&dir).is_ok() {
                    total = total.saturating_sub(bytes);
                }
                let _ = lock.unlock();
            }
        }
    }

    fn validate_chunk_ivf(&self, path: &Path, expected_frames: usize) -> bool {
        if !is_regular_non_symlink(path) {
            return false;
        }
        let Some(header) = parse_ivf_header_file(path) else {
            return false;
        };
        if !header.is_av2()
            || header.width as u32 != self.output_width
            || header.height as u32 != self.output_height
        {
            return false;
        }
        let Some(fps) = header.fps() else {
            return false;
        };
        if (fps - self.fps).abs() >= 0.001 {
            return false;
        }
        scan_ivf_frame_records(path)
            .map(|(_, records)| records.len() == expected_frames)
            .unwrap_or(false)
    }

    fn chunk_path(&self, index: usize) -> PathBuf {
        self.directory.join(format!("chunk_{index}.ivf"))
    }

    fn save_manifest(&self) -> std::io::Result<()> {
        let data = serde_json::to_vec(&self.manifest)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let tmp = self
            .directory
            .join(format!("manifest_{}.tmp", uuid::Uuid::new_v4()));
        if let Err(e) = fs::write(&tmp, data) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, self.directory.join("manifest.json")) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(())
    }

    fn remove_uncommitted_files(&self) {
        let keep: HashSet<String> = self
            .manifest
            .completed
            .keys()
            .map(|k| format!("chunk_{k}.ivf"))
            .collect();
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_regular_non_symlink(&path) {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && (name.starts_with("pending_")
                    || (name.starts_with("manifest_") && name.ends_with(".tmp"))
                    || (name.starts_with("chunk_") && !keep.contains(name)))
            {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

impl Drop for Av2RecoveryStore {
    fn drop(&mut self) {
        // Explicitly unlock the open file description (`LOCK_UN`) so a concurrent
        // sibling `fork()` before `exec()` cannot keep the flock held past drop.
        let _ = self._lease_lock.unlock();
    }
}

fn is_cache_dir_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_regular_non_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.is_file() && !m.file_type().is_symlink())
        .unwrap_or(false)
}

fn sha256_file_hex_cancellable(
    path: &Path,
    cancel: &CancelFlag,
) -> Result<String, Av2RunError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Av2RunError::Cancelled);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn acquire_lease(directory: &Path) -> Option<File> {
    let lock_path = directory.join("lease.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

// ---------------------------------------------------------------------------
// AV2 Audio Staging & Timing Extraction (Opus / AAC -> MatroskaAudioTrack)
// ---------------------------------------------------------------------------

fn run_cancellable_ffmpeg(
    ffmpeg_path: &Path,
    args: &[String],
    cancel: &CancelFlag,
) -> Result<std::process::Output, Av2RunError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }
    let mut child = Command::new(ffmpeg_path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let status = crate::converter::wait_child_cancellable(&mut child, cancel)?;
    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }
    Ok(std::process::Output {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
    })
}

/// Stages source audio through FFmpeg into Opus or AAC-LC, extracts Matroska `DiscardPadding`
/// and `framecrc` packet timestamps, and returns Matroska-ready audio track(s) for muxing.
/// Returns `Ok(Vec::new())` when `audio_codec == Av2AudioCodec::None` or the source has no audio.
pub fn extract_av2_audio_tracks(
    ffmpeg_path: &Path,
    input: &Path,
    scratch_dir: &Path,
    trim: Av2TrimPlan,
    audio_codec: Av2AudioCodec,
    audio_bitrate_kbps: u32,
    cancel: &CancelFlag,
) -> Result<Vec<MatroskaAudioTrack>, Av2RunError> {
    if audio_codec == Av2AudioCodec::None {
        return Ok(Vec::new());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }

    // Step 1: Stage audio into a routed Matroska file with the requested codec & trim range.
    let routed_mkv = scratch_dir.join("routed_audio.mkv");
    let mut stage_args: Vec<String> = vec!["-y".into(), "-nostdin".into()];
    stage_args.extend(trim.input_args());
    stage_args.push("-i".into());
    stage_args.push(input.to_string_lossy().into_owned());
    stage_args.extend(trim.output_args());
    stage_args.extend([
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-map".into(),
        "0:a:0?".into(),
    ]);
    let kbps = format!("{}k", audio_bitrate_kbps.clamp(32, 512));
    match audio_codec {
        Av2AudioCodec::Opus => {
            // Normalize surround layouts like `5.1(side)` to Opus-supported layouts (`7.1|5.1|stereo|mono`)
            // so `libopus` does not abort with "Invalid channel layout for specified mapping family -1".
            stage_args.extend([
                "-af".into(),
                "aformat=channel_layouts=7.1|5.1|stereo|mono".into(),
                "-c:a".into(),
                "libopus".into(),
                "-b:a".into(),
                kbps,
            ]);
        }
        Av2AudioCodec::Aac => {
            stage_args.extend([
                "-c:a".into(),
                "aac".into(),
                "-profile:a".into(),
                "aac_low".into(),
                "-b:a".into(),
                kbps,
            ]);
        }
        Av2AudioCodec::None => return Ok(Vec::new()),
    }
    stage_args.push(routed_mkv.to_string_lossy().into_owned());

    let stage_out = run_cancellable_ffmpeg(ffmpeg_path, &stage_args, cancel)?;

    // If source has no audio streams, FFmpeg exits non-zero saying output file does not contain any stream.
    if !stage_out.status.success() {
        let stderr = String::from_utf8_lossy(&stage_out.stderr);
        if stderr.contains("does not contain any stream")
            || stderr.contains("matches no streams")
            || stderr.contains("Output file is empty")
        {
            return Ok(Vec::new());
        }
        return Err(Av2RunError::ProcessFailed(extract_ffmpeg_error_reason(
            &stderr,
            stage_out.status.code(),
        )));
    }
    if !routed_mkv.exists() || fs::metadata(&routed_mkv).map(|m| m.len() == 0).unwrap_or(true) {
        return Ok(Vec::new());
    }

    // Step 2: Read exact DiscardPadding values from the routed Matroska before elementary demux.
    let routed_bytes = fs::read(&routed_mkv)?;
    let discard_paddings = extract_matroska_discard_padding(&routed_bytes);
    let track_padding = discard_paddings.as_ref().and_then(|v| v.first()).map(Vec::as_slice);

    // Step 3: Capture packet-level framecrc timing manifest from routed_audio.mkv.
    let crc_args = vec![
        "-nostdin".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        routed_mkv.to_string_lossy().into_owned(),
        "-map".into(),
        "0:a:0".into(),
        "-c:a".into(),
        "copy".into(),
        "-f".into(),
        "framecrc".into(),
        "-".into(),
    ];
    let crc_out = run_cancellable_ffmpeg(ffmpeg_path, &crc_args, cancel)?;
    if !crc_out.status.success() {
        let stderr = String::from_utf8_lossy(&crc_out.stderr);
        return Err(Av2RunError::ProcessFailed(extract_ffmpeg_error_reason(
            &stderr,
            crc_out.status.code(),
        )));
    }
    let manifest = String::from_utf8_lossy(&crc_out.stdout);

    // Step 4: Extract elementary audio stream (Ogg Opus or ADTS AAC) without re-encoding.
    let (elem_path, elem_fmt) = match audio_codec {
        Av2AudioCodec::Opus => (scratch_dir.join("audio.ogg"), "ogg"),
        Av2AudioCodec::Aac => (scratch_dir.join("audio.aac"), "adts"),
        Av2AudioCodec::None => return Ok(Vec::new()),
    };
    let elem_args = vec![
        "-y".into(),
        "-nostdin".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        routed_mkv.to_string_lossy().into_owned(),
        "-map".into(),
        "0:a:0".into(),
        "-c:a".into(),
        "copy".into(),
        "-f".into(),
        elem_fmt.into(),
        elem_path.to_string_lossy().into_owned(),
    ];
    let elem_out = run_cancellable_ffmpeg(ffmpeg_path, &elem_args, cancel)?;
    if !elem_out.status.success() {
        let stderr = String::from_utf8_lossy(&elem_out.stderr);
        return Err(Av2RunError::ProcessFailed(extract_ffmpeg_error_reason(
            &stderr,
            elem_out.status.code(),
        )));
    }
    let elem_bytes = fs::read(&elem_path)?;

    let raw_track = match audio_codec {
        Av2AudioCodec::Opus => parse_ogg_opus(&elem_bytes)
            .map(|t| t.to_matroska_track())
            .ok_or_else(|| {
                Av2RunError::ProcessFailed("Failed to parse staged Ogg Opus stream for AV2 MKV".into())
            })?,
        Av2AudioCodec::Aac => parse_aac_adts(&elem_bytes)
            .map(|t| t.to_matroska_track())
            .ok_or_else(|| {
                Av2RunError::ProcessFailed("Failed to parse staged ADTS AAC stream for AV2 MKV".into())
            })?,
        Av2AudioCodec::None => return Ok(Vec::new()),
    };

    let timed_track = apply_audio_packet_timing(&manifest, &raw_track, track_padding)
        .unwrap_or(raw_track);
    Ok(vec![timed_track])
}

// ---------------------------------------------------------------------------
// Single & Chunked Pipe Runner
// ---------------------------------------------------------------------------

/// Parses encoded frame count from an `avmenc` stderr status line (e.g. `Pass 1/1 frame  42/120`).
pub fn parse_avmenc_encoded_frame(text: &str) -> Option<u64> {
    let mut best = None;
    for part in text.split(['\r', '\n']) {
        if let Some(pos) = part.rfind("frame") {
            let after = part[pos + 5..].trim_start();
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>() {
                best = Some(best.map_or(n, |prev: u64| prev.max(n)));
            }
        }
    }
    best
}

fn run_ffmpeg_to_avmenc_pipe_with_progress<F>(
    ffmpeg_path: &Path,
    avmenc_path: &Path,
    ffmpeg_args: &[String],
    avmenc_args: &[String],
    cancel: &CancelFlag,
    mut on_frame: Option<F>,
) -> Result<(), Av2RunError>
where
    F: FnMut(u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }

    let mut ff_child = Command::new(ffmpeg_path)
        .args(ffmpeg_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let ff_stdout = ff_child
        .stdout
        .take()
        .ok_or_else(|| Av2RunError::ProcessFailed("Failed to capture ffmpeg stdout".into()))?;
    let ff_stderr = ff_child.stderr.take();
    let ff_err_handle = thread::spawn(move || {
        const MAX_STDERR_BYTES: usize = 64 * 1024;
        let mut ring: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
        if let Some(mut e) = ff_stderr {
            let mut chunk = [0u8; 4096];
            loop {
                match e.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        if n >= MAX_STDERR_BYTES {
                            ring.clear();
                            ring.extend(&chunk[n - MAX_STDERR_BYTES..n]);
                        } else {
                            let overflow = (ring.len() + n).saturating_sub(MAX_STDERR_BYTES);
                            if overflow > 0 {
                                ring.drain(..overflow);
                            }
                            ring.extend(&chunk[..n]);
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let bytes: Vec<u8> = ring.into_iter().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    });

    let mut avm_child = match Command::new(avmenc_path)
        .args(avmenc_args)
        .stdin(Stdio::from(ff_stdout))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = ff_child.kill();
            let _ = ff_child.wait();
            let _ = ff_err_handle.join();
            return Err(Av2RunError::Io(e));
        }
    };

    let latest_frame = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let latest_frame_bg = Arc::clone(&latest_frame);
    let avm_stderr = avm_child.stderr.take();
    let avm_err_handle = thread::spawn(move || {
        const MAX_STDERR_BYTES: usize = 64 * 1024;
        let mut full = String::new();
        if let Some(mut e) = avm_stderr {
            let mut buf = [0u8; 1024];
            let mut tail = String::new();
            loop {
                match e.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]);
                        full.push_str(&chunk);
                        if full.len() > MAX_STDERR_BYTES {
                            let mut trim_to = full.len() - MAX_STDERR_BYTES;
                            while trim_to < full.len() && !full.is_char_boundary(trim_to) {
                                trim_to += 1;
                            }
                            full.drain(..trim_to);
                        }
                        tail.push_str(&chunk);
                        if let Some(frame) = parse_avmenc_encoded_frame(&tail) {
                            latest_frame_bg.fetch_max(frame, Ordering::Relaxed);
                        }
                        if tail.len() > 256 {
                            let mut keep = tail.len() - 128;
                            while keep < tail.len() && !tail.is_char_boundary(keep) {
                                keep += 1;
                            }
                            tail.drain(..keep);
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        full
    });

    let mut last_reported = 0u64;
    let avm_status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = avm_child.kill();
            let _ = avm_child.wait();
            let _ = ff_child.kill();
            let _ = ff_child.wait();
            let _ = avm_err_handle.join();
            let _ = ff_err_handle.join();
            return Err(Av2RunError::Cancelled);
        }
        if let Some(ref mut cb) = on_frame {
            let cur = latest_frame.load(Ordering::Relaxed);
            if cur > last_reported {
                last_reported = cur;
                cb(cur);
            }
        }
        match avm_child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(err) => {
                let _ = avm_child.kill();
                let _ = avm_child.wait();
                let _ = ff_child.kill();
                let _ = ff_child.wait();
                let _ = avm_err_handle.join();
                let _ = ff_err_handle.join();
                return Err(Av2RunError::Io(err));
            }
        }
        thread::sleep(std::time::Duration::from_millis(40));
    };
    if let Some(ref mut cb) = on_frame {
        let cur = latest_frame.load(Ordering::Relaxed);
        if cur > last_reported {
            cb(cur);
        }
    }
    // Check whether upstream ffmpeg already exited with an error before killing it, so an
    // ffmpeg decode/filter failure isn't masked by avmenc's generic EOF error.
    let ff_exited_before_kill = ff_child.try_wait().ok().flatten();
    if ff_exited_before_kill.is_none() && (cancel.load(Ordering::Relaxed) || !avm_status.success())
    {
        let _ = ff_child.kill();
    }
    let ff_status = match ff_exited_before_kill {
        Some(status) => status,
        None => wait_child_cancellable(&mut ff_child, cancel)?,
    };

    let avm_err = avm_err_handle.join().unwrap_or_default();
    let ff_err = ff_err_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }
    if ff_exited_before_kill.is_some_and(|s| !s.success()) {
        return Err(Av2RunError::ProcessFailed(extract_ffmpeg_error_reason(
            &ff_err,
            ff_status.code(),
        )));
    }
    if !avm_status.success() {
        return Err(Av2RunError::ProcessFailed(extract_avmenc_error_reason(
            &avm_err,
            avm_status.code(),
        )));
    }
    if !ff_status.success() {
        return Err(Av2RunError::ProcessFailed(extract_ffmpeg_error_reason(
            &ff_err,
            ff_status.code(),
        )));
    }
    Ok(())
}

fn run_ffmpeg_to_avmenc_pipe(
    ffmpeg_path: &Path,
    avmenc_path: &Path,
    ffmpeg_args: &[String],
    avmenc_args: &[String],
    cancel: &CancelFlag,
) -> Result<(), Av2RunError> {
    run_ffmpeg_to_avmenc_pipe_with_progress::<fn(u64)>(
        ffmpeg_path,
        avmenc_path,
        ffmpeg_args,
        avmenc_args,
        cancel,
        None,
    )
}

/// Runs an end-to-end AV2 export (single or memory-bounded parallel chunked `ffmpeg | avmenc`
/// with crash-safe `Av2RecoveryStore` checkpoints, IVF concatenation, Opus/AAC audio staging,
/// and pure-Rust Matroska `.mkv` muxing).
#[allow(clippy::too_many_arguments)]
pub fn run_av2_conversion<F>(
    ffmpeg_path: &Path,
    avmenc_path: &Path,
    input: &Path,
    output: &Path,
    geometry: &Av2SourceGeometry,
    trim: Av2TrimPlan,
    crop: Option<&CropRect>,
    settings: &Av2Settings,
    metadata: Option<&MatroskaMetadata>,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(), Av2RunError>
where
    F: FnMut(FfmpegProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(Av2RunError::Cancelled);
    }

    let existed_before = output.exists();
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let scratch = tempfile::tempdir()?;
    let target_ivf: PathBuf = match settings.container {
        Av2Container::Ivf => output.to_path_buf(),
        Av2Container::Mkv => scratch.path().join("encoded.ivf"),
    };

    let mut active_recovery_store: Option<Av2RecoveryStore> = None;

    let (out_w, out_h, fps_num, fps_den, keyframe_indices) = if let Some(plan) =
        build_av2_segment_plan(input, scratch.path(), geometry, trim, crop, settings)
            .map_err(Av2RunError::Plan)?
    {
        let total = plan.segments.len();
        let recovery_root = Av2RecoveryStore::default_root();
        let recovery = match Av2RecoveryStore::open_cancellable(
            input,
            &plan,
            ffmpeg_path,
            avmenc_path,
            &recovery_root,
            &cancel,
        ) {
            Ok(store) => store,
            Err(err @ (Av2RunError::SourceChanged | Av2RunError::Cancelled)) => return Err(err),
            Err(_) => None,
        };
        let recovery_mutex = Mutex::new(recovery);

        let mem_snap = read_system_memory_snapshot();
        let max_workers = mem_snap
            .worker_limit(plan.output_width, plan.output_height, plan.bit_depth, total, 0)
            .max(1);

        let mut completed = 0usize;
        let mut seg_paths = vec![PathBuf::new(); total];

        // Process chunks in memory-bounded waves so peak RAM stays within `Av2MemorySnapshot`.
        for wave in plan.segments.chunks(max_workers) {
            if cancel.load(Ordering::Relaxed) {
                return Err(Av2RunError::Cancelled);
            }
            let wave_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let wave_results: Vec<Result<(usize, PathBuf), Av2RunError>> = thread::scope(|scope| {
                // Propagate outer `cancel` into `wave_cancel` while this wave is active.
                let wave_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let outer_cancel = Arc::clone(&cancel);
                let inner_cancel = Arc::clone(&wave_cancel);
                let done_flag = Arc::clone(&wave_done);
                let forwarder = scope.spawn(move || {
                    while !done_flag.load(Ordering::Acquire) {
                        if outer_cancel.load(Ordering::Relaxed) {
                            inner_cancel.store(true, Ordering::Release);
                            break;
                        }
                        thread::sleep(std::time::Duration::from_millis(40));
                    }
                });

                let handles: Vec<_> = wave
                    .iter()
                    .map(|seg| {
                        let cancel_ref = &wave_cancel;
                        let rec_ref = &recovery_mutex;
                        scope.spawn(move || {
                            // Try restoring already-checkpointed chunk first.
                            let restored = {
                                let mut guard = rec_ref.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(store) = guard.as_mut() {
                                    store.restore(seg)?
                                } else {
                                    false
                                }
                            };
                            if !restored {
                                if let Err(err) = run_ffmpeg_to_avmenc_pipe(
                                    ffmpeg_path,
                                    avmenc_path,
                                    &seg.ffmpeg_args,
                                    &seg.avmenc_args,
                                    cancel_ref,
                                ) {
                                    // Cancel sibling workers in the same wave promptly on failure.
                                    cancel_ref.store(true, Ordering::Release);
                                    return Err(err);
                                }
                                let mut guard = rec_ref.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(store) = guard.as_mut()
                                    && let Err(err) = store.store(seg)
                                {
                                    cancel_ref.store(true, Ordering::Release);
                                    return Err(err);
                                }
                            }
                            Ok((seg.index, seg.output_ivf.clone()))
                        })
                    })
                    .collect();

                let results = handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| {
                            wave_cancel.store(true, Ordering::Release);
                            Err(Av2RunError::ProcessFailed("AV2 worker panicked".into()))
                        })
                    })
                    .collect();
                wave_done.store(true, Ordering::Release);
                let _ = forwarder.join();
                results
            });

            // Surface real worker failures ahead of sibling cancellation errors.
            let mut first_real_err: Option<Av2RunError> = None;
            let mut saw_cancel = false;
            let mut ok_segments = Vec::with_capacity(wave_results.len());
            for res in wave_results {
                match res {
                    Ok(pair) => ok_segments.push(pair),
                    Err(Av2RunError::Cancelled) => saw_cancel = true,
                    Err(err) => {
                        if first_real_err.is_none() {
                            first_real_err = Some(err);
                        }
                    }
                }
            }
            if let Some(err) = first_real_err {
                return Err(err);
            }
            if saw_cancel {
                return Err(Av2RunError::Cancelled);
            }
            for (idx, path) in ok_segments {
                seg_paths[idx] = path;
                completed += 1;
                on_progress(FfmpegProgress {
                    fraction: (completed as f64 / total as f64) * 0.88,
                    ..Default::default()
                });
            }
        }

        let concat = match concatenate_ivf_segments(&seg_paths, &target_ivf) {
            Ok(c) => c,
            Err(err) => {
                if settings.container == Av2Container::Ivf && !existed_before {
                    let _ = std::fs::remove_file(output);
                }
                return Err(err.into());
            }
        };
        active_recovery_store = recovery_mutex.into_inner().ok().flatten();
        (
            concat.width as u32,
            concat.height as u32,
            concat.fps_numerator,
            concat.fps_denominator,
            concat.keyframe_indices,
        )
    } else {
        let cmd = build_av2_command(input, &target_ivf, geometry, trim, crop, settings)
            .map_err(Av2RunError::Plan)?;
        let eff_dur = match trim.end {
            Some(e) if e > trim.start => Some(e - trim.start),
            _ => geometry.duration_secs.map(|d| (d - trim.start).max(0.1)),
        };
        let fps = cmd.fps_numerator as f64 / cmd.fps_denominator.max(1) as f64;
        let expected_frames = eff_dur
            .map(|d| (d * fps).round().max(1.0))
            .unwrap_or(1.0);
        on_progress(FfmpegProgress {
            fraction: 0.05,
            ..Default::default()
        });
        if let Err(err) = run_ffmpeg_to_avmenc_pipe_with_progress(
            ffmpeg_path,
            avmenc_path,
            &cmd.ffmpeg_args,
            &cmd.avmenc_args,
            &cancel,
            Some(|frame: u64| {
                let frac = 0.05 + ((frame as f64 / expected_frames).clamp(0.0, 1.0) * 0.83);
                on_progress(FfmpegProgress {
                    fraction: frac,
                    frame: Some(frame),
                    ..Default::default()
                });
            }),
        ) {
            if settings.container == Av2Container::Ivf && !existed_before {
                let _ = fs::remove_file(output);
            }
            return Err(err);
        }
        on_progress(FfmpegProgress {
            fraction: 0.88,
            ..Default::default()
        });
        let detected_keys = amc_core::detect_ivf_keyframe_indices(&target_ivf)
            .unwrap_or_else(|_| vec![0]);
        (
            cmd.output_width,
            cmd.output_height,
            cmd.fps_numerator,
            cmd.fps_denominator,
            detected_keys,
        )
    };

    if settings.container == Av2Container::Mkv {
        let audio_bitrate_kbps = match settings.audio_bitrate {
            amc_core::AudioBitrate::K128 => 128,
            amc_core::AudioBitrate::K192 => 192,
            amc_core::AudioBitrate::K256 => 256,
            amc_core::AudioBitrate::K320 => 320,
        };
        let audio_tracks = extract_av2_audio_tracks(
            ffmpeg_path,
            input,
            scratch.path(),
            trim,
            settings.audio_codec,
            audio_bitrate_kbps,
            &cancel,
        )?;
        on_progress(FfmpegProgress {
            fraction: 0.94,
            ..Default::default()
        });
        let resolved_bits = settings.bit_depth.resolve(geometry.bit_depth);
        let color_meta = resolve_av2_matroska_color(input, resolved_bits);
        let video_track =
            MatroskaVideoTrack::av2(out_w, out_h, fps_num, fps_den, None).with_color(color_meta);
        if let Err(err) = write_matroska_from_ivf(
            output,
            &video_track,
            &target_ivf,
            &keyframe_indices,
            &audio_tracks,
            metadata,
        ) {
            if !existed_before {
                let _ = fs::remove_file(output);
            }
            return Err(err.into());
        }
    }

    if let Some(store) = active_recovery_store {
        store.discard_owned();
    }

    on_progress(FfmpegProgress {
        fraction: 1.0,
        finished: true,
        ..Default::default()
    });
    Ok(())
}

fn resolve_av2_matroska_color(input: &Path, bits_per_channel: u32) -> amc_core::MatroskaColorMetadata {
    let mut meta = amc_core::MatroskaColorMetadata {
        bits_per_channel: Some(bits_per_channel),
        matrix_coefficients: Some(1),
        transfer_characteristics: Some(1),
        primaries: Some(1),
        range: Some(1),
    };
    if let Ok(native) = amc_metadata::probe_path(input)
        && let Some(v) = native.video_tracks.first()
    {
        if let Some(p) = v.color_primaries.as_deref() {
            meta.primaries = Some(match p.to_ascii_lowercase().as_str() {
                "bt2020" => 9,
                "smpte431" => 11,
                "smpte432" | "display-p3" => 12,
                "bt470bg" => 5,
                "smpte170m" => 6,
                _ => 1,
            });
        }
        if let Some(t) = v.color_transfer.as_deref() {
            meta.transfer_characteristics = Some(match t.to_ascii_lowercase().as_str() {
                "smpte2084" | "pq" => 16,
                "arib-std-b67" | "hlg" => 18,
                "iec61966-2-1" | "srgb" => 13,
                "bt2020-10" => 14,
                "bt2020-12" => 15,
                "smpte170m" => 6,
                _ => 1,
            });
        }
        if let Some(m) = v.color_matrix.as_deref() {
            meta.matrix_coefficients = Some(match m.to_ascii_lowercase().as_str() {
                "bt2020nc" | "bt2020" => 9,
                "bt2020c" => 10,
                "bt470bg" => 5,
                "smpte170m" => 6,
                _ => 1,
            });
        }
        if let Some(full) = v.full_range {
            meta.range = Some(if full { 2 } else { 1 });
        }
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use amc_core::{IvfHeader, MatroskaVideoFrame, write_matroska_from_frames};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    fn write_synthetic_ivf(path: &Path, w: u16, h: u16, fps_num: u32, fps_den: u32, frames: &[&[u8]]) {
        let hdr = IvfHeader {
            fourcc: "AV02".to_string(),
            width: w,
            height: h,
            fps_numerator: fps_num,
            fps_denominator: fps_den,
            frame_count: frames.len() as u32,
        };
        let mut buf = hdr.to_bytes().to_vec();
        for (pts, payload) in frames.iter().enumerate() {
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(&(pts as u64).to_le_bytes());
            buf.extend_from_slice(payload);
        }
        fs::write(path, buf).unwrap();
    }

    #[test]
    fn recovery_store_checkpoints_restores_and_rejects_corrupted_chunks() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("source.mp4");
        let fake_ff = tmp.path().join("ffmpeg");
        let fake_avm = tmp.path().join("avmenc");
        fs::write(&src, b"source-bytes-v1").unwrap();
        fs::write(&fake_ff, b"ffmpeg-bin").unwrap();
        fs::write(&fake_avm, b"avmenc-bin").unwrap();

        let seg_out = tmp.path().join("seg0.ivf");
        let plan = Av2SegmentPlan {
            segments: vec![Av2SegmentCommand {
                index: 0,
                ffmpeg_args: vec!["-i".into(), "src".into()],
                avmenc_args: vec!["-o".into(), seg_out.to_string_lossy().into_owned()],
                output_ivf: seg_out.clone(),
                frame_count: 2,
            }],
            output_width: 320,
            output_height: 180,
            bit_depth: 10,
            total_frames: 2,
            effective_duration: Some(2.0 / 24.0),
            fps_numerator: 24,
            fps_denominator: 1,
        };

        let root = tmp.path().join("recovery");
        let mut store = Av2RecoveryStore::open(&src, &plan, &fake_ff, &fake_avm, &root)
            .unwrap()
            .expect("lease acquired");

        // Second concurrent open for same job returns None (leased).
        assert!(
            Av2RecoveryStore::open(&src, &plan, &fake_ff, &fake_avm, &root)
                .unwrap()
                .is_none()
        );

        assert!(!store.restore(&plan.segments[0]).unwrap());
        write_synthetic_ivf(&seg_out, 320, 180, 24, 1, &[&[1, 2, 3], &[4, 5, 6]]);
        store.store(&plan.segments[0]).unwrap();

        // Remove working segment and verify restore recovers it byte-for-byte.
        fs::remove_file(&seg_out).unwrap();
        assert!(store.restore(&plan.segments[0]).unwrap());
        assert!(seg_out.exists());

        // Corrupt cached chunk and verify restore rejects and cleans it up.
        let cached = store.directory().join("chunk_0.ivf");
        fs::write(&cached, b"corrupted").unwrap();
        fs::remove_file(&seg_out).unwrap();
        assert!(!store.restore(&plan.segments[0]).unwrap());
        assert!(!cached.exists());

        let dir = store.directory().to_path_buf();
        drop(store);
        Av2RecoveryStore::discard(&dir);
        assert!(!dir.exists());
    }

    #[test]
    fn stages_real_opus_and_aac_audio_into_matroska() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("tone.mkv");
        let status = Command::new(&ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x64:d=0.5:r=24",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=0.5",
                "-c:v",
                "libx264",
                "-c:a",
                "pcm_s16le",
                &src.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success());

        let cancel = Arc::new(AtomicBool::new(false));
        for codec in [Av2AudioCodec::Opus, Av2AudioCodec::Aac] {
            let stage_dir = tmp.path().join(format!("stage_{codec:?}"));
            fs::create_dir_all(&stage_dir).unwrap();
            let tracks = extract_av2_audio_tracks(
                &ffmpeg,
                &src,
                &stage_dir,
                Av2TrimPlan::new(None, None),
                codec,
                128,
                &cancel,
            )
            .expect("audio staging succeeds");
            assert_eq!(tracks.len(), 1);
            assert!(!tracks[0].frames.is_empty());

            let out_mkv = stage_dir.join("muxed.mkv");
            let vtrack = MatroskaVideoTrack::av2(64, 64, 24, 1, None);
            write_matroska_from_frames(
                &out_mkv,
                &vtrack,
                &[MatroskaVideoFrame {
                    data: vec![0x12, 0x00, 0x0A],
                    is_keyframe: true,
                }],
                &tracks,
                None,
            )
            .expect("muxes with audio");
            assert!(fs::metadata(&out_mkv).unwrap().len() > 200);
        }
    }

    #[test]
    fn parses_avmenc_stderr_frame_progress() {
        assert_eq!(
            parse_avmenc_encoded_frame("Pass 1/1 frame   42/120    12345B"),
            Some(42)
        );
        assert_eq!(
            parse_avmenc_encoded_frame("frame 10/100\rPass 1/1 frame  87/100"),
            Some(87)
        );
        assert_eq!(parse_avmenc_encoded_frame("starting encoder..."), None);
    }
}

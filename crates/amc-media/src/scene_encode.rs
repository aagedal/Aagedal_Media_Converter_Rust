//! Parallel per-scene quality-targeted encoding engine (`amc-media`).
//!
//! Orchestrates:
//! 1. Source geometry & HDR10 metadata probing via `ffprobe`
//! 2. Streaming scene-cut detection (`scdet`) with live progress & cancellation
//! 3. RAM-bounded parallel chunk workers with LPT (longest-scene-first) scheduling
//! 4. Lossless FFV1 reference slicing (`-ss` + `-copyts` + half-open `trim`)
//! 5. Per-scene adaptive CRF search scored by `libvmaf` (with 4K/NEG auto-fallback)
//!    and/or parallel `ssimulacra2_rs`
//! 6. Crash-safe SHA-256 checkpoint recovery (`SceneRecoveryStore`)
//! 7. Lossless chunk concatenation + audio/subtitle/chapter/attachment remux

use crate::analytics::{ffmpeg_supports_filter, measure_ssimulacra2_frames};
use crate::av2::read_system_memory_snapshot;
use crate::binaries::MediaBinaries;
use crate::converter::{CancelFlag, spawn_cancel_watchdog, wait_child_cancellable};
use amc_core::{
    CrfSearchDecision, CrfSearchState, HdrColorParams, QualityAggregation,
    SceneClassification, SceneEncodeConfig, SceneOptimizationStats, SceneProbePoint, SceneResult,
    SceneSegment, SceneSourceInfo, aggregate_frame_scores, build_scene_concat_mux_args,
    build_scene_encode_args, build_scene_extract_args, build_scene_vmaf_args,
    compute_scene_optimization_stats, parse_ffmpeg_out_time, parse_vmaf_json_frames,
    plan_scenes_from_cuts, recommended_scene_workers, score_harmonic_mean, score_percentile,
    sha256_file_hex, sha256_hex,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Instant, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SceneEncodeError {
    #[error("Required binary '{0}' was not found")]
    MissingBinary(&'static str),
    #[error("FFmpeg does not support required filter '{0}'")]
    MissingFilter(&'static str),
    #[error("FFmpeg does not support encoder '{0}'")]
    MissingEncoder(String),
    #[error("Scene optimization cancelled")]
    Cancelled,
    #[error("Source file changed during scene optimization; retry to start a fresh run")]
    SourceChanged,
    #[error("Failed to probe source video: {0}")]
    ProbeFailed(String),
    #[error("Scene optimization failed during {stage} (exit {code:?}): {stderr}")]
    ProcessFailed {
        stage: String,
        code: Option<i32>,
        stderr: String,
    },
    #[error("No quality metric score could be measured: {0}")]
    NoQualityData(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Live progress & telemetry events emitted during a per-scene optimization run.
#[derive(Debug, Clone)]
pub enum SceneEncodeEvent {
    Probed {
        info: SceneSourceInfo,
    },
    DetectingScenesProgress {
        progress: f32,
        cuts_found: usize,
    },
    ScenesPlanned {
        scenes: Vec<SceneSegment>,
        resumed_count: usize,
        workers: usize,
    },
    SceneStarted {
        index: usize,
        total: usize,
    },
    SceneProbed {
        index: usize,
        probe_num: usize,
        crf: u8,
        vmaf: Option<f64>,
        ssim2: Option<f64>,
    },
    SceneCompleted {
        result: SceneResult,
        completed: usize,
        total: usize,
    },
    Muxing {
        progress: f32,
    },
    Finished {
        output_path: PathBuf,
        stats: SceneOptimizationStats,
        scenes: Vec<SceneResult>,
    },
}

/// Final outcome returned by [`run_scene_encode`].
#[derive(Debug, Clone)]
pub struct SceneEncodeOutcome {
    pub output_path: PathBuf,
    pub source_info: SceneSourceInfo,
    pub stats: SceneOptimizationStats,
    pub scenes: Vec<SceneResult>,
}

// ---------------------------------------------------------------------------
// Preflight & Encoder Capability Checks
// ---------------------------------------------------------------------------

/// Checks whether the FFmpeg binary supports a named encoder (video, audio, or subtitle),
/// cached per binary path.
pub fn ffmpeg_supports_encoder(ffmpeg_path: &Path, encoder_name: &str) -> bool {
    static ENCODER_CACHE: OnceLock<Mutex<BTreeMap<PathBuf, HashSet<String>>>> = OnceLock::new();
    let cache = ENCODER_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let key = ffmpeg_path.to_path_buf();
    if let Some(set) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return set.contains(encoder_name);
    }

    let Ok(out) = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let set: HashSet<String> = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            if flags.len() >= 6 && matches!(flags.as_bytes().first(), Some(b'V' | b'A' | b'S')) {
                parts.next().map(str::to_string)
            } else {
                None
            }
        })
        .collect();
    let ok = set.contains(encoder_name);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, set);
    ok
}

/// Verifies required binaries, filters, and encoder before starting a run.
pub fn check_scene_encode_preflight(
    bins: &MediaBinaries,
    config: &SceneEncodeConfig,
) -> Result<(PathBuf, PathBuf, Option<PathBuf>), SceneEncodeError> {
    let ffmpeg = bins
        .ffmpeg
        .clone()
        .ok_or(SceneEncodeError::MissingBinary("ffmpeg"))?;
    let ffprobe = bins
        .ffprobe
        .clone()
        .ok_or(SceneEncodeError::MissingBinary("ffprobe"))?;

    if !ffmpeg_supports_filter(&ffmpeg, "scdet") {
        return Err(SceneEncodeError::MissingFilter("scdet"));
    }
    if config.metric.uses_vmaf() && !ffmpeg_supports_filter(&ffmpeg, "libvmaf") {
        return Err(SceneEncodeError::MissingFilter("libvmaf"));
    }
    let enc = config.codec.ffmpeg_encoder();
    if !ffmpeg_supports_encoder(&ffmpeg, enc) {
        return Err(SceneEncodeError::MissingEncoder(enc.to_string()));
    }
    let ssim2 = if config.metric.uses_ssimulacra2() {
        Some(
            bins.ssimulacra2
                .clone()
                .ok_or(SceneEncodeError::MissingBinary("ssimulacra2_rs"))?,
        )
    } else {
        bins.ssimulacra2.clone()
    };

    Ok((ffmpeg, ffprobe, ssim2))
}

// ---------------------------------------------------------------------------
// Source Geometry & HDR10 Probing
// ---------------------------------------------------------------------------

fn parse_rational(raw: &str) -> Option<(u32, u32)> {
    let (a, b) = raw.split_once('/')?;
    let num: u32 = a.trim().parse().ok()?;
    let den: u32 = b.trim().parse().ok()?;
    if num > 0 && den > 0 {
        Some((num, den))
    } else {
        None
    }
}

fn rational_to_f64(raw: &str) -> Option<f64> {
    if let Some((a, b)) = raw.split_once('/') {
        let num: f64 = a.trim().parse().ok()?;
        let den: f64 = b.trim().parse().ok()?;
        if den.abs() > 1e-9 && num.is_finite() && den.is_finite() {
            return Some(num / den);
        }
    }
    raw.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_hdr_side_data(stream: &serde_json::Value) -> (Option<String>, Option<String>) {
    let mut master_display = None;
    let mut max_cll = None;
    let Some(list) = stream.get("side_data_list").and_then(|v| v.as_array()) else {
        return (None, None);
    };
    for sd in list {
        let kind = sd
            .get("side_data_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if kind.contains("mastering display") {
            let get = |k: &str| sd.get(k).and_then(|v| v.as_str()).and_then(rational_to_f64);
            if let (
                Some(gx),
                Some(gy),
                Some(bx),
                Some(by),
                Some(rx),
                Some(ry),
                Some(wpx),
                Some(wpy),
                Some(lmax),
                Some(lmin),
            ) = (
                get("green_x"),
                get("green_y"),
                get("blue_x"),
                get("blue_y"),
                get("red_x"),
                get("red_y"),
                get("white_point_x"),
                get("white_point_y"),
                get("max_luminance"),
                get("min_luminance"),
            ) {
                // Standard CTA-861.3 / x265 / SVT-AV1 normalized format (50000 chroma scale, 10000 lum scale)
                master_display = Some(format!(
                    "G({},{})B({},{})R({},{})WP({},{})L({},{})",
                    (gx * 50000.0).round() as u32,
                    (gy * 50000.0).round() as u32,
                    (bx * 50000.0).round() as u32,
                    (by * 50000.0).round() as u32,
                    (rx * 50000.0).round() as u32,
                    (ry * 50000.0).round() as u32,
                    (wpx * 50000.0).round() as u32,
                    (wpy * 50000.0).round() as u32,
                    (lmax * 10000.0).round() as u64,
                    (lmin * 10000.0).round() as u64,
                ));
            }
        } else if kind.contains("content light level") {
            let mc = sd.get("max_content").and_then(|v| v.as_u64());
            let ma = sd.get("max_average").and_then(|v| v.as_u64());
            if let (Some(c), Some(a)) = (mc, ma)
                && c > 0
            {
                max_cll = Some(format!("{c},{a}"));
            }
        }
    }
    (master_display, max_cll)
}

/// Probes video geometry, frame rate, HDR10 static metadata, and stream inventory using `ffprobe`.
pub fn probe_source_for_scene_encode(
    ffprobe_path: &Path,
    input: &Path,
) -> Result<SceneSourceInfo, SceneEncodeError> {
    let out = Command::new(ffprobe_path)
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .output()?;

    if !out.status.success() {
        return Err(SceneEncodeError::ProbeFailed(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }

    let val: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| SceneEncodeError::ProbeFailed(e.to_string()))?;
    let streams = val
        .get("streams")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SceneEncodeError::ProbeFailed("no streams found".into()))?;

    let video = streams
        .iter()
        .find(|s| {
            s.get("codec_type").and_then(|v| v.as_str()) == Some("video")
                && s.get("disposition")
                    .and_then(|d| d.get("attached_pic"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    == 0
        })
        .ok_or_else(|| SceneEncodeError::ProbeFailed("no video stream found".into()))?;

    let width = video.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let height = video.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err(SceneEncodeError::ProbeFailed(
            "invalid video dimensions".into(),
        ));
    }

    let (fps_num, fps_den) = video
        .get("r_frame_rate")
        .and_then(|v| v.as_str())
        .and_then(parse_rational)
        .or_else(|| {
            video
                .get("avg_frame_rate")
                .and_then(|v| v.as_str())
                .and_then(parse_rational)
        })
        .unwrap_or((24, 1));

    let duration_secs = video
        .get("duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| {
            val.get("format")
                .and_then(|f| f.get("duration"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok())
        })
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| SceneEncodeError::ProbeFailed("unable to determine duration".into()))?;

    let start_time_secs = video
        .get("start_time")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|t| t.is_finite())
        .unwrap_or(0.0);

    let total_frames = video
        .get("nb_frames")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0);

    let pix_fmt = video
        .get("pix_fmt")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let bit_depth = video
        .get("bits_per_raw_sample")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<u32>().ok())
        .or_else(|| {
            pix_fmt.as_deref().map(|pf| {
                if pf.contains("12le") || pf.contains("12be") {
                    12
                } else if pf.contains("10le") || pf.contains("10be") || pf.contains("p010") {
                    10
                } else {
                    8
                }
            })
        });

    let (master_display, max_cll) = parse_hdr_side_data(video);
    let hdr = HdrColorParams {
        color_primaries: video
            .get("color_primaries")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        color_trc: video
            .get("color_transfer")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        colorspace: video
            .get("color_space")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        color_range: video
            .get("color_range")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        master_display,
        max_cll,
    };

    let has_audio = streams
        .iter()
        .any(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("audio"));
    let has_subtitles = streams
        .iter()
        .any(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("subtitle"));
    let source_bytes = fs::metadata(input).map(|m| m.len()).unwrap_or(0);

    Ok(SceneSourceInfo {
        width,
        height,
        fps_num,
        fps_den,
        duration_secs,
        start_time_secs,
        total_frames,
        bit_depth,
        pix_fmt,
        source_bytes,
        hdr,
        has_audio,
        has_subtitles,
    })
}

// ---------------------------------------------------------------------------
// Crash-Safe Checkpoint Recovery Store
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SceneSourceStamp {
    size: u64,
    modified_nanos: u128,
}

impl SceneSourceStamp {
    fn capture(path: &Path) -> std::io::Result<Self> {
        let meta = fs::metadata(path)?;
        let modified_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Ok(Self {
            size: meta.len(),
            modified_nanos,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedSceneChunk {
    sha256: String,
    bytes: u64,
    result: SceneResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SceneRecoveryManifest {
    version: u32,
    identity: String,
    source_stamp: SceneSourceStamp,
    scenes: Vec<SceneSegment>,
    completed: BTreeMap<usize, SavedSceneChunk>,
}

/// Content-addressed checkpoint store for resumable per-scene encodes.
/// Completed scene chunks are stored atomically with SHA-256 verification so
/// paused, cancelled, or crashed multi-hour movie encodes resume cleanly.
pub struct SceneRecoveryStore {
    directory: PathBuf,
    chunks_dir: PathBuf,
    manifest: SceneRecoveryManifest,
}

impl SceneRecoveryStore {
    pub fn default_root() -> PathBuf {
        if let Some(proj) = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        {
            proj.cache_dir().join("SceneOptimizeRecovery")
        } else {
            std::env::temp_dir().join("amc-scene-opt-recovery")
        }
    }

    pub fn cache_size_bytes(root: &Path) -> u64 {
        fn walk(p: &Path) -> u64 {
            let Ok(entries) = fs::read_dir(p) else {
                return 0;
            };
            let mut sum = 0u64;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sum = sum.saturating_add(walk(&path));
                } else if let Ok(m) = entry.metadata() {
                    sum = sum.saturating_add(m.len());
                }
            }
            sum
        }
        walk(root)
    }

    pub fn purge_cache(root: &Path) -> std::io::Result<()> {
        if root.exists() {
            fs::remove_dir_all(root)?;
        }
        Ok(())
    }

    fn compute_identity(
        source: &Path,
        stamp: &SceneSourceStamp,
        config: &SceneEncodeConfig,
    ) -> String {
        let payload = serde_json::json!({
            "v": 1,
            "source": source.to_string_lossy(),
            "size": stamp.size,
            "mtime": stamp.modified_nanos.to_string(),
            "config": config,
        });
        let raw = serde_json::to_vec(&payload).unwrap_or_default();
        sha256_hex(&raw)
    }

    fn open_or_create(
        root: &Path,
        source: &Path,
        config: &SceneEncodeConfig,
    ) -> Result<Self, SceneEncodeError> {
        let stamp = SceneSourceStamp::capture(source)?;
        let identity = Self::compute_identity(source, &stamp, config);
        let directory = root.join(&identity[..24]);
        let chunks_dir = directory.join("chunks");
        fs::create_dir_all(&chunks_dir)?;

        let manifest_path = directory.join("manifest.json");
        let manifest = if manifest_path.is_file() {
            if let Ok(text) = fs::read_to_string(&manifest_path)
                && let Ok(parsed) = serde_json::from_str::<SceneRecoveryManifest>(&text)
                && parsed.version == 1
                && parsed.identity == identity
                && parsed.source_stamp == stamp
            {
                parsed
            } else {
                SceneRecoveryManifest {
                    version: 1,
                    identity,
                    source_stamp: stamp,
                    scenes: Vec::new(),
                    completed: BTreeMap::new(),
                }
            }
        } else {
            SceneRecoveryManifest {
                version: 1,
                identity,
                source_stamp: stamp,
                scenes: Vec::new(),
                completed: BTreeMap::new(),
            }
        };

        Ok(Self {
            directory,
            chunks_dir,
            manifest,
        })
    }

    fn chunk_path(&self, scene_index: usize) -> PathBuf {
        self.chunks_dir.join(format!("scene_{scene_index:05}.mkv"))
    }

    fn planned_scenes(&self) -> Option<&[SceneSegment]> {
        (!self.manifest.scenes.is_empty()).then_some(self.manifest.scenes.as_slice())
    }

    fn set_planned_scenes(&mut self, scenes: Vec<SceneSegment>) -> std::io::Result<()> {
        self.manifest.scenes = scenes;
        self.save_manifest()
    }

    /// Validates previously checkpointed chunks on disk via SHA-256, dropping corrupted entries.
    fn validate_completed(&mut self) -> Vec<SceneResult> {
        let mut valid_indices = Vec::new();
        let mut invalid_indices = Vec::new();
        for (&idx, saved) in &self.manifest.completed {
            let p = self.chunk_path(idx);
            let ok = p.is_file()
                && fs::metadata(&p).map(|m| m.len()).unwrap_or(0) == saved.bytes
                && sha256_file_hex(&p)
                    .map(|h| h == saved.sha256)
                    .unwrap_or(false);
            if ok {
                valid_indices.push(idx);
            } else {
                invalid_indices.push(idx);
            }
        }
        if !invalid_indices.is_empty() {
            for idx in invalid_indices {
                self.manifest.completed.remove(&idx);
                let _ = fs::remove_file(self.chunk_path(idx));
            }
            let _ = self.save_manifest();
        }
        valid_indices.sort_unstable();
        valid_indices
            .into_iter()
            .filter_map(|idx| {
                self.manifest.completed.get(&idx).map(|s| {
                    let mut r = s.result.clone();
                    r.resumed_from_cache = true;
                    r
                })
            })
            .collect()
    }

    fn commit_chunk(
        &mut self,
        scene_index: usize,
        temp_chunk_path: &Path,
        result: SceneResult,
    ) -> std::io::Result<PathBuf> {
        let dest = self.chunk_path(scene_index);
        let staging = self
            .chunks_dir
            .join(format!("scene_{scene_index:05}.mkv.tmp"));
        fs::copy(temp_chunk_path, &staging)?;
        fs::rename(&staging, &dest)?;
        let bytes = fs::metadata(&dest)?.len();
        let sha256 = sha256_file_hex(&dest)?;
        self.manifest.completed.insert(
            scene_index,
            SavedSceneChunk {
                sha256,
                bytes,
                result,
            },
        );
        self.save_manifest()?;
        Ok(dest)
    }

    fn save_manifest(&self) -> std::io::Result<()> {
        let tmp = self.directory.join("manifest.json.tmp");
        let dst = self.directory.join("manifest.json");
        let json = serde_json::to_string_pretty(&self.manifest)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &dst)?;
        Ok(())
    }

    fn cleanup(self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

// ---------------------------------------------------------------------------
// Subprocess Helpers
// ---------------------------------------------------------------------------

fn run_ffmpeg_checked(
    ffmpeg_path: &Path,
    args: &[String],
    stage: &str,
    cancel: &CancelFlag,
) -> Result<String, SceneEncodeError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(SceneEncodeError::Cancelled);
    }
    let mut child = Command::new(ffmpeg_path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let status = wait_child_cancellable(&mut child, cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(SceneEncodeError::Cancelled);
    }
    if !status.success() {
        let tail: String = stderr_text
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(SceneEncodeError::ProcessFailed {
            stage: stage.to_string(),
            code: status.code(),
            stderr: tail,
        });
    }
    Ok(stderr_text)
}

// ---------------------------------------------------------------------------
// Streaming Scene Cut Detection (`scdet`)
// ---------------------------------------------------------------------------

/// Runs FFmpeg `scdet` across the source video with live progress updates and cancellation.
pub fn detect_scene_cuts_with_progress<F>(
    ffmpeg_path: &Path,
    source: &Path,
    source_info: &SceneSourceInfo,
    scene_threshold: f64,
    cancel: &CancelFlag,
    mut on_progress: F,
) -> Result<Vec<(f64, Option<f64>)>, SceneEncodeError>
where
    F: FnMut(f32, usize),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(SceneEncodeError::Cancelled);
    }
    let thresh = scene_threshold.clamp(2.0, 80.0);
    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        source.to_string_lossy().into_owned(),
        "-map".into(),
        "0:V:0".into(),
        "-an".into(),
        "-sn".into(),
        "-dn".into(),
        "-vf".into(),
        format!("scdet=t={thresh:.1}"),
        "-progress".into(),
        "pipe:1".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];

    let mut child = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let cuts = Arc::new(Mutex::new(Vec::<(f64, Option<f64>)>::new()));
    let cuts_bg = Arc::clone(&cuts);
    let cuts_count = Arc::new(AtomicUsize::new(0));
    let cuts_count_bg = Arc::clone(&cuts_count);

    let stderr_handle = thread::spawn(move || {
        let mut tail_lines: Vec<String> = Vec::new();
        if let Some(err) = stderr {
            let reader = BufReader::new(err);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(cut) = parse_scdet_line(&line) {
                    if let Ok(mut guard) = cuts_bg.lock() {
                        guard.push(cut);
                        cuts_count_bg.store(guard.len(), Ordering::Relaxed);
                    }
                } else {
                    if tail_lines.len() >= 12 {
                        tail_lines.remove(0);
                    }
                    tail_lines.push(line);
                }
            }
        }
        tail_lines.join("\n")
    });

    let (finished_flag, watchdog) = spawn_cancel_watchdog(child.id(), Arc::clone(cancel));
    let duration = source_info.duration_secs.max(0.1);

    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines().map_while(Result::ok) {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            if let Some(secs) = parse_ffmpeg_out_time(&line) {
                let frac = (secs / duration).clamp(0.0, 0.99) as f32;
                on_progress(frac, cuts_count.load(Ordering::Relaxed));
            }
        }
    }

    finished_flag.store(true, Ordering::Release);
    let _ = watchdog.join();
    let status = wait_child_cancellable(&mut child, cancel)?;
    let stderr_tail = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        return Err(SceneEncodeError::Cancelled);
    }
    if !status.success() {
        return Err(SceneEncodeError::ProcessFailed {
            stage: "scene detection".into(),
            code: status.code(),
            stderr: stderr_tail,
        });
    }

    let result = cuts.lock().unwrap_or_else(|e| e.into_inner()).clone();
    on_progress(1.0, result.len());
    Ok(result)
}

fn parse_scdet_line(line: &str) -> Option<(f64, Option<f64>)> {
    if !line.contains("lavfi.scd.time:") {
        return None;
    }
    let time = line
        .split("lavfi.scd.time:")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())?;
    let score = line
        .split("lavfi.scd.score:")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .and_then(|tok| tok.trim_end_matches(',').parse::<f64>().ok())
        .filter(|v| v.is_finite());
    Some((time, score))
}

// ---------------------------------------------------------------------------
// Per-Chunk Quality Metric Evaluation (VMAF + SSIMULACRA2)
// ---------------------------------------------------------------------------

struct VmafChunkScores {
    mean: f64,
    p5: f64,
    min: f64,
    harmonic: f64,
}

struct VmafEvalContext<'a> {
    ffmpeg_path: &'a Path,
    work_dir: &'a Path,
    config: &'a SceneEncodeConfig,
    source_info: &'a SceneSourceInfo,
    vmaf_threads: usize,
    cancel: &'a CancelFlag,
}

fn evaluate_chunk_vmaf(
    ctx: &VmafEvalContext<'_>,
    distorted_chunk: &Path,
    ref_chunk: &Path,
) -> Result<VmafChunkScores, SceneEncodeError> {
    let ffmpeg_path = ctx.ffmpeg_path;
    let work_dir = ctx.work_dir;
    let config = ctx.config;
    let source_info = ctx.source_info;
    let vmaf_threads = ctx.vmaf_threads;
    let cancel = ctx.cancel;
    let log_json = work_dir.join("vmaf_probe.json");
    let _ = fs::remove_file(&log_json);
    let args = build_scene_vmaf_args(
        distorted_chunk,
        ref_chunk,
        &log_json,
        config,
        source_info,
        vmaf_threads,
    );

    // If a specific VMAF model version (e.g. vmaf_v0.6.1neg or vmaf_4k_v0.6.1) is unavailable
    // in the user's FFmpeg/libvmaf build, fall back cleanly to default libvmaf model.
    if let Err(err) = run_ffmpeg_checked(ffmpeg_path, &args, "VMAF evaluation", cancel) {
        if matches!(err, SceneEncodeError::Cancelled) {
            return Err(err);
        }
        let _ = fs::remove_file(&log_json);
        let escaped_log = amc_core::escape_ffmpeg_filter_path(&log_json.to_string_lossy());
        let subsample = config.frame_subsample.clamp(1, 12);
        let threads = vmaf_threads.clamp(1, 8);
        let fallback_graph = format!(
            "[0:v]settb=AVTB,setpts=PTS-STARTPTS[dist];\
             [1:v]settb=AVTB,setpts=PTS-STARTPTS[ref];\
             [dist][ref]libvmaf=log_fmt=json:log_path='{escaped_log}':n_subsample={subsample}:n_threads={threads}"
        );
        let fallback_args = vec![
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostdin".into(),
            "-i".into(),
            distorted_chunk.to_string_lossy().into_owned(),
            "-i".into(),
            ref_chunk.to_string_lossy().into_owned(),
            "-lavfi".into(),
            fallback_graph,
            "-f".into(),
            "null".into(),
            "-".into(),
        ];
        run_ffmpeg_checked(ffmpeg_path, &fallback_args, "VMAF fallback", cancel)?;
    }

    let raw_json = fs::read_to_string(&log_json)?;
    let _ = fs::remove_file(&log_json);
    let pairs = parse_vmaf_json_frames(&raw_json);
    let scores: Vec<f64> = pairs.into_iter().map(|(_, s)| s).collect();
    if scores.is_empty() {
        return Err(SceneEncodeError::NoQualityData(
            "libvmaf produced no per-frame scores".into(),
        ));
    }

    let mean = aggregate_frame_scores(&scores, QualityAggregation::Mean).unwrap_or(0.0);
    let p5 = score_percentile(&scores, 0.05).unwrap_or(mean);
    let min = aggregate_frame_scores(&scores, QualityAggregation::Min).unwrap_or(p5);
    let harmonic = score_harmonic_mean(&scores).unwrap_or(mean);
    Ok(VmafChunkScores {
        mean,
        p5,
        min,
        harmonic,
    })
}

struct Ssim2ChunkScores {
    mean: f64,
    p5: f64,
    min: f64,
}

fn evaluate_chunk_ssim2(
    ffmpeg_path: &Path,
    ssim2_path: &Path,
    distorted_chunk: &Path,
    ref_chunk: &Path,
    max_frames: usize,
    cancel: &CancelFlag,
) -> Result<Ssim2ChunkScores, SceneEncodeError> {
    let scores = measure_ssimulacra2_frames(
        ffmpeg_path,
        ssim2_path,
        ref_chunk,
        distorted_chunk,
        max_frames,
        Arc::clone(cancel),
    )
    .map_err(|e| match e {
        crate::analytics::AnalyticsError::Cancelled => SceneEncodeError::Cancelled,
        other => SceneEncodeError::NoQualityData(other.to_string()),
    })?;

    if scores.is_empty() {
        return Err(SceneEncodeError::NoQualityData(
            "ssimulacra2 returned no frame scores".into(),
        ));
    }
    let mean = aggregate_frame_scores(&scores, QualityAggregation::Mean).unwrap_or(0.0);
    let p5 = score_percentile(&scores, 0.05).unwrap_or(mean);
    let min = aggregate_frame_scores(&scores, QualityAggregation::Min).unwrap_or(p5);
    Ok(Ssim2ChunkScores { mean, p5, min })
}

// ---------------------------------------------------------------------------
// Single Scene Worker Pipeline
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn encode_single_scene(
    ffmpeg_path: &Path,
    ssim2_path: Option<&Path>,
    source: &Path,
    source_info: &SceneSourceInfo,
    scene: &SceneSegment,
    config: &SceneEncodeConfig,
    encoder_threads: usize,
    cancel: &CancelFlag,
    on_probe: &dyn Fn(usize, u8, Option<f64>, Option<f64>),
) -> Result<(tempfile::TempDir, PathBuf, SceneResult), SceneEncodeError> {
    let work_dir = tempfile::tempdir()?;
    let pix_fmt = config.codec.pixel_format(source_info.bit_depth);
    let ref_chunk = work_dir.path().join("ref.mkv");

    // 1. Extract lossless intra-only reference slice once for exact alignment across all probes.
    let extract_args =
        build_scene_extract_args(source, source_info, scene, pix_fmt, &ref_chunk);
    run_ffmpeg_checked(
        ffmpeg_path,
        &extract_args,
        &format!("extract scene {}", scene.index + 1),
        cancel,
    )?;

    let dur = scene.duration_secs().max(0.05);
    let same_preset_no_grain = config.probe_preset == config.final_preset
        && config.probe_crf_offset == 0
        && config.film_grain == 0;

    // 2. Adaptive CRF search loop
    let probe_start = Instant::now();
    let mut solver = CrfSearchState::new(config);
    let mut probe_files: BTreeMap<u8, PathBuf> = BTreeMap::new();
    let mut probe_num = 0usize;

    let selection = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(SceneEncodeError::Cancelled);
        }
        match solver.next_action() {
            CrfSearchDecision::Probe(crf) => {
                probe_num += 1;
                let t0 = Instant::now();
                let probe_out = work_dir.path().join(format!("probe_crf_{crf}.mkv"));
                let enc_args = build_scene_encode_args(
                    &ref_chunk,
                    &probe_out,
                    config,
                    source_info,
                    crf,
                    false,
                    encoder_threads,
                );
                run_ffmpeg_checked(
                    ffmpeg_path,
                    &enc_args,
                    &format!("probe scene {} crf {crf}", scene.index + 1),
                    cancel,
                )?;

                let encoded_bytes = fs::metadata(&probe_out).map(|m| m.len()).unwrap_or(0);
                let bitrate_bps = ((encoded_bytes as f64 * 8.0) / dur).round() as u64;

                let vmaf = if config.metric.uses_vmaf() {
                    let vmaf_ctx = VmafEvalContext {
                        ffmpeg_path,
                        work_dir: work_dir.path(),
                        config,
                        source_info,
                        vmaf_threads: encoder_threads.clamp(1, 4),
                        cancel,
                    };
                    Some(evaluate_chunk_vmaf(&vmaf_ctx, &probe_out, &ref_chunk)?)
                } else {
                    None
                };

                let ssim2 = if config.metric.uses_ssimulacra2() {
                    let bin = ssim2_path
                        .ok_or(SceneEncodeError::MissingBinary("ssimulacra2_rs"))?;
                    Some(evaluate_chunk_ssim2(
                        ffmpeg_path,
                        bin,
                        &probe_out,
                        &ref_chunk,
                        config.ssimulacra2_probe_frames,
                        cancel,
                    )?)
                } else {
                    None
                };

                let pt = SceneProbePoint {
                    crf,
                    vmaf_mean: vmaf.as_ref().map(|v| v.mean),
                    vmaf_p5: vmaf.as_ref().map(|v| v.p5),
                    vmaf_min: vmaf.as_ref().map(|v| v.min),
                    vmaf_harmonic: vmaf.as_ref().map(|v| v.harmonic),
                    ssim2_mean: ssim2.as_ref().map(|s| s.mean),
                    ssim2_p5: ssim2.as_ref().map(|s| s.p5),
                    ssim2_min: ssim2.as_ref().map(|s| s.min),
                    encoded_bytes,
                    bitrate_bps,
                    probe_secs: t0.elapsed().as_secs_f64(),
                };
                on_probe(
                    probe_num,
                    crf,
                    pt.pooled_vmaf(config.aggregation),
                    pt.pooled_ssim2(config.aggregation),
                );
                solver.record_probe(pt);

                if same_preset_no_grain {
                    probe_files.insert(crf, probe_out);
                } else {
                    let _ = fs::remove_file(&probe_out);
                }
            }
            CrfSearchDecision::Done(sel) => break sel,
        }
    };
    let probe_duration_secs = probe_start.elapsed().as_secs_f64();

    // 3. Final encode (or zero-cost reuse when probe preset == final preset and no grain/offset)
    let encode_start = Instant::now();
    let final_chunk = work_dir.path().join("final.mkv");
    if same_preset_no_grain
        && let Some(reusable) = probe_files.remove(&selection.final_crf)
        && reusable.is_file()
    {
        fs::rename(&reusable, &final_chunk)?;
    } else {
        let enc_args = build_scene_encode_args(
            &ref_chunk,
            &final_chunk,
            config,
            source_info,
            selection.final_crf,
            true,
            encoder_threads,
        );
        run_ffmpeg_checked(
            ffmpeg_path,
            &enc_args,
            &format!("final encode scene {} crf {}", scene.index + 1, selection.final_crf),
            cancel,
        )?;
    }
    let encode_duration_secs = encode_start.elapsed().as_secs_f64();

    // Clean up any other cached probe files and the large lossless reference slice immediately.
    for (_, p) in probe_files {
        let _ = fs::remove_file(p);
    }
    let _ = fs::remove_file(&ref_chunk);

    let encoded_bytes = fs::metadata(&final_chunk).map(|m| m.len()).unwrap_or(0);
    let bitrate_bps = ((encoded_bytes as f64 * 8.0) / dur).round() as u64;

    let probes = solver.probes().to_vec();
    let winning_probe = probes.get(selection.best_probe_index).or_else(|| probes.first());
    let baseline_probe = probes
        .iter()
        .find(|p| p.crf == config.reference_crf)
        .or_else(|| probes.first());

    let achieved_vmaf = winning_probe.and_then(|p| p.pooled_vmaf(config.aggregation));
    let achieved_vmaf_mean = winning_probe.and_then(|p| p.vmaf_mean);
    let achieved_vmaf_p5 = winning_probe.and_then(|p| p.vmaf_p5);
    let achieved_ssim2 = winning_probe.and_then(|p| p.pooled_ssim2(config.aggregation));
    let achieved_ssim2_mean = winning_probe.and_then(|p| p.ssim2_mean);
    let achieved_ssim2_p5 = winning_probe.and_then(|p| p.ssim2_p5);
    let met_target = winning_probe
        .map(|p| p.meets_target(config.metric, config.aggregation))
        .unwrap_or(false);

    // If Probe 1 ran at probe_preset != final_preset, scale baseline bytes by the ratio at the
    // winning CRF if both exist, so savings are never inflated by probe-vs-final preset differences.
    let baseline_constant_crf_bytes = baseline_probe.map(|bp| {
        if let Some(wp) = winning_probe
            && wp.encoded_bytes > 0
            && encoded_bytes > 0
            && !same_preset_no_grain
        {
            let preset_ratio = (encoded_bytes as f64 / wp.encoded_bytes as f64).clamp(0.5, 1.5);
            (bp.encoded_bytes as f64 * preset_ratio).round() as u64
        } else {
            bp.encoded_bytes
        }
    });
    let baseline_constant_crf_vmaf =
        baseline_probe.and_then(|p| p.pooled_vmaf(config.aggregation));
    let baseline_constant_crf_ssim2 =
        baseline_probe.and_then(|p| p.pooled_ssim2(config.aggregation));
    let baseline_met = baseline_probe
        .map(|p| p.meets_target(config.metric, config.aggregation))
        .unwrap_or(true);
    let rescued_from_quality_dip = !baseline_met && met_target;

    let crf_delta = selection.final_crf as i16 - config.reference_crf as i16;
    let result = SceneResult {
        index: scene.index,
        start_secs: scene.start_secs,
        end_secs: scene.end_secs,
        start_frame: scene.start_frame,
        end_frame: scene.end_frame,
        chosen_crf: selection.chosen_probe_crf,
        final_crf: selection.final_crf,
        reference_crf: config.reference_crf,
        crf_delta,
        classification: SceneClassification::from_crf_delta(crf_delta),
        probes,
        achieved_vmaf,
        achieved_vmaf_mean,
        achieved_vmaf_p5,
        achieved_ssim2,
        achieved_ssim2_mean,
        achieved_ssim2_p5,
        encoded_bytes,
        bitrate_bps,
        baseline_constant_crf_bytes,
        baseline_constant_crf_vmaf,
        baseline_constant_crf_ssim2,
        rescued_from_quality_dip,
        met_target,
        hit_crf_floor: selection.hit_floor,
        hit_crf_ceiling: selection.hit_ceiling,
        resumed_from_cache: false,
        probe_duration_secs,
        encode_duration_secs,
    };

    Ok((work_dir, final_chunk, result))
}

// ---------------------------------------------------------------------------
// Top-Level Parallel Scene Optimization Runner
// ---------------------------------------------------------------------------

/// Executes the full per-scene adaptive quality optimization pipeline on `source`,
/// writing the concatenated & remuxed movie to `output_path`.
pub fn run_scene_encode<F>(
    bins: &MediaBinaries,
    source: &Path,
    output_path: &Path,
    config: &SceneEncodeConfig,
    cancel: CancelFlag,
    mut on_event: F,
) -> Result<SceneEncodeOutcome, SceneEncodeError>
where
    F: FnMut(SceneEncodeEvent) + Send,
{
    run_scene_encode_with_recovery_root(
        bins,
        source,
        output_path,
        config,
        &SceneRecoveryStore::default_root(),
        cancel,
        &mut on_event,
    )
}

/// Same as [`run_scene_encode`] with an explicit recovery checkpoint root directory (useful for tests).
pub fn run_scene_encode_with_recovery_root<F>(
    bins: &MediaBinaries,
    source: &Path,
    output_path: &Path,
    config: &SceneEncodeConfig,
    recovery_root: &Path,
    cancel: CancelFlag,
    on_event: &mut F,
) -> Result<SceneEncodeOutcome, SceneEncodeError>
where
    F: FnMut(SceneEncodeEvent) + Send,
{
    let start_wall = Instant::now();
    let cfg = config.sanitized();
    let (ffmpeg, ffprobe, ssim2) = check_scene_encode_preflight(bins, &cfg)?;

    let source_info = probe_source_for_scene_encode(&ffprobe, source)?;
    on_event(SceneEncodeEvent::Probed {
        info: source_info.clone(),
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(SceneEncodeError::Cancelled);
    }

    // Open or create crash-safe recovery store (or temporary working directory if resume disabled)
    let temp_fallback_dir = if cfg.enable_resume {
        None
    } else {
        Some(tempfile::tempdir()?)
    };
    let effective_root = temp_fallback_dir
        .as_ref()
        .map(|d| d.path())
        .unwrap_or(recovery_root);

    let mut store = SceneRecoveryStore::open_or_create(effective_root, source, &cfg)?;
    let initial_stamp = store.manifest.source_stamp.clone();

    // 1. Scene detection (reused automatically from checkpoint on resume!)
    let scenes = if let Some(cached) = store.planned_scenes() {
        cached.to_vec()
    } else {
        let cuts = detect_scene_cuts_with_progress(
            &ffmpeg,
            source,
            &source_info,
            cfg.scene_threshold,
            &cancel,
            |progress, cuts_found| {
                on_event(SceneEncodeEvent::DetectingScenesProgress {
                    progress,
                    cuts_found,
                });
            },
        )?;
        let planned = plan_scenes_from_cuts(
            &cuts,
            source_info.start_time_secs,
            source_info.duration_secs,
            source_info.fps(),
            cfg.min_scene_secs,
            cfg.max_scene_secs,
        );
        store.set_planned_scenes(planned.clone())?;
        planned
    };

    let total_scenes = scenes.len();
    let resumed_results = store.validate_completed();
    let resumed_indices: HashSet<usize> = resumed_results.iter().map(|r| r.index).collect();

    // Determine RAM- and CPU-bounded worker count
    let mem = read_system_memory_snapshot();
    let cores = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let workers = recommended_scene_workers(
        &cfg,
        source_info.width,
        source_info.height,
        cores,
        mem.available_bytes,
    )
    .min(total_scenes.max(1));
    let encoder_threads = (cores / workers.max(1)).clamp(1, 8);

    on_event(SceneEncodeEvent::ScenesPlanned {
        scenes: scenes.clone(),
        resumed_count: resumed_results.len(),
        workers,
    });

    let completed_count = Arc::new(AtomicUsize::new(resumed_results.len()));
    let results_map: Arc<Mutex<BTreeMap<usize, SceneResult>>> =
        Arc::new(Mutex::new(BTreeMap::new()));

    for r in resumed_results {
        let idx = r.index;
        results_map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(idx, r.clone());
        on_event(SceneEncodeEvent::SceneCompleted {
            result: r,
            completed: completed_count.load(Ordering::Relaxed),
            total: total_scenes,
        });
    }

    // Build pending queue sorted longest-duration-first (LPT scheduling reduces tail stragglers).
    let mut pending: Vec<SceneSegment> = scenes
        .iter()
        .filter(|s| !resumed_indices.contains(&s.index))
        .cloned()
        .collect();
    pending.sort_by(|a, b| b.duration_secs().total_cmp(&a.duration_secs()));

    let next_idx = Arc::new(AtomicUsize::new(0));
    let store_lock = Arc::new(Mutex::new(store));
    let callback_lock = Mutex::new(on_event);
    let first_error: Arc<Mutex<Option<SceneEncodeError>>> = Arc::new(Mutex::new(None));

    // 2. Execute remaining scenes in parallel across `workers` scoped threads.
    if !pending.is_empty() {
        thread::scope(|scope| {
            for _ in 0..workers {
                let ffmpeg_ref = &ffmpeg;
                let ssim2_ref = ssim2.as_deref();
                let source_ref = source;
                let source_info_ref = &source_info;
                let cfg_ref = &cfg;
                let pending_ref = &pending;
                let next_idx = Arc::clone(&next_idx);
                let cancel_ref = Arc::clone(&cancel);
                let store_lock = Arc::clone(&store_lock);
                let results_map = Arc::clone(&results_map);
                let completed_count = Arc::clone(&completed_count);
                let first_error = Arc::clone(&first_error);
                let callback_lock = &callback_lock;

                scope.spawn(move || {
                    loop {
                        if cancel_ref.load(Ordering::Relaxed)
                            || first_error
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_some()
                        {
                            break;
                        }
                        let slot = next_idx.fetch_add(1, Ordering::Relaxed);
                        let Some(scene) = pending_ref.get(slot) else {
                            break;
                        };

                        if let Ok(mut cb) = callback_lock.lock() {
                            (*cb)(SceneEncodeEvent::SceneStarted {
                                index: scene.index,
                                total: total_scenes,
                            });
                        }

                        let scene_idx = scene.index;
                        let outcome = encode_single_scene(
                            ffmpeg_ref,
                            ssim2_ref,
                            source_ref,
                            source_info_ref,
                            scene,
                            cfg_ref,
                            encoder_threads,
                            &cancel_ref,
                            &|probe_num, crf, vmaf, ssim2| {
                                if let Ok(mut cb) = callback_lock.lock() {
                                    (*cb)(SceneEncodeEvent::SceneProbed {
                                        index: scene_idx,
                                        probe_num,
                                        crf,
                                        vmaf,
                                        ssim2,
                                    });
                                }
                            },
                        );

                        match outcome {
                            Ok((_work_dir, chunk_path, result)) => {
                                let commit_res = {
                                    let mut guard =
                                        store_lock.lock().unwrap_or_else(|e| e.into_inner());
                                    guard.commit_chunk(scene.index, &chunk_path, result.clone())
                                };
                                match commit_res {
                                    Ok(_) => {
                                        results_map
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .insert(scene.index, result.clone());
                                        let done =
                                            completed_count.fetch_add(1, Ordering::Relaxed) + 1;
                                        if let Ok(mut cb) = callback_lock.lock() {
                                            (*cb)(SceneEncodeEvent::SceneCompleted {
                                                result,
                                                completed: done,
                                                total: total_scenes,
                                            });
                                        }
                                    }
                                    Err(io_err) => {
                                        let mut err_guard =
                                            first_error.lock().unwrap_or_else(|e| e.into_inner());
                                        if err_guard.is_none() {
                                            *err_guard = Some(SceneEncodeError::Io(io_err));
                                        }
                                        break;
                                    }
                                }
                            }
                            Err(err) => {
                                let mut err_guard =
                                    first_error.lock().unwrap_or_else(|e| e.into_inner());
                                if err_guard.is_none() {
                                    *err_guard = Some(err);
                                }
                                break;
                            }
                        }
                    }
                });
            }
        });
    }

    if let Some(err) = first_error.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return Err(err);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(SceneEncodeError::Cancelled);
    }

    // Verify source hasn't been modified underneath us before final remux.
    if SceneSourceStamp::capture(source)? != initial_stamp {
        return Err(SceneEncodeError::SourceChanged);
    }

    // 3. Concatenate all chunks in exact scene order and remux audio/subtitles/chapters.
    let on_event = callback_lock.into_inner().unwrap_or_else(|e| e.into_inner());
    on_event(SceneEncodeEvent::Muxing { progress: 0.1 });

    let store = Arc::try_unwrap(store_lock)
        .map_err(|_| SceneEncodeError::Io(std::io::Error::other("recovery store still locked")))?
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());

    let concat_list_path = store.directory.join("concat_list.txt");
    {
        let mut f = fs::File::create(&concat_list_path)?;
        for idx in 0..total_scenes {
            let chunk = store.chunk_path(idx);
            let escaped = chunk.to_string_lossy().replace('\'', "'\\''");
            writeln!(f, "file '{escaped}'")?;
        }
    }

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    // Write to a sibling temp path (preserving extension so FFmpeg picks the right muxer) then rename atomically.
    let ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mkv");
    let stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let staging_output = output_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{stem}.amc_scene_tmp.{ext}"));

    let mux_args = build_scene_concat_mux_args(
        &concat_list_path,
        source,
        &staging_output,
        &cfg,
        &source_info,
    );
    let mux_res = run_ffmpeg_checked(&ffmpeg, &mux_args, "final concat remux", &cancel);
    if let Err(err) = mux_res {
        let _ = fs::remove_file(&staging_output);
        return Err(err);
    }

    fs::rename(&staging_output, output_path)?;
    on_event(SceneEncodeEvent::Muxing { progress: 1.0 });

    let output_bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
    let ordered_scenes: Vec<SceneResult> = results_map
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect();
    let stats = compute_scene_optimization_stats(
        &ordered_scenes,
        total_scenes,
        source_info.source_bytes,
        output_bytes,
        &cfg,
        start_wall.elapsed().as_secs_f64(),
        workers,
    );

    // Clean up recovery directory now that final movie is atomically in place.
    store.cleanup();

    on_event(SceneEncodeEvent::Finished {
        output_path: output_path.to_path_buf(),
        stats: stats.clone(),
        scenes: ordered_scenes.clone(),
    });

    Ok(SceneEncodeOutcome {
        output_path: output_path.to_path_buf(),
        source_info,
        stats,
        scenes: ordered_scenes,
    })
}

// ---------------------------------------------------------------------------
// Integration Tests (Real FFmpeg + libvmaf)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use amc_core::{QualityMetricTarget, SceneAudioPolicy, SceneCodec, SceneContainer};
    use std::sync::atomic::AtomicBool;

    fn count_video_frames(ffprobe: &Path, path: &Path) -> u64 {
        let out = Command::new(ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-count_frames",
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "default=nokey=1:noprint_wrappers=1",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap()
    }

    #[test]
    fn optimizes_easy_and_complex_scenes_preserving_exact_frame_count_and_resume() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg.clone(), bins.ffprobe.clone()) else {
            return;
        };
        if !ffmpeg_supports_filter(&ffmpeg, "libvmaf")
            || !ffmpeg_supports_filter(&ffmpeg, "scdet")
            || !ffmpeg_supports_encoder(&ffmpeg, "libx264")
        {
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("two_scenes.mkv");

        // Build a 6-second 24fps test clip with 2 sharply contrasting scenes:
        // Scene 1 (0..3s): flat solid color (extremely easy to compress -> should get high CRF)
        // Scene 2 (3..6s): high-frequency moving noise/patterns (complex -> should get much lower CRF)
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x1e293b:s=320x180:r=24:d=3",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=320x180:r=24:d=3,noise=alls=35:allf=t+u",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=6",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0[vout]",
                "-map",
                "[vout]",
                "-map",
                "2:a",
                "-c:v",
                "libx264",
                "-crf",
                "16",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success(), "failed to create synthetic two-scene video");
        let src_frames = count_video_frames(&ffprobe, &src);
        assert_eq!(src_frames, 144);

        let cfg = SceneEncodeConfig {
            codec: SceneCodec::X264,
            container: SceneContainer::Mkv,
            metric: QualityMetricTarget::Vmaf { target: 92.0 },
            aggregation: QualityAggregation::Percentile5,
            crf_min: 14,
            crf_max: 42,
            reference_crf: 24,
            probe_preset: "ultrafast".into(),
            final_preset: "ultrafast".into(),
            max_probes: 4,
            score_tolerance: 0.5,
            frame_subsample: 2,
            scene_threshold: 10.0,
            min_scene_secs: 1.5,
            max_scene_secs: 10.0,
            max_workers: 2,
            audio_policy: SceneAudioPolicy::CopyAll,
            enable_resume: true,
            ..Default::default()
        };

        let out_path = dir.path().join("optimized.mkv");
        let recovery_root = dir.path().join("recovery");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut events_seen = 0usize;

        let outcome = run_scene_encode_with_recovery_root(
            &bins,
            &src,
            &out_path,
            &cfg,
            &recovery_root,
            cancel,
            &mut |_ev| {
                events_seen += 1;
            },
        )
        .unwrap();

        assert!(out_path.is_file());
        assert!(events_seen >= 4);
        assert!(
            outcome.scenes.len() >= 2,
            "expected at least 2 detected scenes, got {}",
            outcome.scenes.len()
        );

        // Exact frame count preserved across split -> parallel encode -> concat!
        let out_frames = count_video_frames(&ffprobe, &out_path);
        assert_eq!(
            out_frames, src_frames,
            "scene split+concat must preserve exact frame count"
        );

        // Easy flat scene (#0) must get a higher CRF than noisy complex scene (#last)!
        let easy_scene = &outcome.scenes[0];
        let hard_scene = outcome.scenes.last().unwrap();
        assert!(
            easy_scene.final_crf > hard_scene.final_crf,
            "expected easy scene CRF ({}) > noisy scene CRF ({})",
            easy_scene.final_crf,
            hard_scene.final_crf
        );
        assert!(outcome.stats.weighted_vmaf.is_some());
        assert!(outcome.stats.crf_max_used > outcome.stats.crf_min_used);
        assert!(outcome.stats.total_probes >= 2);
    }

    #[test]
    fn resumes_from_checkpoint_after_cancellation_and_supports_svtav1() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg.clone(), bins.ffprobe.clone()) else {
            return;
        };
        if !ffmpeg_supports_filter(&ffmpeg, "libvmaf")
            || !ffmpeg_supports_filter(&ffmpeg, "scdet")
            || !ffmpeg_supports_encoder(&ffmpeg, "libsvtav1")
        {
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("resume_clip.mkv");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x111827:s=160x96:r=24:d=2.5",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=160x96:r=24:d=2.5",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0[vout]",
                "-map",
                "[vout]",
                "-c:v",
                "libx264",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        let cfg = SceneEncodeConfig {
            codec: SceneCodec::SvtAv1,
            container: SceneContainer::Mkv,
            metric: QualityMetricTarget::Vmaf { target: 90.0 },
            aggregation: QualityAggregation::Percentile5,
            crf_min: 20,
            crf_max: 48,
            reference_crf: 34,
            probe_preset: "10".into(),
            final_preset: "10".into(),
            max_probes: 3,
            frame_subsample: 4,
            scene_threshold: 10.0,
            min_scene_secs: 1.5,
            max_scene_secs: 6.0,
            max_workers: 1, // serial so cancelling after scene 1 leaves scene 2 pending
            audio_policy: SceneAudioPolicy::None,
            enable_resume: true,
            ..Default::default()
        };

        let out_path = dir.path().join("resumed_av1.mkv");
        let recovery_root = dir.path().join("recovery");

        // Run 1: cancel right after the first scene completes
        let cancel1 = Arc::new(AtomicBool::new(false));
        let cancel1_cb = Arc::clone(&cancel1);
        let run1 = run_scene_encode_with_recovery_root(
            &bins,
            &src,
            &out_path,
            &cfg,
            &recovery_root,
            cancel1,
            &mut |ev| {
                if matches!(ev, SceneEncodeEvent::SceneCompleted { completed: 1, .. }) {
                    cancel1_cb.store(true, Ordering::Relaxed);
                }
            },
        );
        assert!(matches!(run1, Err(SceneEncodeError::Cancelled)));
        assert!(SceneRecoveryStore::cache_size_bytes(&recovery_root) > 0);

        // Run 2: resume — should reuse the checkpointed scene!
        let cancel2 = Arc::new(AtomicBool::new(false));
        let mut resumed_from_event = 0usize;
        let outcome = run_scene_encode_with_recovery_root(
            &bins,
            &src,
            &out_path,
            &cfg,
            &recovery_root,
            cancel2,
            &mut |ev| {
                if let SceneEncodeEvent::ScenesPlanned { resumed_count, .. } = ev {
                    resumed_from_event = resumed_count;
                }
            },
        )
        .unwrap();

        assert!(resumed_from_event >= 1, "expected at least 1 resumed scene");
        assert!(outcome.stats.resumed_scenes >= 1);
        assert_eq!(count_video_frames(&ffprobe, &out_path), 120);
        // Recovery directory cleaned up after successful finish
        assert_eq!(SceneRecoveryStore::cache_size_bytes(&recovery_root), 0);
    }
}

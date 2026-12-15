#![recursion_limit = "512"]

use amc_core::{
    AppSettings, AudioRoutingConfig, Av2SourceGeometry, Av2TrimPlan, CardGroupingMode,
    CodecContainer, CodecQualityLevel, CommandExtras, CropAspectPreset, CropRect, DcpConfig,
    DownloadRequestOptions, DownloadSection, EncodeHistoryEntry, EncodeHistoryStore, EncodeOutcome,
    ExportPreset, FfmpegCommandBuilder, HardwareAccel, HdrTonemapAlgorithm, ImfConfig,
    LoudnessConfig, LoudnessTarget, MarkerExportFormat, MatroskaMetadata, MediaAdjustments,
    MergeClip, MergeMode, MergePlan, MergeResolution, MergeTransition, MetadataEdits,
    MxfWrapperMode, NativeWaveformRenderConfig, OutputDestinationSettings, OutputSubfolderMode,
    PresetOptions, ProResProfile, RcloneConfig, Rgb, ScreenshotAlphaHandling, ScreenshotFormat,
    ScreenshotSettings, SubtitleAttachment, SubtitleMode, SubtitleOcrConfig, SubtitleRoutingConfig,
    TargetFrameRate, TimelineMarker, TranscriptFormat, TrimPlan, VideoRotation, Vp9Container,
    WaveformColor, WaveformStyle, WhisperConfig, WhisperModel, YtDlpQuality,
    assign_speaker_segments_to_words, export_timeline_markers, local_history_device_identity,
    now_utc_secs, parse_diarization_auto, parse_imf_package, parse_ivf_header_file,
    propose_card_groups, renumber_mxf_mpeg2_first_gop, render_metadata_sidecar,
    resolve_output_path_with_processing, scan_ivf_frame_records, sidecar_path_for,
    suggest_non_silent_trim, validate_dcp_directory,
};
use amc_media::{
    CancelFlag, CompletedOutputLedger, MediaBinaries, MergeRunOptions, QualityMetricsSelection,
    SubtitleEmbedTrack, analyze_audio_peaks, analyze_audio_phase, analyze_bitrate,
    analyze_loudness, apply_post_encode_mxf_processing_with_mca_defaults, capture_frame_screenshot,
    check_conversion_preflight, cleanup_old_outputs_with_ledger, detect_silence,
    detect_video_events, embed_subtitle_into_video, embed_subtitles_into_video,
    ffmpeg_supports_whisper, find_local_wav2vec2_model, inspect_mxf,
    inspect_ytdlp_url_routed_with_policy, list_bitmap_subtitle_tracks, list_rclone_remotes,
    list_tesseract_languages, measure_video_quality_with_selection, probe_card_entries,
    probe_ffmpeg_capabilities, probe_file, probe_file_native, probe_file_with_bmx, probe_keyframes,
    probe_stream_copy_clean_end_cut, render_native_waveform_video, rewrap_mxf_in_place,
    run_av2_conversion, run_bitmap_subtitle_ocr, run_conformance_merge_with_options,
    run_conversion, run_dcp_package, run_download_routed_with_policy,
    run_image_sequence_export_full, run_imf_package, run_merge_with_options,
    run_rclone_upload_with_sidecars, run_transcription, scan_camera_card, transwrap_mxf,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpJobState {
    Queued,
    Running,
    Cancelling,
    Done,
    Failed,
    Cancelled,
}

impl McpJobState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }
}

#[derive(Debug, Clone)]
struct McpJobRecord {
    id: Uuid,
    owner_pid: u32,
    input_path: PathBuf,
    output_path: PathBuf,
    preset: String,
    state: McpJobState,
    progress: f64,
    speed: Option<String>,
    eta: Option<String>,
    warnings: Vec<String>,
    error: Option<String>,
    created_at_utc: u64,
    finished_at_utc: Option<u64>,
    cancel_flag: CancelFlag,
}

impl McpJobRecord {
    fn to_json(&self) -> Value {
        json!({
            "job_id": self.id.to_string(),
            "input_path": self.input_path.display().to_string(),
            "output_path": self.output_path.display().to_string(),
            "preset": self.preset,
            "state": self.state.as_str(),
            "progress": self.progress,
            "speed": self.speed,
            "eta": self.eta,
            "warnings": self.warnings,
            "error": self.error,
            "created_at_utc": self.created_at_utc,
            "finished_at_utc": self.finished_at_utc,
        })
    }
}

static MCP_JOBS: OnceLock<Mutex<HashMap<Uuid, McpJobRecord>>> = OnceLock::new();
const MAX_CONCURRENT_MCP_JOBS: usize = 4;
const MAX_RETAINED_MCP_JOBS: usize = 200;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PersistedMcpJob {
    id: Uuid,
    #[serde(default)]
    owner_pid: Option<u32>,
    input_path: PathBuf,
    output_path: PathBuf,
    preset: String,
    state: String,
    progress: f64,
    speed: Option<String>,
    eta: Option<String>,
    warnings: Vec<String>,
    error: Option<String>,
    created_at_utc: u64,
    finished_at_utc: Option<u64>,
}

fn mcp_jobs_path() -> Option<PathBuf> {
    AppSettings::config_path().and_then(|p| p.parent().map(|d| d.join("mcp_jobs.json")))
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let rc = unsafe { kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM means the process exists (owned by another user); ESRCH means it is gone.
        std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn lock_mcp_jobs_file(path: &Path) -> Option<std::fs::File> {
    let lock_path = path.with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()
        .and_then(|f| f.lock().ok().map(|()| f))
}

fn load_persisted_mcp_jobs() -> HashMap<Uuid, McpJobRecord> {
    let Some(path) = mcp_jobs_path() else {
        return HashMap::new();
    };
    let _lock = lock_mcp_jobs_file(&path);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<PersistedMcpJob>>(&raw) else {
        return HashMap::new();
    };
    let mut map = HashMap::with_capacity(items.len());
    for item in items {
        let owner_alive = item.owner_pid.is_some_and(is_pid_alive);
        let (state, error) = match item.state.as_str() {
            "done" => (McpJobState::Done, item.error),
            "cancelled" => (McpJobState::Cancelled, item.error),
            "failed" => (McpJobState::Failed, item.error),
            "queued" if owner_alive => (McpJobState::Queued, item.error),
            "running" if owner_alive => (McpJobState::Running, item.error),
            "cancelling" if owner_alive => (McpJobState::Cancelling, item.error),
            _ => (
                McpJobState::Failed,
                item.error
                    .or_else(|| Some("Interrupted by MCP server restart".to_string())),
            ),
        };
        map.insert(
            item.id,
            McpJobRecord {
                id: item.id,
                owner_pid: item.owner_pid.unwrap_or(0),
                input_path: item.input_path,
                output_path: item.output_path,
                preset: item.preset,
                state,
                progress: item.progress,
                speed: item.speed,
                eta: item.eta,
                warnings: item.warnings,
                error,
                created_at_utc: item.created_at_utc,
                finished_at_utc: item.finished_at_utc,
                cancel_flag: Arc::new(AtomicBool::new(false)),
            },
        );
    }
    map
}

fn save_persisted_mcp_jobs(jobs: &HashMap<Uuid, McpJobRecord>) {
    let Some(path) = mcp_jobs_path() else {
        return;
    };
    let _lock = lock_mcp_jobs_file(&path);
    let my_pid = std::process::id();
    // Read-merge-write under lock so concurrent MCP server processes never clobber each other's
    // live jobs on disk.
    let mut merged: HashMap<Uuid, PersistedMcpJob> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<PersistedMcpJob>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.owner_pid != Some(my_pid))
        .map(|item| (item.id, item))
        .collect();
    for r in jobs.values() {
        // Keep fresher records written by another live process intact unless this process owns `r`.
        if r.owner_pid != my_pid
            && merged
                .get(&r.id)
                .and_then(|existing| existing.owner_pid)
                .is_some_and(is_pid_alive)
        {
            continue;
        }
        merged.insert(
            r.id,
            PersistedMcpJob {
                id: r.id,
                owner_pid: Some(r.owner_pid),
                input_path: r.input_path.clone(),
                output_path: r.output_path.clone(),
                preset: r.preset.clone(),
                state: r.state.as_str().to_string(),
                progress: r.progress,
                speed: r.speed.clone(),
                eta: r.eta.clone(),
                warnings: r.warnings.clone(),
                error: r.error.clone(),
                created_at_utc: r.created_at_utc,
                finished_at_utc: r.finished_at_utc,
            },
        );
    }
    let list: Vec<PersistedMcpJob> = merged.into_values().collect();
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = amc_core::atomic_write_string(&path, &json);
    }
}

fn mcp_jobs() -> &'static Mutex<HashMap<Uuid, McpJobRecord>> {
    MCP_JOBS.get_or_init(|| Mutex::new(load_persisted_mcp_jobs()))
}

fn prune_finished_mcp_jobs(jobs: &mut HashMap<Uuid, McpJobRecord>) {
    if jobs.len() <= MAX_RETAINED_MCP_JOBS {
        return;
    }
    let mut finished: Vec<(Uuid, u64)> = jobs
        .iter()
        .filter(|(_, r)| matches!(r.state, McpJobState::Done | McpJobState::Failed | McpJobState::Cancelled))
        .map(|(id, r)| (*id, r.finished_at_utc.unwrap_or(r.created_at_utc)))
        .collect();
    finished.sort_by_key(|(_, ts)| *ts);
    let excess = jobs.len().saturating_sub(MAX_RETAINED_MCP_JOBS);
    for (id, _) in finished.into_iter().take(excess) {
        jobs.remove(&id);
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = Arc::new(Mutex::new(io::stdout()));
    let mut active_handlers: Vec<std::thread::JoinHandle<()>> = Vec::new();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {err}") }
                });
                if let Ok(mut out) = stdout.lock() {
                    let _ = writeln!(out, "{resp}");
                    let _ = out.flush();
                }
                continue;
            }
        };

        // Reload settings per request so GUI changes to `mcp_enabled` or
        // `mcp_approved_folders` take effect immediately without restarting.
        let settings = AppSettings::load();
        let binaries = MediaBinaries::discover_from_settings(&settings);

        // Dispatch potentially long-running `tools/call` requests on worker threads so
        // `ping`, `get_job`, `list_jobs`, and `cancel_job` stay responsive during long waits.
        let is_blocking_tool = req.get("method").and_then(Value::as_str) == Some("tools/call")
            && !matches!(
                req.get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str),
                Some("get_job" | "list_jobs" | "cancel_job" | "get_app_status" | "get_settings")
            );
        const MAX_CONCURRENT_BLOCKING_REQUESTS: usize = 16;
        if is_blocking_tool {
            active_handlers.retain(|h| !h.is_finished());
            if active_handlers.len() >= MAX_CONCURRENT_BLOCKING_REQUESTS {
                if let Some(id) = req.get("id").cloned()
                    && let Ok(mut out) = stdout.lock()
                {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32001,
                            "message": format!("Server busy: too many concurrent blocking tool calls (limit {MAX_CONCURRENT_BLOCKING_REQUESTS}).")
                        }
                    });
                    let _ = writeln!(out, "{resp}");
                    let _ = out.flush();
                }
                continue;
            }
            let stdout_w = stdout.clone();
            active_handlers.push(std::thread::spawn(move || {
                let req_id = req.get("id").cloned();
                let resp_opt = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_request(&req, &settings, &binaries)
                })) {
                    Ok(r) => r,
                    Err(_) => req_id.map(|id| {
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32603,
                                "message": "Internal server error: tool worker panicked"
                            }
                        })
                    }),
                };
                if let Some(resp) = resp_opt
                    && let Ok(mut out) = stdout_w.lock()
                {
                    let _ = writeln!(out, "{resp}");
                    let _ = out.flush();
                }
            }));
        } else {
            let req_id = req.get("id").cloned();
            let resp_opt = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle_request(&req, &settings, &binaries)
            })) {
                Ok(r) => r,
                Err(_) => req_id.map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32603,
                            "message": "Internal server error: request handler panicked"
                        }
                    })
                }),
            };
            if let Some(resp) = resp_opt
                && let Ok(mut out) = stdout.lock()
            {
                let _ = writeln!(out, "{resp}");
                let _ = out.flush();
            }
        }
    }

    // Signal server shutdown and cancel active background jobs BEFORE joining worker threads
    // so `wait_for_job` and synchronous FFmpeg/AVM/BMX calls abort promptly on client EOF.
    server_shutdown_flag().store(true, Ordering::Release);
    let mut had_active = false;
    if let Ok(mut guard) = mcp_jobs().lock() {
        let my_pid = std::process::id();
        for rec in guard.values_mut() {
            if rec.owner_pid == my_pid && rec.state.is_active() {
                rec.cancel_flag.store(true, Ordering::Release);
                rec.state = McpJobState::Cancelling;
                had_active = true;
            }
        }
    }
    for handle in active_handlers {
        let _ = handle.join();
    }
    // Re-scan jobs after joining active request handlers in case a concurrent submit raced with EOF.
    if let Ok(mut guard) = mcp_jobs().lock() {
        let my_pid = std::process::id();
        for rec in guard.values_mut() {
            if rec.owner_pid == my_pid && rec.state.is_active() {
                rec.cancel_flag.store(true, Ordering::Release);
                rec.state = McpJobState::Cancelling;
                had_active = true;
            }
        }
    }
    if had_active {
        let my_pid = std::process::id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let still_active = mcp_jobs()
                .lock()
                .map(|g| g.values().any(|r| r.owner_pid == my_pid && r.state.is_active()))
                .unwrap_or(false);
            if !still_active {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
}

static SERVER_SHUTDOWN: OnceLock<CancelFlag> = OnceLock::new();

fn server_shutdown_flag() -> CancelFlag {
    SERVER_SHUTDOWN
        .get_or_init(|| Arc::new(AtomicBool::new(false)))
        .clone()
}

fn is_known_tool_name(name: &str) -> bool {
    static KNOWN_TOOLS: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    let set = KNOWN_TOOLS.get_or_init(|| {
        tool_definitions()
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
            .collect()
    });
    set.contains(name)
}

pub fn handle_request(req: &Value, settings: &AppSettings, binaries: &MediaBinaries) -> Option<Value> {
    if !req.is_object() {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: expected JSON object" }
        }));
    }
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        let safe_id = req
            .get("id")
            .filter(|v| v.is_string() || v.is_i64() || v.is_u64())
            .cloned()
            .unwrap_or(Value::Null);
        return Some(json!({
            "jsonrpc": "2.0",
            "id": safe_id,
            "error": { "code": -32600, "message": "Invalid Request: `jsonrpc` must be \"2.0\"" }
        }));
    }
    if let Some(raw_id) = req.get("id")
        && !(raw_id.is_string() || raw_id.is_i64() || raw_id.is_u64())
    {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: `id` must be a string or integer (null is not allowed)" }
        }));
    }

    let method_opt = req.get("method").and_then(Value::as_str);
    let id = req.get("id").cloned();

    let Some(method) = method_opt else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": { "code": -32600, "message": "Invalid Request: missing `method`" }
        }));
    };

    // JSON-RPC notifications have no `id` and expect no response.
    let id = id?;

    let result = match method {
        "initialize" => {
            let requested = req
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str);
            let negotiated = requested
                .filter(|v| SUPPORTED_PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            Ok(json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "aagedal-media-converter-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "Use `get_app_status` to check approved folders and available binaries, `list_media` to browse media files, `probe_media`/`inspect_media` to inspect streams, `plan_conversion` to preview output paths and FFmpeg commands, and `submit_conversion` + `wait_for_job` for non-blocking encodes."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let Some(params) = req.get("params").filter(|p| p.is_object()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid params: expected `params` object" }
                }));
            };
            let Some(tool_name) = params.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid params: missing string `params.name`" }
                }));
            };
            let args = match params.get("arguments") {
                None => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "Invalid params: `params.arguments` must be an object" }
                    }));
                }
            };
            if !is_known_tool_name(tool_name) {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": format!("Unknown tool: {tool_name}") }
                }));
            }
            let dispatch_result = if !settings.mcp_enabled && tool_name != "get_app_status" {
                Err(
                    "Local MCP agent access is disabled in Aagedal Media Converter (Settings -> Agent / MCP)."
                        .to_string(),
                )
            } else {
                match enforce_mcp_approved_folders(tool_name, &args, settings) {
                    Err(msg) => Err(msg),
                    Ok(sanitized_args) => dispatch_tool(tool_name, &sanitized_args, settings, binaries),
                }
            };
            match dispatch_result {
                Ok(payload) => {
                    let mut result_obj = json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
                        }],
                        "isError": false
                    });
                    if payload.is_object() {
                        result_obj["structuredContent"] = payload;
                    }
                    Ok(result_obj)
                }
                Err(err) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": err
                    }],
                    "isError": true
                })),
            }
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    Some(match result {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": res
        }),
        Err((code, msg)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        }),
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_presets",
            "description": "List agent-exposed export presets supported by Aagedal Media Converter (set include_all=true to also inspect GUI-only presets).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_all": { "type": "boolean", "description": "Include GUI-only presets (LosslessFfv1, Custom1..10) for inspection." }
                }
            }
        },
        {
            "name": "check_binaries",
            "description": "Report discovered local paths and capabilities for ffmpeg, ffprobe, bmxtools (raw2bmx, bmxtranswrap, mxf2raw), mpv, yt-dlp, whisper, rclone, af_whisper, and libvmaf.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "inspect_mxf",
            "description": "Inspect broadcast MXF metadata (operational pattern, SMPTE ULs, AS-11, start timecode, track layout) using bundled BBC mxf2raw.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to an MXF file." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "rewrap_mxf",
            "description": "Rewrap an MXF file into a broadcast-compliant flavor (op1a, rdd9, as11op1a, avid, imf) using BBC bmxtranswrap.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string", "description": "Absolute path to the source MXF file." },
                    "output_path": { "type": "string", "description": "Destination MXF path (or omit to rewrap in-place)." },
                    "clip_type": { "type": "string", "description": "op1a, rdd9, as11op1a, avid, or imf (default op1a)." },
                    "timecode": { "type": "string", "description": "Optional start timecode (HH:MM:SS:FF)." },
                    "clip_name": { "type": "string", "description": "Optional MXF clip name." }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "list_rclone_remotes",
            "description": "List configured rclone remotes available for cloud upload.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "probe_media",
            "description": "Inspect a media file with ffprobe (or pure-Rust fallback) enriched with native C2PA, Sony NRT camera, and XMP metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the media file." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "inspect_native_metadata",
            "description": "Pure-Rust, zero-subprocess media metadata inspector (ported from SwiftMediaMetadata). Extracts container tracks, C2PA Content Credentials (JUMBF/CBOR/COSE), Sony NonRealTimeMeta (RDD-18) camera & ASC CDL metadata, EXIF, and XMP.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to a video, audio, image, or sidecar file." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "write_mp4_xmp",
            "description": "Losslessly write or update an XMP metadata packet inside an MP4/MOV/M4V file via an ISO-BMFF XMP uuid box without re-muxing or shifting mdat offsets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the MP4/MOV/M4V file." },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "creator": { "type": "string" },
                    "rights": { "type": "string" },
                    "keywords": { "type": "array", "items": { "type": "string" } },
                    "rating": { "type": "integer", "description": "Star rating (0-5)." },
                    "digital_source_type": { "type": "string", "description": "IPTC DigitalSourceType URI." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "convert_media",
            "description": "Convert a media file using a preset with optional trim, crop, 2-pass EBU R128 loudness normalization, metadata/timecode edits, and subtitle mux/burn-in.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string", "description": "Optional output directory (defaults to AppSettings.output_dir)." },
                    "save_next_to_original": { "type": "boolean", "description": "Optional override to save next to the source file." },
                    "subfolder": { "type": "string", "description": "Optional subfolder name when saving next to original." },
                    "preset": { "type": "string", "description": "Preset name, e.g. H264, H265, Av1, Av2, ProRes, DnxHr, AudioOnly, WaveformVideo, ImageSequence, Dcp, Imf, StreamCopy." },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string", "description": "Optional aspect ratio: 16:9, 9:16, 4:5, 1:1, 4:3, 2.39:1." },
                    "loudness_target": { "type": "string", "description": "Optional loudness preset: ebu_r128, atsc_a85, streaming, podcast." },
                    "two_pass_loudness": { "type": "boolean" },
                    "rotation": { "type": "integer", "description": "Optional clockwise rotation: 0, 90, 180, or 270." },
                    "flip_horizontal": { "type": "boolean" },
                    "flip_vertical": { "type": "boolean" },
                    "speed": { "type": "number", "description": "Optional playback speed multiplier (0.25..=4.0)." },
                    "deinterlace": { "type": "boolean" },
                    "video_fade_in": { "type": "number", "description": "Optional video fade-in duration in seconds." },
                    "video_fade_out": { "type": "number", "description": "Optional video fade-out duration in seconds." },
                    "audio_fade_in": { "type": "number", "description": "Optional audio fade-in duration in seconds." },
                    "audio_fade_out": { "type": "number", "description": "Optional audio fade-out duration in seconds." },
                    "audio_gain_db": { "type": "number", "description": "Optional audio gain in dB." },
                    "audio_offset_ms": { "type": "integer", "description": "Optional audio sync offset in milliseconds (-30000..=30000)." },
                    "replacement_audio_path": { "type": "string", "description": "Optional external audio file path to replace, mix, or add as a track." },
                    "replacement_audio_mode": { "type": "string", "description": "replace, mix, or add_track" },
                    "hdr_tonemap": { "type": "string", "description": "HDR to SDR tonemapping: off, hable, mobius, reinhard, or bt2390." },
                    "lut_path": { "type": "string", "description": "Optional 3D LUT (.cube/.3dl) file path." },
                    "brightness": { "type": "number", "description": "Optional color EQ brightness (-1.0..=1.0)." },
                    "contrast": { "type": "number", "description": "Optional color EQ contrast (0.0..=2.0, default 1.0)." },
                    "saturation": { "type": "number", "description": "Optional color EQ saturation (0.0..=3.0, default 1.0)." },
                    "gamma": { "type": "number", "description": "Optional color EQ gamma (0.1..=10.0, default 1.0)." },
                    "target_fps": { "type": "string", "description": "Optional output frame rate override (e.g. 23.976, 24, 25, 29.97, 30, 50, 59.94, 60)." },
                    "container": { "type": "string", "description": "Optional container override: mp4, mov, mkv, webm (VP9), or mxf (DNxHR)." },
                    "quality": { "type": "string", "description": "Optional quality override: high, good, balanced, or compact." },
                    "hardware_accel": { "type": "string", "description": "Optional hardware acceleration override: software, nvenc, vaapi, videotoolbox." },
                    "prores_profile": { "type": "string", "description": "Optional ProRes profile override: proxy, lt, 422, hq, 4444, 4444xq." },
                    "av2_qp": { "type": "integer", "description": "Optional AV2 constant quality QP (0..=255)." },
                    "av2_speed": { "type": "integer", "description": "Optional AV2 encoding speed preset (0..=9)." },
                    "av2_container": { "type": "string", "description": "Optional AV2 container: mkv or ivf." },
                    "dcp_resolution": { "type": "string", "description": "Optional DCP resolution: 2k_flat, 2k_scope, 4k_flat, 4k_scope." },
                    "dcp_fps": { "type": "integer", "description": "Optional DCP frame rate (24..=48)." },
                    "imf_profile": { "type": "string", "description": "Optional IMF profile: app2e_j2k, prores_hq, prores_4444." },
                    "rating_label": { "type": "string", "description": "Optional DCP rating label (e.g. PG-13)." },
                    "audio_language": { "type": "string", "description": "Optional DCP/IMF audio language tag (e.g. en, nb)." },
                    "keep_intermediate_files": { "type": "boolean", "description": "Optional flag to preserve intermediate MXF/J2K files for DCP/IMF." },
                    "waveform_style": { "type": "string", "description": "Optional waveform style (e.g. capsules, bars, wire, halo, orb, ridgeline, led_meter, cline, line)." },
                    "waveform_resolution": { "type": "string", "description": "Optional waveform resolution: 1080p, 720p, 4k, square, vertical." },
                    "image_sequence_format": { "type": "string", "description": "Optional image sequence output format: png, jpg, tiff, exr, dpx, webp." },
                    "image_sequence_jpeg_quality": { "type": "integer", "description": "Optional JPEG quality (1..=31, lower is better) for ImageSequence." },
                    "image_sequence_padding": { "type": "integer", "description": "Optional frame number digit padding (3..=8) for ImageSequence." },
                    "audio_routing": { "type": "object", "description": "Optional AudioRoutingConfig JSON object for per-track routing, downmix, or mute_all." },
                    "subtitle_routing": { "type": "object", "description": "Optional SubtitleRoutingConfig JSON object for per-track subtitle routing." },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string", "description": "Optional SMPTE timecode override (HH:MM:SS:FF)." },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string", "description": "mux or burn" },
                    "keep_subtitles": { "type": "boolean" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "analyze_loudness",
            "description": "Measure EBU R128 Integrated LUFS, True Peak (dBTP), Loudness Range (LRA), and target compliance.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "target": { "type": "string", "description": "ebu_r128, atsc_a85, streaming, or podcast" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "detect_silence",
            "description": "Detect silent intervals in a media file and suggest a non-silent trim range.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "noise_db": { "type": "number", "description": "Noise threshold in dB (default -40.0)." },
                    "min_duration": { "type": "number", "description": "Minimum silence duration in seconds (default 0.5)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "measure_video_quality",
            "description": "Compute PSNR, XPSNR, SSIM, optional VMAF, and optional sampled SSIMULACRA2 between a reference video and an encoded video.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reference_path": { "type": "string" },
                    "distorted_path": { "type": "string" },
                    "include_psnr": { "type": "boolean", "description": "Measure PSNR (default true)." },
                    "include_xpsnr": { "type": "boolean", "description": "Measure XPSNR when supported by FFmpeg (default true)." },
                    "include_ssim": { "type": "boolean", "description": "Measure SSIM (default true)." },
                    "include_vmaf": { "type": "boolean", "description": "Measure VMAF when libvmaf is available (default false)." },
                    "include_ssimulacra2": { "type": "boolean", "description": "Sample per-frame SSIMULACRA2 via ssimulacra2_rs (default false)." },
                    "ssimulacra2_max_frames": { "type": "integer", "description": "Maximum frames to sample for SSIMULACRA2 (default 30, range 1..=120)." }
                },
                "required": ["reference_path", "distorted_path"]
            }
        },
        {
            "name": "merge_clips",
            "description": "Concatenate or stitch 2+ clips using fast stream copy (with optional BMX MXF rewrap) or normalized re-encoding with optional crossfades and per-clip trims.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": {
                        "type": "array",
                        "items": {
                            "oneOf": [
                                { "type": "string" },
                                {
                                    "type": "object",
                                    "properties": {
                                        "path": { "type": "string" },
                                        "trim_start": { "type": "number" },
                                        "trim_end": { "type": "number" }
                                    },
                                    "required": ["path"]
                                }
                            ]
                        },
                        "description": "Array of file path strings OR objects { path, trim_start?, trim_end? }."
                    },
                    "output_path": { "type": "string" },
                    "mode": { "type": "string", "description": "reencode or stream_copy" },
                    "transition": { "type": "string", "description": "cut, crossfade_05s, crossfade_10s, or crossfade_15s" },
                    "resolution": { "type": "string", "description": "match_first, 4k, 1080p, 720p, or vertical_1080p" },
                    "fps": { "type": "integer" },
                    "preset": { "type": "string" }
                },
                "required": ["inputs", "output_path"]
            }
        },
        {
            "name": "download_url",
            "description": "Download a video or audio stream from a URL using smart-routed yt-dlp-rs / yt-dlp with optional clip section (--download-sections) and --live-from-start.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "quality": { "type": "string", "description": "best, 1080p, 720p, mp3, m4a, or opus" },
                    "section_start": { "type": "string", "description": "Optional clip start timestamp (SS, MM:SS, or HH:MM:SS)" },
                    "section_end": { "type": "string", "description": "Optional clip end timestamp (SS, MM:SS, or HH:MM:SS)" },
                    "live_from_start": { "type": "boolean", "description": "Record live streams from the beginning (--live-from-start)" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "transcribe_media",
            "description": "Transcribe speech from a media file using local Whisper (built-in FFmpeg af_whisper + Silero VAD or Whisper CLI) with optional multi-track audio selection and wav2vec2 CTC word-level forced alignment.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "model": { "type": "string", "description": "tiny, base, small, medium, large-v3, or large-v3-turbo" },
                    "model_path": { "type": "string" },
                    "language": { "type": "string" },
                    "format": { "type": "string", "description": "srt, vtt, or txt" },
                    "translate_to_english": { "type": "boolean" },
                    "audio_stream_index": { "type": "integer", "description": "Optional 0-based audio track index (0:a:<n>) for multi-track media" },
                    "vad_enabled": { "type": "boolean", "description": "Enable bundled Silero VAD speech gating (default true)." },
                    "vad_threshold": { "type": "number", "description": "Silero VAD probability threshold 0.05-0.95 (default 0.5)." },
                    "wav2vec2_align": { "type": "boolean", "description": "Run pure-Rust Candle wav2vec2 CTC forced alignment for word-level timestamps." },
                    "wav2vec2_model_dir": { "type": "string", "description": "Path to HuggingFace wav2vec2/MMS folder (config.json, vocab.json, *.safetensors)." }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "align_transcript",
            "description": "Perform pure-Rust Candle wav2vec2 CTC forced alignment on an SRT file against a media file to produce millisecond-accurate word timestamps.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string", "description": "Absolute path to the audio/video file." },
                    "srt_path": { "type": "string", "description": "Absolute path to an existing SRT transcript to align." },
                    "model_dir": { "type": "string", "description": "HuggingFace wav2vec2/MMS safetensors directory." },
                    "audio_stream_index": { "type": "integer", "description": "Optional 0-based audio track index (0:a:<n>) for multi-track media." },
                    "write_srt": { "type": "boolean", "description": "Overwrite srt_path with refined segment timings (default false)." }
                },
                "required": ["input_path", "srt_path"]
            }
        },
        {
            "name": "upload_rclone",
            "description": "Upload a local file to a configured rclone remote or named upload profile.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "local_path": { "type": "string" },
                    "profile_name": { "type": "string", "description": "Named upload profile from Settings -> Upload (alternative to remote_name)." },
                    "remote_name": { "type": "string" },
                    "remote_path": { "type": "string" },
                    "bandwidth_limit": { "type": "string" },
                    "verify_checksum": { "type": "boolean" },
                    "upload_sidecars": { "type": "boolean" }
                },
                "required": ["local_path"]
            }
        },
        {
            "name": "analyze_bitrate",
            "description": "Analyze packet-level video bitrate distribution (average, min, peak 1s window) and GOP/keyframe cadence via ffprobe.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "bucket_secs": { "type": "number", "description": "Time bucket size in seconds (default 1.0)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "analyze_audio_peaks",
            "description": "Measure windowed audio peak and RMS levels (dBFS) and count potentially clipped windows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "clip_threshold_dbfs": { "type": "number", "description": "Peak threshold for clipping warnings (default -0.5)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "analyze_audio_phase",
            "description": "Measure stereo phase correlation (-1.0..+1.0) and detect out-of-phase intervals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "warn_threshold": { "type": "number", "description": "Phase threshold for warnings (default 0.0)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "detect_video_events",
            "description": "Detect black frames, freeze frames, and scene cuts in a single FFmpeg pass.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "black_min_duration": { "type": "number" },
                    "freeze_min_duration": { "type": "number" },
                    "scene_threshold": { "type": "number" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "validate_dcp",
            "description": "Validate a SMPTE or Interop DCP directory (VOLINDEX, ASSETMAP, PKL, CPL, sizes, and optional SHA-1 digest verification).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string" },
                    "verify_hashes": { "type": "boolean", "description": "Verify SHA-1 digests of all PKL assets (default true)." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "inspect_imf",
            "description": "Parse an IMF package directory (ASSETMAP + CPL XML) and list resolved MXF essence tracks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string" }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "ocr_bitmap_subtitles",
            "description": "Convert Blu-ray PGS (.sup), DVD VOBSUB (.idx + .sub), or embedded MKV/M2TS bitmap subtitle tracks to SRT using Tesseract OCR.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Path to .sup, .idx, or media container (.mkv/.m2ts/.ts)" },
                    "output_srt": { "type": "string", "description": "Optional output .srt path (defaults beside input)" },
                    "language": { "type": "string", "description": "Tesseract language code (default 'eng')" },
                    "track_index": { "type": "integer", "description": "Optional relative subtitle track index (0:s:N) for embedded tracks" },
                    "trim_start": { "type": "number", "description": "Optional start time offset in seconds to filter/shift OCR cues" },
                    "trim_end": { "type": "number", "description": "Optional end time in seconds to filter OCR cues" },
                    "list_tracks_only": { "type": "boolean", "description": "Only list detected PGS/VOBSUB tracks without running OCR" }
                },
                "required": ["input"]
            }
        },
        {
            "name": "capture_screenshot",
            "description": "Capture a full-resolution still frame from a media file at a given timestamp in PNG, JPEG, JPEG XL, AVIF, or TIFF.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string" },
                    "timestamp_secs": { "type": "number", "description": "Timestamp in seconds (default 0.0)" },
                    "output_dir": { "type": "string", "description": "Output directory (defaults to app output_dir)" },
                    "format": { "type": "string", "description": "png | jpg | jxl | avif | tiff" }
                },
                "required": ["input"]
            }
        },
        {
            "name": "list_keyframes",
            "description": "Fast packet-level keyframe (I-frame) timestamp scan via ffprobe, with optional lossless trim-range snapping for Stream Copy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Absolute path to video file." },
                    "trim_start": { "type": "number", "description": "Optional requested trim start (seconds) to snap to preceding keyframe." },
                    "trim_end": { "type": "number", "description": "Optional requested trim end (seconds) to snap to following keyframe." }
                },
                "required": ["input"]
            }
        },
        {
            "name": "inspect_url",
            "description": "Inspect a web video, live/upcoming premiere, or playlist URL via yt-dlp without downloading media bytes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP(S) video or playlist URL." }
                },
                "required": ["url"]
            }
        },
        {
            "name": "inspect_mxf_essence",
            "description": "Pure-Rust SMPTE ST 377-1 MXF essence header, JPEG 2000 codestream, MCA audio label, encryption, and DCI peak frame bitrate inspector.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Absolute path to an MXF essence file." }
                },
                "required": ["input"]
            }
        },
        {
            "name": "analyze_merge_conformance",
            "description": "Probes 2 or more media clips and returns Stream Copy compatibility plus per-clip conformance mismatches relative to a reference clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Ordered list of media file paths to compare."
                    },
                    "reference_index": {
                        "type": "integer",
                        "description": "Zero-based index of the reference clip (default 0)."
                    }
                },
                "required": ["inputs"]
            }
        },
        {
            "name": "cleanup_preview_cache",
            "description": "Measures or cleans the managed preview/thumbnail cache according to a PreviewCacheCleanupPolicy ('measure', 'purge', 'keep_1_day', 'keep_3_days', 'keep_7_days').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "description": "One of 'measure' (default), 'purge', 'keep_1_day', 'keep_3_days', 'keep_7_days'."
                    }
                }
            }
        },
        {
            "name": "inspect_ivf",
            "description": "Pure-Rust IVF bitstream header & frame index inspector (supports AV2 'AV02' / AV1 / VP9 IVF files).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to .ivf file" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "render_waveform_video",
            "description": "Renders an audio clip into an animated video using AMC's native pure-Rust frequency-band visualizer ('capsules', 'bars', 'wire', 'halo', 'orb', 'ridgeline', 'led_meter').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string", "description": "Input audio or video file" },
                    "output_path": { "type": "string", "description": "Destination MP4 or transparent MOV path" },
                    "style": { "type": "string", "description": "capsules | bars | wire | halo | orb | ridgeline | led_meter" },
                    "color": { "type": "string", "description": "cyan | amber | emerald | magenta | violet | coral | white" },
                    "gradient_color": { "type": "string", "description": "Optional secondary gradient color" },
                    "width": { "type": "integer", "description": "Frame width (default 1280)" },
                    "height": { "type": "integer", "description": "Frame height (default 720)" },
                    "fps": { "type": "integer", "description": "Frame rate (default 30)" },
                    "transparent": { "type": "boolean", "description": "Emit transparent ProRes 4444 alpha MOV" }
                },
                "required": ["input_path", "output_path"]
            }
        },
        {
            "name": "diagnose_tools",
            "description": "Runs read-only architecture, compatibility, and version diagnostics across all configured media tools (ffmpeg, ffprobe, bmxtools, yt-dlp, yt-dlp-rs, avmenc, avmdec, tesseract, rclone) and local AI models (Silero VAD, Whisper, wav2vec2).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "route_download_url",
            "description": "Determines whether a URL routes to native yt-dlp-rs or upstream yt-dlp (site matching, version rules, operation constraints) and returns the routing decision.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP(S) media URL" },
                    "operation": { "type": "string", "description": "metadata | playlist | post | upcoming | download (default: metadata)" },
                    "audio_only": { "type": "boolean", "description": "When operation=download, whether audio-only extraction is requested" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "format_subtitle_cues",
            "description": "Re-formats an SRT subtitle text or file into broadcast-grade SRT or WebVTT cues with script-scaled CJK/Latin line lengths, reading-speed timing, balanced 2-line wrapping, and optional speaker attribution ('off', 'dashes', 'names') from JSON or RTTM diarization.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "srt_text": { "type": "string", "description": "Inline SRT subtitle text (provide either srt_text or srt_path)" },
                    "srt_path": { "type": "string", "description": "Path to input .srt file" },
                    "diarization_text": { "type": "string", "description": "Optional inline JSON or NIST RTTM speaker diarization segments" },
                    "diarization_path": { "type": "string", "description": "Optional path to JSON or NIST RTTM speaker diarization file" },
                    "language": { "type": "string", "description": "Optional ISO language code (e.g. en, ja, zh, ko)" },
                    "max_line_length": { "type": "integer", "description": "Max Latin characters per line (default 42; auto-scaled for CJK)" },
                    "speaker_style": { "type": "string", "description": "off | dashes | names (default: off)" },
                    "format": { "type": "string", "description": "srt | vtt (default: srt)" }
                }
            }
        },
        {
            "name": "plan_conversion",
            "description": "Dry-run planner for a media conversion: resolves output destination (including save_next_to_original/subfolder), probes source metadata, runs preflight checks, and returns the exact FFmpeg command without writing files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "save_next_to_original": { "type": "boolean", "description": "Save next to source file (overrides settings.output_destination)" },
                    "subfolder": { "type": "string", "description": "Optional subfolder name when save_next_to_original is true" },
                    "preset": { "type": "string" },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string" },
                    "loudness_target": { "type": "string" },
                    "two_pass_loudness": { "type": "boolean" },
                    "rotation": { "type": "integer" },
                    "flip_horizontal": { "type": "boolean" },
                    "flip_vertical": { "type": "boolean" },
                    "speed": { "type": "number" },
                    "deinterlace": { "type": "boolean" },
                    "video_fade_in": { "type": "number" },
                    "video_fade_out": { "type": "number" },
                    "audio_fade_in": { "type": "number" },
                    "audio_fade_out": { "type": "number" },
                    "audio_gain_db": { "type": "number" },
                    "audio_offset_ms": { "type": "integer" },
                    "replacement_audio_path": { "type": "string" },
                    "replacement_audio_mode": { "type": "string" },
                    "hdr_tonemap": { "type": "string" },
                    "lut_path": { "type": "string" },
                    "brightness": { "type": "number" },
                    "contrast": { "type": "number" },
                    "saturation": { "type": "number" },
                    "gamma": { "type": "number" },
                    "target_fps": { "type": "string" },
                    "container": { "type": "string" },
                    "quality": { "type": "string" },
                    "hardware_accel": { "type": "string" },
                    "prores_profile": { "type": "string" },
                    "av2_qp": { "type": "integer" },
                    "av2_speed": { "type": "integer" },
                    "av2_container": { "type": "string" },
                    "dcp_resolution": { "type": "string" },
                    "dcp_fps": { "type": "integer" },
                    "imf_profile": { "type": "string" },
                    "rating_label": { "type": "string" },
                    "audio_language": { "type": "string" },
                    "keep_intermediate_files": { "type": "boolean" },
                    "waveform_style": { "type": "string" },
                    "waveform_resolution": { "type": "string" },
                    "image_sequence_format": { "type": "string" },
                    "image_sequence_jpeg_quality": { "type": "integer" },
                    "image_sequence_padding": { "type": "integer" },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string" },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string", "description": "mux or burn" },
                    "audio_routing": { "type": "object", "description": "Optional AudioRoutingConfig JSON object." },
                    "subtitle_routing": { "type": "object", "description": "Optional SubtitleRoutingConfig JSON object." },
                    "keep_subtitles": { "type": "boolean" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "submit_conversion",
            "description": "Starts an asynchronous background conversion job and returns a job_id immediately. Poll with get_job or list_jobs, and cancel with cancel_job.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "save_next_to_original": { "type": "boolean" },
                    "subfolder": { "type": "string" },
                    "preset": { "type": "string" },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string" },
                    "loudness_target": { "type": "string" },
                    "two_pass_loudness": { "type": "boolean" },
                    "rotation": { "type": "integer" },
                    "flip_horizontal": { "type": "boolean" },
                    "flip_vertical": { "type": "boolean" },
                    "speed": { "type": "number" },
                    "deinterlace": { "type": "boolean" },
                    "video_fade_in": { "type": "number" },
                    "video_fade_out": { "type": "number" },
                    "audio_fade_in": { "type": "number" },
                    "audio_fade_out": { "type": "number" },
                    "audio_gain_db": { "type": "number" },
                    "audio_offset_ms": { "type": "integer" },
                    "replacement_audio_path": { "type": "string" },
                    "replacement_audio_mode": { "type": "string" },
                    "hdr_tonemap": { "type": "string" },
                    "lut_path": { "type": "string" },
                    "brightness": { "type": "number" },
                    "contrast": { "type": "number" },
                    "saturation": { "type": "number" },
                    "gamma": { "type": "number" },
                    "target_fps": { "type": "string" },
                    "container": { "type": "string" },
                    "quality": { "type": "string" },
                    "hardware_accel": { "type": "string" },
                    "prores_profile": { "type": "string" },
                    "av2_qp": { "type": "integer" },
                    "av2_speed": { "type": "integer" },
                    "av2_container": { "type": "string" },
                    "dcp_resolution": { "type": "string" },
                    "dcp_fps": { "type": "integer" },
                    "imf_profile": { "type": "string" },
                    "rating_label": { "type": "string" },
                    "audio_language": { "type": "string" },
                    "keep_intermediate_files": { "type": "boolean" },
                    "waveform_style": { "type": "string" },
                    "waveform_resolution": { "type": "string" },
                    "image_sequence_format": { "type": "string" },
                    "image_sequence_jpeg_quality": { "type": "integer" },
                    "image_sequence_padding": { "type": "integer" },
                    "audio_routing": { "type": "object" },
                    "subtitle_routing": { "type": "object" },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string" },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string" },
                    "keep_subtitles": { "type": "boolean" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "get_job",
            "description": "Reads the live status, progress fraction, speed, ETA, output path, and any error for an asynchronous conversion job started by submit_conversion.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "UUID returned by submit_conversion" }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "list_jobs",
            "description": "Lists all asynchronous conversion jobs created in this MCP session, newest first.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "cancel_job",
            "description": "Cancels a running asynchronous conversion job by job_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "UUID returned by submit_conversion" }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "wait_for_job",
            "description": "Waits up to timeout_secs (default 30, max 300) for an asynchronous conversion job to reach a terminal state (done, failed, cancelled) or transition away from `known_state`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "UUID returned by submit_conversion" },
                    "timeout_secs": { "type": "number", "description": "Maximum seconds to wait before returning current progress (default 30, range 0.1..=300)." },
                    "known_state": { "type": "string", "description": "Optional current state string (e.g. 'queued', 'running'); returns early as soon as the job transitions away from this state." }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "embed_subtitles",
            "description": "Atomically embeds one or more external .srt subtitle tracks into an MP4, MOV, MKV, or WebM video without re-encoding video or audio.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "video_path": { "type": "string", "description": "Path to the target video file (.mp4, .m4v, .mov, .mkv, .webm)." },
                    "srt_path": { "type": "string", "description": "Path to a single external .srt subtitle file (optional if `tracks` is provided)." },
                    "language": { "type": "string", "description": "Optional ISO 639-2 language code (e.g. 'eng', 'nor')." },
                    "title": { "type": "string", "description": "Optional subtitle track title." },
                    "is_default": { "type": "boolean", "description": "Mark the single embedded subtitle track as default." },
                    "is_forced": { "type": "boolean", "description": "Mark the single embedded subtitle track as forced." },
                    "tracks": {
                        "type": "array",
                        "description": "Optional array of subtitle track objects ({ srt_path, language?, title?, is_default?, is_forced? }) for multi-track embedding.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "srt_path": { "type": "string" },
                                "language": { "type": "string" },
                                "title": { "type": "string" },
                                "is_default": { "type": "boolean" },
                                "is_forced": { "type": "boolean" }
                            },
                            "required": ["srt_path"]
                        }
                    }
                },
                "required": ["video_path"]
            }
        },
        {
            "name": "conformance_merge_clips",
            "description": "Selectively re-encodes only clips that mismatch the reference clip's codec/resolution/fps/audio, then merges all clips losslessly via stream copy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": { "type": "array", "items": { "type": "string" }, "description": "Ordered list of 2+ clip paths." },
                    "output_path": { "type": "string", "description": "Target merged output file path." },
                    "reference_index": { "type": "integer", "description": "0-based index of the reference clip whose specs mismatched clips conform to (default 0)." },
                    "preset": { "type": "string", "description": "Optional fallback preset when conforming mismatched clips." }
                },
                "required": ["inputs", "output_path"]
            }
        },
        {
            "name": "scan_camera_card",
            "description": "Scans a camera memory card directory (Sony XAVC, Panasonic P2, Canon XF/CRM, RED R3D, Blackmagic BRAW, ARRI, DCIM) and proposes grouped shots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string", "description": "Root path of the camera card or clip folder." },
                    "grouping_mode": { "type": "string", "description": "Optional grouping mode: single, by_day, or by_day_and_gaps (default by_day)." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "compare_media_metadata",
            "description": "Probes two media files and returns structured field-by-field metadata differences (codec, resolution, HDR, timecode, audio, bitrate, C2PA).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path_a": { "type": "string", "description": "First media file path (e.g. source)." },
                    "path_b": { "type": "string", "description": "Second media file path (e.g. encoded output)." },
                    "diffs_only": { "type": "boolean", "description": "Return only differing rows (default false)." }
                },
                "required": ["path_a", "path_b"]
            }
        },
        {
            "name": "export_markers",
            "description": "Formats timeline markers into DaVinci Resolve EDL, CSV, FCPXML, or FFmpeg FFMETADATA chapters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Sequence or clip title." },
                    "fps": { "type": "number", "description": "Timeline frame rate (default 25.0)." },
                    "format": { "type": "string", "description": "edl, csv, fcpxml, or ffmetadata (default edl)." },
                    "markers": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "time_secs": { "type": "number" },
                                "label": { "type": "string" },
                                "note": { "type": "string" },
                                "color": { "type": "string" }
                            },
                            "required": ["time_secs"]
                        },
                        "description": "Array of { time_secs, label, note?, color? } objects."
                    },
                    "output_path": { "type": "string", "description": "Optional file path to write the formatted export." }
                },
                "required": ["title", "markers"]
            }
        },
        {
            "name": "get_settings",
            "description": "Returns the active Aagedal Media Converter AppSettings snapshot (output folder, presets, filename template, watch folder, post-conversion flags).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "get_encode_history",
            "description": "Returns persisted encode history statistics and recent conversion entries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "Maximum number of recent entries to return (default 25, max 500)." }
                }
            }
        },
        {
            "name": "cleanup_old_outputs",
            "description": "Safely cleans up old AMC-owned completed outputs in an output folder using CompletedOutputLedger ownership checks. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_dir": { "type": "string", "description": "Folder to scan (defaults to configured output_dir)." },
                    "max_age_days": { "type": "integer", "description": "Delete AMC-owned outputs older than N days (defaults to settings.output_cleanup_days)." },
                    "dry_run": { "type": "boolean", "description": "If true (default), reports what would be removed without deleting any files." }
                }
            }
        },
        {
            "name": "validate_imf",
            "description": "Validates a SMPTE ST 2067-3 IMF package directory (ASSETMAP, PKL SHA-1 hashes, EssenceDescriptorList, SourceEncoding linkage, and MXF essence headers).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string", "description": "Path to IMF package directory." },
                    "verify_hashes": { "type": "boolean", "description": "Verify PKL SHA-1 file digests (default true)." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "get_app_status",
            "description": "Returns MCP access status (mcp_enabled, approved source folders, output folder, active job counts, and binary availability).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_media",
            "description": "List supported media files inside an approved source folder (or across all approved folders if `folder` is omitted) with optional filename/extension filtering and pagination.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Optional directory to scan (defaults to approved source folders or output_dir)." },
                    "recursive": { "type": "boolean", "description": "Scan subdirectories recursively (default false)." },
                    "name_contains": { "type": "string", "description": "Optional case-insensitive substring filter on file names." },
                    "extensions": { "type": "array", "items": { "type": "string" }, "description": "Optional list of file extensions to include (e.g. ['mov', 'mxf'])." },
                    "limit": { "type": "integer", "description": "Maximum number of files to return (default 50, max 200)." },
                    "offset": { "type": "integer", "description": "Number of sorted entries to skip for pagination (default 0)." }
                }
            }
        },
        {
            "name": "inspect_media",
            "description": "Alias for `probe_media` matching SwiftUI MCP naming: probes video/audio/subtitle streams, container metadata, duration, timecode, and C2PA status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to media file." }
                },
                "required": ["path"]
            }
        }
    ])
}

fn normalize_policy_path(path: &Path) -> Result<PathBuf, String> {
    normalize_policy_path_depth(path, 0)
}

fn normalize_policy_path_depth(path: &Path, depth: usize) -> Result<PathBuf, String> {
    const MAX_SYMLINK_DEPTH: usize = 40;
    if depth >= MAX_SYMLINK_DEPTH {
        return Err(format!(
            "Access denied: symlink depth limit ({MAX_SYMLINK_DEPTH}) exceeded while resolving `{}`",
            path.display()
        ));
    }
    // Always canonicalize existing paths directly first so symlinks are resolved BEFORE `..`
    // (matching the OS kernel and preventing `/approved/symlink/../secret` sandbox escapes).
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Ok(canon);
    }
    // For non-existent paths (including dangling symlinks whose target does not exist yet),
    // walk components left-to-right resolving both existing prefixes AND dangling symlinks
    // BEFORE applying `..` so the policy matches OS kernel `O_CREAT` resolution.
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::Prefix(p) => cur.push(p.as_os_str()),
            std::path::Component::RootDir => cur.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if let Ok(canon) = std::fs::canonicalize(&cur) {
                    cur = canon;
                }
                cur.pop();
            }
            std::path::Component::Normal(part) => {
                let parent = cur.clone();
                cur.push(part);
                if let Ok(canon) = std::fs::canonicalize(&cur) {
                    cur = canon;
                } else if let Ok(meta) = std::fs::symlink_metadata(&cur)
                    && meta.file_type().is_symlink()
                {
                    let target = std::fs::read_link(&cur).map_err(|e| {
                        format!(
                            "Access denied: failed to resolve symlink `{}`: {e}",
                            cur.display()
                        )
                    })?;
                    let resolved_target = if target.is_absolute() {
                        target
                    } else {
                        parent.join(target)
                    };
                    cur = normalize_policy_path_depth(&resolved_target, depth + 1)?;
                }
            }
        }
    }
    Ok(cur)
}

fn has_uri_scheme(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    // Allow Windows drive letters like `C:\` or `C:/`.
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return false;
    }
    if let Some(colon) = raw.find(':')
        && colon > 0
    {
        let scheme = &raw[..colon];
        if scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return true;
        }
    }
    false
}

/// Rejects malformed or injection-prone raw MCP filesystem path strings (URI/protocol schemes
/// such as `file://`, `http://`, `concat:`, NUL bytes, leading `-` flags, or leading/trailing
/// whitespace that would desync validation from handler execution).
fn validate_and_normalize_mcp_path(raw: &str, key: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err(format!("Invalid empty path for `{key}`"));
    }
    if raw != raw.trim() {
        return Err(format!(
            "Invalid path for `{key}`: leading or trailing whitespace is not allowed"
        ));
    }
    if raw.contains('\0') {
        return Err(format!("Invalid path for `{key}`: NUL byte not allowed"));
    }
    if raw.starts_with('-') {
        return Err(format!(
            "Invalid path for `{key}`: leading '-' is not allowed (pass an absolute filesystem path)"
        ));
    }
    if has_uri_scheme(raw) {
        return Err(format!(
            "Access denied: protocol/URI paths are not allowed for `{key}` (`{raw}`)"
        ));
    }
    normalize_policy_path(Path::new(raw))
}

fn mcp_write_roots(settings: &AppSettings, include_download_dir: bool) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::with_capacity(settings.mcp_approved_folders.len() + 2);
    for p in &settings.mcp_approved_folders {
        roots.push(normalize_policy_path(p)?);
    }
    roots.push(normalize_policy_path(&settings.output_dir)?);
    if include_download_dir {
        roots.push(normalize_policy_path(&settings.download_dir)?);
    }
    Ok(roots)
}

fn ensure_mcp_write_target_allowed(path: &Path, settings: &AppSettings) -> Result<(), String> {
    if settings.mcp_approved_folders.is_empty() {
        return Err(
            "Access denied: no approved MCP folders are configured. Add approved folders in Settings -> Agent / MCP."
                .to_string(),
        );
    }
    let norm = normalize_policy_path(path)?;
    let write_roots = mcp_write_roots(settings, false)?;
    if write_roots.iter().any(|root| norm.starts_with(root)) {
        Ok(())
    } else {
        Err(format!(
            "Access denied: derived write target `{}` resolves outside approved MCP folders and configured output folder.",
            path.display()
        ))
    }
}

fn effective_mcp_default_preset(settings: &AppSettings) -> ExportPreset {
    if is_agent_exposed_preset(settings.default_preset) {
        settings.default_preset
    } else {
        ExportPreset::H264
    }
}

fn mcp_fps_label(meta: Option<&amc_core::MediaMetadata>) -> Option<String> {
    meta.and_then(|m| m.primary_video())
        .and_then(|v| v.frame_rate.as_ref())
        .map(|f| f.as_f64())
        .filter(|f| f.is_finite() && *f > 0.0)
        .map(|f| {
            if (f - f.round()).abs() < 0.05 {
                format!("{:.0}fps", f.round())
            } else {
                format!("{f:.2}fps")
            }
        })
}

fn is_agent_exposed_preset(preset: ExportPreset) -> bool {
    !matches!(
        preset,
        ExportPreset::LosslessFfv1
            | ExportPreset::Custom1
            | ExportPreset::Custom2
            | ExportPreset::Custom3
            | ExportPreset::Custom4
            | ExportPreset::Custom5
            | ExportPreset::Custom6
            | ExportPreset::Custom7
            | ExportPreset::Custom8
            | ExportPreset::Custom9
            | ExportPreset::Custom10
    )
}

fn enforce_mcp_approved_folders(
    tool_name: &str,
    args: &Value,
    settings: &AppSettings,
) -> Result<Value, String> {
    if tool_name == "get_app_status" {
        return Ok(args.clone());
    }

    const READ_PATH_KEYS: &[&str] = &[
        "path",
        "input",
        "input_path",
        "video_path",
        "reference_path",
        "distorted_path",
        "path_a",
        "path_b",
        "directory",
        "card_root",
        "local_path",
        "srt_path",
        "subtitle_path",
        "replacement_audio_path",
        "lut_path",
        "diarization_path",
        "model_path",
        "wav2vec2_model_dir",
        "model_dir",
        "folder",
    ];

    const WRITE_PATH_KEYS: &[&str] = &[
        "output_dir",
        "output_path",
        "output_srt",
        "output_file",
        "destination_path",
        "package_dir",
    ];

    let mut sanitized = args.clone();
    let mut read_paths: Vec<(String, PathBuf)> = Vec::new();
    let mut write_paths: Vec<(String, PathBuf)> = Vec::new();

    if let Some(obj) = sanitized.as_object_mut() {
        for key in READ_PATH_KEYS {
            if let Some(s) = obj.get(*key).and_then(Value::as_str).map(str::to_string) {
                let norm = validate_and_normalize_mcp_path(&s, key)?;
                obj.insert(
                    (*key).to_string(),
                    Value::String(norm.to_string_lossy().into_owned()),
                );
                read_paths.push((s, norm));
            }
        }
        for key in WRITE_PATH_KEYS {
            if let Some(s) = obj.get(*key).and_then(Value::as_str).map(str::to_string) {
                let norm = validate_and_normalize_mcp_path(&s, key)?;
                obj.insert(
                    (*key).to_string(),
                    Value::String(norm.to_string_lossy().into_owned()),
                );
                write_paths.push((s, norm));
            }
        }
        if let Some(inputs) = obj.get_mut("inputs").and_then(Value::as_array_mut) {
            for item in inputs.iter_mut() {
                if let Some(s) = item.as_str().map(str::to_string) {
                    let norm = validate_and_normalize_mcp_path(&s, "inputs[]")?;
                    *item = Value::String(norm.to_string_lossy().into_owned());
                    read_paths.push((s, norm));
                } else if let Some(s) = item.get("path").and_then(Value::as_str).map(str::to_string)
                {
                    let norm = validate_and_normalize_mcp_path(&s, "inputs[].path")?;
                    if let Some(map) = item.as_object_mut() {
                        map.insert(
                            "path".to_string(),
                            Value::String(norm.to_string_lossy().into_owned()),
                        );
                    }
                    read_paths.push((s, norm));
                }
            }
        }
        // Nested subtitle track paths (`embed_subtitles` `tracks[*].srt_path`)
        if let Some(tracks) = obj.get_mut("tracks").and_then(Value::as_array_mut) {
            for track in tracks.iter_mut() {
                if let Some(tmap) = track.as_object_mut() {
                    for key in ["srt_path", "path", "subtitle_path"] {
                        if let Some(s) = tmap.get(key).and_then(Value::as_str).map(str::to_string) {
                            let norm = validate_and_normalize_mcp_path(&s, key)?;
                            tmap.insert(
                                key.to_string(),
                                Value::String(norm.to_string_lossy().into_owned()),
                            );
                            read_paths.push((s, norm));
                        }
                    }
                }
            }
        }
        // Nested external subtitle paths inside `subtitle_routing.tracks[*].source`
        if let Some(routing) = obj.get_mut("subtitle_routing")
            && let Some(tracks) = routing.get_mut("tracks").and_then(Value::as_array_mut)
        {
            for track in tracks.iter_mut() {
                if let Some(src) = track.get_mut("source") {
                    if let Some(ef) = src.get_mut("ExternalFile")
                        && let Some(s) = ef.get("path").and_then(Value::as_str).map(str::to_string)
                    {
                        let norm =
                            validate_and_normalize_mcp_path(&s, "subtitle_routing.ExternalFile.path")?;
                        if let Some(ef_map) = ef.as_object_mut() {
                            ef_map.insert(
                                "path".to_string(),
                                Value::String(norm.to_string_lossy().into_owned()),
                            );
                        }
                        read_paths.push((s, norm));
                    }
                    if let Some(s) = src.get("path").and_then(Value::as_str).map(str::to_string) {
                        let norm =
                            validate_and_normalize_mcp_path(&s, "subtitle_routing.source.path")?;
                        if let Some(src_map) = src.as_object_mut() {
                            src_map.insert(
                                "path".to_string(),
                                Value::String(norm.to_string_lossy().into_owned()),
                            );
                        }
                        read_paths.push((s, norm));
                    }
                }
            }
        }
    }

    let uses_implicit_dir = matches!(
        tool_name,
        "list_media" | "download_url" | "cleanup_old_outputs"
    );
    if read_paths.is_empty() && write_paths.is_empty() && !uses_implicit_dir {
        return Ok(sanitized);
    }

    if settings.mcp_approved_folders.is_empty() {
        return Err(
            "Access denied: no approved MCP folders are configured. Add approved folders in Settings -> Agent / MCP."
                .to_string(),
        );
    }

    if tool_name == "cleanup_old_outputs" && write_paths.is_empty() {
        let norm = normalize_policy_path(&settings.output_dir)?;
        write_paths.push((settings.output_dir.to_string_lossy().into_owned(), norm));
    }
    if tool_name == "download_url" && write_paths.is_empty() {
        let norm = normalize_policy_path(&settings.download_dir)?;
        write_paths.push((settings.download_dir.to_string_lossy().into_owned(), norm));
    }

    let mut approved_roots = Vec::with_capacity(settings.mcp_approved_folders.len());
    for p in &settings.mcp_approved_folders {
        approved_roots.push(normalize_policy_path(p)?);
    }
    let write_roots = mcp_write_roots(settings, tool_name == "download_url")?;

    for (raw, norm) in read_paths {
        let permitted = approved_roots.iter().any(|root| norm.starts_with(root));
        if !permitted {
            return Err(format!(
                "Access denied: `{raw}` is outside the approved MCP source folders configured in Settings -> Agent / MCP."
            ));
        }
    }
    for (raw, norm) in write_paths {
        let permitted = write_roots.iter().any(|root| norm.starts_with(root));
        if !permitted {
            return Err(format!(
                "Access denied: write target `{raw}` is outside approved MCP folders and configured output folder."
            ));
        }
    }
    Ok(sanitized)
}

fn parse_preset(raw: &str, options: &PresetOptions) -> Option<ExportPreset> {
    amc_core::parse_preset_name(raw, options)
}

fn parse_loudness_target(raw: &str) -> Option<LoudnessTarget> {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "-23" => return Some(LoudnessTarget::EbuR128),
        "-24" => return Some(LoudnessTarget::AtscA85),
        "-14" => return Some(LoudnessTarget::Streaming),
        "-16" => return Some(LoudnessTarget::Podcast),
        _ => {}
    }
    match trimmed.replace('-', "_").as_str() {
        "off" | "none" => Some(LoudnessTarget::Off),
        "ebu_r128" | "ebu" | "r128" => Some(LoudnessTarget::EbuR128),
        "atsc_a85" | "atsc" | "a85" => Some(LoudnessTarget::AtscA85),
        "streaming" | "youtube" | "web" => Some(LoudnessTarget::Streaming),
        "podcast" => Some(LoudnessTarget::Podcast),
        _ => None,
    }
}

fn parse_crop_aspect(raw: &str) -> Option<CropAspectPreset> {
    match raw.trim() {
        "16:9" => Some(CropAspectPreset::Ratio16x9),
        "9:16" => Some(CropAspectPreset::Ratio9x16),
        "4:5" => Some(CropAspectPreset::Ratio4x5),
        "1:1" => Some(CropAspectPreset::Ratio1x1),
        "4:3" => Some(CropAspectPreset::Ratio4x3),
        "2.39:1" | "2.39" => Some(CropAspectPreset::Ratio239x1),
        _ => None,
    }
}

fn resolve_mcp_output_dir(
    args: &Value,
    input_path: &Path,
    preset: ExportPreset,
    settings: &AppSettings,
) -> Result<PathBuf, String> {
    let resolved = if let Some(dir) = args.get("output_dir").and_then(Value::as_str) {
        PathBuf::from(dir)
    } else if let Some(save_next) = args.get("save_next_to_original").and_then(Value::as_bool) {
        let subfolder = args
            .get("subfolder")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let dest = OutputDestinationSettings {
            save_next_to_original: save_next,
            use_subfolder: subfolder.is_some(),
            subfolder_mode: OutputSubfolderMode::CustomName,
            custom_subfolder_name: subfolder.unwrap_or("Converted").to_string(),
        };
        let suffix = preset.file_suffix(&settings.preset_options);
        dest.resolve_dir_for_source(input_path, &settings.output_dir, &suffix)
    } else {
        settings.resolved_output_dir_for(input_path, preset)
    };
    if !settings.mcp_approved_folders.is_empty() {
        let write_roots = mcp_write_roots(settings, false)?;
        let norm = normalize_policy_path(&resolved)?;
        if !write_roots.iter().any(|root| norm.starts_with(root)) {
            return Err(format!(
                "Access denied: resolved output directory `{}` is outside approved MCP folders and configured output folder.",
                resolved.display()
            ));
        }
    }
    Ok(resolved)
}

fn apply_preset_option_overrides(args: &Value, options: &mut PresetOptions) -> Result<(), String> {
    if let Some(raw) = args.get("container").and_then(Value::as_str) {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mp4" => {
                options.container = CodecContainer::Mp4;
                options.stream_copy_container = amc_core::StreamCopyContainer::Mp4;
            }
            "mov" => {
                options.container = CodecContainer::Mov;
                options.stream_copy_container = amc_core::StreamCopyContainer::Mov;
                options.dnxhr_container = amc_core::DnxHrContainer::Mov;
            }
            "mkv" => {
                options.container = CodecContainer::Mkv;
                options.stream_copy_container = amc_core::StreamCopyContainer::Mkv;
                options.vp9_container = Vp9Container::Mkv;
            }
            "webm" => options.vp9_container = Vp9Container::WebM,
            "mxf" => options.dnxhr_container = amc_core::DnxHrContainer::Mxf,
            other => {
                return Err(format!(
                    "Unknown container `{other}` (expected mp4, mov, mkv, webm, or mxf)"
                ));
            }
        }
    }
    if let Some(raw) = args.get("quality").and_then(Value::as_str) {
        options.quality = match raw.trim().to_ascii_lowercase().as_str() {
            "high" => CodecQualityLevel::High,
            "good" => CodecQualityLevel::Good,
            "balanced" => CodecQualityLevel::Balanced,
            "compact" => CodecQualityLevel::Compact,
            other => {
                return Err(format!(
                    "Unknown quality `{other}` (expected high, good, balanced, or compact)"
                ));
            }
        };
    }
    if let Some(raw) = args.get("hardware_accel").and_then(Value::as_str) {
        options.hardware_accel = match raw.trim().to_ascii_lowercase().as_str() {
            "software" | "cpu" => HardwareAccel::Software,
            "nvenc" => HardwareAccel::Nvenc,
            "vaapi" => HardwareAccel::Vaapi,
            "qsv" => HardwareAccel::Qsv,
            "amf" => HardwareAccel::Amf,
            #[cfg(target_os = "macos")]
            "videotoolbox" => HardwareAccel::VideoToolbox,
            other => {
                return Err(format!(
                    "Unsupported hardware_accel `{other}` on this platform"
                ));
            }
        };
    }
    if let Some(raw) = args.get("prores_profile").and_then(Value::as_str) {
        options.prores_profile = match raw
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '_', '-'], "")
            .as_str()
        {
            "proxy" => ProResProfile::Proxy,
            "lt" => ProResProfile::Lt,
            "422" | "standard" => ProResProfile::Standard,
            "hq" | "422hq" => ProResProfile::Hq,
            "4444" => ProResProfile::FourFourFourFour,
            "4444xq" | "xq" => ProResProfile::FourFourFourFourXq,
            other => {
                return Err(format!(
                    "Unknown prores_profile `{other}` (expected proxy, lt, 422, hq, 4444, or 4444xq)"
                ));
            }
        };
    }
    if let Some(qp) = args.get("av2_qp").and_then(Value::as_u64) {
        options.av2.quality_qp = qp.min(255) as u32;
    }
    if let Some(sp) = args.get("av2_speed").and_then(Value::as_u64) {
        options.av2.speed = sp.min(9) as u32;
    }
    if let Some(c) = args.get("av2_container").and_then(Value::as_str) {
        options.av2.container = match c.trim().to_ascii_lowercase().as_str() {
            "ivf" => amc_core::Av2Container::Ivf,
            "mkv" | "matroska" => amc_core::Av2Container::Mkv,
            other => return Err(format!("Unknown av2_container `{other}` (expected mkv or ivf)")),
        };
    }
    if let Some(res) = args.get("dcp_resolution").and_then(Value::as_str) {
        options.dcp_resolution = match res.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "2k_flat" | "flat2k" => amc_core::DcpResolution::Flat2K,
            "2k_scope" | "scope2k" => amc_core::DcpResolution::Scope2K,
            "4k_flat" | "flat4k" => amc_core::DcpResolution::Flat4K,
            "4k_scope" | "scope4k" => amc_core::DcpResolution::Scope4K,
            other => return Err(format!("Unknown dcp_resolution `{other}`")),
        };
    }
    if let Some(fps) = args.get("dcp_fps").and_then(Value::as_u64) {
        options.dcp_fps = fps.clamp(24, 48) as u32;
    }
    if let Some(prof) = args.get("imf_profile").and_then(Value::as_str) {
        options.imf_profile = match prof.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "app2e" | "app2e_j2k" | "j2k" => amc_core::ImfProfile::App2eJ2k,
            "prores_hq" | "hq" | "rdd45_hq" => amc_core::ImfProfile::Rdd45ProResHq,
            "prores_4444" | "4444" | "rdd45_4444" => amc_core::ImfProfile::Rdd45ProRes4444,
            other => return Err(format!("Unknown imf_profile `{other}`")),
        };
    }
    if let Some(st) = args.get("waveform_style").and_then(Value::as_str) {
        let key = st.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        if let Some(found) = WaveformStyle::ALL.iter().copied().find(|s| {
            format!("{s:?}").to_ascii_lowercase() == key.replace('_', "")
                || s.label().to_ascii_lowercase().replace(' ', "_") == key
        }) {
            options.waveform_style = found;
        } else {
            return Err(format!("Unknown waveform_style `{st}`"));
        }
    }
    if let Some(wr) = args.get("waveform_resolution").and_then(Value::as_str) {
        options.waveform_resolution = match wr.trim().to_ascii_lowercase().as_str() {
            "1080p" | "fhd" | "hd1080" => amc_core::WaveformResolution::Fhd1080p,
            "720p" | "hd" | "hd720" => amc_core::WaveformResolution::Hd720p,
            "4k" | "uhd" | "uhd4k" | "2160p" => amc_core::WaveformResolution::Uhd4k,
            "square" | "1:1" => amc_core::WaveformResolution::Square1080,
            "vertical" | "9:16" => amc_core::WaveformResolution::Vertical1080,
            other => return Err(format!("Unknown waveform_resolution `{other}`")),
        };
    }
    if let Some(fmt) = args.get("image_sequence_format").and_then(Value::as_str) {
        options.image_sequence_format = match fmt.trim().to_ascii_lowercase().as_str() {
            "png" => amc_core::ImageSequenceFormat::Png,
            "jpg" | "jpeg" => amc_core::ImageSequenceFormat::Jpeg,
            "tif" | "tiff" => amc_core::ImageSequenceFormat::Tiff,
            "exr" => amc_core::ImageSequenceFormat::Exr,
            "dpx" => amc_core::ImageSequenceFormat::Dpx,
            "webp" => amc_core::ImageSequenceFormat::Webp,
            "bmp" => amc_core::ImageSequenceFormat::Bmp,
            "tga" => amc_core::ImageSequenceFormat::Tga,
            "sgi" => amc_core::ImageSequenceFormat::Sgi,
            "jxl" => amc_core::ImageSequenceFormat::Jxl,
            "j2k" | "jp2" => amc_core::ImageSequenceFormat::J2k,
            other => return Err(format!("Unknown image_sequence_format `{other}`")),
        };
    }
    if let Some(q) = args.get("image_sequence_jpeg_quality").and_then(Value::as_u64) {
        options.image_sequence_jpeg_quality = q.clamp(1, 31) as u8;
    }
    if let Some(pad) = args.get("image_sequence_padding").and_then(Value::as_u64) {
        options.image_sequence_padding = pad.clamp(3, 8) as u8;
    }
    Ok(())
}

fn parse_media_adjustments(args: &Value) -> Result<Option<MediaAdjustments>, String> {
    let rotation = match args.get("rotation") {
        None | Some(Value::Null) => VideoRotation::None,
        Some(v) => match v.as_i64() {
            Some(0) => VideoRotation::None,
            Some(90) => VideoRotation::Clockwise90,
            Some(180) => VideoRotation::Rotate180,
            Some(270) => VideoRotation::CounterClockwise90,
            _ => {
                return Err(format!(
                    "Invalid `rotation` `{v}` (valid: 0, 90, 180, 270)"
                ));
            }
        },
    };
    let adj = MediaAdjustments {
        rotation,
        flip_horizontal: args
            .get("flip_horizontal")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        flip_vertical: args
            .get("flip_vertical")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        speed: args.get("speed").and_then(Value::as_f64).unwrap_or(1.0),
        deinterlace: args
            .get("deinterlace")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        video_fade_in: args
            .get("video_fade_in")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        video_fade_out: args
            .get("video_fade_out")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        audio_fade_in: args
            .get("audio_fade_in")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        audio_fade_out: args
            .get("audio_fade_out")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        audio_gain_db: args
            .get("audio_gain_db")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        audio_offset_ms: args
            .get("audio_offset_ms")
            .and_then(Value::as_i64)
            .map(|v| v.clamp(-30_000, 30_000) as i32)
            .unwrap_or(0),
        replacement_audio_path: args
            .get("replacement_audio_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        replacement_audio_mode: match args.get("replacement_audio_mode").and_then(Value::as_str) {
            None | Some("replace") => amc_core::ReplacementAudioMode::Replace,
            Some("mix") => amc_core::ReplacementAudioMode::Mix,
            Some("add_track") | Some("add") => amc_core::ReplacementAudioMode::AddTrack,
            Some(other) => {
                return Err(format!(
                    "Unknown replacement_audio_mode `{other}` (expected replace, mix, or add_track)"
                ));
            }
        },
        hdr_tonemap: match args.get("hdr_tonemap").and_then(Value::as_str) {
            Some(raw) => HdrTonemapAlgorithm::parse_key(raw)
                .ok_or_else(|| format!("Unknown hdr_tonemap `{raw}` (expected off, hable, mobius, reinhard, bt2390)"))?,
            None => HdrTonemapAlgorithm::Off,
        },
        lut_path: args
            .get("lut_path")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
        brightness: args.get("brightness").and_then(Value::as_f64).unwrap_or(0.0),
        contrast: args.get("contrast").and_then(Value::as_f64).unwrap_or(1.0),
        saturation: args.get("saturation").and_then(Value::as_f64).unwrap_or(1.0),
        gamma: args.get("gamma").and_then(Value::as_f64).unwrap_or(1.0),
        target_fps: match args.get("target_fps").and_then(Value::as_str) {
            Some(raw) => TargetFrameRate::parse_key(raw)
                .ok_or_else(|| format!("Unknown target_fps `{raw}` (expected source, 23.976, 24, 25, 29.97, 30, 50, 59.94, 60)"))?,
            None => TargetFrameRate::Source,
        },
    };
    Ok(adj.is_active().then_some(adj))
}

fn parse_subtitle_attachment(args: &Value) -> Result<Option<SubtitleAttachment>, String> {
    let Some(p) = args
        .get("subtitle_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let mut s = SubtitleAttachment::new(PathBuf::from(p));
    if let Some(m) = args.get("subtitle_mode").and_then(Value::as_str) {
        if m.eq_ignore_ascii_case("burn") {
            s.mode = SubtitleMode::BurnIn;
        } else if m.eq_ignore_ascii_case("mux") {
            s.mode = SubtitleMode::SoftMux;
        } else {
            return Err(format!(
                "Unknown subtitle_mode `{m}` (expected `mux` or `burn`)"
            ));
        }
    }
    Ok(Some(s))
}

fn parse_audio_routing(args: &Value) -> Result<Option<AudioRoutingConfig>, String> {
    let Some(val) = args.get("audio_routing") else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<AudioRoutingConfig>(val.clone())
        .map(Some)
        .map_err(|e| format!("Invalid `audio_routing` object: {e}"))
}

fn parse_subtitle_routing(args: &Value) -> Result<Option<SubtitleRoutingConfig>, String> {
    let Some(val) = args.get("subtitle_routing") else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<SubtitleRoutingConfig>(val.clone())
        .map(Some)
        .map_err(|e| format!("Invalid `subtitle_routing` object: {e}"))
}

fn mcp_record_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn validate_container_for_preset(args: &Value, preset: ExportPreset) -> Result<(), String> {
    let Some(raw) = args.get("container").and_then(Value::as_str) else {
        return Ok(());
    };
    let c = raw.trim().to_ascii_lowercase();
    match (preset, c.as_str()) {
        (ExportPreset::Vp9, "webm" | "mkv") => Ok(()),
        (ExportPreset::Vp9, other) => Err(format!(
            "Container `{other}` is not supported for VP9 (expected webm or mkv)"
        )),
        (ExportPreset::DnxHr, "mov" | "mxf") => Ok(()),
        (ExportPreset::DnxHr, other) => Err(format!(
            "Container `{other}` is not supported for DNxHR (expected mov or mxf)"
        )),
        (_, "webm") => Err(format!(
            "Container `webm` is only supported with the VP9 preset (not `{preset:?}`)"
        )),
        (_, "mxf") if !matches!(
            preset,
            ExportPreset::DnxHr | ExportPreset::TvAvcIntra | ExportPreset::XdcamHd422
        ) =>
        {
            Err(format!(
                "Container `mxf` is not supported for preset `{preset:?}`"
            ))
        }
        _ => Ok(()),
    }
}

fn record_mcp_completed_output(
    input_path: &Path,
    output_path: &Path,
    preset_name: &str,
    media_duration_secs: Option<f64>,
    encode_duration_secs: f64,
    record_history: bool,
    history_retention_days: u32,
) {
    let _guard = mcp_record_lock().lock().ok();
    if output_path.is_file() {
        CompletedOutputLedger::update_default(|ledger| {
            ledger.mark_completed(output_path);
        });
    }
    if !record_history {
        return;
    }
    let input_size_bytes = if input_path.is_dir() {
        amc_media::measure_dir_bytes(input_path)
    } else {
        std::fs::metadata(input_path).map(|m| m.len()).unwrap_or(0)
    };
    let output_size_bytes = if output_path.is_dir() {
        amc_media::measure_dir_bytes(output_path)
    } else {
        std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0)
    };
    let (device_id, machine_name) = local_history_device_identity();
    let mut history = EncodeHistoryStore::load();
    history.record(EncodeHistoryEntry {
        id: Uuid::new_v4(),
        timestamp_utc: now_utc_secs(),
        source_path: input_path.to_path_buf(),
        output_path: Some(output_path.to_path_buf()),
        preset_name: preset_name.to_string(),
        outcome: EncodeOutcome::Succeeded,
        input_size_bytes,
        output_size_bytes,
        media_duration_secs,
        encode_duration_secs,
        error_message: None,
        device_id: Some(device_id),
        machine_name: Some(machine_name),
        source_paths: Vec::new(),
        is_merge: false,
        package_metadata: None,
        source_url: None,
        session_id: None,
        source_facts: None,
        recipe: None,
    });
    if history_retention_days > 0 {
        history.prune_by_retention_days(history_retention_days, now_utc_secs());
    }
    let _ = history.save();
}

fn dispatch_tool(
    name: &str,
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let cancel = server_shutdown_flag();
    match name {
        "list_presets" => {
            let include_all = args
                .get("include_all")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let list: Vec<Value> = ExportPreset::ALL
                .iter()
                .copied()
                .filter(|p| include_all || is_agent_exposed_preset(*p))
                .map(|p| {
                    json!({
                        "id": format!("{p:?}"),
                        "name": p.resolved_display_name(&settings.preset_options),
                        "category": p.category(),
                        "description": p.description(),
                        "default_extension": p.output_extension(&settings.preset_options, None),
                    })
                })
                .collect();
            Ok(json!({ "presets": list }))
        }
        "check_binaries" => {
            let ff_caps = binaries
                .ffmpeg
                .as_deref()
                .map(probe_ffmpeg_capabilities);
            let vmaf = ff_caps.as_ref().is_some_and(|c| c.libvmaf);
            let xpsnr = ff_caps.as_ref().is_some_and(|c| c.xpsnr_filter);
            let ff_whisper = ff_caps.as_ref().is_some_and(|c| c.whisper_filter);
            Ok(json!({
                "ffmpeg": binaries.ffmpeg.as_ref().map(|p| p.display().to_string()),
                "ffprobe": binaries.ffprobe.as_ref().map(|p| p.display().to_string()),
                "raw2bmx": binaries.raw2bmx.as_ref().map(|p| p.display().to_string()),
                "bmxtranswrap": binaries.bmxtranswrap.as_ref().map(|p| p.display().to_string()),
                "mxf2raw": binaries.mxf2raw.as_ref().map(|p| p.display().to_string()),
                "mpv": binaries.mpv.as_ref().map(|p| p.display().to_string()),
                "libmpv": amc_media::probe_libmpv_library_path().ok(),
                "yt_dlp": binaries.yt_dlp.as_ref().map(|p| p.display().to_string()),
                "yt_dlp_rs": binaries.yt_dlp_rs.as_ref().map(|p| p.display().to_string()),
                "deno": binaries.deno.as_ref().map(|p| p.display().to_string()),
                "whisper": binaries.whisper.as_ref().map(|p| p.display().to_string()),
                "rclone": binaries.rclone.as_ref().map(|p| p.display().to_string()),
                "tesseract": binaries.tesseract.as_ref().map(|p| p.display().to_string()),
                "mkvextract": binaries.mkvextract.as_ref().map(|p| p.display().to_string()),
                "avmenc": binaries.avmenc.as_ref().map(|p| p.display().to_string()),
                "avmdec": binaries.avmdec.as_ref().map(|p| p.display().to_string()),
                "ssimulacra2": binaries.ssimulacra2.as_ref().map(|p| p.display().to_string()),
                "silero_vad_model": binaries.silero_vad.as_ref().map(|p| p.display().to_string()),
                "managed_tools_dir": amc_media::managed_tools_dir().display().to_string(),
                "wav2vec2_backend": "candle-pure-rust",
                "wav2vec2_model_dir": find_local_wav2vec2_model(settings.wav2vec2_model_dir.as_deref())
                    .map(|p| p.display().to_string()),
                "ffmpeg_whisper_supported": ff_whisper,
                "libvmaf_supported": vmaf,
                "xpsnr_supported": xpsnr,
                "ffmpeg_capabilities": ff_caps,
            }))
        }
        "inspect_mxf" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let mxf2raw = binaries
                .mxf2raw
                .as_deref()
                .ok_or("mxf2raw (bmxtools) binary not found")?;
            let summary = inspect_mxf(mxf2raw, Path::new(path)).map_err(|e| e.to_string())?;
            serde_json::to_value(summary).map_err(|e| e.to_string())
        }
        "rewrap_mxf" => {
            let input_str = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `input_path`")?;
            let bmx_exe = binaries
                .bmxtranswrap
                .as_deref()
                .ok_or("bmxtranswrap (bmxtools) binary not found")?;
            let clip_type = args
                .get("clip_type")
                .and_then(Value::as_str)
                .unwrap_or("op1a");
            if !matches!(clip_type, "op1a" | "rdd9" | "as11op1a" | "avid" | "imf") {
                return Err(format!(
                    "Unsupported clip_type `{clip_type}` (expected op1a, rdd9, as11op1a, avid, or imf)"
                ));
            }
            let tc = args.get("timecode").and_then(Value::as_str);
            let clip_name = args.get("clip_name").and_then(Value::as_str);
            let result_path = if let Some(out_str) = args
                .get("output_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                transwrap_mxf(
                    bmx_exe,
                    Path::new(input_str),
                    Path::new(out_str),
                    clip_type,
                    tc,
                    clip_name,
                    cancel,
                    |_| {},
                )
            } else {
                rewrap_mxf_in_place(
                    bmx_exe,
                    Path::new(input_str),
                    clip_type,
                    tc,
                    clip_name,
                    cancel,
                    |_| {},
                )
            }
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "output_path": result_path.display().to_string(),
                "clip_type": clip_type,
            }))
        }
        "list_rclone_remotes" => {
            let rclone = binaries
                .rclone
                .as_deref()
                .ok_or("rclone binary not found")?;
            let remotes = list_rclone_remotes(rclone).map_err(|e| e.to_string())?;
            Ok(json!({ "remotes": remotes }))
        }
        "probe_media" | "inspect_media" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let p = Path::new(path);
            let meta = if let Some(ffprobe) = binaries.ffprobe.as_deref() {
                probe_file_with_bmx(ffprobe, binaries.mxf2raw.as_deref(), p)
                    .or_else(|_| probe_file_native(p))
                    .map_err(|e| e.to_string())?
            } else {
                probe_file_native(p).map_err(|e| e.to_string())?
            };
            serde_json::to_value(meta).map_err(|e| e.to_string())
        }
        "inspect_native_metadata" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let parsed = amc_metadata::probe_path(Path::new(path)).map_err(|e| e.to_string())?;
            serde_json::to_value(parsed).map_err(|e| e.to_string())
        }
        "write_mp4_xmp" => {
            let path_str = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let path = Path::new(path_str);
            let mut xmp = amc_metadata::probe_path(path)
                .ok()
                .and_then(|p| p.xmp)
                .unwrap_or_default();
            if let Some(t) = args.get("title").and_then(Value::as_str) {
                xmp.title = Some(t.to_string());
            }
            if let Some(d) = args.get("description").and_then(Value::as_str) {
                xmp.description = Some(d.to_string());
            }
            if let Some(c) = args.get("creator").and_then(Value::as_str) {
                xmp.creators = vec![c.to_string()];
            }
            if let Some(r) = args.get("rights").and_then(Value::as_str) {
                xmp.rights = Some(r.to_string());
            }
            if let Some(arr) = args.get("keywords").and_then(Value::as_array) {
                xmp.keywords = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
            }
            if let Some(rating) = args.get("rating").and_then(Value::as_i64) {
                if !(0..=5).contains(&rating) {
                    return Err(format!("`rating` must be between 0 and 5 (got {rating})"));
                }
                xmp.rating = Some(rating as i32);
            }
            if let Some(dst) = args.get("digital_source_type").and_then(Value::as_str) {
                xmp.digital_source_type = Some(dst.to_string());
            }
            amc_metadata::write_mp4_xmp(path, &xmp).map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "path": path_str,
                "xmp": xmp,
            }))
        }
        "convert_media" => {
            let input_str = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `input_path`")?;
            let input_path = PathBuf::from(input_str);
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;

            let mut options = settings.preset_options.clone();
            apply_preset_option_overrides(args, &mut options)?;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(|s| parse_preset(s, &options).ok_or_else(|| format!("Unknown preset: {s}")))
                .transpose()?
                .unwrap_or_else(|| effective_mcp_default_preset(settings));
            if !is_agent_exposed_preset(preset) {
                return Err(format!(
                    "Preset `{preset:?}` is excluded from the MCP agent contract (custom/FFV1 presets are GUI-only)."
                ));
            }
            validate_container_for_preset(args, preset)?;
            let started_at = std::time::Instant::now();

            let out_dir = resolve_mcp_output_dir(args, &input_path, preset, settings)?;
            let overwrite = args
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(settings.overwrite_existing);

            let meta = amc_media::probe_with_native_fallback(
                binaries.ffprobe.as_deref(),
                &input_path,
            );
            let dims = meta
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            let duration = meta.as_ref().and_then(|m| m.duration);
            let has_audio = meta.as_ref().map(|m| m.has_audio()).unwrap_or(true);

            let trim = TrimPlan::normalized(
                args.get("trim_start").and_then(Value::as_f64),
                args.get("trim_end").and_then(Value::as_f64),
            )
            .map_err(|e| e.to_string())?;

            let crop = if let Some(raw_asp) = args.get("crop_aspect").and_then(Value::as_str) {
                let asp = parse_crop_aspect(raw_asp).ok_or_else(|| {
                    format!("Unknown crop_aspect `{raw_asp}` (expected 16:9, 9:16, 4:5, 1:1, 4:3, or 2.39:1)")
                })?;
                let (w, h) = dims.ok_or("Cannot compute crop_aspect: failed to probe source video dimensions")?;
                CropRect::centered_for_aspect(w, h, asp)
            } else {
                None
            };

            let mut loudness = options.loudness.clone();
            if let Some(lt) = args.get("loudness_target").and_then(Value::as_str) {
                let parsed = parse_loudness_target(lt).ok_or_else(|| {
                    format!("Unknown loudness_target `{lt}` (expected ebu_r128, atsc_a85, streaming, podcast, or off)")
                })?;
                loudness = LoudnessConfig::for_target(parsed);
            }
            if let Some(tp) = args.get("two_pass_loudness").and_then(Value::as_bool) {
                loudness.two_pass = tp;
            }

            let meta_edits = MetadataEdits {
                title: args.get("title").and_then(Value::as_str).map(str::to_string),
                artist: args.get("artist").and_then(Value::as_str).map(str::to_string),
                comment: args
                    .get("comment")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                timecode_override: args
                    .get("timecode")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                ..Default::default()
            };
            let meta_edits_opt = (!meta_edits.is_empty()).then_some(meta_edits);

            let subtitle = parse_subtitle_attachment(args)?;
            let audio_routing = parse_audio_routing(args)?;
            let subtitle_routing = parse_subtitle_routing(args)?;
            let adjustments_opt = parse_media_adjustments(args)?;
            if let Some(ref adj) = adjustments_opt {
                adj.validate_for_preset(preset)?;
            }

            if let Err(reason) = check_conversion_preflight(preset, &options, binaries) {
                return Err(format!("Preflight check failed: {reason}"));
            }

            let eff_tpl = settings.effective_filename_template();
            let eff_proc = settings.effective_filename_processing();
            let fps_label = mcp_fps_label(meta.as_ref());
            let output_path = resolve_output_path_with_processing(
                &input_path,
                &out_dir,
                preset,
                &options,
                eff_tpl,
                None,
                args.get("comment").and_then(Value::as_str),
                fps_label.as_deref(),
                None,
                &eff_proc,
                overwrite,
            );
            ensure_mcp_write_target_allowed(&output_path, settings)?;
            let eff_target_check = amc_media::effective_output_target(preset, &output_path);
            ensure_mcp_write_target_allowed(&eff_target_check, settings)?;
            if settings.post_conversion.generate_metadata_sidecar {
                let sc_check =
                    sidecar_path_for(&eff_target_check, settings.post_conversion.sidecar_format);
                ensure_mcp_write_target_allowed(&sc_check, settings)?;
            }

            match preset {
                ExportPreset::Av2 => {
                    let avmenc = binaries
                        .avmenc
                        .as_deref()
                        .ok_or("avmenc binary not found (install AVM or configure path in Settings → Tools)")?;
                    let pv = meta.as_ref().and_then(|m| m.primary_video());
                    let (w, h) = dims.unwrap_or((1920, 1080));
                    let (fps_num, fps_den) = pv
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| (f.numerator.max(1) as u32, f.denominator.max(1) as u32))
                        .unwrap_or((30, 1));
                    let geometry = Av2SourceGeometry {
                        width: w,
                        height: h,
                        bit_depth: pv.and_then(|v| v.bit_depth),
                        fps_numerator: fps_num,
                        fps_denominator: fps_den,
                        duration_secs: duration,
                    };
                    let mkv_meta = meta_edits_opt.as_ref().map(|m| MatroskaMetadata {
                        comment: m.comment.clone(),
                        timecode: m.timecode_override.clone(),
                        description: None,
                        title: m.title.clone(),
                        artist: m.artist.clone(),
                        source_url: None,
                    });
                    let av2_trim = Av2TrimPlan {
                        start: trim.start.unwrap_or(0.0),
                        end: trim.end,
                    };
                    run_av2_conversion(
                        ffmpeg,
                        avmenc,
                        &input_path,
                        &output_path,
                        &geometry,
                        av2_trim,
                        crop.as_ref(),
                        &options.av2,
                        mkv_meta.as_ref(),
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    if settings.post_conversion.generate_metadata_sidecar {
                        let sc_path = sidecar_path_for(
                            &output_path,
                            settings.post_conversion.sidecar_format,
                        );
                        let content = render_metadata_sidecar(
                            &input_path,
                            &output_path,
                            &preset.resolved_display_name(&options),
                            meta.as_ref(),
                            meta_edits_opt.as_ref().and_then(|e| e.comment.as_deref()),
                            settings.post_conversion.sidecar_format,
                        );
                        let _ = std::fs::write(sc_path, content);
                    }
                    record_mcp_completed_output(
                        &input_path,
                        &output_path,
                        &preset.resolved_display_name(&options),
                        duration,
                        started_at.elapsed().as_secs_f64(),
                        settings.post_conversion.record_encode_history,
                        settings.history_retention_days,
                    );
                    return Ok(json!({
                        "status": "done",
                        "output_path": output_path.display().to_string(),
                        "preset": format!("{preset:?}"),
                    }));
                }
                ExportPreset::WaveformVideo if options.waveform_style.is_native() => {
                    let (w, h) = options.waveform_resolution.dimensions();
                    let (fr, fg, fb) = options.effective_waveform_fg_rgb();
                    let (br, bg, bb) = options.effective_waveform_bg_rgb();
                    let wf_cfg = NativeWaveformRenderConfig {
                        style: options.waveform_style,
                        width: w,
                        height: h,
                        fps: options.waveform_fps.clamp(15, 60),
                        band_count: options.waveform_bands.clamp(8, 128),
                        normalize: options.waveform_normalize,
                        foreground: Rgb::new(fr, fg, fb),
                        foreground_gradient_end: options
                            .effective_waveform_fg_gradient_rgb()
                            .map(|(r, g, b)| Rgb::new(r, g, b)),
                        background: Rgb::new(br, bg, bb),
                        background_gradient_end: options
                            .effective_waveform_bg_gradient_rgb()
                            .map(|(r, g, b)| Rgb::new(r, g, b)),
                        transparent_background: options.waveform_transparent,
                        opacity: options.waveform_opacity.clamp(0.1, 1.0),
                    };
                    render_native_waveform_video(
                        ffmpeg,
                        &input_path,
                        &output_path,
                        &wf_cfg,
                        &trim,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    if settings.post_conversion.generate_metadata_sidecar {
                        let sc_path = sidecar_path_for(
                            &output_path,
                            settings.post_conversion.sidecar_format,
                        );
                        let content = render_metadata_sidecar(
                            &input_path,
                            &output_path,
                            &preset.resolved_display_name(&options),
                            meta.as_ref(),
                            meta_edits_opt.as_ref().and_then(|e| e.comment.as_deref()),
                            settings.post_conversion.sidecar_format,
                        );
                        let _ = std::fs::write(sc_path, content);
                    }
                    record_mcp_completed_output(
                        &input_path,
                        &output_path,
                        &preset.resolved_display_name(&options),
                        duration,
                        started_at.elapsed().as_secs_f64(),
                        settings.post_conversion.record_encode_history,
                        settings.history_retention_days,
                    );
                    return Ok(json!({
                        "status": "done",
                        "output_path": output_path.display().to_string(),
                        "preset": format!("{preset:?}"),
                    }));
                }
                ExportPreset::Dcp => {
                    let pkg_dir = output_path.with_extension("");
                    let resolved = settings
                        .package_metadata
                        .resolve_dcp_metadata(None, &input_path);
                    let title = args
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or(resolved.content_title);
                    let rating_label = args
                        .get("rating_label")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(resolved.rating_label);
                    let audio_language = args
                        .get("audio_language")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(resolved.audio_language);
                    let keep_intermediate_files = args
                        .get("keep_intermediate_files")
                        .and_then(Value::as_bool)
                        .unwrap_or(options.dcp_keep_intermediate_files);
                    let out = run_dcp_package(
                        ffmpeg,
                        &input_path,
                        &pkg_dir,
                        &DcpConfig {
                            resolution: options.dcp_resolution,
                            fps: options.dcp_fps,
                            max_bitrate_mbps: options.dcp_max_bitrate_mbps,
                            content_title: title,
                            content_kind: resolved.content_kind.as_str().to_string(),
                            issuer: settings.package_metadata.issuer.clone(),
                            annotation: resolved.annotation,
                            rating_label,
                            audio_language,
                            keep_intermediate_files,
                        },
                        &trim,
                        has_audio,
                        duration,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    if settings.post_conversion.generate_metadata_sidecar {
                        let sc_path =
                            sidecar_path_for(&out, settings.post_conversion.sidecar_format);
                        let content = render_metadata_sidecar(
                            &input_path,
                            &out,
                            &preset.resolved_display_name(&options),
                            meta.as_ref(),
                            meta_edits_opt.as_ref().and_then(|e| e.comment.as_deref()),
                            settings.post_conversion.sidecar_format,
                        );
                        let _ = std::fs::write(sc_path, content);
                    }
                    record_mcp_completed_output(
                        &input_path,
                        &out,
                        &preset.resolved_display_name(&options),
                        duration,
                        started_at.elapsed().as_secs_f64(),
                        settings.post_conversion.record_encode_history,
                        settings.history_retention_days,
                    );
                    let out_str = out.display().to_string();
                    return Ok(json!({
                        "status": "done",
                        "output_path": out_str,
                        "package_dir": out_str,
                        "preset": format!("{preset:?}"),
                    }));
                }
                ExportPreset::Imf => {
                    let pkg_dir = output_path.with_extension("");
                    let resolved = settings
                        .package_metadata
                        .resolve_imf_metadata(None, &input_path);
                    let title = args
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or(resolved.content_title);
                    let audio_language = args
                        .get("audio_language")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(resolved.audio_language);
                    let keep_intermediate_files = args
                        .get("keep_intermediate_files")
                        .and_then(Value::as_bool)
                        .unwrap_or(options.imf_keep_intermediate_files);
                    let out = run_imf_package(
                        ffmpeg,
                        &input_path,
                        &pkg_dir,
                        &ImfConfig {
                            profile: options.imf_profile,
                            content_title: title,
                            content_kind: resolved.content_kind.as_str().to_string(),
                            issuer: settings.package_metadata.issuer.clone(),
                            annotation: resolved.annotation,
                            audio_language,
                            keep_intermediate_files,
                        },
                        &trim,
                        has_audio,
                        duration,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    if settings.post_conversion.generate_metadata_sidecar {
                        let sc_path =
                            sidecar_path_for(&out, settings.post_conversion.sidecar_format);
                        let content = render_metadata_sidecar(
                            &input_path,
                            &out,
                            &preset.resolved_display_name(&options),
                            meta.as_ref(),
                            meta_edits_opt.as_ref().and_then(|e| e.comment.as_deref()),
                            settings.post_conversion.sidecar_format,
                        );
                        let _ = std::fs::write(sc_path, content);
                    }
                    record_mcp_completed_output(
                        &input_path,
                        &out,
                        &preset.resolved_display_name(&options),
                        duration,
                        started_at.elapsed().as_secs_f64(),
                        settings.post_conversion.record_encode_history,
                        settings.history_retention_days,
                    );
                    let out_str = out.display().to_string();
                    return Ok(json!({
                        "status": "done",
                        "output_path": out_str,
                        "package_dir": out_str,
                        "preset": format!("{preset:?}"),
                    }));
                }
                ExportPreset::ImageSequence => {
                    let seq_dir = output_path.with_extension("");
                    let out = run_image_sequence_export_full(
                        ffmpeg,
                        &input_path,
                        &seq_dir,
                        options.image_sequence_format,
                        options.image_sequence_jpeg_quality,
                        options.image_sequence_padding,
                        &trim,
                        crop.as_ref(),
                        adjustments_opt.as_ref(),
                        duration,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    if settings.post_conversion.generate_metadata_sidecar {
                        let sc_path =
                            sidecar_path_for(&out, settings.post_conversion.sidecar_format);
                        let content = render_metadata_sidecar(
                            &input_path,
                            &out,
                            &preset.resolved_display_name(&options),
                            meta.as_ref(),
                            meta_edits_opt.as_ref().and_then(|e| e.comment.as_deref()),
                            settings.post_conversion.sidecar_format,
                        );
                        let _ = std::fs::write(sc_path, content);
                    }
                    record_mcp_completed_output(
                        &input_path,
                        &out,
                        &preset.resolved_display_name(&options),
                        duration,
                        started_at.elapsed().as_secs_f64(),
                        settings.post_conversion.record_encode_history,
                        settings.history_retention_days,
                    );
                    let out_str = out.display().to_string();
                    return Ok(json!({
                        "status": "done",
                        "output_path": out_str,
                        "sequence_dir": out_str,
                        "preset": format!("{preset:?}"),
                    }));
                }
                _ => {}
            }

            let mut warnings: Vec<String> = Vec::new();
            let mute_all = audio_routing.as_ref().is_some_and(|r| r.mute_all);
            let measured = if loudness.is_enabled()
                && loudness.two_pass
                && amc_media::preset_supports_two_pass_loudness(preset, mute_all)
            {
                match analyze_loudness(ffmpeg, &input_path, &loudness, Some(&trim), cancel.clone())
                {
                    Ok(m) => Some(m),
                    Err(amc_media::AnalyticsError::Cancelled) => {
                        return Err("Conversion cancelled".into());
                    }
                    Err(err) => {
                        warnings.push(format!(
                            "Pass-1 loudness analysis failed ({err}); fell back to single-pass loudnorm."
                        ));
                        None
                    }
                }
            } else {
                None
            };

            let stream_copy_end_cut = if preset == ExportPreset::StreamCopy
                && let Some(end) = trim.end
            {
                let req_end = end - trim.start.unwrap_or(0.0);
                if req_end.is_finite() && req_end > 0.0 {
                    let seek_args = trim
                        .start
                        .map(|s| vec!["-ss".to_string(), format!("{s:.3}")])
                        .unwrap_or_default();
                    Some(probe_stream_copy_clean_end_cut(
                        ffmpeg,
                        &input_path,
                        &seek_args,
                        req_end,
                        &cancel,
                    ))
                } else {
                    None
                }
            } else {
                None
            };

            let cmd = FfmpegCommandBuilder::build_with_extras(
                &input_path,
                &output_path,
                preset,
                &options,
                &trim,
                &CommandExtras {
                    crop: crop.as_ref(),
                    adjustments: adjustments_opt.as_ref(),
                    audio_routing: audio_routing.as_ref(),
                    subtitle_routing: subtitle_routing.as_ref(),
                    loudness: Some(&loudness),
                    loudness_measurement: measured.as_ref(),
                    metadata_edits: meta_edits_opt.as_ref(),
                    comment: args.get("comment").and_then(Value::as_str),
                    subtitle: subtitle.as_ref(),
                    image_sequence: None,
                    keep_subtitles: args
                        .get("keep_subtitles")
                        .and_then(Value::as_bool)
                        .unwrap_or(settings.keep_subtitles),
                    source_attachment_count: meta
                        .as_ref()
                        .map(|m| m.ffmpeg_attachment_stream_count())
                        .filter(|&n| n > 0),
                    source_fps: meta
                        .as_ref()
                        .and_then(|m| m.primary_video())
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| f.as_f64()),
                    stream_copy_end_cut,
                    source_subtitle_codecs: meta
                        .as_ref()
                        .map(|m| {
                            m.subtitle_streams
                                .iter()
                                .filter_map(|s| s.codec.clone())
                                .collect()
                        })
                        .unwrap_or_default(),
                    source_metadata: meta.as_ref(),
                    waveform_background_image: None,
                },
                dims,
                duration,
            )
            .map_err(|e| e.to_string())?;

            run_conversion(ffmpeg, &cmd, cancel.clone(), |_| {}).map_err(|e| e.to_string())?;
            let mut final_output = output_path;
            let is_mxf = final_output
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
            if is_mxf
                && preset == ExportPreset::StreamCopy
                && trim.start.is_some_and(|s| s > 0.0005)
            {
                let _ = renumber_mxf_mpeg2_first_gop(&final_output);
            }
            if is_mxf {
                let bmx_strict = options.mxf_wrapper != MxfWrapperMode::AutoBmx;
                let tc = meta_edits_opt
                    .as_ref()
                    .and_then(|e| e.timecode_override.as_deref());
                let clip_name = meta_edits_opt
                    .as_ref()
                    .and_then(|e| e.title.as_deref());
                match apply_post_encode_mxf_processing_with_mca_defaults(
                    Some(ffmpeg),
                    binaries.bmxtranswrap.as_deref(),
                    preset,
                    &options,
                    &final_output,
                    meta.as_ref(),
                    audio_routing.as_ref(),
                    Some(&settings.avc_intra_mca_defaults),
                    tc,
                    clip_name,
                    cancel,
                    |_| {},
                ) {
                    Ok(mxf_out) => {
                        final_output = mxf_out.output_path;
                        if let Some(w) = mxf_out.warning {
                            warnings.push(w);
                        }
                    }
                    Err(amc_media::BmxError::Cancelled) => {
                        return Err("Conversion cancelled".into());
                    }
                    Err(err) if bmx_strict => return Err(err.to_string()),
                    Err(err) => warnings.push(format!(
                        "Broadcast MXF post-processing failed ({err}); kept FFmpeg MXF output."
                    )),
                }
            }
            if settings.post_conversion.generate_metadata_sidecar {
                let sc_path = sidecar_path_for(
                    &final_output,
                    settings.post_conversion.sidecar_format,
                );
                let content = render_metadata_sidecar(
                    &input_path,
                    &final_output,
                    &preset.resolved_display_name(&options),
                    meta.as_ref(),
                    meta_edits_opt.as_ref().and_then(|e| e.comment.as_deref()),
                    settings.post_conversion.sidecar_format,
                );
                let _ = std::fs::write(sc_path, content);
            }
            record_mcp_completed_output(
                &input_path,
                &final_output,
                &preset.resolved_display_name(&options),
                duration,
                started_at.elapsed().as_secs_f64(),
                settings.post_conversion.record_encode_history,
                settings.history_retention_days,
            );
            let mut resp = json!({
                "status": "done",
                "output_path": final_output.display().to_string(),
                "preset": format!("{preset:?}"),
            });
            if !warnings.is_empty() {
                resp["warnings"] = json!(warnings);
            }
            Ok(resp)
        }
        "analyze_loudness" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let target = if let Some(raw) = args.get("target").and_then(Value::as_str) {
                parse_loudness_target(raw)
                    .filter(|t| *t != LoudnessTarget::Off)
                    .ok_or_else(|| {
                        format!("Unknown loudness target `{raw}` (expected ebu_r128, atsc_a85, streaming, or podcast)")
                    })?
            } else {
                LoudnessTarget::EbuR128
            };
            let cfg = LoudnessConfig::for_target(target);
            let m = analyze_loudness(ffmpeg, Path::new(path), &cfg, None, cancel)
                .map_err(|e| e.to_string())?;
            let compliant = m.meets_target(&cfg, 1.0);
            Ok(json!({
                "target": cfg.target.label(),
                "measurement": m,
                "compliant_within_1lu": compliant,
            }))
        }
        "detect_silence" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let noise_db = args.get("noise_db").and_then(Value::as_f64).unwrap_or(-40.0);
            let min_dur = args
                .get("min_duration")
                .and_then(Value::as_f64)
                .unwrap_or(0.5);
            let intervals = detect_silence(ffmpeg, Path::new(path), noise_db, min_dur, cancel)
                .map_err(|e| e.to_string())?;
            let dur = binaries
                .ffprobe
                .as_deref()
                .and_then(|p| probe_file(p, Path::new(path)).ok())
                .and_then(|m| m.duration);
            let suggested = dur.and_then(|d| suggest_non_silent_trim(d, &intervals));
            Ok(json!({
                "intervals": intervals,
                "suggested_non_silent_trim": suggested.map(|(s, e)| json!({ "start": s, "end": e })),
            }))
        }
        "measure_video_quality" => {
            let ref_p = args
                .get("reference_path")
                .and_then(Value::as_str)
                .ok_or("Missing `reference_path`")?;
            let dist_p = args
                .get("distorted_path")
                .and_then(Value::as_str)
                .ok_or("Missing `distorted_path`")?;
            let selection = QualityMetricsSelection {
                psnr: args
                    .get("include_psnr")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                xpsnr: args
                    .get("include_xpsnr")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                ssim: args
                    .get("include_ssim")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                vmaf: args
                    .get("include_vmaf")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ssimulacra2: args
                    .get("include_ssimulacra2")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ssimulacra2_max_frames: args
                    .get("ssimulacra2_max_frames")
                    .and_then(Value::as_u64)
                    .unwrap_or(30)
                    .clamp(1, 120) as usize,
                ..Default::default()
            };
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let metrics = measure_video_quality_with_selection(
                ffmpeg,
                binaries.ssimulacra2.as_deref(),
                Path::new(ref_p),
                Path::new(dist_p),
                selection,
                cancel,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "metrics": metrics,
                "verdict": metrics.quality_verdict(),
            }))
        }
        "merge_clips" => {
            let inputs = args
                .get("inputs")
                .and_then(Value::as_array)
                .ok_or("Missing array `inputs`")?;
            if inputs.len() < 2 {
                return Err("`merge_clips` requires at least 2 input paths".into());
            }
            let out_str = args
                .get("output_path")
                .and_then(Value::as_str)
                .ok_or("Missing `output_path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;

            let mut clips = Vec::new();
            for item in inputs {
                let (p, trim) = if let Some(s) = item.as_str() {
                    (PathBuf::from(s), TrimPlan::default())
                } else if let Some(obj) = item.as_object() {
                    let s = obj
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or("Each input object must contain string `path`")?;
                    let trim = TrimPlan::normalized(
                        obj.get("trim_start").and_then(Value::as_f64),
                        obj.get("trim_end").and_then(Value::as_f64),
                    )
                    .map_err(|e| e.to_string())?;
                    (PathBuf::from(s), trim)
                } else {
                    return Err("Each input must be a string path or { path, trim_start?, trim_end? } object".into());
                };
                let meta = binaries
                    .ffprobe
                    .as_deref()
                    .and_then(|pr| probe_file(pr, &p).ok());
                clips.push(MergeClip::from_metadata(
                    Uuid::new_v4(),
                    p,
                    trim,
                    meta.as_ref(),
                ));
            }

            let mode = match args.get("mode").and_then(Value::as_str) {
                None | Some("reencode") => MergeMode::Reencode,
                Some("stream_copy") => MergeMode::StreamCopy,
                Some(other) => {
                    return Err(format!("Unknown mode `{other}` (expected reencode or stream_copy)"));
                }
            };
            let transition = match args.get("transition").and_then(Value::as_str) {
                None | Some("cut") => MergeTransition::Cut,
                Some("crossfade_05s") => MergeTransition::Crossfade05s,
                Some("crossfade_10s") => MergeTransition::Crossfade10s,
                Some("crossfade_15s") => MergeTransition::Crossfade15s,
                Some(other) => {
                    return Err(format!(
                        "Unknown transition `{other}` (expected cut, crossfade_05s, crossfade_10s, or crossfade_15s)"
                    ));
                }
            };
            let resolution = match args.get("resolution").and_then(Value::as_str) {
                None | Some("match_first") => MergeResolution::MatchFirst,
                Some("4k") => MergeResolution::Uhd4K,
                Some("1080p") => MergeResolution::Fhd1080p,
                Some("720p") => MergeResolution::Hd720p,
                Some("vertical_1080p") => MergeResolution::Vertical1080p,
                Some(other) => {
                    return Err(format!(
                        "Unknown resolution `{other}` (expected match_first, 4k, 1080p, 720p, or vertical_1080p)"
                    ));
                }
            };
            let fps = args
                .get("fps")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .clamp(1, 240) as u32;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(|s| {
                    parse_preset(s, &settings.preset_options)
                        .ok_or_else(|| format!("Unknown preset: {s}"))
                })
                .transpose()?
                .unwrap_or(ExportPreset::H264);
            if !is_agent_exposed_preset(preset) {
                return Err(format!(
                    "Preset `{preset:?}` is excluded from the MCP agent contract (custom/FFV1 presets are GUI-only)."
                ));
            }

            let plan = MergePlan {
                clips,
                mode,
                resolution,
                transition,
                fps,
                output_path: PathBuf::from(out_str),
                preset,
            };
            let started_at = std::time::Instant::now();
            let merge_opts = MergeRunOptions {
                native_mxf_trimmed_merge: settings.native_mxf_trimmed_merge,
                export_stitch_markers: settings.export_stitch_markers,
                ignore_stitch_timecode_trim_offset: settings.ignore_stitch_timecode_trim_offset,
                markers: Vec::new(),
            };
            let first_input = plan.clips[0].path.clone();
            let total_dur = plan.total_duration();
            run_merge_with_options(
                ffmpeg,
                binaries.bmxtranswrap.as_deref(),
                &plan,
                &settings.preset_options,
                &merge_opts,
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            record_mcp_completed_output(
                &first_input,
                &plan.output_path,
                &preset.resolved_display_name(&settings.preset_options),
                Some(total_dur),
                started_at.elapsed().as_secs_f64(),
                settings.post_conversion.record_encode_history,
                settings.history_retention_days,
            );
            Ok(json!({
                "status": "done",
                "output_path": out_str,
                "duration": total_dur,
            }))
        }
        "download_url" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .ok_or("Missing `url`")?;
            if binaries.yt_dlp.is_none() && binaries.yt_dlp_rs.is_none() {
                return Err("Neither yt-dlp nor yt-dlp-rs binary was found".into());
            }
            let out_dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.download_dir.clone());
            let quality = match args.get("quality").and_then(Value::as_str) {
                None => settings.ytdlp_quality,
                Some("best") => YtDlpQuality::Best,
                Some("1080p") => YtDlpQuality::Best1080p,
                Some("720p") => YtDlpQuality::Best720p,
                Some("mp3") => YtDlpQuality::AudioMp3,
                Some("m4a") => YtDlpQuality::AudioM4a,
                Some("opus") => YtDlpQuality::AudioOpus,
                Some(other) => {
                    return Err(format!(
                        "Unknown quality `{other}` (expected best, 1080p, 720p, mp3, m4a, or opus)"
                    ));
                }
            };
            let section_start = args
                .get("section_start")
                .and_then(Value::as_str)
                .unwrap_or("");
            let section_end = args.get("section_end").and_then(Value::as_str).unwrap_or("");
            let section = DownloadSection::from_text_fields(section_start, section_end)?;
            let dl_opts = DownloadRequestOptions {
                section,
                live_from_start: args
                    .get("live_from_start")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                deno_path: binaries.deno.clone(),
                growing_file_recording: settings.ytdlp_growing_file_recording,
                ..Default::default()
            };
            let (saved, engine) = run_download_routed_with_policy(
                binaries.yt_dlp.as_deref(),
                binaries.yt_dlp_rs.as_deref(),
                settings.prefer_ytdlp_rs,
                url,
                &out_dir,
                quality,
                settings.ytdlp_cookie_source,
                binaries.ffmpeg.as_deref(),
                binaries.ffprobe.as_deref(),
                &dl_opts,
                settings.ytdlp_allow_private_network,
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "engine": engine.label(),
                "path": saved.display().to_string(),
            }))
        }
        "transcribe_media" => {
            let input_str = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing `input_path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let whisper = binaries.whisper.as_deref();
            if whisper.is_none() && !ffmpeg_supports_whisper(ffmpeg) {
                return Err("Neither Whisper CLI nor FFmpeg af_whisper filter is available".into());
            }
            let out_dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.output_dir.clone());
            let model = match args.get("model").and_then(Value::as_str) {
                None => settings.whisper_model,
                Some("tiny") => WhisperModel::Tiny,
                Some("base") => WhisperModel::Base,
                Some("small") => WhisperModel::Small,
                Some("medium") => WhisperModel::Medium,
                Some("large-v3") => WhisperModel::LargeV3,
                Some("large-v3-turbo") => WhisperModel::LargeV3Turbo,
                Some(other) => {
                    return Err(format!(
                        "Unknown whisper model `{other}` (expected tiny, base, small, medium, large-v3, or large-v3-turbo)"
                    ));
                }
            };
            let format = match args.get("format").and_then(Value::as_str) {
                None => settings.whisper_format,
                Some("srt") => TranscriptFormat::Srt,
                Some("vtt") => TranscriptFormat::Vtt,
                Some("txt") => TranscriptFormat::Txt,
                Some(other) => {
                    return Err(format!(
                        "Unknown transcript format `{other}` (expected srt, vtt, or txt)"
                    ));
                }
            };
            let cfg = WhisperConfig {
                model,
                model_path: args
                    .get("model_path")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                    .or_else(|| settings.whisper_model_path.clone()),
                language: args
                    .get("language")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| settings.whisper_language.clone()),
                translate_to_english: args
                    .get("translate_to_english")
                    .and_then(Value::as_bool)
                    .unwrap_or(settings.whisper_translate_to_english),
                format,
                vad_enabled: args
                    .get("vad_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(settings.whisper_vad_enabled),
                vad_model_path: settings.silero_vad_model_override.clone(),
                vad_threshold: args
                    .get("vad_threshold")
                    .and_then(Value::as_f64)
                    .map(|v| (v as f32).clamp(0.05, 0.95))
                    .unwrap_or(settings.whisper_vad_threshold),
                vad_min_speech_ms: settings.whisper_vad_min_speech_ms,
                vad_min_silence_ms: settings.whisper_vad_min_silence_ms,
                audio_stream_index: args
                    .get("audio_stream_index")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize),
                wav2vec2_enabled: args
                    .get("wav2vec2_align")
                    .and_then(Value::as_bool)
                    .unwrap_or(settings.wav2vec2_enabled),
                wav2vec2_model_dir: args
                    .get("wav2vec2_model_dir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                    .or_else(|| settings.wav2vec2_model_dir.clone()),
                speaker_style: settings.whisper_speaker_style,
                max_line_length: settings.whisper_max_line_length,
                vocabulary: settings.whisper_vocabulary.clone(),
                faster_transcription: settings.whisper_faster_transcription,
                ..Default::default()
            };
            let res = run_transcription(
                ffmpeg,
                whisper,
                Path::new(input_str),
                &out_dir,
                &cfg,
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "output_path": res.output_path.display().to_string(),
                "srt_path": res.srt_path.display().to_string(),
                "vad_used": res.vad_used,
                "wav2vec2_aligned_words": res.wav2vec2_aligned_words,
                "segment_count": res.segments.len(),
                "segments": res.segments,
            }))
        }
        "align_transcript" => {
            let input_str = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing `input_path`")?;
            let srt_str = args
                .get("srt_path")
                .and_then(Value::as_str)
                .ok_or("Missing `srt_path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let explicit_dir = args
                .get("model_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .or_else(|| settings.wav2vec2_model_dir.clone());
            let model_dir = find_local_wav2vec2_model(explicit_dir.as_deref())
                .ok_or("Valid HuggingFace wav2vec2 model directory not found")?;
            let raw_srt = std::fs::read_to_string(srt_str).map_err(|e| e.to_string())?;
            let mut segments = amc_core::parse_srt(&raw_srt);
            if segments.is_empty() {
                return Err(format!(
                    "No valid SRT subtitle cues found in {srt_str}; refusing to align or overwrite."
                ));
            }
            let audio_stream_index = args
                .get("audio_stream_index")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let aligned_words = amc_media::align_segments_with_wav2vec2_track(
                ffmpeg,
                &model_dir,
                Path::new(input_str),
                audio_stream_index,
                &mut segments,
                cancel,
                |_, _| {},
            )
            .map_err(|e| e.to_string())?;
            if args
                .get("write_srt")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && aligned_words > 0
            {
                amc_core::atomic_write_string(Path::new(srt_str), &amc_core::format_srt(&segments))
                    .map_err(|e| e.to_string())?;
            }
            Ok(json!({
                "status": "done",
                "aligned_words": aligned_words,
                "segment_count": segments.len(),
                "segments": segments,
            }))
        }
        "upload_rclone" => {
            let local_str = args
                .get("local_path")
                .and_then(Value::as_str)
                .ok_or("Missing `local_path`")?;
            let rclone = binaries
                .rclone
                .as_deref()
                .ok_or("rclone binary not found")?;
            let mut cfg = if let Some(profile_name) =
                args.get("profile_name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
            {
                let profile = settings
                    .rclone
                    .profiles
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(profile_name))
                    .ok_or_else(|| format!("Upload profile `{profile_name}` not found in settings"))?;
                let mut c = settings.rclone.clone();
                c.active_profile_id = Some(profile.id);
                c.auto_upload_converted = false;
                c
            } else {
                let remote_name = args
                    .get("remote_name")
                    .and_then(Value::as_str)
                    .ok_or("Missing `remote_name` (or provide `profile_name`)")?
                    .trim();
                if remote_name.is_empty()
                    || remote_name.starts_with('-')
                    || remote_name.contains([':', '/', '\\', ','])
                    || remote_name.chars().any(char::is_whitespace)
                {
                    return Err(format!(
                        "Invalid `remote_name` `{remote_name}`: must be a configured rclone remote name (connection strings and paths are disallowed)."
                    ));
                }
                RcloneConfig {
                    remote_name: remote_name.to_string(),
                    remote_path: args
                        .get("remote_path")
                        .and_then(Value::as_str)
                        .unwrap_or(&settings.rclone.remote_path)
                        .to_string(),
                    bandwidth_limit: args
                        .get("bandwidth_limit")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| settings.rclone.bandwidth_limit.clone()),
                    auto_upload_converted: false,
                    verify_checksum: args
                        .get("verify_checksum")
                        .and_then(Value::as_bool)
                        .unwrap_or(settings.rclone.verify_checksum),
                    upload_sidecars: args
                        .get("upload_sidecars")
                        .and_then(Value::as_bool)
                        .unwrap_or(settings.rclone.upload_sidecars),
                    sidecar_filter: settings.rclone.sidecar_filter.clone(),
                    ..Default::default()
                }
            };
            if let Some(rp) = args.get("remote_path").and_then(Value::as_str) {
                cfg.remote_path = rp.to_string();
                if let Some(active_id) = cfg.active_profile_id
                    && let Some(profile) = cfg.profiles.iter_mut().find(|p| p.id == active_id)
                {
                    profile.remote_path = rp.to_string();
                }
            }
            if let Some(bw) = args.get("bandwidth_limit").and_then(Value::as_str) {
                cfg.bandwidth_limit = Some(bw.to_string());
            }
            if let Some(vc) = args.get("verify_checksum").and_then(Value::as_bool) {
                cfg.verify_checksum = vc;
            }
            if let Some(us) = args.get("upload_sidecars").and_then(Value::as_bool) {
                cfg.upload_sidecars = us;
            }
            let (remote, sidecars) =
                run_rclone_upload_with_sidecars(rclone, Path::new(local_str), &cfg, cancel, |_| {})
                    .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "destination": remote,
                "sidecars_uploaded": sidecars,
            }))
        }
        "analyze_bitrate" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffprobe = binaries
                .ffprobe
                .as_deref()
                .ok_or("ffprobe binary not found")?;
            let bucket = args
                .get("bucket_secs")
                .and_then(Value::as_f64)
                .unwrap_or(1.0);
            let report = analyze_bitrate(ffprobe, Path::new(path), bucket, cancel)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "analyze_audio_peaks" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let clip_db = args
                .get("clip_threshold_dbfs")
                .and_then(Value::as_f64)
                .unwrap_or(-0.5);
            let report = analyze_audio_peaks(ffmpeg, Path::new(path), clip_db, cancel)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "analyze_audio_phase" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let thresh = args
                .get("warn_threshold")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let report = analyze_audio_phase(ffmpeg, Path::new(path), thresh, cancel)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "detect_video_events" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let black_d = args
                .get("black_min_duration")
                .and_then(Value::as_f64)
                .unwrap_or(0.25);
            let freeze_d = args
                .get("freeze_min_duration")
                .and_then(Value::as_f64)
                .unwrap_or(1.0);
            let sc_t = args
                .get("scene_threshold")
                .and_then(Value::as_f64)
                .unwrap_or(12.0);
            let report =
                detect_video_events(ffmpeg, Path::new(path), black_d, freeze_d, sc_t, cancel)
                    .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "validate_dcp" => {
            let dir = args
                .get("directory")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `directory`")?;
            let verify_hashes = args
                .get("verify_hashes")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let report = validate_dcp_directory(Path::new(dir), verify_hashes);
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "inspect_imf" => {
            let dir = args
                .get("directory")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `directory`")?;
            let summary = parse_imf_package(Path::new(dir))?;
            serde_json::to_value(summary).map_err(|e| e.to_string())
        }
        "validate_imf" => {
            let dir = args
                .get("directory")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `directory`")?;
            let verify_hashes = args
                .get("verify_hashes")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let report = amc_core::validate_imf_package(Path::new(dir), verify_hashes);
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "ocr_bitmap_subtitles" => {
            let input = PathBuf::from(
                args.get("input")
                    .and_then(Value::as_str)
                    .ok_or("Missing required argument `input`")?,
            );
            let list_only = args
                .get("list_tracks_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if list_only {
                let ffprobe = binaries
                    .ffprobe
                    .as_deref()
                    .ok_or("ffprobe binary not found")?;
                let tracks = list_bitmap_subtitle_tracks(ffprobe, &input)
                    .map_err(|e| e.to_string())?;
                return Ok(json!({ "tracks": tracks }));
            }
            let tesseract = binaries
                .tesseract
                .as_deref()
                .ok_or("tesseract binary not found on PATH")?;
            let language = args
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or(&settings.ocr_language)
                .to_string();
            let track_index = args
                .get("track_index")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let output_srt = args
                .get("output_srt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| input.with_extension("ocr.srt"));
            ensure_mcp_write_target_allowed(&output_srt, settings)?;
            let cfg = SubtitleOcrConfig {
                language,
                trim_start: args.get("trim_start").and_then(Value::as_f64),
                trim_end: args.get("trim_end").and_then(Value::as_f64),
            };
            let res = run_bitmap_subtitle_ocr(
                binaries.ffmpeg.as_deref(),
                binaries.ffprobe.as_deref(),
                tesseract,
                &input,
                track_index,
                &cfg,
                &output_srt,
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "srt_path": res.srt_path,
                "format": res.format.label(),
                "total_bitmap_frames": res.total_bitmap_frames,
                "cue_count": res.segments.len(),
            }))
        }
        "capture_screenshot" => {
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let input = PathBuf::from(
                args.get("input")
                    .and_then(Value::as_str)
                    .ok_or("Missing required argument `input`")?,
            );
            let ts = args
                .get("timestamp_secs")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let output_dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.screenshot.resolve_output_dir(&settings.output_dir));
            let mut shot_settings = settings.screenshot.clone();
            if let Some(fmt_raw) = args.get("format").and_then(Value::as_str) {
                let fmt = match fmt_raw.trim().to_ascii_lowercase().as_str() {
                    "png" => ScreenshotFormat::Png,
                    "jpg" | "jpeg" => ScreenshotFormat::Jpeg,
                    "jxl" | "jpegxl" => ScreenshotFormat::JpegXl,
                    "avif" => ScreenshotFormat::Avif,
                    "tiff" | "tif" => ScreenshotFormat::Tiff,
                    other => {
                        return Err(format!(
                            "Unknown screenshot format `{other}` (expected png, jpeg, jxl, avif, or tiff)"
                        ));
                    }
                };
                shot_settings = ScreenshotSettings {
                    output_dir: shot_settings.output_dir.clone(),
                    eight_bit_format: fmt,
                    ten_bit_format: fmt,
                    high_bit_format: fmt,
                    alpha_handling: ScreenshotAlphaHandling::UseSelectedFormat,
                };
            }
            let probed = binaries
                .ffprobe
                .as_deref()
                .and_then(|pr| probe_file(pr, &input).ok())
                .or_else(|| probe_file_native(&input).ok());
            let (bit_depth, has_alpha) = probed
                .as_ref()
                .and_then(|m| m.primary_video())
                .map(|v| (v.bit_depth.unwrap_or(8).min(255) as u8, v.has_alpha))
                .unwrap_or((8, false));
            let saved = capture_frame_screenshot(
                ffmpeg,
                &input,
                ts,
                None,
                None,
                None,
                bit_depth,
                has_alpha,
                &shot_settings,
                &output_dir,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "output_path": saved,
                "timestamp_secs": ts,
            }))
        }
        "list_keyframes" => {
            let ffprobe = binaries
                .ffprobe
                .as_deref()
                .ok_or("ffprobe binary not found")?;
            let input = PathBuf::from(
                args.get("input")
                    .and_then(Value::as_str)
                    .ok_or("Missing required argument `input`")?,
            );
            let idx = probe_keyframes(ffprobe, &input).map_err(|e| e.to_string())?;
            let trim_start = args.get("trim_start").and_then(Value::as_f64);
            let trim_end = args.get("trim_end").and_then(Value::as_f64);
            let snapped = if trim_start.is_some() || trim_end.is_some() {
                let s = idx.snap_trim_lossless(
                    &TrimPlan {
                        start: trim_start,
                        end: trim_end,
                    },
                    None,
                );
                Some(json!({ "start": s.start, "end": s.end }))
            } else {
                None
            };
            Ok(json!({
                "count": idx.len(),
                "average_gop_secs": idx.average_gop_seconds(),
                "timestamps": idx.timestamps,
                "snapped_trim": snapped,
            }))
        }
        "inspect_url" => {
            if binaries.yt_dlp.is_none() && binaries.yt_dlp_rs.is_none() {
                return Err("Neither yt-dlp nor yt-dlp-rs binary was found".into());
            }
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `url`")?;
            let (res, engine) = inspect_ytdlp_url_routed_with_policy(
                binaries.yt_dlp.as_deref(),
                binaries.yt_dlp_rs.as_deref(),
                settings.prefer_ytdlp_rs,
                url,
                settings.ytdlp_cookie_source,
                settings.ytdlp_allow_private_network,
            )
            .map_err(|e| e.to_string())?;
            let mut v = serde_json::to_value(res).map_err(|e| e.to_string())?;
            if let Some(obj) = v.as_object_mut() {
                obj.insert("engine".into(), json!(engine.label()));
            }
            Ok(v)
        }
        "inspect_mxf_essence" => {
            let input = args
                .get("input")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `input`")?;
            let info = amc_core::inspect_mxf_essence(Path::new(input))
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "kind": info.kind,
                "asset_uuid": info.asset_uuid,
                "edit_rate": info.edit_rate,
                "container_duration": info.container_duration,
                "stored_width": info.stored_width,
                "stored_height": info.stored_height,
                "audio_sample_rate": info.audio_sample_rate,
                "channel_count": info.channel_count,
                "quantization_bits": info.quantization_bits,
                "has_mca_labels": info.has_mca_labels,
                "is_encrypted": info.is_encrypted,
                "frame_count": info.frame_count(),
                "max_frame_size": info.max_frame_size(),
                "peak_bitrate_bps": info.peak_bitrate_bps(),
                "first_j2k_frame": info.first_j2k_frame,
            }))
        }
        "analyze_merge_conformance" => {
            let ffprobe = binaries
                .ffprobe
                .as_deref()
                .ok_or("ffprobe binary not found")?;
            let inputs = args
                .get("inputs")
                .and_then(Value::as_array)
                .ok_or("Missing required argument `inputs` array")?;
            if inputs.len() < 2 {
                return Err("At least 2 input paths are required".into());
            }
            let ref_idx = args
                .get("reference_index")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let mut clips = Vec::with_capacity(inputs.len());
            for val in inputs {
                let p = val
                    .as_str()
                    .ok_or("Each entry in `inputs` must be a path string")?;
                let pb = PathBuf::from(p);
                let meta = probe_file(ffprobe, &pb).ok();
                clips.push(MergeClip::from_metadata(
                    uuid::Uuid::new_v4(),
                    pb,
                    TrimPlan::default(),
                    meta.as_ref(),
                ));
            }
            let compat = amc_core::check_stream_copy_compatibility(&clips);
            let report = amc_core::analyze_conformance(&clips, ref_idx);
            Ok(json!({
                "stream_copy_compatible": compat.is_compatible(),
                "compatibility_summary": compat.summary(),
                "conformance_summary": report.summary(),
                "conforming_count": report.conforming_count(),
                "non_conforming_count": report.non_conforming_count(),
                "target": report.target,
                "clips": report.clips,
            }))
        }
        "cleanup_preview_cache" => {
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("measure");
            let dir = amc_media::preview_cache_dir();
            let policy = match mode {
                "measure" => None,
                "purge" => Some(amc_core::PreviewCacheCleanupPolicy::PurgeOnLaunch),
                "keep_1_day" => Some(amc_core::PreviewCacheCleanupPolicy::Keep1Day),
                "keep_3_days" => Some(amc_core::PreviewCacheCleanupPolicy::Keep3Days),
                "keep_7_days" => Some(amc_core::PreviewCacheCleanupPolicy::Keep7Days),
                other => {
                    return Err(format!(
                        "Unknown cleanup mode `{other}` (expected measure, purge, keep_1_day, keep_3_days, or keep_7_days)"
                    ));
                }
            };
            if let Some(pol) = policy {
                let rep = amc_media::apply_preview_cache_policy(pol);
                Ok(json!({
                    "cache_dir": dir,
                    "policy": pol.label(),
                    "removed_files": rep.removed_files,
                    "reclaimed_bytes": rep.reclaimed_bytes,
                    "remaining_bytes": rep.remaining_bytes,
                }))
            } else {
                let bytes = amc_media::measure_preview_cache_bytes();
                Ok(json!({
                    "cache_dir": dir,
                    "policy": "measure",
                    "remaining_bytes": bytes,
                }))
            }
        }
        "inspect_ivf" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let p = Path::new(path);
            let header = parse_ivf_header_file(p)
                .ok_or_else(|| format!("Not a valid IVF file: {path}"))?;
            let indexed_frames = scan_ivf_frame_records(p).ok().map(|(_, r)| r.len());
            Ok(json!({
                "fourcc": header.fourcc,
                "is_av2": header.is_av2(),
                "width": header.width,
                "height": header.height,
                "fps_numerator": header.fps_numerator,
                "fps_denominator": header.fps_denominator,
                "fps": header.fps(),
                "header_frame_count": header.frame_count,
                "indexed_frame_count": indexed_frames,
                "duration_seconds": header.duration_seconds(),
            }))
        }
        "render_waveform_video" => {
            let input = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing `input_path`")?;
            let output = args
                .get("output_path")
                .and_then(Value::as_str)
                .ok_or("Missing `output_path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let style = match args
                .get("style")
                .and_then(Value::as_str)
                .unwrap_or("capsules")
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "capsules" => WaveformStyle::Capsules,
                "bars" => WaveformStyle::Bars,
                "wire" => WaveformStyle::Wire,
                "halo" => WaveformStyle::Halo,
                "orb" => WaveformStyle::Orb,
                "ridgeline" => WaveformStyle::Ridgeline,
                "led_meter" | "led" => WaveformStyle::LedMeter,
                other => {
                    return Err(format!(
                        "Unknown waveform style `{other}` (expected capsules, bars, wire, halo, orb, ridgeline, or led_meter)"
                    ));
                }
            };
            let parse_col = |s: &str| -> Result<WaveformColor, String> {
                match s.trim().to_ascii_lowercase().as_str() {
                    "cyan" => Ok(WaveformColor::Cyan),
                    "amber" => Ok(WaveformColor::Amber),
                    "emerald" => Ok(WaveformColor::Emerald),
                    "magenta" => Ok(WaveformColor::Magenta),
                    "violet" => Ok(WaveformColor::Violet),
                    "coral" => Ok(WaveformColor::Coral),
                    "white" => Ok(WaveformColor::White),
                    other => Err(format!(
                        "Unknown waveform color `{other}` (expected cyan, amber, emerald, magenta, violet, coral, or white)"
                    )),
                }
            };
            let fg = parse_col(args.get("color").and_then(Value::as_str).unwrap_or("cyan"))?;
            let grad = args
                .get("gradient_color")
                .and_then(Value::as_str)
                .map(|s| parse_col(s).map(Rgb::from_waveform_color))
                .transpose()?;
            let cfg = NativeWaveformRenderConfig {
                style,
                width: args
                    .get("width")
                    .and_then(Value::as_u64)
                    .unwrap_or(1280)
                    .clamp(16, 7680) as u32,
                height: args
                    .get("height")
                    .and_then(Value::as_u64)
                    .unwrap_or(720)
                    .clamp(16, 4320) as u32,
                fps: args
                    .get("fps")
                    .and_then(Value::as_u64)
                    .unwrap_or(30)
                    .clamp(1, 120) as u32,
                foreground: Rgb::from_waveform_color(fg),
                foreground_gradient_end: grad,
                transparent_background: args
                    .get("transparent")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ..Default::default()
            };
            render_native_waveform_video(
                ffmpeg,
                Path::new(input),
                Path::new(output),
                &cfg,
                &TrimPlan::default(),
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "output_path": output,
                "style": style.label(),
                "width": cfg.width,
                "height": cfg.height,
            }))
        }
        "diagnose_tools" => {
            let tools = amc_media::run_tool_diagnostics(binaries);
            let models = amc_media::run_model_diagnostics(settings, binaries);
            let report = amc_media::format_diagnostics_report(&tools, &models);
            let tesseract_languages = binaries
                .tesseract
                .as_deref()
                .map(list_tesseract_languages)
                .unwrap_or_default();
            Ok(json!({
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "tools": tools,
                "models": models,
                "tesseract_languages": tesseract_languages,
                "report": report,
            }))
        }
        "route_download_url" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `url`")?;
            let op_name = args
                .get("operation")
                .and_then(Value::as_str)
                .unwrap_or("metadata");
            let audio_only = args
                .get("audio_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let op = match op_name {
                "metadata" => amc_core::YtDlpOperation::Metadata,
                "playlist" => amc_core::YtDlpOperation::PlaylistListing,
                "post" => amc_core::YtDlpOperation::PostListing,
                "upcoming" => amc_core::YtDlpOperation::UpcomingStreamInfo,
                "download" => amc_core::YtDlpOperation::Download(amc_core::YtDlpDownloadOptions {
                    section: false,
                    audio_only,
                    live_from_start: false,
                    has_ffmpeg: binaries.ffmpeg.is_some(),
                    has_ffprobe: binaries.ffprobe.is_some(),
                }),
                other => return Err(format!("Unknown operation `{other}`")),
            };
            let rs_ver = binaries
                .yt_dlp_rs
                .as_deref()
                .and_then(|p| amc_media::probe_tool_version(p, "--version"));
            let mem = amc_media::ytdlp_rs_failure_memory();
            let decision = amc_core::decide_ytdlp_engine(
                url,
                op,
                settings.prefer_ytdlp_rs && binaries.yt_dlp_rs.is_some() && !mem.is_disabled(),
                rs_ver.as_deref(),
                mem.is_skipped(url),
            );
            let site = amc_core::site_for_url(url).map(|s| s.id);
            Ok(json!({
                "url": url,
                "site": site,
                "engine": decision.engine.label(),
                "reason": decision.reason,
                "yt_dlp_available": binaries.yt_dlp.is_some(),
                "yt_dlp_rs_available": binaries.yt_dlp_rs.is_some(),
                "yt_dlp_rs_version": rs_ver,
            }))
        }
        "format_subtitle_cues" => {
            let raw_srt = if let Some(txt) = args.get("srt_text").and_then(Value::as_str) {
                txt.to_string()
            } else if let Some(path) = args.get("srt_path").and_then(Value::as_str) {
                std::fs::read_to_string(path).map_err(|e| format!("Failed to read SRT: {e}"))?
            } else {
                return Err("Provide either `srt_text` or `srt_path`".to_string());
            };
            let segs = amc_core::parse_srt(&raw_srt);
            let lang = args.get("language").and_then(Value::as_str);
            let sample: String = segs
                .iter()
                .take(20)
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let script = amc_core::TranscriptScript::detect(lang, &sample);
            let speaker_style = match args
                .get("speaker_style")
                .and_then(Value::as_str)
                .unwrap_or("off")
            {
                "off" => amc_core::SubtitleSpeakerStyle::Off,
                "dashes" => amc_core::SubtitleSpeakerStyle::Dashes,
                "names" => amc_core::SubtitleSpeakerStyle::Names,
                other => return Err(format!("Unknown speaker_style `{other}`")),
            };
            let max_line_length = args
                .get("max_line_length")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(42);
            let fmt = args
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("srt");
            let builder = amc_core::SubtitleCueBuilder {
                max_line_length,
                script,
                speaker_style,
                ..Default::default()
            };
            let mut words = amc_core::words_from_segments(&segs);
            let diarization_raw = if let Some(txt) =
                args.get("diarization_text").and_then(Value::as_str)
            {
                Some(txt.to_string())
            } else if let Some(path) = args.get("diarization_path").and_then(Value::as_str) {
                Some(
                    std::fs::read_to_string(path)
                        .map_err(|e| format!("Failed to read diarization file: {e}"))?,
                )
            } else {
                None
            };
            let mut speaker_turns = 0usize;
            if let Some(raw) = diarization_raw {
                let speaker_segs = parse_diarization_auto(&raw)?;
                speaker_turns = speaker_segs.len();
                assign_speaker_segments_to_words(&mut words, &speaker_segs, 0.5);
            }
            let cues = builder.build_cues(&words);
            let formatted = match fmt {
                "srt" => amc_core::SubtitleCueBuilder::format_cues_srt(&cues),
                "vtt" => amc_core::SubtitleCueBuilder::format_cues_vtt(&cues),
                other => {
                    return Err(format!(
                        "Unknown subtitle format `{other}` (expected `srt` or `vtt`)"
                    ));
                }
            };
            Ok(json!({
                "script": format!("{script:?}"),
                "cue_count": cues.len(),
                "speaker_turns_applied": speaker_turns,
                "format": fmt,
                "output": formatted,
            }))
        }
        "plan_conversion" => {
            let input_str = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `input_path`")?;
            let input_path = PathBuf::from(input_str);
            let mut options = settings.preset_options.clone();
            apply_preset_option_overrides(args, &mut options)?;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(|s| parse_preset(s, &options).ok_or_else(|| format!("Unknown preset: {s}")))
                .transpose()?
                .unwrap_or_else(|| effective_mcp_default_preset(settings));
            if !is_agent_exposed_preset(preset) {
                return Err(format!(
                    "Preset `{preset:?}` is excluded from the MCP agent contract (custom/FFV1 presets are GUI-only)."
                ));
            }
            validate_container_for_preset(args, preset)?;
            let out_dir = resolve_mcp_output_dir(args, &input_path, preset, settings)?;
            let overwrite = args
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(settings.overwrite_existing);
            let meta = amc_media::probe_with_native_fallback(
                binaries.ffprobe.as_deref(),
                &input_path,
            );
            let dims = meta
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            let duration = meta.as_ref().and_then(|m| m.duration);
            let trim = TrimPlan::normalized(
                args.get("trim_start").and_then(Value::as_f64),
                args.get("trim_end").and_then(Value::as_f64),
            )
            .map_err(|e| e.to_string())?;
            let crop = if let Some(raw_asp) = args.get("crop_aspect").and_then(Value::as_str) {
                let asp = parse_crop_aspect(raw_asp).ok_or_else(|| {
                    format!("Unknown crop_aspect `{raw_asp}` (expected 16:9, 9:16, 4:5, 1:1, 4:3, or 2.39:1)")
                })?;
                let (w, h) = dims.ok_or("Cannot compute crop_aspect: failed to probe source video dimensions")?;
                CropRect::centered_for_aspect(w, h, asp)
            } else {
                None
            };
            let mut loudness = options.loudness.clone();
            if let Some(lt) = args.get("loudness_target").and_then(Value::as_str) {
                let parsed = parse_loudness_target(lt)
                    .ok_or_else(|| format!("Unknown loudness_target `{lt}`"))?;
                loudness = LoudnessConfig::for_target(parsed);
            }
            if let Some(tp) = args.get("two_pass_loudness").and_then(Value::as_bool) {
                loudness.two_pass = tp;
            }
            let adjustments_opt = parse_media_adjustments(args)?;
            if let Some(adj) = &adjustments_opt {
                adj.validate_for_preset(preset)?;
            }
            let eff_tpl = settings.effective_filename_template();
            let eff_proc = settings.effective_filename_processing();
            let fps_label = mcp_fps_label(meta.as_ref());
            let output_path = resolve_output_path_with_processing(
                &input_path,
                &out_dir,
                preset,
                &options,
                eff_tpl,
                None,
                args.get("comment").and_then(Value::as_str),
                fps_label.as_deref(),
                None,
                &eff_proc,
                overwrite,
            );
            let effective_out = amc_media::effective_output_target(preset, &output_path);
            let preflight_error = check_conversion_preflight(preset, &options, binaries).err();
            let pipeline = match preset {
                ExportPreset::Av2 => "av2_avmenc",
                ExportPreset::WaveformVideo if options.waveform_style.is_native() => {
                    "native_waveform"
                }
                ExportPreset::Dcp => "dcp_package",
                ExportPreset::Imf => "imf_package",
                ExportPreset::ImageSequence => "image_sequence",
                _ => "ffmpeg",
            };
            let effective_dur = adjustments_opt
                .as_ref()
                .and_then(|a| a.adjusted_duration(trim.effective_duration(duration)))
                .or_else(|| trim.effective_duration(duration));
            let ffmpeg_bin = binaries
                .ffmpeg
                .as_deref()
                .and_then(|p| p.to_str())
                .unwrap_or("ffmpeg");
            if preset == ExportPreset::Av2 {
                let pv = meta.as_ref().and_then(|m| m.primary_video());
                let (w, h) = dims.unwrap_or((1920, 1080));
                let (fps_num, fps_den) = pv
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|f| (f.numerator.max(1) as u32, f.denominator.max(1) as u32))
                    .unwrap_or((30, 1));
                let geom = Av2SourceGeometry {
                    width: w,
                    height: h,
                    bit_depth: pv.and_then(|v| v.bit_depth),
                    fps_numerator: fps_num,
                    fps_denominator: fps_den,
                    duration_secs: duration,
                };
                let av2_trim = Av2TrimPlan {
                    start: trim.start.unwrap_or(0.0),
                    end: trim.end,
                };
                let av2_cmd = amc_core::build_av2_command(
                    &input_path,
                    &effective_out,
                    &geom,
                    av2_trim,
                    crop.as_ref(),
                    &options.av2,
                )
                .map_err(|e| e.to_string())?;
                let av2_seg_count = amc_core::build_av2_segment_plan(
                    &input_path,
                    out_dir.as_path(),
                    &geom,
                    av2_trim,
                    crop.as_ref(),
                    &options.av2,
                )
                .ok()
                .flatten()
                .map(|p| p.segments.len())
                .unwrap_or(1);
                let avmenc_bin = binaries
                    .avmenc
                    .as_deref()
                    .and_then(|p| p.to_str())
                    .unwrap_or("avmenc");
                let quoted_ff: Vec<String> = av2_cmd
                    .ffmpeg_args
                    .iter()
                    .map(|a| amc_core::shell_quote_arg(a))
                    .collect();
                let quoted_avm: Vec<String> = av2_cmd
                    .avmenc_args
                    .iter()
                    .map(|a| amc_core::shell_quote_arg(a))
                    .collect();
                let shell_cmd = format!(
                    "{} {} | {} {}",
                    amc_core::shell_quote_arg(ffmpeg_bin),
                    quoted_ff.join(" "),
                    amc_core::shell_quote_arg(avmenc_bin),
                    quoted_avm.join(" "),
                );
                return Ok(json!({
                    "input_path": input_path.display().to_string(),
                    "output_dir": out_dir.display().to_string(),
                    "output_path": effective_out.display().to_string(),
                    "preset": format!("{preset:?}"),
                    "preset_display_name": preset.resolved_display_name(&options),
                    "pipeline": pipeline,
                    "effective_duration_secs": effective_dur,
                    "preflight_ok": preflight_error.is_none(),
                    "preflight_error": preflight_error,
                    "av2_ffmpeg_args": av2_cmd.ffmpeg_args,
                    "av2_avmenc_args": av2_cmd.avmenc_args,
                    "av2_segment_count": av2_seg_count,
                    "shell_command": shell_cmd,
                }));
            }
            if matches!(
                pipeline,
                "native_waveform" | "dcp_package" | "imf_package" | "image_sequence"
            ) {
                return Ok(json!({
                    "input_path": input_path.display().to_string(),
                    "output_dir": out_dir.display().to_string(),
                    "output_path": effective_out.display().to_string(),
                    "preset": format!("{preset:?}"),
                    "preset_display_name": preset.resolved_display_name(&options),
                    "pipeline": pipeline,
                    "multi_stage": true,
                    "effective_duration_secs": effective_dur,
                    "preflight_ok": preflight_error.is_none(),
                    "preflight_error": preflight_error,
                }));
            }
            let meta_edits_val = MetadataEdits {
                title: args.get("title").and_then(Value::as_str).map(str::to_string),
                artist: args.get("artist").and_then(Value::as_str).map(str::to_string),
                comment: args.get("comment").and_then(Value::as_str).map(str::to_string),
                timecode_override: args
                    .get("timecode")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                ..Default::default()
            };
            let meta_edits_opt = (!meta_edits_val.is_empty()).then_some(meta_edits_val);
            let subtitle_opt = parse_subtitle_attachment(args)?;
            let audio_routing_opt = parse_audio_routing(args)?;
            let subtitle_routing_opt = parse_subtitle_routing(args)?;
            let source_subtitle_codecs: Vec<String> = meta
                .as_ref()
                .map(|m| {
                    m.subtitle_streams
                        .iter()
                        .filter_map(|s| s.codec.clone())
                        .collect()
                })
                .unwrap_or_default();
            let cmd = FfmpegCommandBuilder::build_with_extras(
                &input_path,
                &output_path,
                preset,
                &options,
                &trim,
                &CommandExtras {
                    crop: crop.as_ref(),
                    adjustments: adjustments_opt.as_ref(),
                    audio_routing: audio_routing_opt.as_ref(),
                    subtitle_routing: subtitle_routing_opt.as_ref(),
                    loudness: Some(&loudness),
                    metadata_edits: meta_edits_opt.as_ref(),
                    comment: args.get("comment").and_then(Value::as_str),
                    subtitle: subtitle_opt.as_ref(),
                    keep_subtitles: args
                        .get("keep_subtitles")
                        .and_then(Value::as_bool)
                        .unwrap_or(settings.keep_subtitles),
                    source_attachment_count: meta
                        .as_ref()
                        .map(|m| m.ffmpeg_attachment_stream_count())
                        .filter(|&n| n > 0),
                    source_fps: meta
                        .as_ref()
                        .and_then(|m| m.primary_video())
                        .and_then(|v| v.frame_rate.as_ref())
                        .map(|f| f.as_f64()),
                    source_subtitle_codecs,
                    source_metadata: meta.as_ref(),
                    ..Default::default()
                },
                dims,
                duration,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "input_path": input_path.display().to_string(),
                "output_dir": out_dir.display().to_string(),
                "output_path": effective_out.display().to_string(),
                "preset": format!("{preset:?}"),
                "preset_display_name": preset.resolved_display_name(&options),
                "pipeline": pipeline,
                "effective_duration_secs": cmd.effective_duration,
                "preflight_ok": preflight_error.is_none(),
                "preflight_error": preflight_error,
                "ffmpeg_args": cmd.args,
                "shell_command": cmd.to_shell_string(ffmpeg_bin),
            }))
        }
        "submit_conversion" => {
            let input_str = args
                .get("input_path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `input_path`")?;
            let input_path = PathBuf::from(input_str);
            let ffmpeg = binaries
                .ffmpeg
                .clone()
                .ok_or("ffmpeg binary not found")?;
            let mut options = settings.preset_options.clone();
            apply_preset_option_overrides(args, &mut options)?;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(|s| parse_preset(s, &options).ok_or_else(|| format!("Unknown preset: {s}")))
                .transpose()?
                .unwrap_or_else(|| effective_mcp_default_preset(settings));
            if !is_agent_exposed_preset(preset) {
                return Err(format!(
                    "Preset `{preset:?}` is excluded from the MCP agent contract (custom/FFV1 presets are GUI-only)."
                ));
            }
            validate_container_for_preset(args, preset)?;
            if let Err(reason) = check_conversion_preflight(preset, &options, binaries) {
                return Err(format!("Preflight check failed: {reason}"));
            }
            let out_dir = resolve_mcp_output_dir(args, &input_path, preset, settings)?;
            let overwrite = args
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(settings.overwrite_existing);
            let meta = amc_media::probe_with_native_fallback(
                binaries.ffprobe.as_deref(),
                &input_path,
            );
            let dims = meta
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            let duration = meta.as_ref().and_then(|m| m.duration);
            let trim = TrimPlan::normalized(
                args.get("trim_start").and_then(Value::as_f64),
                args.get("trim_end").and_then(Value::as_f64),
            )
            .map_err(|e| e.to_string())?;
            let crop = if let Some(raw_asp) = args.get("crop_aspect").and_then(Value::as_str) {
                let asp = parse_crop_aspect(raw_asp).ok_or_else(|| {
                    format!("Unknown crop_aspect `{raw_asp}` (expected 16:9, 9:16, 4:5, 1:1, 4:3, or 2.39:1)")
                })?;
                let (w, h) = dims.ok_or("Cannot compute crop_aspect: failed to probe source video dimensions")?;
                CropRect::centered_for_aspect(w, h, asp)
            } else {
                None
            };
            let mut loudness = options.loudness.clone();
            if let Some(lt) = args.get("loudness_target").and_then(Value::as_str) {
                let parsed = parse_loudness_target(lt)
                    .ok_or_else(|| format!("Unknown loudness_target `{lt}`"))?;
                loudness = LoudnessConfig::for_target(parsed);
            }
            if let Some(tp) = args.get("two_pass_loudness").and_then(Value::as_bool) {
                loudness.two_pass = tp;
            }
            let meta_edits = MetadataEdits {
                title: args.get("title").and_then(Value::as_str).map(str::to_string),
                artist: args.get("artist").and_then(Value::as_str).map(str::to_string),
                comment: args.get("comment").and_then(Value::as_str).map(str::to_string),
                timecode_override: args.get("timecode").and_then(Value::as_str).map(str::to_string),
                ..Default::default()
            };
            let meta_edits_opt = (!meta_edits.is_empty()).then_some(meta_edits);
            let subtitle = parse_subtitle_attachment(args)?;
            let audio_routing = parse_audio_routing(args)?;
            let subtitle_routing = parse_subtitle_routing(args)?;
            let adjustments_opt = parse_media_adjustments(args)?;
            if let Some(ref adj) = adjustments_opt {
                adj.validate_for_preset(preset)?;
            }
            let keep_subtitles = args
                .get("keep_subtitles")
                .and_then(Value::as_bool)
                .unwrap_or(settings.keep_subtitles);
            let comment = args.get("comment").and_then(Value::as_str).map(str::to_string);
            let eff_tpl = settings.effective_filename_template();
            let eff_proc = settings.effective_filename_processing();
            let fps_label = mcp_fps_label(meta.as_ref());
            let output_path = resolve_output_path_with_processing(
                &input_path,
                &out_dir,
                preset,
                &options,
                eff_tpl,
                None,
                comment.as_deref(),
                fps_label.as_deref(),
                None,
                &eff_proc,
                overwrite,
            );
            ensure_mcp_write_target_allowed(&output_path, settings)?;
            let eff_target = amc_media::effective_output_target(preset, &output_path);
            ensure_mcp_write_target_allowed(&eff_target, settings)?;
            if settings.post_conversion.generate_metadata_sidecar {
                let sc_check = sidecar_path_for(&eff_target, settings.post_conversion.sidecar_format);
                ensure_mcp_write_target_allowed(&sc_check, settings)?;
            }
            let rating_label_arg = args
                .get("rating_label")
                .and_then(Value::as_str)
                .map(str::to_string);
            let audio_language_arg = args
                .get("audio_language")
                .and_then(Value::as_str)
                .map(str::to_string);
            let keep_intermediates_arg = args
                .get("keep_intermediate_files")
                .and_then(Value::as_bool);
            let preset_display = preset.resolved_display_name(&options);

            let job_id = Uuid::new_v4();
            let job_cancel = Arc::new(AtomicBool::new(false));
            let record = McpJobRecord {
                id: job_id,
                owner_pid: std::process::id(),
                input_path: input_path.clone(),
                output_path: eff_target,
                preset: format!("{preset:?}"),
                state: McpJobState::Queued,
                progress: 0.0,
                speed: None,
                eta: None,
                warnings: Vec::new(),
                error: None,
                created_at_utc: now_utc_secs(),
                finished_at_utc: None,
                cancel_flag: job_cancel.clone(),
            };
            let initial_json = record.to_json();
            {
                let mut guard = mcp_jobs()
                    .lock()
                    .map_err(|_| "Job registry lock poisoned".to_string())?;
                if server_shutdown_flag().load(Ordering::Acquire) {
                    return Err("Server is shutting down; cannot submit new conversion jobs.".into());
                }
                let active_count = guard
                    .values()
                    .filter(|r| r.state.is_active())
                    .count();
                if active_count >= MAX_CONCURRENT_MCP_JOBS {
                    return Err(format!(
                        "Too many concurrent jobs ({active_count}/{MAX_CONCURRENT_MCP_JOBS}). Wait for or cancel an active job before submitting another."
                    ));
                }
                guard.insert(job_id, record);
                prune_finished_mcp_jobs(&mut guard);
                save_persisted_mcp_jobs(&guard);
            }

            let bmx_bin = binaries.bmxtranswrap.clone();
            let avmenc_bin = binaries.avmenc.clone();
            let has_audio = meta
                .as_ref()
                .map(|m| !m.audio_streams.is_empty())
                .unwrap_or(true);
            let title_arg = args
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let pkg_meta = settings.package_metadata.clone();
            let mca_defaults = settings.avc_intra_mca_defaults.clone();
            let gen_sidecar = settings.post_conversion.generate_metadata_sidecar;
            let sidecar_fmt = settings.post_conversion.sidecar_format;
            let record_history = settings.post_conversion.record_encode_history;
            let history_retention_days = settings.history_retention_days;
            std::thread::spawn(move || {
                let job_started = std::time::Instant::now();
                if job_cancel.load(Ordering::Acquire) {
                    if let Ok(mut guard) = mcp_jobs().lock()
                        && let Some(rec) = guard.get_mut(&job_id)
                    {
                        rec.state = McpJobState::Cancelled;
                        rec.finished_at_utc = Some(now_utc_secs());
                        save_persisted_mcp_jobs(&guard);
                    }
                    return;
                }
                if let Ok(mut guard) = mcp_jobs().lock()
                    && let Some(rec) = guard.get_mut(&job_id)
                    && rec.state == McpJobState::Queued
                {
                    rec.state = McpJobState::Running;
                }
                let mut warnings = Vec::new();
                let update_progress = |p: amc_core::FfmpegProgress| {
                    if let Ok(mut guard) = mcp_jobs().lock()
                        && let Some(rec) = guard.get_mut(&job_id)
                    {
                        rec.progress = p.fraction;
                        rec.speed = p.speed_label();
                        rec.eta = p.eta_label();
                    }
                };
                let body = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<PathBuf, String> {
                match preset {
                    ExportPreset::Av2 => {
                        let Some(avm) = avmenc_bin.as_deref() else {
                            return Err("avmenc binary not found (install AVM or set path in Settings → Tools)".to_string());
                        };
                        let pv = meta.as_ref().and_then(|m| m.primary_video());
                        let (w, h) = dims.unwrap_or((1920, 1080));
                        let (fps_num, fps_den) = pv
                            .and_then(|v| v.frame_rate.as_ref())
                            .map(|f| (f.numerator.max(1) as u32, f.denominator.max(1) as u32))
                            .unwrap_or((30, 1));
                        let geometry = Av2SourceGeometry {
                            width: w,
                            height: h,
                            bit_depth: pv.and_then(|v| v.bit_depth),
                            fps_numerator: fps_num,
                            fps_denominator: fps_den,
                            duration_secs: duration,
                        };
                        let mkv_meta = meta_edits_opt.as_ref().map(|m| MatroskaMetadata {
                            comment: m.comment.clone().or_else(|| comment.clone()),
                            timecode: m.timecode_override.clone(),
                            description: None,
                            title: m.title.clone(),
                            artist: m.artist.clone(),
                            source_url: None,
                        });
                        match run_av2_conversion(
                            &ffmpeg,
                            avm,
                            &input_path,
                            &output_path,
                            &geometry,
                            Av2TrimPlan {
                                start: trim.start.unwrap_or(0.0),
                                end: trim.end,
                            },
                            crop.as_ref(),
                            &options.av2,
                            mkv_meta.as_ref(),
                            job_cancel.clone(),
                            update_progress,
                        ) {
                            Ok(()) => Ok(output_path),
                            Err(amc_media::Av2RunError::Cancelled) => Err("__CANCELLED__".into()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    ExportPreset::WaveformVideo if options.waveform_style.is_native() => {
                        let (w, h) = options.waveform_resolution.dimensions();
                        let (fr, fg, fb) = options.effective_waveform_fg_rgb();
                        let (br, bg, bb) = options.effective_waveform_bg_rgb();
                        let wf_cfg = NativeWaveformRenderConfig {
                            style: options.waveform_style,
                            width: w,
                            height: h,
                            fps: options.waveform_fps.clamp(15, 60),
                            band_count: options.waveform_bands.clamp(8, 128),
                            normalize: options.waveform_normalize,
                            foreground: Rgb::new(fr, fg, fb),
                            foreground_gradient_end: options
                                .effective_waveform_fg_gradient_rgb()
                                .map(|(r, g, b)| Rgb::new(r, g, b)),
                            background: Rgb::new(br, bg, bb),
                            background_gradient_end: options
                                .effective_waveform_bg_gradient_rgb()
                                .map(|(r, g, b)| Rgb::new(r, g, b)),
                            transparent_background: options.waveform_transparent,
                            opacity: options.waveform_opacity.clamp(0.1, 1.0),
                        };
                        match render_native_waveform_video(
                            &ffmpeg,
                            &input_path,
                            &output_path,
                            &wf_cfg,
                            &trim,
                            job_cancel.clone(),
                            update_progress,
                        ) {
                            Ok(()) => Ok(output_path),
                            Err(amc_media::WaveformError::Cancelled) => Err("__CANCELLED__".into()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    ExportPreset::Dcp => {
                        let pkg_dir = output_path.with_extension("");
                        let resolved = pkg_meta.resolve_dcp_metadata(None, &input_path);
                        let title = title_arg.unwrap_or(resolved.content_title);
                        match run_dcp_package(
                            &ffmpeg,
                            &input_path,
                            &pkg_dir,
                            &DcpConfig {
                                resolution: options.dcp_resolution,
                                fps: options.dcp_fps,
                                max_bitrate_mbps: options.dcp_max_bitrate_mbps,
                                content_title: title,
                                content_kind: resolved.content_kind.as_str().to_string(),
                                issuer: pkg_meta.issuer.clone(),
                                annotation: resolved.annotation,
                                rating_label: rating_label_arg
                                    .clone()
                                    .unwrap_or(resolved.rating_label),
                                audio_language: audio_language_arg
                                    .clone()
                                    .unwrap_or(resolved.audio_language),
                                keep_intermediate_files: keep_intermediates_arg
                                    .unwrap_or(options.dcp_keep_intermediate_files),
                            },
                            &trim,
                            has_audio,
                            duration,
                            job_cancel.clone(),
                            update_progress,
                        ) {
                            Ok(p) => Ok(p),
                            Err(amc_media::ConversionError::Cancelled) => Err("__CANCELLED__".into()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    ExportPreset::Imf => {
                        let pkg_dir = output_path.with_extension("");
                        let resolved = pkg_meta.resolve_imf_metadata(None, &input_path);
                        let title = title_arg.unwrap_or(resolved.content_title);
                        match run_imf_package(
                            &ffmpeg,
                            &input_path,
                            &pkg_dir,
                            &ImfConfig {
                                profile: options.imf_profile,
                                content_title: title,
                                content_kind: resolved.content_kind.as_str().to_string(),
                                issuer: pkg_meta.issuer.clone(),
                                annotation: resolved.annotation,
                                audio_language: audio_language_arg
                                    .clone()
                                    .unwrap_or(resolved.audio_language),
                                keep_intermediate_files: keep_intermediates_arg
                                    .unwrap_or(options.imf_keep_intermediate_files),
                            },
                            &trim,
                            has_audio,
                            duration,
                            job_cancel.clone(),
                            update_progress,
                        ) {
                            Ok(p) => Ok(p),
                            Err(amc_media::ConversionError::Cancelled) => Err("__CANCELLED__".into()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    ExportPreset::ImageSequence => {
                        let seq_dir = output_path.with_extension("");
                        match run_image_sequence_export_full(
                            &ffmpeg,
                            &input_path,
                            &seq_dir,
                            options.image_sequence_format,
                            options.image_sequence_jpeg_quality,
                            options.image_sequence_padding,
                            &trim,
                            crop.as_ref(),
                            adjustments_opt.as_ref(),
                            duration,
                            job_cancel.clone(),
                            update_progress,
                        ) {
                            Ok(p) => Ok(p),
                            Err(amc_media::ConversionError::Cancelled) => Err("__CANCELLED__".into()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    _ => {
                        let mute_all = audio_routing.as_ref().is_some_and(|r| r.mute_all);
                        let measured = if loudness.is_enabled()
                            && loudness.two_pass
                            && amc_media::preset_supports_two_pass_loudness(preset, mute_all)
                        {
                            match analyze_loudness(
                                &ffmpeg,
                                &input_path,
                                &loudness,
                                Some(&trim),
                                job_cancel.clone(),
                            ) {
                                Ok(m) => Some(m),
                                Err(amc_media::AnalyticsError::Cancelled) => {
                                    None
                                }
                                Err(err) => {
                                    warnings.push(format!(
                                        "Pass-1 loudness failed ({err}); used single-pass."
                                    ));
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        if job_cancel.load(Ordering::Relaxed) {
                            Err("__CANCELLED__".into())
                        } else {
                        let stream_copy_end_cut = if preset == ExportPreset::StreamCopy
                            && let Some(end) = trim.end
                        {
                            let req_end = end - trim.start.unwrap_or(0.0);
                            if req_end.is_finite() && req_end > 0.0 {
                                let seek_args = trim
                                    .start
                                    .map(|s| vec!["-ss".to_string(), format!("{s:.3}")])
                                    .unwrap_or_default();
                                Some(probe_stream_copy_clean_end_cut(
                                    &ffmpeg,
                                    &input_path,
                                    &seek_args,
                                    req_end,
                                    &job_cancel,
                                ))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        let build_res = FfmpegCommandBuilder::build_with_extras(
                            &input_path,
                            &output_path,
                            preset,
                            &options,
                            &trim,
                            &CommandExtras {
                                crop: crop.as_ref(),
                                adjustments: adjustments_opt.as_ref(),
                                audio_routing: audio_routing.as_ref(),
                                subtitle_routing: subtitle_routing.as_ref(),
                                loudness: Some(&loudness),
                                loudness_measurement: measured.as_ref(),
                                metadata_edits: meta_edits_opt.as_ref(),
                                comment: comment.as_deref(),
                                subtitle: subtitle.as_ref(),
                                keep_subtitles,
                                source_attachment_count: meta
                                    .as_ref()
                                    .map(|m| m.ffmpeg_attachment_stream_count())
                                    .filter(|&n| n > 0),
                                source_fps: meta
                                    .as_ref()
                                    .and_then(|m| m.primary_video())
                                    .and_then(|v| v.frame_rate.as_ref())
                                    .map(|f| f.as_f64()),
                                stream_copy_end_cut,
                                source_subtitle_codecs: meta
                                    .as_ref()
                                    .map(|m| {
                                        m.subtitle_streams
                                            .iter()
                                            .filter_map(|s| s.codec.clone())
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                source_metadata: meta.as_ref(),
                                ..Default::default()
                            },
                            dims,
                            duration,
                        );
                        match build_res {
                            Err(e) => Err(e.to_string()),
                            Ok(cmd) => match run_conversion(
                                &ffmpeg,
                                &cmd,
                                job_cancel.clone(),
                                update_progress,
                            ) {
                                Ok(()) => {
                                    let mut final_out = output_path;
                                    let is_mxf = final_out
                                        .extension()
                                        .and_then(|e| e.to_str())
                                        .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
                                    if is_mxf
                                        && preset == ExportPreset::StreamCopy
                                        && trim.start.is_some_and(|s| s > 0.0005)
                                    {
                                        let _ = renumber_mxf_mpeg2_first_gop(&final_out);
                                    }
                                    if is_mxf {
                                        let tc = meta_edits_opt
                                            .as_ref()
                                            .and_then(|e| e.timecode_override.as_deref());
                                        let clip_name = meta_edits_opt
                                            .as_ref()
                                            .and_then(|e| e.title.as_deref());
                                        match apply_post_encode_mxf_processing_with_mca_defaults(
                                            Some(&ffmpeg),
                                            bmx_bin.as_deref(),
                                            preset,
                                            &options,
                                            &final_out,
                                            meta.as_ref(),
                                            audio_routing.as_ref(),
                                            Some(&mca_defaults),
                                            tc,
                                            clip_name,
                                            job_cancel.clone(),
                                            |_| {},
                                        ) {
                                            Ok(mxf_out) => {
                                                final_out = mxf_out.output_path;
                                                if let Some(w) = mxf_out.warning {
                                                    warnings.push(w);
                                                }
                                                Ok(final_out)
                                            }
                                            Err(amc_media::BmxError::Cancelled) => {
                                                Err("__CANCELLED__".into())
                                            }
                                            Err(err)
                                                if options.mxf_wrapper
                                                    != MxfWrapperMode::AutoBmx =>
                                            {
                                                Err(err.to_string())
                                            }
                                            Err(err) => {
                                                warnings.push(format!(
                                                    "Broadcast MXF post-processing failed ({err}); kept FFmpeg MXF."
                                                ));
                                                Ok(final_out)
                                            }
                                        }
                                    } else {
                                        Ok(final_out)
                                    }
                                }
                                Err(amc_media::ConversionError::Cancelled) => {
                                    Err("__CANCELLED__".into())
                                }
                                Err(e) => Err(e.to_string()),
                            },
                        }
                        }
                    }
                }
                }));
                let run_res: Result<PathBuf, String> = match body {
                    Ok(res) => res,
                    Err(_) => Err("Internal worker panic during conversion job".into()),
                };

                // Write metadata sidecar, completed-output ledger, and encode history BEFORE
                // publishing `McpJobState::Done`, so `wait_for_job` observes artifacts on disk
                // immediately and client EOF cannot terminate the worker mid-write.
                if let Ok(ref final_path) = run_res
                    && !job_cancel.load(Ordering::Acquire)
                {
                    if gen_sidecar {
                        let sc_path = sidecar_path_for(final_path, sidecar_fmt);
                        let content = render_metadata_sidecar(
                            &input_path,
                            final_path,
                            &preset_display,
                            meta.as_ref(),
                            comment.as_deref(),
                            sidecar_fmt,
                        );
                        let _ = std::fs::write(sc_path, content);
                    }
                    record_mcp_completed_output(
                        &input_path,
                        final_path,
                        &preset_display,
                        duration,
                        job_started.elapsed().as_secs_f64(),
                        record_history,
                        history_retention_days,
                    );
                }

                if let Ok(mut guard) = mcp_jobs().lock()
                    && let Some(rec) = guard.get_mut(&job_id)
                {
                    rec.warnings = warnings;
                    rec.finished_at_utc = Some(now_utc_secs());
                    let cancelled = rec.state == McpJobState::Cancelling
                        || rec.state == McpJobState::Cancelled
                        || job_cancel.load(Ordering::Acquire);
                    if cancelled {
                        rec.state = McpJobState::Cancelled;
                        rec.eta = None;
                    } else {
                        match run_res {
                            Ok(final_path) => {
                                rec.output_path = final_path;
                                rec.progress = 1.0;
                                rec.eta = None;
                                rec.state = McpJobState::Done;
                            }
                            Err(msg) if msg == "__CANCELLED__" => {
                                rec.state = McpJobState::Cancelled;
                                rec.eta = None;
                            }
                            Err(err) => {
                                rec.state = McpJobState::Failed;
                                rec.error = Some(err);
                                rec.eta = None;
                            }
                        }
                    }
                    save_persisted_mcp_jobs(&guard);
                }
            });

            Ok(initial_json)
        }
        "get_job" => {
            let raw_id = args
                .get("job_id")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `job_id`")?;
            let id = Uuid::parse_str(raw_id).map_err(|_| format!("Invalid job_id `{raw_id}`"))?;
            let guard = mcp_jobs()
                .lock()
                .map_err(|_| "Job registry lock poisoned".to_string())?;
            let rec = guard
                .get(&id)
                .ok_or_else(|| format!("Unknown job_id `{raw_id}`"))?;
            Ok(rec.to_json())
        }
        "list_jobs" => {
            let guard = mcp_jobs()
                .lock()
                .map_err(|_| "Job registry lock poisoned".to_string())?;
            let mut records: Vec<&McpJobRecord> = guard.values().collect();
            records.sort_by_key(|a| std::cmp::Reverse(a.created_at_utc));
            let jobs: Vec<Value> = records.into_iter().map(McpJobRecord::to_json).collect();
            Ok(json!({ "count": jobs.len(), "jobs": jobs }))
        }
        "cancel_job" => {
            let raw_id = args
                .get("job_id")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `job_id`")?;
            let id = Uuid::parse_str(raw_id).map_err(|_| format!("Invalid job_id `{raw_id}`"))?;
            let mut guard = mcp_jobs()
                .lock()
                .map_err(|_| "Job registry lock poisoned".to_string())?;
            let rec = guard
                .get_mut(&id)
                .ok_or_else(|| format!("Unknown job_id `{raw_id}`"))?;
            if matches!(rec.state, McpJobState::Queued | McpJobState::Running) {
                rec.cancel_flag.store(true, Ordering::Release);
                rec.state = McpJobState::Cancelling;
            }
            Ok(rec.to_json())
        }
        "wait_for_job" => {
            let raw_id = args
                .get("job_id")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `job_id`")?;
            let id = Uuid::parse_str(raw_id)
                .map_err(|e| format!("Invalid job_id UUID `{raw_id}`: {e}"))?;
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(Value::as_f64)
                .unwrap_or(30.0)
                .clamp(0.1, 300.0);
            let known_state = args
                .get("known_state")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs_f64(timeout_secs);
            loop {
                let snapshot = {
                    let guard = mcp_jobs()
                        .lock()
                        .map_err(|_| "Job registry poisoned".to_string())?;
                    let rec = guard
                        .get(&id)
                        .ok_or_else(|| format!("Unknown job_id `{raw_id}`"))?;
                    (rec.state, rec.to_json())
                };
                let is_terminal = matches!(
                    snapshot.0,
                    McpJobState::Done | McpJobState::Failed | McpJobState::Cancelled
                );
                let state_changed = known_state.as_deref().is_some_and(|ks| {
                    let cur = snapshot
                        .1
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    !cur.is_empty() && cur != ks
                });
                if is_terminal
                    || state_changed
                    || cancel.load(Ordering::Acquire)
                    || std::time::Instant::now() >= deadline
                {
                    let mut payload = snapshot.1;
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("timed_out".into(), json!(!is_terminal && !state_changed));
                    }
                    return Ok(payload);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        "embed_subtitles" => {
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let video_path = args
                .get("video_path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `video_path`")?;
            if let Some(tracks_arr) = args.get("tracks").and_then(Value::as_array) {
                if tracks_arr.is_empty() {
                    return Err("`tracks` array must contain at least one subtitle track".into());
                }
                let mut tracks = Vec::with_capacity(tracks_arr.len());
                for item in tracks_arr {
                    let srt = item
                        .get("srt_path")
                        .and_then(Value::as_str)
                        .ok_or("Each item in `tracks` requires `srt_path`")?;
                    tracks.push(SubtitleEmbedTrack {
                        srt_path: PathBuf::from(srt),
                        language: item
                            .get("language")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        title: item
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        is_default: item
                            .get("is_default")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        is_forced: item
                            .get("is_forced")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    });
                }
                let codec = embed_subtitles_into_video(
                    ffmpeg,
                    Path::new(video_path),
                    &tracks,
                    cancel,
                )
                .map_err(|e| e.to_string())?;
                return Ok(json!({
                    "status": "done",
                    "video_path": video_path,
                    "track_count": tracks.len(),
                    "subtitle_codec": codec,
                }));
            }
            let srt_path = args
                .get("srt_path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `srt_path` (or `tracks`)")?;
            let language = args.get("language").and_then(Value::as_str);
            let title = args.get("title").and_then(Value::as_str).map(str::to_string);
            let is_default = args.get("is_default").and_then(Value::as_bool).unwrap_or(false);
            let is_forced = args.get("is_forced").and_then(Value::as_bool).unwrap_or(false);
            let codec = if title.is_some() || is_default || is_forced {
                embed_subtitles_into_video(
                    ffmpeg,
                    Path::new(video_path),
                    &[SubtitleEmbedTrack {
                        srt_path: PathBuf::from(srt_path),
                        language: language.map(str::to_string),
                        title,
                        is_default,
                        is_forced,
                    }],
                    cancel,
                )
            } else {
                embed_subtitle_into_video(
                    ffmpeg,
                    Path::new(video_path),
                    Path::new(srt_path),
                    language,
                    cancel,
                )
            }
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "video_path": video_path,
                "srt_path": srt_path,
                "subtitle_codec": codec,
            }))
        }
        "conformance_merge_clips" => {
            let inputs = args
                .get("inputs")
                .and_then(Value::as_array)
                .ok_or("Missing array `inputs`")?;
            if inputs.len() < 2 {
                return Err("`conformance_merge_clips` requires at least 2 input paths".into());
            }
            let out_str = args
                .get("output_path")
                .and_then(Value::as_str)
                .ok_or("Missing `output_path`")?;
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let ref_idx = args
                .get("reference_index")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(|s| {
                    parse_preset(s, &settings.preset_options)
                        .ok_or_else(|| format!("Unknown preset: {s}"))
                })
                .transpose()?
                .unwrap_or(ExportPreset::H264);
            if !is_agent_exposed_preset(preset) {
                return Err(format!(
                    "Preset `{preset:?}` is excluded from the MCP agent contract (custom/FFV1 presets are GUI-only)."
                ));
            }

            let mut clips = Vec::new();
            for item in inputs {
                let (p, trim) = if let Some(s) = item.as_str() {
                    (PathBuf::from(s), TrimPlan::default())
                } else if let Some(obj) = item.as_object() {
                    let s = obj
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or("Input object requires string `path`")?;
                    let trim = TrimPlan::normalized(
                        obj.get("trim_start").and_then(Value::as_f64),
                        obj.get("trim_end").and_then(Value::as_f64),
                    )
                    .map_err(|e| e.to_string())?;
                    (PathBuf::from(s), trim)
                } else {
                    return Err("Each input must be a string path or `{ path, trim_start?, trim_end? }`".into());
                };
                let meta = binaries
                    .ffprobe
                    .as_deref()
                    .and_then(|pr| probe_file(pr, &p).ok());
                clips.push(MergeClip::from_metadata(
                    Uuid::new_v4(),
                    p,
                    trim,
                    meta.as_ref(),
                ));
            }
            let plan = MergePlan {
                clips,
                mode: MergeMode::StreamCopy,
                resolution: MergeResolution::MatchFirst,
                transition: MergeTransition::Cut,
                fps: 30,
                output_path: PathBuf::from(out_str),
                preset,
            };
            let started_at = std::time::Instant::now();
            let merge_opts = MergeRunOptions {
                native_mxf_trimmed_merge: settings.native_mxf_trimmed_merge,
                export_stitch_markers: settings.export_stitch_markers,
                ignore_stitch_timecode_trim_offset: settings.ignore_stitch_timecode_trim_offset,
                markers: Vec::new(),
            };
            let first_input = plan.clips[0].path.clone();
            let total_dur = plan.total_duration();
            let conformed_count = run_conformance_merge_with_options(
                ffmpeg,
                binaries.bmxtranswrap.as_deref(),
                &plan,
                ref_idx,
                &settings.preset_options,
                &merge_opts,
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            record_mcp_completed_output(
                &first_input,
                &plan.output_path,
                &preset.resolved_display_name(&settings.preset_options),
                Some(total_dur),
                started_at.elapsed().as_secs_f64(),
                settings.post_conversion.record_encode_history,
                settings.history_retention_days,
            );
            Ok(json!({
                "status": "done",
                "output_path": out_str,
                "clip_count": plan.clips.len(),
                "conformed_count": conformed_count,
            }))
        }
        "scan_camera_card" => {
            let dir = args
                .get("directory")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `directory`")?;
            let mode = match args
                .get("grouping_mode")
                .and_then(Value::as_str)
                .unwrap_or("by_day")
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "single" | "single_timeline" => CardGroupingMode::SingleTimeline,
                "by_day" | "recording_day" => CardGroupingMode::RecordingDay,
                "by_day_and_gaps" | "gaps" => CardGroupingMode::RecordingDayAndGaps,
                other => {
                    return Err(format!(
                        "Unknown grouping_mode `{other}` (expected single, by_day, or by_day_and_gaps)"
                    ));
                }
            };
            let dir_path = Path::new(dir);
            if !dir_path.is_dir() {
                return Err(format!("Camera card directory not found: {dir}"));
            }
            let scan = scan_camera_card(dir_path);
            let entries = probe_card_entries(&scan, binaries);
            let groups = propose_card_groups(&entries, mode, &scan.folder_name);
            let entries_json: Vec<Value> = entries
                .iter()
                .map(|e| {
                    json!({
                        "display_name": e.display_name,
                        "path": e.source_path.display().to_string(),
                        "is_p2": e.p2_shot.is_some(),
                        "duration_secs": e.duration(),
                        "recording_day": e.recording_day,
                    })
                })
                .collect();
            let groups_json: Vec<Value> = groups
                .iter()
                .map(|g| {
                    json!({
                        "label": g.label,
                        "clip_count": g.clips.len(),
                        "total_duration_secs": g.total_duration(),
                        "stream_copy_compatible": g.compatibility.is_compatible(),
                        "clips": g.clips.iter().map(|c| c.source_path.display().to_string()).collect::<Vec<_>>(),
                    })
                })
                .collect();
            Ok(json!({
                "card_kind": scan.kind.label(),
                "folder_name": scan.folder_name,
                "removable": scan.removable,
                "clip_count": entries.len(),
                "p2_shot_count": scan.p2_shots.len(),
                "entries": entries_json,
                "proposed_groups": groups_json,
            }))
        }
        "compare_media_metadata" => {
            let path_a = Path::new(
                args.get("path_a")
                    .and_then(Value::as_str)
                    .ok_or("Missing required argument `path_a`")?,
            );
            let path_b = Path::new(
                args.get("path_b")
                    .and_then(Value::as_str)
                    .ok_or("Missing required argument `path_b`")?,
            );
            let diffs_only = args
                .get("diffs_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let probe_one = |p: &Path| -> Result<amc_core::MediaMetadata, String> {
                if let Some(ffprobe) = binaries.ffprobe.as_deref() {
                    probe_file_with_bmx(ffprobe, binaries.mxf2raw.as_deref(), p)
                        .or_else(|_| probe_file_native(p))
                        .map_err(|e| e.to_string())
                } else {
                    probe_file_native(p).map_err(|e| e.to_string())
                }
            };
            let meta_a = probe_one(path_a).map_err(|e| format!("path_a: {e}"))?;
            let meta_b = probe_one(path_b).map_err(|e| format!("path_b: {e}"))?;
            let rows = meta_a.comparison_rows(&meta_b);
            let total_rows = rows.len();
            let diff_count = rows.iter().filter(|r| r.differs).count();
            let filtered: Vec<_> = rows
                .into_iter()
                .filter(|r| !diffs_only || r.differs)
                .collect();
            Ok(json!({
                "path_a": path_a.display().to_string(),
                "path_b": path_b.display().to_string(),
                "total_fields": total_rows,
                "diff_count": diff_count,
                "rows": filtered,
            }))
        }
        "export_markers" => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `title`")?;
            let fps = args.get("fps").and_then(Value::as_f64).unwrap_or(25.0);
            let fmt = match args
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("edl")
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "edl" | "cmx3600" => MarkerExportFormat::Cmx3600Edl,
                "csv" | "resolve_csv" => MarkerExportFormat::ResolveCsv,
                "fcpxml" => MarkerExportFormat::Fcpxml,
                "ffmetadata" | "chapters" => MarkerExportFormat::FfmpegChapters,
                other => {
                    return Err(format!(
                        "Unknown marker format `{other}` (expected edl, csv, fcpxml, or ffmetadata)"
                    ));
                }
            };
            let raw_markers = args
                .get("markers")
                .and_then(Value::as_array)
                .ok_or("Missing required array `markers`")?;
            let mut timeline_markers = Vec::with_capacity(raw_markers.len());
            for m in raw_markers {
                let time_secs = m
                    .get("time_secs")
                    .and_then(Value::as_f64)
                    .ok_or("Each marker requires numeric `time_secs`")?;
                let mut label = m
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("Marker")
                    .to_string();
                if let Some(note) = m
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    label = format!("{label} — {note}");
                }
                let color = m
                    .get("color")
                    .and_then(Value::as_str)
                    .unwrap_or("Blue")
                    .to_string();
                let mut tm = TimelineMarker::new(time_secs, label);
                tm.color = color;
                timeline_markers.push(tm);
            }
            let content = export_timeline_markers(
                &[],
                &timeline_markers,
                MergeTransition::Cut,
                title,
                fps,
                fmt,
            );
            let out_path_opt = args
                .get("output_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(out_path) = out_path_opt {
                amc_core::atomic_write_string(Path::new(out_path), &content)
                    .map_err(|e| format!("Failed to write marker export: {e}"))?;
            }
            Ok(json!({
                "format": fmt.label(),
                "extension": fmt.extension(),
                "marker_count": timeline_markers.len(),
                "output_path": out_path_opt,
                "content": content,
            }))
        }
        "get_settings" => {
            let mut safe = settings.clone();
            safe.rclone.strip_secrets();
            serde_json::to_value(&safe).map_err(|e| e.to_string())
        }
        "get_encode_history" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(25)
                .clamp(1, 500) as usize;
            let store = EncodeHistoryStore::load();
            let stats = store.statistics();
            let recent: Vec<_> = store.entries.iter().take(limit).collect();
            Ok(json!({
                "total_entries": store.entries.len(),
                "statistics": stats,
                "entries": recent,
            }))
        }
        "cleanup_old_outputs" => {
            let dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.output_dir.clone());
            let max_age_days = args
                .get("max_age_days")
                .and_then(Value::as_u64)
                .map(|d| d.min(u32::MAX as u64) as u32)
                .unwrap_or(settings.output_cleanup_days);
            let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(true);
            let ledger = CompletedOutputLedger::load_from(&CompletedOutputLedger::default_path());
            let report = cleanup_old_outputs_with_ledger(
                &dir,
                max_age_days,
                &std::collections::HashSet::new(),
                Some(&ledger),
                dry_run,
            );
            Ok(json!({
                "output_dir": dir.display().to_string(),
                "max_age_days": max_age_days,
                "dry_run": dry_run,
                "removed_files": report.removed_files,
                "reclaimed_bytes": report.reclaimed_bytes,
                "skipped_protected": report.skipped_protected,
                "skipped_unowned": report.skipped_unowned,
            }))
        }
        "get_app_status" => {
            let (active_jobs, total_jobs) = mcp_jobs()
                .lock()
                .map(|g| {
                    let active = g.values().filter(|r| r.state.is_active()).count();
                    (active, g.len())
                })
                .unwrap_or((0, 0));
            Ok(json!({
                "app": "Aagedal Media Converter",
                "version": env!("CARGO_PKG_VERSION"),
                "mcp_enabled": settings.mcp_enabled,
                "approved_folders": settings
                    .mcp_approved_folders
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>(),
                "output_dir": settings.output_dir.display().to_string(),
                "active_jobs": active_jobs,
                "total_jobs": total_jobs,
                "ffmpeg_available": binaries.ffmpeg.is_some(),
                "ffprobe_available": binaries.ffprobe.is_some(),
            }))
        }
        "list_media" => {
            let recursive = args.get("recursive").and_then(Value::as_bool).unwrap_or(false);
            let name_contains = args
                .get("name_contains")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let ext_filter: Vec<String> = args
                .get("extensions")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, 200) as usize)
                .unwrap_or(50);
            let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;

            let mut approved_roots: Vec<PathBuf> = Vec::with_capacity(settings.mcp_approved_folders.len());
            for p in &settings.mcp_approved_folders {
                approved_roots.push(normalize_policy_path(p)?);
            }
            let roots: Vec<PathBuf> = if let Some(folder) = args.get("folder").and_then(Value::as_str) {
                vec![PathBuf::from(folder)]
            } else {
                settings.mcp_approved_folders.clone()
            };

            let mut files: Vec<PathBuf> = Vec::new();
            let mut stack: Vec<PathBuf> = roots.clone();
            let mut visited_dirs: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
            while let Some(dir) = stack.pop() {
                let Ok(norm_dir) = normalize_policy_path(&dir) else {
                    continue;
                };
                if !approved_roots.iter().any(|r| norm_dir.starts_with(r))
                    || !visited_dirs.insert(norm_dir)
                {
                    continue;
                }
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in rd.flatten() {
                    let path = entry.path();
                    let Ok(norm_entry) = normalize_policy_path(&path) else {
                        continue;
                    };
                    if !approved_roots.iter().any(|r| norm_entry.starts_with(r)) {
                        continue;
                    }
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    if ft.is_symlink() {
                        continue;
                    }
                    if ft.is_dir() {
                        if recursive {
                            stack.push(path);
                        }
                    } else if ft.is_file() && amc_media::is_supported_media_file(&path) {
                        if let Some(ref needle) = name_contains {
                            let fname = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if !fname.contains(needle) {
                                continue;
                            }
                        }
                        if !ext_filter.is_empty() {
                            let ext = path
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if !ext_filter.iter().any(|allowed| allowed == &ext) {
                                continue;
                            }
                        }
                        files.push(path);
                    }
                }
            }
            files.sort();
            let total = files.len();
            let items: Vec<Value> = files
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|p| {
                    let meta = std::fs::metadata(&p).ok();
                    let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                    let modified_utc = meta
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs());
                    json!({
                        "name": p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                        "path": p.display().to_string(),
                        "size_bytes": size_bytes,
                        "modified_utc": modified_utc,
                    })
                })
                .collect();
            let returned = items.len();
            Ok(json!({
                "roots": roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>(),
                "total": total,
                "offset": offset,
                "limit": limit,
                "has_more": offset + returned < total,
                "items": items,
            }))
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn handles_mcp_initialize_tools_list_probe_and_convert() {
        let mut settings = AppSettings::default();
        assert!(!settings.mcp_enabled, "MCP access must default to opt-in (false)");
        settings.mcp_enabled = true;
        let binaries = MediaBinaries::discover();

        // 1. initialize (with protocol version negotiation)
        let init_resp = handle_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "aagedal-media-converter-mcp");
        assert_eq!(init_resp["result"]["protocolVersion"], "2025-06-18");
        assert!(init_resp["result"]["instructions"].as_str().is_some_and(|s| !s.is_empty()));

        // 2. tools/list
        let list_resp = handle_request(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            &settings,
            &binaries,
        )
        .unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 53);
        // Every array property in every MCP tool schema must declare `items` for strict JSON Schema validators
        for tool in tools {
            if let Some(props) = tool["inputSchema"]["properties"].as_object() {
                for (prop_name, prop_schema) in props {
                    if prop_schema.get("type").and_then(Value::as_str) == Some("array") {
                        assert!(
                            prop_schema.get("items").is_some(),
                            "Tool `{}` array property `{prop_name}` is missing `items` schema",
                            tool["name"]
                        );
                    }
                }
            }
        }

        // 2b. diagnose_tools + route_download_url + format_subtitle_cues
        let diag_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": { "name": "diagnose_tools", "arguments": {} }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(diag_resp["result"]["isError"], false);

        let route_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "tools/call",
                "params": { "name": "route_download_url", "arguments": { "url": "https://youtu.be/dQw4w9WgXcQ" } }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(route_resp["result"]["isError"], false);

        let cue_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 23,
                "method": "tools/call",
                "params": {
                    "name": "format_subtitle_cues",
                    "arguments": {
                        "srt_text": "1\n00:00:00,000 --> 00:00:01,000\nAre you ready?\n\n2\n00:00:01,100 --> 00:00:02,000\nYes let us go.\n",
                        "diarization_text": "{\"segments\":[{\"start\":0.0,\"end\":1.0,\"speaker\":0},{\"start\":1.05,\"end\":2.1,\"speaker\":1}]}",
                        "speaker_style": "dashes",
                        "format": "vtt"
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(cue_resp["result"]["isError"], false);
        let cue_payload: Value =
            serde_json::from_str(cue_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(cue_payload["speaker_turns_applied"], 2);
        assert!(cue_payload["output"].as_str().unwrap().contains("– "));

        // 3. list_presets tool call
        let presets_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "list_presets", "arguments": {} }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(presets_resp["result"]["isError"], false);

        // 4. Real probe_media + convert_media + analyze_loudness via MCP when ffmpeg/ffprobe installed
        let (Some(ffmpeg), Some(_)) = (&binaries.ffmpeg, &binaries.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        settings.mcp_approved_folders = vec![dir.path().to_path_buf()];
        let src = dir.path().join("mcp_src.mp4");
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        let probe_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "probe_media", "arguments": { "path": src.to_string_lossy() } }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(probe_resp["result"]["isError"], false);

        let conv_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "convert_media",
                    "arguments": {
                        "input_path": src.to_string_lossy(),
                        "output_dir": dir.path().to_string_lossy(),
                        "preset": "H264",
                        "loudness_target": "ebu_r128",
                        "two_pass_loudness": true,
                        "overwrite": true
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(conv_resp["result"]["isError"], false);
        let text = conv_resp["result"]["content"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert!(Path::new(parsed["output_path"].as_str().unwrap()).is_file());

        // 5. Missing `method` returns JSON-RPC -32600 Invalid Request
        let bad_req = handle_request(&json!({"jsonrpc": "2.0", "id": 6}), &settings, &binaries)
            .unwrap();
        assert_eq!(bad_req["error"]["code"], -32600);

        // 6. Invalid enum arguments are explicitly rejected instead of silently ignored
        let bad_conv = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "convert_media",
                    "arguments": {
                        "input_path": src.to_string_lossy(),
                        "crop_aspect": "invalid_aspect"
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(bad_conv["result"]["isError"], true);

        // 7. Pure-Rust write_mp4_xmp + inspect_native_metadata round-trip via MCP
        let xmp_write_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "write_mp4_xmp",
                    "arguments": {
                        "path": src.to_string_lossy(),
                        "title": "MCP Native XMP Title",
                        "creator": "Aagedal MCP",
                        "keywords": ["rust", "metadata"],
                        "rating": 4
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(xmp_write_resp["result"]["isError"], false);

        let native_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "inspect_native_metadata",
                    "arguments": { "path": src.to_string_lossy() }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(native_resp["result"]["isError"], false);
        let native_json: Value =
            serde_json::from_str(native_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(native_json["xmp"]["title"], "MCP Native XMP Title");
        assert_eq!(native_json["xmp"]["rating"], 4);
        assert_eq!(native_json["video_tracks"][0]["width"], 320);

        // 8. Bitrate & Video Event analytics via MCP
        let br_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "analyze_bitrate",
                    "arguments": { "path": src.to_string_lossy() }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(br_resp["result"]["isError"], false);

        let ev_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "detect_video_events",
                    "arguments": { "path": src.to_string_lossy() }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(ev_resp["result"]["isError"], false);

        // 9. plan_conversion (with save_next_to_original + subfolder) & async job lifecycle
        let plan_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "plan_conversion",
                    "arguments": {
                        "input_path": src.to_string_lossy(),
                        "save_next_to_original": true,
                        "subfolder": "Exports",
                        "preset": "H264",
                        "overwrite": true
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(plan_resp["result"]["isError"], false);
        let plan_json: Value =
            serde_json::from_str(plan_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(plan_json["preflight_ok"], true);
        assert!(plan_json["output_dir"].as_str().unwrap().ends_with("Exports"));
        assert!(plan_json["shell_command"].as_str().unwrap().contains("libx264"));

        let submit_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/call",
                "params": {
                    "name": "submit_conversion",
                    "arguments": {
                        "input_path": src.to_string_lossy(),
                        "save_next_to_original": true,
                        "subfolder": "AsyncExports",
                        "preset": "H264",
                        "overwrite": true
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(submit_resp["result"]["isError"], false);
        let submit_json: Value =
            serde_json::from_str(submit_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        let job_id = submit_json["job_id"].as_str().unwrap().to_string();

        let list_jobs_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "tools/call",
                "params": { "name": "list_jobs", "arguments": {} }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(list_jobs_resp["result"]["isError"], false);

        // Wait for async job completion via wait_for_job tool
        let wait_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tools/call",
                "params": {
                    "name": "wait_for_job",
                    "arguments": { "job_id": job_id, "timeout_secs": 30 }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(wait_resp["result"]["isError"], false);
        let j: Value =
            serde_json::from_str(wait_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(j["state"], "done");
        assert_eq!(j["timed_out"], false);
        let final_out = j["output_path"].as_str().unwrap().to_string();
        assert!(Path::new(&final_out).is_file());

        // 10. embed_subtitles tool on the newly encoded output
        let srt_file = dir.path().join("test.srt");
        std::fs::write(&srt_file, "1\n00:00:00,000 --> 00:00:00,800\nMCP Embedded\n").unwrap();
        let embed_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "tools/call",
                "params": {
                    "name": "embed_subtitles",
                    "arguments": {
                        "video_path": final_out,
                        "srt_path": srt_file.to_string_lossy(),
                        "language": "eng"
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(embed_resp["result"]["isError"], false);
        let embed_json: Value =
            serde_json::from_str(embed_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(embed_json["subtitle_codec"], "mov_text");

        // 11. compare_media_metadata, export_markers, get_settings, get_encode_history, cleanup_old_outputs
        let cmp_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 17,
                "method": "tools/call",
                "params": {
                    "name": "compare_media_metadata",
                    "arguments": {
                        "path_a": src.to_string_lossy(),
                        "path_b": final_out,
                        "diffs_only": true
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(cmp_resp["result"]["isError"], false);

        let markers_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 18,
                "method": "tools/call",
                "params": {
                    "name": "export_markers",
                    "arguments": {
                        "title": "MCP_SEQ",
                        "fps": 25.0,
                        "format": "edl",
                        "markers": [
                            { "time_secs": 1.0, "label": "Scene 1" },
                            { "time_secs": 2.5, "label": "Scene 2" }
                        ]
                    }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(markers_resp["result"]["isError"], false);
        let mk_json: Value =
            serde_json::from_str(markers_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(mk_json["marker_count"], 2);
        assert!(mk_json["content"].as_str().unwrap().contains("TITLE: MCP_SEQ"));

        let settings_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 19,
                "method": "tools/call",
                "params": { "name": "get_settings", "arguments": {} }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(settings_resp["result"]["isError"], false);

        let cleanup_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": {
                    "name": "cleanup_old_outputs",
                    "arguments": { "output_dir": dir.path().to_string_lossy(), "dry_run": true }
                }
            }),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(cleanup_resp["result"]["isError"], false);
        assert!(cleanup_resp["result"]["structuredContent"].is_object());
    }

    #[test]
    fn enforces_mcp_enabled_and_approved_folders_policy() {
        let allowed_dir = tempfile::tempdir().unwrap();
        let forbidden_dir = tempfile::tempdir().unwrap();
        let allowed_file = allowed_dir.path().join("ok.mp4");
        let forbidden_file = forbidden_dir.path().join("secret.mp4");
        std::fs::write(&allowed_file, b"fake").unwrap();
        std::fs::write(&forbidden_file, b"fake").unwrap();

        let binaries = MediaBinaries::discover();

        // 1. Disabled MCP rejects normal tools but still allows get_app_status
        let disabled_settings = AppSettings {
            mcp_enabled: false,
            ..Default::default()
        };
        let denied = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "list_presets", "arguments": {} }
            }),
            &disabled_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        assert!(
            denied["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("disabled")
        );

        let status = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "get_app_status", "arguments": {} }
            }),
            &disabled_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(status["result"]["isError"], false);
        assert_eq!(status["result"]["structuredContent"]["mcp_enabled"], false);

        // 2. Approved folders restricts access outside allowed_dir and supports list_media
        let scoped_settings = AppSettings {
            mcp_enabled: true,
            output_dir: allowed_dir.path().join("out"),
            download_dir: allowed_dir.path().join("dl"),
            mcp_approved_folders: vec![allowed_dir.path().to_path_buf()],
            ..Default::default()
        };

        let blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "probe_media",
                    "arguments": { "path": forbidden_file.to_string_lossy() }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(blocked["result"]["isError"], true);
        assert!(
            blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Access denied")
        );

        let listed = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "list_media", "arguments": {} }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(listed["result"]["isError"], false);
        assert_eq!(listed["result"]["structuredContent"]["total"], 1);
        assert_eq!(
            listed["result"]["structuredContent"]["items"][0]["name"],
            "ok.mp4"
        );

        // 3. list_media supports name_contains + extensions filtering
        let filtered_miss = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "list_media",
                    "arguments": { "name_contains": "ok", "extensions": ["mov"] }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(filtered_miss["result"]["structuredContent"]["total"], 0);

        // 4. Write targets (output_dir) outside approved folders are also denied
        let write_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "plan_conversion",
                    "arguments": {
                        "input": allowed_file.to_string_lossy(),
                        "output_dir": forbidden_dir.path().to_string_lossy(),
                        "preset": "h264"
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(write_blocked["result"]["isError"], true);
        assert!(
            write_blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Access denied")
        );

        // 5. Path traversal via non-existent subdir + `..` must NEVER escape approved folders
        let traversal = allowed_dir
            .path()
            .join("nonexistent")
            .join("..")
            .join("..")
            .join(forbidden_dir.path().file_name().unwrap())
            .join("secret.mp4");
        let traversal_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "plan_conversion",
                    "arguments": {
                        "input": traversal.to_string_lossy(),
                        "preset": "h264"
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(traversal_blocked["result"]["isError"], true);
        assert!(
            traversal_blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Access denied")
        );

        // 6. Side-channel path keys (`diarization_path`, `lut_path`) are also policy-checked
        let lut_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "plan_conversion",
                    "arguments": {
                        "input": allowed_file.to_string_lossy(),
                        "lut_path": forbidden_file.to_string_lossy(),
                        "preset": "h264"
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(lut_blocked["result"]["isError"], true);

        // 7. Empty approved folders MUST deny filesystem tools (never allow arbitrary reads)
        let empty_approved = AppSettings {
            mcp_enabled: true,
            mcp_approved_folders: Vec::new(),
            ..Default::default()
        };
        let empty_denied = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "probe_media",
                    "arguments": { "path": allowed_file.to_string_lossy() }
                }
            }),
            &empty_approved,
            &binaries,
        )
        .unwrap();
        assert_eq!(empty_denied["result"]["isError"], true);
        assert!(
            empty_denied["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no approved MCP folders")
        );

        // 8. Agent preset contract excludes LosslessFfv1 & Custom1..Custom10 by default
        let presets_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "list_presets", "arguments": {} }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        let presets_arr = presets_resp["result"]["structuredContent"]["presets"]
            .as_array()
            .unwrap();
        assert!(!presets_arr.iter().any(|p| p["id"] == "LosslessFfv1" || p["id"] == "Custom1"));
        let ffv1_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "plan_conversion",
                    "arguments": {
                        "input_path": allowed_file.to_string_lossy(),
                        "preset": "LosslessFfv1"
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(ffv1_blocked["result"]["isError"], true);

        // 9. get_settings MUST redact upload credentials (passwords & S3 secret keys)
        let mut secret_settings = scoped_settings.clone();
        secret_settings.rclone.profiles.push(amc_core::UploadProfile {
            name: "ProdS3".into(),
            backend: amc_core::UploadBackendType::S3,
            server: "my-bucket".into(),
            password: Some("super-secret-ftp-pass".into()),
            s3_secret_access_key: Some("super-secret-aws-key".into()),
            ..Default::default()
        });
        let settings_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": { "name": "get_settings", "arguments": {} }
            }),
            &secret_settings,
            &binaries,
        )
        .unwrap();
        let settings_text = settings_resp.to_string();
        assert!(!settings_text.contains("super-secret-ftp-pass"));
        assert!(!settings_text.contains("super-secret-aws-key"));

        // 10. Implicit-dir tools (`list_media {}`, `cleanup_old_outputs {}`) MUST fail when
        // mcp_approved_folders is empty.
        let list_empty_denied = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/call",
                "params": { "name": "list_media", "arguments": {} }
            }),
            &empty_approved,
            &binaries,
        )
        .unwrap();
        assert_eq!(list_empty_denied["result"]["isError"], true);

        let cleanup_empty_denied = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "tools/call",
                "params": { "name": "cleanup_old_outputs", "arguments": {} }
            }),
            &empty_approved,
            &binaries,
        )
        .unwrap();
        assert_eq!(cleanup_empty_denied["result"]["isError"], true);

        // 11. Symlinks inside an approved folder pointing outside MUST NOT be traversed or disclosed
        #[cfg(unix)]
        {
            let escape_link = allowed_dir.path().join("escape_dir");
            let _ = std::os::unix::fs::symlink(forbidden_dir.path(), &escape_link);
            let list_resp = handle_request(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 15,
                    "method": "tools/call",
                    "params": { "name": "list_media", "arguments": { "recursive": true } }
                }),
                &scoped_settings,
                &binaries,
            )
            .unwrap();
            assert!(!list_resp.to_string().contains("secret.mp4"));

            // 12. Symlink + `..` escape MUST NOT bypass approved folders
            let symlink_dotdot = escape_link
                .join("..")
                .join(forbidden_dir.path().file_name().unwrap())
                .join("secret.mp4");
            let sym_blocked = handle_request(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 16,
                    "method": "tools/call",
                    "params": {
                        "name": "probe_media",
                        "arguments": { "path": symlink_dotdot.to_string_lossy() }
                    }
                }),
                &scoped_settings,
                &binaries,
            )
            .unwrap();
            assert_eq!(sym_blocked["result"]["isError"], true);
            assert!(
                sym_blocked["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("Access denied")
            );
        }

        // 13. Nested `tracks[*].srt_path` and `subtitle_routing` ExternalFile MUST be policy-checked
        let nested_sub_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 17,
                "method": "tools/call",
                "params": {
                    "name": "embed_subtitles",
                    "arguments": {
                        "video_path": allowed_file.to_string_lossy(),
                        "tracks": [{ "srt_path": forbidden_file.to_string_lossy(), "language": "eng" }]
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(nested_sub_blocked["result"]["isError"], true);

        let routing_sub_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 18,
                "method": "tools/call",
                "params": {
                    "name": "plan_conversion",
                    "arguments": {
                        "input_path": allowed_file.to_string_lossy(),
                        "subtitle_routing": {
                            "tracks": [{
                                "source": { "ExternalFile": { "path": forbidden_file.to_string_lossy() } },
                                "enabled": true
                            }]
                        }
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(routing_sub_blocked["result"]["isError"], true);

        // 14. `upload_rclone` rejects connection-string remote_name (e.g. `:local`)
        let rclone_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 19,
                "method": "tools/call",
                "params": {
                    "name": "upload_rclone",
                    "arguments": {
                        "local_path": allowed_file.to_string_lossy(),
                        "remote_name": ":local",
                        "remote_path": "/tmp/pwn"
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(rclone_blocked["result"]["isError"], true);

        // 15. `merge_clips` rejects empty inputs cleanly without panicking
        let empty_merge = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": {
                    "name": "merge_clips",
                    "arguments": {
                        "inputs": [],
                        "output_path": allowed_dir.path().join("merged.mp4").to_string_lossy()
                    }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(empty_merge["result"]["isError"], true);

        // 16. Numeric loudness aliases (`-23`, `-24`, `-14`, `-16`) parse properly
        assert_eq!(parse_loudness_target("-23"), Some(LoudnessTarget::EbuR128));
        assert_eq!(parse_loudness_target("-24"), Some(LoudnessTarget::AtscA85));
        assert_eq!(parse_loudness_target("-14"), Some(LoudnessTarget::Streaming));
        assert_eq!(parse_loudness_target("-16"), Some(LoudnessTarget::Podcast));
    }

    #[test]
    fn preset_option_overrides_validate_4k_hw_image_seq_and_waveform_style() {
        let mut opts = PresetOptions::default();
        apply_preset_option_overrides(
            &json!({
                "waveform_resolution": "4k",
                "hardware_accel": "qsv",
                "image_sequence_format": "jxl"
            }),
            &mut opts,
        )
        .unwrap();
        assert_eq!(opts.waveform_resolution, amc_core::WaveformResolution::Uhd4k);
        assert_eq!(opts.hardware_accel, HardwareAccel::Qsv);
        assert_eq!(opts.image_sequence_format, amc_core::ImageSequenceFormat::Jxl);

        assert!(
            apply_preset_option_overrides(
                &json!({ "waveform_style": "nonexistent_style" }),
                &mut opts,
            )
            .is_err()
        );

        // Regression: out-of-range u64 values must clamp BEFORE narrowing cast (no modulo wrap)
        apply_preset_option_overrides(
            &json!({
                "dcp_fps": 1000,
                "image_sequence_jpeg_quality": 256,
                "image_sequence_padding": 256
            }),
            &mut opts,
        )
        .unwrap();
        assert_eq!(opts.dcp_fps, 48);
        assert_eq!(opts.image_sequence_jpeg_quality, 31);
        assert_eq!(opts.image_sequence_padding, 8);

        // Regression: negative rotation & unknown replacement_audio_mode must fail validation
        assert!(parse_media_adjustments(&json!({ "rotation": -90 })).is_err());
        assert!(parse_media_adjustments(&json!({ "replacement_audio_mode": "bogus" })).is_err());

        // Regression: empty/whitespace path args and dangling symlinks cannot escape MCP sandbox
        let approved = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let s = AppSettings {
            mcp_enabled: true,
            mcp_approved_folders: vec![approved.path().to_path_buf()],
            output_dir: approved.path().to_path_buf(),
            ..Default::default()
        };
        assert!(enforce_mcp_approved_folders("cleanup_old_outputs", &json!({ "output_dir": "" }), &s).is_err());
        assert!(enforce_mcp_approved_folders("download_url", &json!({ "output_dir": "   " }), &s).is_err());

        #[cfg(unix)]
        {
            let dangling = approved.path().join("escape_out.mp4");
            let outside_target = outside.path().join("does_not_exist_yet.mp4");
            std::os::unix::fs::symlink(&outside_target, &dangling).unwrap();
            assert!(
                enforce_mcp_approved_folders(
                    "render_waveform_video",
                    &json!({ "output_path": dangling.to_string_lossy() }),
                    &s,
                )
                .is_err(),
                "dangling symlink pointing outside approved folders must be denied"
            );
        }
    }

    #[test]
    fn mcp_container_overrides_and_schemas_match_handlers() {
        let mut opts = PresetOptions::default();
        apply_preset_option_overrides(&json!({ "container": "mp4" }), &mut opts).unwrap();
        assert_eq!(opts.stream_copy_container, amc_core::StreamCopyContainer::Mp4);

        apply_preset_option_overrides(&json!({ "container": "mxf" }), &mut opts).unwrap();
        assert_eq!(opts.dnxhr_container, amc_core::DnxHrContainer::Mxf);
        assert!(validate_container_for_preset(&json!({ "container": "mxf" }), ExportPreset::DnxHr).is_ok());
        assert!(validate_container_for_preset(&json!({ "container": "webm" }), ExportPreset::H264).is_err());
        assert!(validate_container_for_preset(&json!({ "container": "webm" }), ExportPreset::Vp9).is_ok());

        let defs = tool_definitions();
        let embed_def = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t.get("name").and_then(Value::as_str) == Some("embed_subtitles"))
            .unwrap();
        let req_fields: Vec<&str> = embed_def["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(req_fields, vec!["video_path"]);
        assert!(embed_def["inputSchema"]["properties"]["tracks"].is_object());
    }

    #[test]
    fn mcp_blocks_protocol_uri_whitespace_flag_paths_and_enforces_jsonrpc_conformance() {
        let approved = tempfile::tempdir().unwrap();
        let s = AppSettings {
            mcp_enabled: true,
            mcp_approved_folders: vec![approved.path().to_path_buf()],
            output_dir: approved.path().to_path_buf(),
            ..Default::default()
        };
        let bins = MediaBinaries::default();

        // Protocol/URI paths, leading '-', and whitespace-padded paths must be rejected
        for bad in [
            "file:///etc/passwd",
            "http://169.254.169.254/latest/meta-data/",
            "concat:/etc/hosts|/etc/passwd",
            "-version",
            &format!(" {}", approved.path().join("a.mp4").display()),
            &format!("{} ", approved.path().join("a.mp4").display()),
        ] {
            assert!(
                enforce_mcp_approved_folders("probe_media", &json!({ "path": bad }), &s).is_err(),
                "expected `{bad}` to be rejected"
            );
        }

        // JSON-RPC 2.0 conformance: reject id=null, missing jsonrpc, unknown tool -> -32602
        let null_id = handle_request(
            &json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }),
            &s,
            &bins,
        )
        .unwrap();
        assert_eq!(null_id["error"]["code"], -32600);

        let bad_ver = handle_request(
            &json!({ "jsonrpc": "1.0", "id": 1, "method": "ping" }),
            &s,
            &bins,
        )
        .unwrap();
        assert_eq!(bad_ver["error"]["code"], -32600);

        let unknown_tool = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "nonexistent_tool", "arguments": {} }
            }),
            &s,
            &bins,
        )
        .unwrap();
        assert_eq!(unknown_tool["error"]["code"], -32602);
    }
}

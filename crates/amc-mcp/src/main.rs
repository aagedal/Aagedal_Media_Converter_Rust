use amc_core::{
    AppSettings, CommandExtras, CropAspectPreset, CropRect, DcpConfig, ExportPreset,
    FfmpegCommandBuilder, ImfConfig, LoudnessConfig, LoudnessTarget, MergeClip, MergeMode,
    MergePlan, MergeResolution, MergeTransition, MetadataEdits, PresetOptions, RcloneConfig,
    SubtitleAttachment, SubtitleMode, TranscriptFormat, TrimPlan, WhisperConfig, WhisperModel,
    YtDlpQuality, resolve_output_path_with_template, suggest_non_silent_trim,
};
use amc_media::{
    MediaBinaries, analyze_loudness, detect_silence, ffmpeg_supports_filter, measure_video_quality,
    probe_file, run_conversion, run_dcp_package, run_download, run_image_sequence_export,
    run_imf_package, run_merge, run_rclone_upload, run_transcription,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use uuid::Uuid;

const PROTOCOL_VERSION: &str = "2024-11-05";

fn main() {
    let settings = AppSettings::load();
    let binaries = MediaBinaries::discover_from_settings(&settings);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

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
                let _ = writeln!(out, "{resp}");
                let _ = out.flush();
                continue;
            }
        };

        if let Some(resp) = handle_request(&req, &settings, &binaries) {
            let _ = writeln!(out, "{resp}");
            let _ = out.flush();
        }
    }
}

pub fn handle_request(req: &Value, settings: &AppSettings, binaries: &MediaBinaries) -> Option<Value> {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no `id` and expect no response.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap_or(Value::Null);

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {
                "tools": {}
            },
            "serverInfo": {
                "name": "aagedal-media-converter-mcp",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match dispatch_tool(tool_name, &args, settings, binaries) {
                Ok(payload) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
                    }],
                    "isError": false
                })),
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
            "description": "List all built-in and custom export presets supported by Aagedal Media Converter.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "check_binaries",
            "description": "Report discovered local paths and capabilities for ffmpeg, ffprobe, mpv, yt-dlp, whisper, rclone, and libvmaf.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "probe_media",
            "description": "Inspect a media file with ffprobe and C2PA provenance detection, returning structured streams and metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the media file." }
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
                    "preset": { "type": "string", "description": "Preset name, e.g. H264, H265, Av1, ProRes, DnxHr, AudioOnly, WaveformVideo, ImageSequence, Dcp, Imf, StreamCopy." },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string", "description": "Optional aspect ratio: 16:9, 9:16, 4:5, 1:1, 4:3, 2.39:1." },
                    "loudness_target": { "type": "string", "description": "Optional loudness preset: ebu_r128, atsc_a85, streaming, podcast." },
                    "two_pass_loudness": { "type": "boolean" },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string", "description": "Optional SMPTE timecode override (HH:MM:SS:FF)." },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string", "description": "mux or burn" },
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
            "description": "Compute PSNR, SSIM, and optional VMAF between a reference video and an encoded video.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reference_path": { "type": "string" },
                    "distorted_path": { "type": "string" },
                    "include_vmaf": { "type": "boolean" }
                },
                "required": ["reference_path", "distorted_path"]
            }
        },
        {
            "name": "merge_clips",
            "description": "Concatenate or stitch 2+ clips using fast stream copy or normalized re-encoding with optional crossfades.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": { "type": "array", "items": { "type": "string" } },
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
            "description": "Download a video or audio stream from a URL using yt-dlp.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "quality": { "type": "string", "description": "best, 1080p, 720p, mp3, m4a, or opus" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "transcribe_media",
            "description": "Transcribe speech from a media file using local Whisper CLI into SRT, WebVTT, or plain text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "model": { "type": "string", "description": "tiny, base, small, medium, large-v3, or large-v3-turbo" },
                    "model_path": { "type": "string" },
                    "language": { "type": "string" },
                    "format": { "type": "string", "description": "srt, vtt, or txt" },
                    "translate_to_english": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "upload_rclone",
            "description": "Upload a local file to a configured rclone remote.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "local_path": { "type": "string" },
                    "remote_name": { "type": "string" },
                    "remote_path": { "type": "string" },
                    "bandwidth_limit": { "type": "string" },
                    "verify_checksum": { "type": "boolean" }
                },
                "required": ["local_path", "remote_name"]
            }
        }
    ])
}

fn parse_preset(raw: &str) -> Option<ExportPreset> {
    let key = raw.trim().to_ascii_lowercase().replace([' ', '-', '_'], "");
    for p in ExportPreset::ALL {
        let variant = format!("{p:?}").to_ascii_lowercase();
        let display = p.display_name().to_ascii_lowercase().replace([' ', '-', '_', '/', '(', ')'], "");
        if key == variant || key == display {
            return Some(*p);
        }
    }
    None
}

fn parse_loudness_target(raw: &str) -> LoudnessTarget {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "ebu_r128" | "ebu" | "r128" | "-23" => LoudnessTarget::EbuR128,
        "atsc_a85" | "atsc" | "a85" | "-24" => LoudnessTarget::AtscA85,
        "streaming" | "youtube" | "web" | "-14" => LoudnessTarget::Streaming,
        "podcast" | "-16" => LoudnessTarget::Podcast,
        _ => LoudnessTarget::Off,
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

fn dispatch_tool(
    name: &str,
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    match name {
        "list_presets" => {
            let list: Vec<Value> = ExportPreset::ALL
                .iter()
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
            let vmaf = binaries
                .ffmpeg
                .as_deref()
                .is_some_and(|ff| ffmpeg_supports_filter(ff, "libvmaf"));
            Ok(json!({
                "ffmpeg": binaries.ffmpeg.as_ref().map(|p| p.display().to_string()),
                "ffprobe": binaries.ffprobe.as_ref().map(|p| p.display().to_string()),
                "mpv": binaries.mpv.as_ref().map(|p| p.display().to_string()),
                "yt_dlp": binaries.yt_dlp.as_ref().map(|p| p.display().to_string()),
                "whisper": binaries.whisper.as_ref().map(|p| p.display().to_string()),
                "rclone": binaries.rclone.as_ref().map(|p| p.display().to_string()),
                "libvmaf_supported": vmaf,
            }))
        }
        "probe_media" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing required argument `path`")?;
            let ffprobe = binaries
                .ffprobe
                .as_deref()
                .ok_or("ffprobe binary not found")?;
            let meta = probe_file(ffprobe, Path::new(path)).map_err(|e| e.to_string())?;
            serde_json::to_value(meta).map_err(|e| e.to_string())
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

            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(|s| parse_preset(s).ok_or_else(|| format!("Unknown preset: {s}")))
                .transpose()?
                .unwrap_or(settings.default_preset);

            let out_dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.output_dir.clone());
            let overwrite = args
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(settings.overwrite_existing);
            let options = settings.preset_options.clone();

            let meta = binaries
                .ffprobe
                .as_deref()
                .and_then(|p| probe_file(p, &input_path).ok());
            let dims = meta
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            let duration = meta.as_ref().and_then(|m| m.duration);
            let has_audio = meta.as_ref().map(|m| m.has_audio()).unwrap_or(true);

            let trim = TrimPlan {
                start: args.get("trim_start").and_then(Value::as_f64),
                end: args.get("trim_end").and_then(Value::as_f64),
            };

            let crop = args
                .get("crop_aspect")
                .and_then(Value::as_str)
                .and_then(parse_crop_aspect)
                .and_then(|asp| {
                    let (w, h) = dims.unwrap_or((1920, 1080));
                    CropRect::centered_for_aspect(w, h, asp)
                });

            let mut loudness = options.loudness.clone();
            if let Some(lt) = args.get("loudness_target").and_then(Value::as_str) {
                loudness = LoudnessConfig::for_target(parse_loudness_target(lt));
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

            let subtitle = args
                .get("subtitle_path")
                .and_then(Value::as_str)
                .map(|p| {
                    let mut s = SubtitleAttachment::new(PathBuf::from(p));
                    if args
                        .get("subtitle_mode")
                        .and_then(Value::as_str)
                        .is_some_and(|m| m.eq_ignore_ascii_case("burn"))
                    {
                        s.mode = SubtitleMode::BurnIn;
                    }
                    s
                });

            let output_path = resolve_output_path_with_template(
                &input_path,
                &out_dir,
                preset,
                &options,
                &settings.filename_template,
                None,
                overwrite,
            );

            match preset {
                ExportPreset::Dcp => {
                    let pkg_dir = output_path.with_extension("");
                    let title = pkg_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Aagedal_DCP")
                        .to_string();
                    let out = run_dcp_package(
                        ffmpeg,
                        &input_path,
                        &pkg_dir,
                        &DcpConfig {
                            resolution: options.dcp_resolution,
                            content_title: title,
                            ..Default::default()
                        },
                        &trim,
                        has_audio,
                        duration,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    return Ok(json!({ "status": "done", "package_dir": out.display().to_string() }));
                }
                ExportPreset::Imf => {
                    let pkg_dir = output_path.with_extension("");
                    let title = pkg_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Aagedal_IMF")
                        .to_string();
                    let out = run_imf_package(
                        ffmpeg,
                        &input_path,
                        &pkg_dir,
                        &ImfConfig {
                            profile: options.imf_profile,
                            content_title: title,
                        },
                        &trim,
                        has_audio,
                        duration,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    return Ok(json!({ "status": "done", "package_dir": out.display().to_string() }));
                }
                ExportPreset::ImageSequence => {
                    let seq_dir = output_path.with_extension("");
                    let out = run_image_sequence_export(
                        ffmpeg,
                        &input_path,
                        &seq_dir,
                        options.image_sequence_format,
                        &trim,
                        duration,
                        cancel,
                        |_| {},
                    )
                    .map_err(|e| e.to_string())?;
                    return Ok(json!({ "status": "done", "sequence_dir": out.display().to_string() }));
                }
                _ => {}
            }

            let measured = if loudness.is_enabled() && loudness.two_pass {
                analyze_loudness(ffmpeg, &input_path, &loudness, Some(&trim), cancel.clone()).ok()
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
                    audio_routing: None,
                    loudness: Some(&loudness),
                    loudness_measurement: measured.as_ref(),
                    metadata_edits: meta_edits_opt.as_ref(),
                    subtitle: subtitle.as_ref(),
                    image_sequence: None,
                },
                dims,
                duration,
            )
            .map_err(|e| e.to_string())?;

            run_conversion(ffmpeg, &cmd, cancel, |_| {}).map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "output_path": output_path.display().to_string(),
                "preset": format!("{preset:?}"),
            }))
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
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .map(parse_loudness_target)
                .filter(|t| *t != LoudnessTarget::Off)
                .unwrap_or(LoudnessTarget::EbuR128);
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
            let include_vmaf = args
                .get("include_vmaf")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ffmpeg = binaries
                .ffmpeg
                .as_deref()
                .ok_or("ffmpeg binary not found")?;
            let metrics = measure_video_quality(
                ffmpeg,
                Path::new(ref_p),
                Path::new(dist_p),
                include_vmaf,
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
                let p = PathBuf::from(item.as_str().ok_or("Each input must be a string path")?);
                let meta = binaries
                    .ffprobe
                    .as_deref()
                    .and_then(|pr| probe_file(pr, &p).ok());
                let dims = meta
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.oriented_dimensions());
                clips.push(MergeClip {
                    id: Uuid::new_v4(),
                    path: p,
                    trim: TrimPlan::default(),
                    source_duration: meta.as_ref().and_then(|m| m.duration),
                    has_video: meta.as_ref().map(|m| m.has_video()).unwrap_or(true),
                    has_audio: meta.as_ref().map(|m| m.has_audio()).unwrap_or(true),
                    dimensions: dims,
                });
            }

            let mode = match args.get("mode").and_then(Value::as_str) {
                Some("stream_copy") => MergeMode::StreamCopy,
                _ => MergeMode::Reencode,
            };
            let transition = match args.get("transition").and_then(Value::as_str) {
                Some("crossfade_05s") => MergeTransition::Crossfade05s,
                Some("crossfade_10s") => MergeTransition::Crossfade10s,
                Some("crossfade_15s") => MergeTransition::Crossfade15s,
                _ => MergeTransition::Cut,
            };
            let resolution = match args.get("resolution").and_then(Value::as_str) {
                Some("4k") => MergeResolution::Uhd4K,
                Some("1080p") => MergeResolution::Fhd1080p,
                Some("720p") => MergeResolution::Hd720p,
                Some("vertical_1080p") => MergeResolution::Vertical1080p,
                _ => MergeResolution::MatchFirst,
            };
            let fps = args.get("fps").and_then(Value::as_u64).unwrap_or(30) as u32;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .and_then(parse_preset)
                .unwrap_or(ExportPreset::H264);

            let plan = MergePlan {
                clips,
                mode,
                resolution,
                transition,
                fps,
                output_path: PathBuf::from(out_str),
                preset,
            };
            run_merge(ffmpeg, &plan, &PresetOptions::default(), cancel, |_| {})
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "done",
                "output_path": out_str,
                "duration": plan.total_duration(),
            }))
        }
        "download_url" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .ok_or("Missing `url`")?;
            let ytdlp = binaries
                .yt_dlp
                .as_deref()
                .ok_or("yt-dlp binary not found")?;
            let out_dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.download_dir.clone());
            let quality = match args.get("quality").and_then(Value::as_str) {
                Some("1080p") => YtDlpQuality::Best1080p,
                Some("720p") => YtDlpQuality::Best720p,
                Some("mp3") => YtDlpQuality::AudioMp3,
                Some("m4a") => YtDlpQuality::AudioM4a,
                Some("opus") => YtDlpQuality::AudioOpus,
                _ => YtDlpQuality::Best,
            };
            let saved = run_download(
                ytdlp,
                binaries.ffmpeg.as_deref(),
                url,
                &out_dir,
                quality,
                cancel,
                |_| {},
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({ "status": "done", "path": saved.display().to_string() }))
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
            let whisper = binaries
                .whisper
                .as_deref()
                .ok_or("Whisper CLI binary not found")?;
            let out_dir = args
                .get("output_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| settings.output_dir.clone());
            let model = match args.get("model").and_then(Value::as_str) {
                Some("tiny") => WhisperModel::Tiny,
                Some("small") => WhisperModel::Small,
                Some("medium") => WhisperModel::Medium,
                Some("large-v3") => WhisperModel::LargeV3,
                Some("large-v3-turbo") => WhisperModel::LargeV3Turbo,
                _ => WhisperModel::Base,
            };
            let format = match args.get("format").and_then(Value::as_str) {
                Some("vtt") => TranscriptFormat::Vtt,
                Some("txt") => TranscriptFormat::Txt,
                _ => TranscriptFormat::Srt,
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
                    .unwrap_or("auto")
                    .to_string(),
                translate_to_english: args
                    .get("translate_to_english")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                format,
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
                "segment_count": res.segments.len(),
                "segments": res.segments,
            }))
        }
        "upload_rclone" => {
            let local_str = args
                .get("local_path")
                .and_then(Value::as_str)
                .ok_or("Missing `local_path`")?;
            let remote_name = args
                .get("remote_name")
                .and_then(Value::as_str)
                .ok_or("Missing `remote_name`")?;
            let rclone = binaries
                .rclone
                .as_deref()
                .ok_or("rclone binary not found")?;
            let cfg = RcloneConfig {
                remote_name: remote_name.to_string(),
                remote_path: args
                    .get("remote_path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                bandwidth_limit: args
                    .get("bandwidth_limit")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                auto_upload_converted: false,
                verify_checksum: args
                    .get("verify_checksum")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let remote = run_rclone_upload(rclone, Path::new(local_str), &cfg, cancel, |_| {})
                .map_err(|e| e.to_string())?;
            Ok(json!({ "status": "done", "destination": remote }))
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
        let settings = AppSettings::default();
        let binaries = MediaBinaries::discover();

        // 1. initialize
        let init_resp = handle_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            &settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "aagedal-media-converter-mcp");

        // 2. tools/list
        let list_resp = handle_request(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            &settings,
            &binaries,
        )
        .unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 10);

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
    }
}

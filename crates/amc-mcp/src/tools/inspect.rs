use crate::jobs::mcp_jobs;
use crate::policy::{is_agent_exposed_preset, normalize_policy_path};
use amc_core::{
    AppSettings, CardGroupingMode, EncodeHistoryStore, ExportPreset, ScreenshotAlphaHandling,
    ScreenshotFormat, ScreenshotSettings, TrimPlan, parse_ivf_header_file, propose_card_groups,
    scan_ivf_frame_records,
};
use amc_media::{
    CancelFlag, CompletedOutputLedger, MediaBinaries, capture_frame_screenshot,
    cleanup_old_outputs_with_ledger, find_local_wav2vec2_model, inspect_mxf,
    list_tesseract_languages, probe_card_entries, probe_ffmpeg_capabilities, probe_file,
    probe_file_native, probe_file_with_bmx, probe_keyframes, rewrap_mxf_in_place, scan_camera_card,
    transwrap_mxf,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn probe_media_with_bmx_fallback(
    binaries: &MediaBinaries,
    path: &Path,
) -> Result<amc_core::MediaMetadata, String> {
    if let Some(ffprobe) = binaries.ffprobe.as_deref() {
        probe_file_with_bmx(ffprobe, binaries.mxf2raw.as_deref(), path)
            .or_else(|_| probe_file_native(path))
            .map_err(|e| e.to_string())
    } else {
        probe_file_native(path).map_err(|e| e.to_string())
    }
}

pub(crate) fn handle_list_presets(args: &Value, settings: &AppSettings) -> Result<Value, String> {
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

pub(crate) fn handle_check_binaries(
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let ff_caps = binaries.ffmpeg.as_deref().map(probe_ffmpeg_capabilities);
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

pub(crate) fn handle_diagnose_tools(
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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

pub(crate) fn handle_inspect_mxf(args: &Value, binaries: &MediaBinaries) -> Result<Value, String> {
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

pub(crate) fn handle_rewrap_mxf(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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
        let out_path = Path::new(out_str);
        if clip_type == "avid" {
            let derived = out_path.with_extension("avid_opatom");
            crate::policy::ensure_mcp_write_target_allowed(&derived, settings)?;
        }
        transwrap_mxf(
            bmx_exe,
            Path::new(input_str),
            out_path,
            clip_type,
            tc,
            clip_name,
            cancel,
            |_| {},
        )
    } else {
        let in_path = Path::new(input_str);
        if clip_type == "avid" {
            let derived = in_path.with_extension("avid_opatom");
            crate::policy::ensure_mcp_write_target_allowed(&derived, settings)?;
        }
        rewrap_mxf_in_place(
            bmx_exe,
            in_path,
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

pub(crate) fn handle_probe_media(args: &Value, binaries: &MediaBinaries) -> Result<Value, String> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `path`")?;
    let meta = probe_media_with_bmx_fallback(binaries, Path::new(path))?;
    serde_json::to_value(meta).map_err(|e| e.to_string())
}

pub(crate) fn handle_inspect_native_metadata(args: &Value) -> Result<Value, String> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `path`")?;
    let parsed = amc_metadata::probe_path(Path::new(path)).map_err(|e| e.to_string())?;
    serde_json::to_value(parsed).map_err(|e| e.to_string())
}

pub(crate) fn handle_write_mp4_xmp(args: &Value) -> Result<Value, String> {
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

pub(crate) fn handle_compare_media_metadata(
    args: &Value,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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
    let meta_a = probe_media_with_bmx_fallback(binaries, path_a).map_err(|e| format!("path_a: {e}"))?;
    let meta_b = probe_media_with_bmx_fallback(binaries, path_b).map_err(|e| format!("path_b: {e}"))?;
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

pub(crate) fn handle_inspect_mxf_essence(args: &Value) -> Result<Value, String> {
    let input = args
        .get("input")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `input`")?;
    let info = amc_core::inspect_mxf_essence(Path::new(input)).map_err(|e| e.to_string())?;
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

pub(crate) fn handle_inspect_ivf(args: &Value) -> Result<Value, String> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `path`")?;
    let p = Path::new(path);
    let header = parse_ivf_header_file(p).ok_or_else(|| format!("Not a valid IVF file: {path}"))?;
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

pub(crate) fn handle_list_keyframes(
    args: &Value,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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

pub(crate) fn handle_capture_screenshot(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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
    crate::policy::ensure_mcp_write_target_allowed(&output_dir, settings)?;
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

pub(crate) fn handle_scan_camera_card(
    args: &Value,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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

pub(crate) fn handle_get_settings(settings: &AppSettings) -> Result<Value, String> {
    let mut safe = settings.clone();
    safe.rclone.strip_secrets();
    serde_json::to_value(&safe).map_err(|e| e.to_string())
}

pub(crate) fn handle_get_encode_history(args: &Value) -> Result<Value, String> {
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

pub(crate) fn handle_cleanup_old_outputs(
    args: &Value,
    settings: &AppSettings,
) -> Result<Value, String> {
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

pub(crate) fn handle_cleanup_preview_cache(args: &Value) -> Result<Value, String> {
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

pub(crate) fn handle_get_app_status(
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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

pub(crate) fn handle_list_media(args: &Value, settings: &AppSettings) -> Result<Value, String> {
    let recursive = args
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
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

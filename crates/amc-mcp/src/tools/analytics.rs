use crate::params::parse_loudness_target;
use amc_core::{
    LoudnessConfig, LoudnessTarget, MarkerExportFormat, MergeTransition, TimelineMarker,
    export_timeline_markers, suggest_non_silent_trim,
};
use amc_media::{
    CancelFlag, MediaBinaries, QualityMetricsSelection, analyze_audio_peaks, analyze_audio_phase,
    analyze_bitrate, analyze_loudness, detect_silence, detect_video_events,
    measure_video_quality_with_selection, probe_file,
};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn handle_analyze_loudness(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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
                format!(
                    "Unknown loudness target `{raw}` (expected ebu_r128, atsc_a85, streaming, or podcast)"
                )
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

pub(crate) fn handle_detect_silence(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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

pub(crate) fn handle_measure_video_quality(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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

pub(crate) fn handle_analyze_bitrate(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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
    let report =
        analyze_bitrate(ffprobe, Path::new(path), bucket, cancel).map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

pub(crate) fn handle_analyze_audio_peaks(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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

pub(crate) fn handle_analyze_audio_phase(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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
    let report =
        analyze_audio_phase(ffmpeg, Path::new(path), thresh, cancel).map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

pub(crate) fn handle_detect_video_events(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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
    let report = detect_video_events(ffmpeg, Path::new(path), black_d, freeze_d, sc_t, cancel)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

pub(crate) fn handle_export_markers(args: &Value) -> Result<Value, String> {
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

use crate::convert::record_mcp_completed_output;
use crate::params::parse_preset;
use crate::policy::is_agent_exposed_preset;
use amc_core::{
    AppSettings, ExportPreset, MergeClip, MergeMode, MergePlan, MergeResolution, MergeTransition,
    NativeWaveformRenderConfig, Rgb, TrimPlan, WaveformColor, WaveformStyle, parse_imf_package,
    validate_dcp_directory,
};
use amc_media::{
    CancelFlag, MediaBinaries, MergeRunOptions, probe_file, render_native_waveform_video,
    run_conformance_merge_with_options, run_merge_with_options,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn parse_merge_inputs(
    args: &Value,
    tool_name: &str,
    binaries: &MediaBinaries,
) -> Result<Vec<MergeClip>, String> {
    let inputs = args
        .get("inputs")
        .and_then(Value::as_array)
        .ok_or("Missing array `inputs`")?;
    if inputs.len() < 2 {
        return Err(format!("`{tool_name}` requires at least 2 input paths"));
    }
    let mut clips = Vec::with_capacity(inputs.len());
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
            return Err(
                "Each input must be a string path or `{ path, trim_start?, trim_end? }` object"
                    .into(),
            );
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
    Ok(clips)
}

fn parse_agent_merge_preset(args: &Value, settings: &AppSettings) -> Result<ExportPreset, String> {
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
    Ok(preset)
}

fn default_merge_run_options(settings: &AppSettings) -> MergeRunOptions {
    MergeRunOptions {
        native_mxf_trimmed_merge: settings.native_mxf_trimmed_merge,
        export_stitch_markers: settings.export_stitch_markers,
        ignore_stitch_timecode_trim_offset: settings.ignore_stitch_timecode_trim_offset,
        markers: Vec::new(),
        // Headless runs never replace chapters the sources already contain.
        replace_existing_chapters: false,
    }
}

pub(crate) fn handle_validate_dcp(args: &Value) -> Result<Value, String> {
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

pub(crate) fn handle_inspect_imf(args: &Value) -> Result<Value, String> {
    let dir = args
        .get("directory")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `directory`")?;
    let summary = parse_imf_package(Path::new(dir))?;
    serde_json::to_value(summary).map_err(|e| e.to_string())
}

pub(crate) fn handle_validate_imf(args: &Value) -> Result<Value, String> {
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

pub(crate) fn handle_merge_clips(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let clips = parse_merge_inputs(args, "merge_clips", binaries)?;
    let out_str = args
        .get("output_path")
        .and_then(Value::as_str)
        .ok_or("Missing `output_path`")?;
    let ffmpeg = binaries
        .ffmpeg
        .as_deref()
        .ok_or("ffmpeg binary not found")?;

    let mode = match args.get("mode").and_then(Value::as_str) {
        None | Some("reencode") => MergeMode::Reencode,
        Some("stream_copy") => MergeMode::StreamCopy,
        Some(other) => {
            return Err(format!(
                "Unknown mode `{other}` (expected reencode or stream_copy)"
            ));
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
    let preset = parse_agent_merge_preset(args, settings)?;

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
    let merge_opts = default_merge_run_options(settings);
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

pub(crate) fn handle_analyze_merge_conformance(
    args: &Value,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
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
            Uuid::new_v4(),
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

pub(crate) fn handle_conformance_merge_clips(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let clips = parse_merge_inputs(args, "conformance_merge_clips", binaries)?;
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
    let preset = parse_agent_merge_preset(args, settings)?;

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
    let merge_opts = default_merge_run_options(settings);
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

pub(crate) fn handle_render_waveform_video(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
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

use crate::jobs::{
    MAX_CONCURRENT_MCP_JOBS, McpJobRecord, McpJobState, mcp_jobs, mcp_jobs_path,
    prune_finished_mcp_jobs, save_persisted_mcp_jobs, server_shutdown_flag,
};
use amc_core::agent_jobs::{agent_job_cancel_requested, clear_agent_job_cancel};
use crate::params::{
    apply_preset_option_overrides, mcp_fps_label, parse_audio_routing, parse_crop_aspect,
    parse_loudness_target, parse_media_adjustments, parse_preset, parse_subtitle_attachment,
    parse_subtitle_routing, validate_container_for_preset,
};
use crate::policy::{
    effective_mcp_default_preset, ensure_mcp_write_target_allowed, is_agent_exposed_preset,
    resolve_mcp_output_dir,
};
use amc_core::{
    AppSettings, AudioRoutingConfig, Av2SourceGeometry, Av2TrimPlan, CropRect, EncodeOutcome,
    ExportPreset, FfmpegCommand, FfmpegProgress, LoudnessConfig, LoudnessMeasurement,
    McaChannelDefaults, MediaAdjustments, MediaMetadata, MetadataEdits, MetadataSidecarFormat,
    PackageMetadataSettings, PresetOptions, StreamCopyEndCut, SubtitleAttachment,
    SubtitleRoutingConfig, TrimPlan, now_utc_secs, resolve_output_path_with_processing,
    sidecar_path_for,
};
use amc_media::{
    CancelFlag, ConversionExecTools, ConversionJob, ConversionJobError, ConversionJobOutcome,
    MediaBinaries, StandaloneHistoryRecord, av2_source_geometry_from_metadata, build_dcp_config,
    build_imf_config, check_conversion_preflight, execute_conversion_job,
    record_standalone_encode_outcome, write_metadata_sidecar_if_enabled,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

pub(crate) fn record_mcp_completed_output(
    input_path: &Path,
    output_path: &Path,
    preset_name: &str,
    media_duration_secs: Option<f64>,
    encode_duration_secs: f64,
    record_history: bool,
    history_retention_days: u32,
) {
    record_standalone_encode_outcome(StandaloneHistoryRecord {
        input_path,
        output_path: Some(output_path),
        preset_name,
        outcome: EncodeOutcome::Succeeded,
        media_duration_secs,
        encode_duration_secs,
        error_message: None,
        record_history,
        history_retention_days,
    });
}

/// Parsed, validated conversion request shared across `plan_conversion`, `convert_media`, and
/// `submit_conversion` so planning, synchronous execution, and background jobs stay strictly in
/// parity.
pub(crate) struct ConversionRequest {
    pub(crate) input_path: PathBuf,
    pub(crate) preset: ExportPreset,
    pub(crate) options: PresetOptions,
    pub(crate) out_dir: PathBuf,
    pub(crate) output_path: PathBuf,
    pub(crate) effective_target: PathBuf,
    pub(crate) meta: Option<MediaMetadata>,
    pub(crate) dims: Option<(u32, u32)>,
    pub(crate) duration: Option<f64>,
    pub(crate) has_audio: bool,
    pub(crate) trim: TrimPlan,
    pub(crate) crop: Option<CropRect>,
    pub(crate) loudness: LoudnessConfig,
    pub(crate) meta_edits: Option<MetadataEdits>,
    pub(crate) subtitle: Option<SubtitleAttachment>,
    pub(crate) audio_routing: Option<AudioRoutingConfig>,
    pub(crate) subtitle_routing: Option<SubtitleRoutingConfig>,
    pub(crate) adjustments: Option<MediaAdjustments>,
    pub(crate) keep_subtitles: bool,
    pub(crate) comment: Option<String>,
    pub(crate) title_arg: Option<String>,
    pub(crate) rating_label_arg: Option<String>,
    pub(crate) audio_language_arg: Option<String>,
    pub(crate) keep_intermediates_arg: Option<bool>,
}

impl ConversionRequest {
    pub(crate) fn parse(
        args: &Value,
        settings: &AppSettings,
        binaries: &MediaBinaries,
    ) -> Result<Self, String> {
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

        let meta =
            amc_media::probe_with_native_fallback(binaries.ffprobe.as_deref(), &input_path);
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
                format!(
                    "Unknown crop_aspect `{raw_asp}` (expected 16:9, 9:16, 4:5, 1:1, 4:3, or 2.39:1)"
                )
            })?;
            let (w, h) = dims
                .ok_or("Cannot compute crop_aspect: failed to probe source video dimensions")?;
            CropRect::centered_for_aspect(w, h, asp)
        } else {
            None
        };

        let mut loudness = options.loudness.clone();
        if let Some(lt) = args.get("loudness_target").and_then(Value::as_str) {
            let parsed = parse_loudness_target(lt).ok_or_else(|| {
                format!(
                    "Unknown loudness_target `{lt}` (expected ebu_r128, atsc_a85, streaming, podcast, or off)"
                )
            })?;
            loudness = LoudnessConfig::for_target(parsed);
        }
        if let Some(tp) = args.get("two_pass_loudness").and_then(Value::as_bool) {
            loudness.two_pass = tp;
        }

        let comment = args
            .get("comment")
            .and_then(Value::as_str)
            .map(str::to_string);
        let meta_edits_val = MetadataEdits {
            title: args.get("title").and_then(Value::as_str).map(str::to_string),
            artist: args
                .get("artist")
                .and_then(Value::as_str)
                .map(str::to_string),
            comment: comment.clone(),
            timecode_override: args
                .get("timecode")
                .and_then(Value::as_str)
                .map(str::to_string),
            ..Default::default()
        };
        let meta_edits = (!meta_edits_val.is_empty()).then_some(meta_edits_val);

        let subtitle = parse_subtitle_attachment(args)?;
        let audio_routing = parse_audio_routing(args)?;
        let subtitle_routing = parse_subtitle_routing(args)?;
        let adjustments = parse_media_adjustments(args)?;
        if let Some(ref adj) = adjustments {
            adj.validate_for_preset(preset)?;
        }

        let keep_subtitles = args
            .get("keep_subtitles")
            .and_then(Value::as_bool)
            .unwrap_or(settings.keep_subtitles);
        let title_arg = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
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
        let effective_target = amc_media::effective_output_target(preset, &output_path);

        Ok(Self {
            input_path,
            preset,
            options,
            out_dir,
            output_path,
            effective_target,
            meta,
            dims,
            duration,
            has_audio,
            trim,
            crop,
            loudness,
            meta_edits,
            subtitle,
            audio_routing,
            subtitle_routing,
            adjustments,
            keep_subtitles,
            comment,
            title_arg,
            rating_label_arg,
            audio_language_arg,
            keep_intermediates_arg,
        })
    }

    fn validate_for_execution(
        &self,
        settings: &AppSettings,
        binaries: &MediaBinaries,
    ) -> Result<ConversionExecContext, String> {
        let ffmpeg = binaries
            .ffmpeg
            .clone()
            .ok_or("ffmpeg binary not found")?;
        if let Err(reason) = check_conversion_preflight(self.preset, &self.options, binaries) {
            return Err(format!("Preflight check failed: {reason}"));
        }
        ensure_mcp_write_target_allowed(&self.output_path, settings)?;
        ensure_mcp_write_target_allowed(&self.effective_target, settings)?;
        if settings.post_conversion.generate_metadata_sidecar {
            let sc_check = sidecar_path_for(
                &self.effective_target,
                settings.post_conversion.sidecar_format,
            );
            ensure_mcp_write_target_allowed(&sc_check, settings)?;
        }
        Ok(ConversionExecContext {
            ffmpeg,
            avmenc: binaries.avmenc.clone(),
            bmxtranswrap: binaries.bmxtranswrap.clone(),
            package_metadata: settings.package_metadata.clone(),
            mca_defaults: settings.avc_intra_mca_defaults.clone(),
            generate_metadata_sidecar: settings.post_conversion.generate_metadata_sidecar,
            sidecar_format: settings.post_conversion.sidecar_format,
            record_encode_history: settings.post_conversion.record_encode_history,
            history_retention_days: settings.history_retention_days,
        })
    }

    fn pipeline_name(&self) -> &'static str {
        match self.preset {
            ExportPreset::Av2 => "av2_avmenc",
            ExportPreset::WaveformVideo if self.options.waveform_style.is_native() => {
                "native_waveform"
            }
            ExportPreset::Dcp => "dcp_package",
            ExportPreset::Imf => "imf_package",
            ExportPreset::ImageSequence => "image_sequence",
            _ => "ffmpeg",
        }
    }

    fn preset_display_name(&self) -> String {
        self.preset.resolved_display_name(&self.options)
    }

    fn av2_geometry(&self) -> Av2SourceGeometry {
        av2_source_geometry_from_metadata(self.meta.as_ref(), self.dims, self.duration)
    }

    fn av2_trim(&self) -> Av2TrimPlan {
        Av2TrimPlan {
            start: self.trim.start.unwrap_or(0.0),
            end: self.trim.end,
        }
    }

    fn to_conversion_job(&self, package_metadata: &PackageMetadataSettings) -> ConversionJob {
        let is_audio_only = self
            .meta
            .as_ref()
            .is_some_and(|m| m.video_streams.is_empty() && !m.audio_streams.is_empty());
        let dcp_config = (self.preset == ExportPreset::Dcp).then(|| {
            let mut cfg = build_dcp_config(&self.options, package_metadata, None, &self.input_path);
            if let Some(t) = &self.title_arg {
                cfg.content_title = t.clone();
            }
            if let Some(r) = &self.rating_label_arg {
                cfg.rating_label = r.clone();
            }
            if let Some(l) = &self.audio_language_arg {
                cfg.audio_language = l.clone();
            }
            if let Some(k) = self.keep_intermediates_arg {
                cfg.keep_intermediate_files = k;
            }
            cfg
        });
        let imf_config = (self.preset == ExportPreset::Imf).then(|| {
            let mut cfg = build_imf_config(&self.options, package_metadata, None, &self.input_path);
            if let Some(t) = &self.title_arg {
                cfg.content_title = t.clone();
            }
            if let Some(l) = &self.audio_language_arg {
                cfg.audio_language = l.clone();
            }
            if let Some(k) = self.keep_intermediates_arg {
                cfg.keep_intermediate_files = k;
            }
            cfg
        });
        ConversionJob {
            input_path: self.input_path.clone(),
            output_path: self.output_path.clone(),
            preset: self.preset,
            options: self.options.clone(),
            trim: self.trim.clone(),
            crop: self.crop.clone(),
            adjustments: self.adjustments.clone(),
            audio_routing: self.audio_routing.clone(),
            subtitle_routing: self.subtitle_routing.clone(),
            loudness: self.loudness.clone(),
            metadata_edits: self.meta_edits.clone(),
            comment: self.comment.clone(),
            subtitle: self.subtitle.clone(),
            image_sequence: None,
            keep_subtitles: self.keep_subtitles,
            source_metadata: self.meta.clone(),
            source_url: None,
            dims: self.dims,
            duration: self.duration,
            has_audio: self.has_audio,
            audio_waveform_av2: is_audio_only,
            waveform_background_image: None,
            dcp_config,
            imf_config,
            recursive_generations: None,
        }
    }

    fn build_ffmpeg_command(
        &self,
        measured: Option<&LoudnessMeasurement>,
        stream_copy_end_cut: Option<StreamCopyEndCut>,
    ) -> Result<FfmpegCommand, String> {
        self.to_conversion_job(&PackageMetadataSettings::default())
            .build_ffmpeg_command(measured, stream_copy_end_cut)
            .map_err(|e| e.to_string())
    }
}

struct ConversionExecContext {
    ffmpeg: PathBuf,
    avmenc: Option<PathBuf>,
    bmxtranswrap: Option<PathBuf>,
    package_metadata: PackageMetadataSettings,
    mca_defaults: McaChannelDefaults,
    generate_metadata_sidecar: bool,
    sidecar_format: MetadataSidecarFormat,
    record_encode_history: bool,
    history_retention_days: u32,
}

type ConversionRunError = ConversionJobError;
type ConversionExecutionOutcome = ConversionJobOutcome;

fn execute_conversion(
    req: &ConversionRequest,
    ctx: &ConversionExecContext,
    cancel: CancelFlag,
    on_progress: impl FnMut(FfmpegProgress),
) -> Result<ConversionExecutionOutcome, ConversionRunError> {
    let job = req.to_conversion_job(&ctx.package_metadata);
    let tools = ConversionExecTools {
        ffmpeg: ctx.ffmpeg.clone(),
        avmenc: ctx.avmenc.clone(),
        bmxtranswrap: ctx.bmxtranswrap.clone(),
        mca_defaults: Some(ctx.mca_defaults.clone()),
    };
    execute_conversion_job(&job, &tools, cancel, on_progress)
}

fn finalize_completed_output(
    req: &ConversionRequest,
    ctx: &ConversionExecContext,
    final_output: &Path,
    encode_duration_secs: f64,
) {
    let preset_display = req.preset_display_name();
    write_metadata_sidecar_if_enabled(
        ctx.generate_metadata_sidecar,
        ctx.sidecar_format,
        &req.input_path,
        final_output,
        &preset_display,
        req.meta.as_ref(),
        req.comment.as_deref(),
    );
    record_mcp_completed_output(
        &req.input_path,
        final_output,
        &preset_display,
        req.duration,
        encode_duration_secs,
        ctx.record_encode_history,
        ctx.history_retention_days,
    );
}

pub(crate) fn handle_plan_conversion(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let req = ConversionRequest::parse(args, settings, binaries)?;
    let preflight_error = check_conversion_preflight(req.preset, &req.options, binaries).err();
    let pipeline = req.pipeline_name();
    let effective_dur = req
        .adjustments
        .as_ref()
        .and_then(|a| a.adjusted_duration(req.trim.effective_duration(req.duration)))
        .or_else(|| req.trim.effective_duration(req.duration));
    let ffmpeg_bin = binaries
        .ffmpeg
        .as_deref()
        .and_then(|p| p.to_str())
        .unwrap_or("ffmpeg");

    if req.preset == ExportPreset::Av2 {
        let geom = req.av2_geometry();
        let av2_trim = req.av2_trim();
        let av2_cmd = amc_core::build_av2_command(
            &req.input_path,
            &req.effective_target,
            &geom,
            av2_trim,
            req.crop.as_ref(),
            &req.options.av2,
        )
        .map_err(|e| e.to_string())?;
        let av2_seg_count = amc_core::build_av2_segment_plan(
            &req.input_path,
            req.out_dir.as_path(),
            &geom,
            av2_trim,
            req.crop.as_ref(),
            &req.options.av2,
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
            "input_path": req.input_path.display().to_string(),
            "output_dir": req.out_dir.display().to_string(),
            "output_path": req.effective_target.display().to_string(),
            "preset": format!("{:?}", req.preset),
            "preset_display_name": req.preset_display_name(),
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
            "input_path": req.input_path.display().to_string(),
            "output_dir": req.out_dir.display().to_string(),
            "output_path": req.effective_target.display().to_string(),
            "preset": format!("{:?}", req.preset),
            "preset_display_name": req.preset_display_name(),
            "pipeline": pipeline,
            "multi_stage": true,
            "effective_duration_secs": effective_dur,
            "preflight_ok": preflight_error.is_none(),
            "preflight_error": preflight_error,
        }));
    }

    let cmd = req.build_ffmpeg_command(None, None)?;
    Ok(json!({
        "input_path": req.input_path.display().to_string(),
        "output_dir": req.out_dir.display().to_string(),
        "output_path": req.effective_target.display().to_string(),
        "preset": format!("{:?}", req.preset),
        "preset_display_name": req.preset_display_name(),
        "pipeline": pipeline,
        "effective_duration_secs": cmd.effective_duration,
        "preflight_ok": preflight_error.is_none(),
        "preflight_error": preflight_error,
        "ffmpeg_args": cmd.args,
        "shell_command": cmd.to_shell_string(ffmpeg_bin),
    }))
}

pub(crate) fn handle_convert_media(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let req = ConversionRequest::parse(args, settings, binaries)?;
    let ctx = req.validate_for_execution(settings, binaries)?;

    // Registered like a submitted job so the app's queue shows it while it runs.
    let (job_id, _) = register_job(&req, cancel.clone(), false)?;
    run_registered_job(job_id, &req, &ctx, cancel);
    let record = mcp_jobs()
        .lock()
        .map_err(|_| "Job registry lock poisoned".to_string())?
        .get(&job_id)
        .cloned()
        .ok_or("Conversion job record disappeared")?;
    match record.state {
        McpJobState::Done => {}
        McpJobState::Failed => {
            return Err(record.error.unwrap_or_else(|| "Conversion failed".into()));
        }
        _ => return Err("Conversion cancelled".into()),
    }

    let out_str = record.output_path.display().to_string();
    let mut resp = json!({
        "status": "done",
        "output_path": out_str,
        "preset": format!("{:?}", req.preset),
    });
    match req.preset {
        ExportPreset::Dcp | ExportPreset::Imf => {
            resp["package_dir"] = json!(out_str);
        }
        ExportPreset::ImageSequence => {
            resp["sequence_dir"] = json!(out_str);
        }
        _ => {}
    }
    if !record.warnings.is_empty() {
        resp["warnings"] = json!(record.warnings);
    }
    Ok(resp)
}

pub(crate) fn handle_submit_conversion(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let req = ConversionRequest::parse(args, settings, binaries)?;
    let ctx = req.validate_for_execution(settings, binaries)?;

    let job_cancel = Arc::new(AtomicBool::new(false));
    let (job_id, initial_json) = register_job(&req, job_cancel.clone(), true)?;
    std::thread::spawn(move || run_registered_job(job_id, &req, &ctx, job_cancel));
    Ok(initial_json)
}

/// Adds a queued job to the registry and `mcp_jobs.json`. Background jobs are limited to
/// `MAX_CONCURRENT_MCP_JOBS` per server.
fn register_job(
    req: &ConversionRequest,
    cancel: CancelFlag,
    background: bool,
) -> Result<(Uuid, Value), String> {
    let job_id = Uuid::new_v4();
    let record = McpJobRecord {
        id: job_id,
        owner_pid: std::process::id(),
        input_path: req.input_path.clone(),
        output_path: req.effective_target.clone(),
        preset: format!("{:?}", req.preset),
        state: McpJobState::Queued,
        progress: 0.0,
        speed: None,
        eta: None,
        warnings: Vec::new(),
        error: None,
        created_at_utc: now_utc_secs(),
        finished_at_utc: None,
        cancel_flag: cancel,
        background,
    };
    let initial_json = record.to_json();
    let mut guard = mcp_jobs()
        .lock()
        .map_err(|_| "Job registry lock poisoned".to_string())?;
    if server_shutdown_flag().load(Ordering::Acquire) {
        return Err("Server is shutting down; cannot submit new conversion jobs.".into());
    }
    if background {
        let my_pid = std::process::id();
        let active_count = guard
            .values()
            .filter(|r| r.owner_pid == my_pid && r.background && r.state.is_active())
            .count();
        if active_count >= MAX_CONCURRENT_MCP_JOBS {
            return Err(format!(
                "Too many concurrent jobs ({active_count}/{MAX_CONCURRENT_MCP_JOBS}). Wait for or cancel an active job before submitting another."
            ));
        }
    }
    guard.insert(job_id, record);
    prune_finished_mcp_jobs(&mut guard);
    save_persisted_mcp_jobs(&guard);
    Ok((job_id, initial_json))
}

/// Publishes a running job's progress about once a second and turns a cancel request from the
/// app (`mcp_job_cancels/<id>`) into a cancellation, until `done` is set.
fn watch_registered_job(job_id: Uuid, job_cancel: CancelFlag, done: Arc<AtomicBool>) {
    let jobs_file = mcp_jobs_path();
    let mut saved_progress = 0.0;
    let mut last_save = std::time::Instant::now();
    while !done.load(Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let cancel_requested = jobs_file
            .as_deref()
            .is_some_and(|file| agent_job_cancel_requested(file, job_id));
        let Ok(mut guard) = mcp_jobs().lock() else {
            return;
        };
        if done.load(Ordering::Acquire) {
            return;
        }
        let Some(rec) = guard.get_mut(&job_id) else {
            return;
        };
        let mut changed = false;
        if cancel_requested && matches!(rec.state, McpJobState::Queued | McpJobState::Running) {
            job_cancel.store(true, Ordering::Release);
            rec.state = McpJobState::Cancelling;
            changed = true;
        }
        if rec.progress != saved_progress && last_save.elapsed().as_secs_f64() >= 1.0 {
            saved_progress = rec.progress;
            changed = true;
        }
        if changed {
            last_save = std::time::Instant::now();
            save_persisted_mcp_jobs(&guard);
        }
    }
}

/// Runs a registered job to its end state.
fn run_registered_job(
    job_id: Uuid,
    req: &ConversionRequest,
    ctx: &ConversionExecContext,
    job_cancel: CancelFlag,
) {
    let job_started = std::time::Instant::now();
    let finish_cancelled_early = || {
        if let Ok(mut guard) = mcp_jobs().lock()
            && let Some(rec) = guard.get_mut(&job_id)
        {
            rec.state = McpJobState::Cancelled;
            rec.finished_at_utc = Some(now_utc_secs());
            save_persisted_mcp_jobs(&guard);
        }
    };
    if job_cancel.load(Ordering::Acquire) {
        finish_cancelled_early();
        return;
    }
    if let Ok(mut guard) = mcp_jobs().lock()
        && let Some(rec) = guard.get_mut(&job_id)
        && rec.state == McpJobState::Queued
    {
        rec.state = McpJobState::Running;
        save_persisted_mcp_jobs(&guard);
    }

    let done = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (job_cancel, done) = (job_cancel.clone(), done.clone());
        std::thread::spawn(move || watch_registered_job(job_id, job_cancel, done))
    };

    let update_progress = |p: FfmpegProgress| {
        if let Ok(mut guard) = mcp_jobs().lock()
            && let Some(rec) = guard.get_mut(&job_id)
        {
            rec.progress = p.fraction;
            rec.speed = p.speed_label();
            rec.eta = p.eta_label();
        }
    };

    let run_res = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_conversion(req, ctx, job_cancel.clone(), update_progress)
    })) {
        Ok(res) => res,
        Err(_) => Err(ConversionRunError::Failed(
            "Internal worker panic during conversion job".into(),
        )),
    };

    // Write metadata sidecar, completed-output ledger, and encode history BEFORE
    // publishing `McpJobState::Done`, so `wait_for_job` observes artifacts on disk
    // immediately and client EOF cannot terminate the worker mid-write.
    if let Ok(ref outcome) = run_res
        && !job_cancel.load(Ordering::Acquire)
    {
        finalize_completed_output(
            req,
            ctx,
            &outcome.output_path,
            job_started.elapsed().as_secs_f64(),
        );
    }

    done.store(true, Ordering::Release);
    let _ = watcher.join();
    if let Ok(mut guard) = mcp_jobs().lock()
        && let Some(rec) = guard.get_mut(&job_id)
    {
        rec.finished_at_utc = Some(now_utc_secs());
        let cancelled = rec.state == McpJobState::Cancelling
            || rec.state == McpJobState::Cancelled
            || job_cancel.load(Ordering::Acquire);
        if cancelled {
            rec.state = McpJobState::Cancelled;
            rec.eta = None;
        } else {
            match run_res {
                Ok(outcome) => {
                    rec.warnings = outcome.warnings;
                    rec.output_path = outcome.output_path;
                    rec.progress = 1.0;
                    rec.eta = None;
                    rec.state = McpJobState::Done;
                }
                Err(ConversionRunError::Cancelled) => {
                    rec.state = McpJobState::Cancelled;
                    rec.eta = None;
                }
                Err(ConversionRunError::Failed(err)) => {
                    rec.state = McpJobState::Failed;
                    rec.error = Some(err);
                    rec.eta = None;
                }
            }
        }
        save_persisted_mcp_jobs(&guard);
    }
    if let Some(file) = mcp_jobs_path() {
        clear_agent_job_cancel(&file, job_id);
    }
}

#[cfg(test)]
mod app_cancel_tests {
    use super::*;

    #[test]
    fn a_cancel_request_from_the_app_cancels_the_job() {
        let job_id = Uuid::new_v4();
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        mcp_jobs().lock().unwrap().insert(
            job_id,
            McpJobRecord {
                id: job_id,
                owner_pid: std::process::id(),
                input_path: "/in.mov".into(),
                output_path: "/out.mp4".into(),
                preset: "H264".into(),
                state: McpJobState::Running,
                progress: 0.25,
                speed: None,
                eta: None,
                warnings: Vec::new(),
                error: None,
                created_at_utc: now_utc_secs(),
                finished_at_utc: None,
                cancel_flag: cancel.clone(),
                background: true,
            },
        );
        let done = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (cancel, done) = (cancel.clone(), done.clone());
            std::thread::spawn(move || watch_registered_job(job_id, cancel, done))
        };
        let file = mcp_jobs_path().unwrap();
        amc_core::agent_jobs::request_agent_job_cancel(&file, job_id).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !cancel.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        done.store(true, Ordering::Release);
        watcher.join().unwrap();
        clear_agent_job_cancel(&file, job_id);

        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(
            mcp_jobs().lock().unwrap()[&job_id].state,
            McpJobState::Cancelling
        );
        let on_disk = amc_core::agent_jobs::load_agent_jobs(&file);
        let saved = on_disk.iter().find(|j| j.id == job_id).unwrap();
        assert_eq!(saved.state, "cancelling");
        assert_eq!(saved.progress, 0.25);
    }
}

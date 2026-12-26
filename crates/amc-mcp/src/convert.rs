use crate::jobs::{
    MAX_CONCURRENT_MCP_JOBS, McpJobRecord, McpJobState, mcp_jobs, prune_finished_mcp_jobs,
    save_persisted_mcp_jobs, server_shutdown_flag,
};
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
    AppSettings, AudioRoutingConfig, Av2SourceGeometry, Av2TrimPlan, CommandExtras, CropRect,
    DcpConfig, EncodeHistoryEntry, EncodeHistoryStore, EncodeOutcome, ExportPreset, FfmpegCommand,
    FfmpegCommandBuilder, FfmpegProgress, ImfConfig, LoudnessConfig, LoudnessMeasurement,
    MatroskaMetadata, McaChannelDefaults, MediaAdjustments, MediaMetadata, MetadataEdits,
    MetadataSidecarFormat, MxfWrapperMode, NativeWaveformRenderConfig, PackageMetadataSettings,
    PresetOptions, Rgb, StreamCopyEndCut, SubtitleAttachment, SubtitleRoutingConfig, TrimPlan,
    local_history_device_identity, now_utc_secs, renumber_mxf_mpeg2_first_gop,
    render_metadata_sidecar, resolve_output_path_with_processing, sidecar_path_for,
};
use amc_media::{
    CancelFlag, CompletedOutputLedger, MediaBinaries, analyze_loudness,
    apply_post_encode_mxf_processing_with_mca_defaults, check_conversion_preflight,
    probe_stream_copy_clean_end_cut, render_native_waveform_video, run_av2_conversion,
    run_conversion, run_dcp_package, run_image_sequence_export_full, run_imf_package,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

fn mcp_record_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub(crate) fn record_mcp_completed_output(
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
        let pv = self.meta.as_ref().and_then(|m| m.primary_video());
        let (w, h) = self.dims.unwrap_or((1920, 1080));
        let (fps_num, fps_den) = pv
            .and_then(|v| v.frame_rate.as_ref())
            .map(|f| (f.numerator.max(1) as u32, f.denominator.max(1) as u32))
            .unwrap_or((30, 1));
        Av2SourceGeometry {
            width: w,
            height: h,
            bit_depth: pv.and_then(|v| v.bit_depth),
            fps_numerator: fps_num,
            fps_denominator: fps_den,
            duration_secs: self.duration,
        }
    }

    fn av2_trim(&self) -> Av2TrimPlan {
        Av2TrimPlan {
            start: self.trim.start.unwrap_or(0.0),
            end: self.trim.end,
        }
    }

    fn native_waveform_config(&self) -> NativeWaveformRenderConfig {
        let (w, h) = self.options.waveform_resolution.dimensions();
        let (fr, fg, fb) = self.options.effective_waveform_fg_rgb();
        let (br, bg, bb) = self.options.effective_waveform_bg_rgb();
        NativeWaveformRenderConfig {
            style: self.options.waveform_style,
            width: w,
            height: h,
            fps: self.options.waveform_fps.clamp(15, 60),
            band_count: self.options.waveform_bands.clamp(8, 128),
            normalize: self.options.waveform_normalize,
            foreground: Rgb::new(fr, fg, fb),
            foreground_gradient_end: self
                .options
                .effective_waveform_fg_gradient_rgb()
                .map(|(r, g, b)| Rgb::new(r, g, b)),
            background: Rgb::new(br, bg, bb),
            background_gradient_end: self
                .options
                .effective_waveform_bg_gradient_rgb()
                .map(|(r, g, b)| Rgb::new(r, g, b)),
            transparent_background: self.options.waveform_transparent,
            opacity: self.options.waveform_opacity.clamp(0.1, 1.0),
        }
    }

    fn build_ffmpeg_command(
        &self,
        measured: Option<&LoudnessMeasurement>,
        stream_copy_end_cut: Option<StreamCopyEndCut>,
    ) -> Result<FfmpegCommand, String> {
        let source_subtitle_codecs: Vec<String> = self
            .meta
            .as_ref()
            .map(|m| {
                m.subtitle_streams
                    .iter()
                    .filter_map(|s| s.codec.clone())
                    .collect()
            })
            .unwrap_or_default();
        FfmpegCommandBuilder::build_with_extras(
            &self.input_path,
            &self.output_path,
            self.preset,
            &self.options,
            &self.trim,
            &CommandExtras {
                crop: self.crop.as_ref(),
                adjustments: self.adjustments.as_ref(),
                audio_routing: self.audio_routing.as_ref(),
                subtitle_routing: self.subtitle_routing.as_ref(),
                loudness: Some(&self.loudness),
                loudness_measurement: measured,
                metadata_edits: self.meta_edits.as_ref(),
                comment: self.comment.as_deref(),
                subtitle: self.subtitle.as_ref(),
                image_sequence: None,
                keep_subtitles: self.keep_subtitles,
                source_attachment_count: self
                    .meta
                    .as_ref()
                    .map(|m| m.ffmpeg_attachment_stream_count())
                    .filter(|&n| n > 0),
                source_fps: self
                    .meta
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|f| f.as_f64()),
                stream_copy_end_cut,
                source_subtitle_codecs,
                source_metadata: self.meta.as_ref(),
                waveform_background_image: None,
            },
            self.dims,
            self.duration,
        )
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

enum ConversionRunError {
    Cancelled,
    Failed(String),
}

struct ConversionExecutionOutcome {
    output_path: PathBuf,
    warnings: Vec<String>,
}

fn execute_conversion(
    req: &ConversionRequest,
    ctx: &ConversionExecContext,
    cancel: CancelFlag,
    mut on_progress: impl FnMut(FfmpegProgress),
) -> Result<ConversionExecutionOutcome, ConversionRunError> {
    let mut warnings = Vec::new();
    match req.preset {
        ExportPreset::Av2 => {
            let avmenc = ctx.avmenc.as_deref().ok_or_else(|| {
                ConversionRunError::Failed(
                    "avmenc binary not found (install AVM or configure path in Settings → Tools)"
                        .to_string(),
                )
            })?;
            let geometry = req.av2_geometry();
            let mkv_meta = req.meta_edits.as_ref().map(|m| MatroskaMetadata {
                comment: m.comment.clone().or_else(|| req.comment.clone()),
                timecode: m.timecode_override.clone(),
                description: None,
                title: m.title.clone(),
                artist: m.artist.clone(),
                source_url: None,
            });
            match run_av2_conversion(
                &ctx.ffmpeg,
                avmenc,
                &req.input_path,
                &req.output_path,
                &geometry,
                req.av2_trim(),
                req.crop.as_ref(),
                &req.options.av2,
                mkv_meta.as_ref(),
                cancel,
                on_progress,
            ) {
                Ok(()) => Ok(ConversionExecutionOutcome {
                    output_path: req.output_path.clone(),
                    warnings,
                }),
                Err(amc_media::Av2RunError::Cancelled) => Err(ConversionRunError::Cancelled),
                Err(e) => Err(ConversionRunError::Failed(e.to_string())),
            }
        }
        ExportPreset::WaveformVideo if req.options.waveform_style.is_native() => {
            let wf_cfg = req.native_waveform_config();
            match render_native_waveform_video(
                &ctx.ffmpeg,
                &req.input_path,
                &req.output_path,
                &wf_cfg,
                &req.trim,
                cancel,
                on_progress,
            ) {
                Ok(()) => Ok(ConversionExecutionOutcome {
                    output_path: req.output_path.clone(),
                    warnings,
                }),
                Err(amc_media::WaveformError::Cancelled) => Err(ConversionRunError::Cancelled),
                Err(e) => Err(ConversionRunError::Failed(e.to_string())),
            }
        }
        ExportPreset::Dcp => {
            let resolved = ctx
                .package_metadata
                .resolve_dcp_metadata(None, &req.input_path);
            let cfg = DcpConfig {
                resolution: req.options.dcp_resolution,
                fps: req.options.dcp_fps,
                max_bitrate_mbps: req.options.dcp_max_bitrate_mbps,
                content_title: req
                    .title_arg
                    .clone()
                    .unwrap_or(resolved.content_title),
                content_kind: resolved.content_kind.as_str().to_string(),
                issuer: ctx.package_metadata.issuer.clone(),
                annotation: resolved.annotation,
                rating_label: req
                    .rating_label_arg
                    .clone()
                    .unwrap_or(resolved.rating_label),
                audio_language: req
                    .audio_language_arg
                    .clone()
                    .unwrap_or(resolved.audio_language),
                keep_intermediate_files: req
                    .keep_intermediates_arg
                    .unwrap_or(req.options.dcp_keep_intermediate_files),
            };
            match run_dcp_package(
                &ctx.ffmpeg,
                &req.input_path,
                &req.effective_target,
                &cfg,
                &req.trim,
                req.has_audio,
                req.duration,
                cancel,
                on_progress,
            ) {
                Ok(out) => Ok(ConversionExecutionOutcome {
                    output_path: out,
                    warnings,
                }),
                Err(amc_media::ConversionError::Cancelled) => Err(ConversionRunError::Cancelled),
                Err(e) => Err(ConversionRunError::Failed(e.to_string())),
            }
        }
        ExportPreset::Imf => {
            let resolved = ctx
                .package_metadata
                .resolve_imf_metadata(None, &req.input_path);
            let cfg = ImfConfig {
                profile: req.options.imf_profile,
                content_title: req
                    .title_arg
                    .clone()
                    .unwrap_or(resolved.content_title),
                content_kind: resolved.content_kind.as_str().to_string(),
                issuer: ctx.package_metadata.issuer.clone(),
                annotation: resolved.annotation,
                audio_language: req
                    .audio_language_arg
                    .clone()
                    .unwrap_or(resolved.audio_language),
                keep_intermediate_files: req
                    .keep_intermediates_arg
                    .unwrap_or(req.options.imf_keep_intermediate_files),
            };
            match run_imf_package(
                &ctx.ffmpeg,
                &req.input_path,
                &req.effective_target,
                &cfg,
                &req.trim,
                req.has_audio,
                req.duration,
                cancel,
                on_progress,
            ) {
                Ok(out) => Ok(ConversionExecutionOutcome {
                    output_path: out,
                    warnings,
                }),
                Err(amc_media::ConversionError::Cancelled) => Err(ConversionRunError::Cancelled),
                Err(e) => Err(ConversionRunError::Failed(e.to_string())),
            }
        }
        ExportPreset::ImageSequence => {
            match run_image_sequence_export_full(
                &ctx.ffmpeg,
                &req.input_path,
                &req.effective_target,
                req.options.image_sequence_format,
                req.options.image_sequence_jpeg_quality,
                req.options.image_sequence_padding,
                &req.trim,
                req.crop.as_ref(),
                req.adjustments.as_ref(),
                req.duration,
                cancel,
                on_progress,
            ) {
                Ok(out) => Ok(ConversionExecutionOutcome {
                    output_path: out,
                    warnings,
                }),
                Err(amc_media::ConversionError::Cancelled) => Err(ConversionRunError::Cancelled),
                Err(e) => Err(ConversionRunError::Failed(e.to_string())),
            }
        }
        _ => {
            let mute_all = req.audio_routing.as_ref().is_some_and(|r| r.mute_all);
            let measured = if req.loudness.is_enabled()
                && req.loudness.two_pass
                && amc_media::preset_supports_two_pass_loudness(req.preset, mute_all)
            {
                match analyze_loudness(
                    &ctx.ffmpeg,
                    &req.input_path,
                    &req.loudness,
                    Some(&req.trim),
                    cancel.clone(),
                ) {
                    Ok(m) => Some(m),
                    Err(amc_media::AnalyticsError::Cancelled) => {
                        return Err(ConversionRunError::Cancelled);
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
            if cancel.load(Ordering::Acquire) {
                return Err(ConversionRunError::Cancelled);
            }

            let stream_copy_end_cut = if req.preset == ExportPreset::StreamCopy
                && let Some(end) = req.trim.end
            {
                let req_end = end - req.trim.start.unwrap_or(0.0);
                if req_end.is_finite() && req_end > 0.0 {
                    let seek_args = req
                        .trim
                        .start
                        .map(|s| vec!["-ss".to_string(), format!("{s:.3}")])
                        .unwrap_or_default();
                    Some(probe_stream_copy_clean_end_cut(
                        &ctx.ffmpeg,
                        &req.input_path,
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

            let cmd = req
                .build_ffmpeg_command(measured.as_ref(), stream_copy_end_cut)
                .map_err(ConversionRunError::Failed)?;

            match run_conversion(&ctx.ffmpeg, &cmd, cancel.clone(), &mut on_progress) {
                Ok(()) => {}
                Err(amc_media::ConversionError::Cancelled) => {
                    return Err(ConversionRunError::Cancelled);
                }
                Err(e) => return Err(ConversionRunError::Failed(e.to_string())),
            }

            let mut final_output = req.output_path.clone();
            let is_mxf = final_output
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
            if is_mxf
                && req.preset == ExportPreset::StreamCopy
                && req.trim.start.is_some_and(|s| s > 0.0005)
            {
                let _ = renumber_mxf_mpeg2_first_gop(&final_output);
            }
            if is_mxf {
                let bmx_strict = req.options.mxf_wrapper != MxfWrapperMode::AutoBmx;
                let tc = req
                    .meta_edits
                    .as_ref()
                    .and_then(|e| e.timecode_override.as_deref());
                let clip_name = req.meta_edits.as_ref().and_then(|e| e.title.as_deref());
                match apply_post_encode_mxf_processing_with_mca_defaults(
                    Some(&ctx.ffmpeg),
                    ctx.bmxtranswrap.as_deref(),
                    req.preset,
                    &req.options,
                    &final_output,
                    req.meta.as_ref(),
                    req.audio_routing.as_ref(),
                    Some(&ctx.mca_defaults),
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
                        return Err(ConversionRunError::Cancelled);
                    }
                    Err(err) if bmx_strict => {
                        return Err(ConversionRunError::Failed(err.to_string()));
                    }
                    Err(err) => warnings.push(format!(
                        "Broadcast MXF post-processing failed ({err}); kept FFmpeg MXF output."
                    )),
                }
            }

            Ok(ConversionExecutionOutcome {
                output_path: final_output,
                warnings,
            })
        }
    }
}

fn finalize_completed_output(
    req: &ConversionRequest,
    ctx: &ConversionExecContext,
    final_output: &Path,
    encode_duration_secs: f64,
) {
    let preset_display = req.preset_display_name();
    if ctx.generate_metadata_sidecar {
        let sc_path = sidecar_path_for(final_output, ctx.sidecar_format);
        let content = render_metadata_sidecar(
            &req.input_path,
            final_output,
            &preset_display,
            req.meta.as_ref(),
            req.comment.as_deref(),
            ctx.sidecar_format,
        );
        let _ = std::fs::write(sc_path, content);
    }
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
    let started_at = std::time::Instant::now();

    let outcome = match execute_conversion(&req, &ctx, cancel, |_| {}) {
        Ok(o) => o,
        Err(ConversionRunError::Cancelled) => return Err("Conversion cancelled".into()),
        Err(ConversionRunError::Failed(msg)) => return Err(msg),
    };

    finalize_completed_output(
        &req,
        &ctx,
        &outcome.output_path,
        started_at.elapsed().as_secs_f64(),
    );

    let out_str = outcome.output_path.display().to_string();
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
    if !outcome.warnings.is_empty() {
        resp["warnings"] = json!(outcome.warnings);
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

    let job_id = Uuid::new_v4();
    let job_cancel = Arc::new(AtomicBool::new(false));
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
        let my_pid = std::process::id();
        let active_count = guard
            .values()
            .filter(|r| r.owner_pid == my_pid && r.state.is_active())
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
            execute_conversion(&req, &ctx, job_cancel.clone(), update_progress)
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
                &req,
                &ctx,
                &outcome.output_path,
                job_started.elapsed().as_secs_f64(),
            );
        }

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
    });

    Ok(initial_json)
}

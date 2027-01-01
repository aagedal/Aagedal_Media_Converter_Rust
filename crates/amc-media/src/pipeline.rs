//! Shared conversion planning, execution, outcome recording, and post-processing pipeline helpers
//! used by `amc-ui`, `amc-app` (`--headless`), and `amc-mcp` so queue UI jobs, headless CLI
//! batches, and agent/MCP jobs stay strictly in parity.

use crate::analytics::{AnalyticsError, analyze_loudness};
use crate::av2::{Av2RunError, run_av2_conversion};
use crate::bmx::rewrap_mxf_in_place_with_mca;
use crate::cinema::{run_dcp_package, run_image_sequence_export_full, run_imf_package};
use crate::converter::{
    CancelFlag, ConversionError, prepare_recursive_generation_dir,
    probe_stream_copy_clean_end_cut, recursive_generation_output_path, run_conversion,
};
use crate::probe::{probe_file, probe_file_native};
use crate::{CompletedOutputLedger, measure_dir_bytes};
use crate::waveform::{
    WaveformError, render_native_waveform_av2, render_native_waveform_video_with_background,
};
use amc_core::command::CommandBuildError;
use amc_core::{
    AudioRoutingConfig, AudioTrackMcaOverride, Av2SourceGeometry, Av2TrimPlan,
    CommandExtras, CropRect, DcpConfig, EncodeHistoryEntry, EncodeHistoryStore, EncodeOutcome,
    ExportPreset, FfmpegCommand, FfmpegCommandBuilder, FfmpegProgress, ImageSequenceImport,
    ImfConfig, LoudnessConfig, LoudnessMeasurement, MatroskaMetadata, McaChannelDefaults,
    McaInputStream, McaStandardSoundfield, MediaAdjustments, MediaMetadata, MetadataEdits,
    MetadataSidecarFormat, MxfWrapperMode, NativeWaveformRenderConfig, PackageMetadataSettings,
    PresetOptions, Rgb, StreamCopyEndCut, SubtitleAttachment, SubtitleRoutingConfig, TrimPlan,
    build_mca_labels_file_with_defaults, compute_mxf_temporal_offsets,
    local_history_device_identity, matte_sidecar_command, now_utc_secs, output_keeps_alpha,
    parse_framecrc_packets, pixel_format_has_alpha, unique_matte_sidecar_path,
    renumber_mxf_mpeg2_first_gop, render_metadata_sidecar, sidecar_path_for, validate_timecode,
    write_mxf_index_temporal_offsets,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

/// Returns `true` when `preset` produces a directory package (`DCP`, `IMF`, or `ImageSequence`)
/// rather than a single media file.
pub fn preset_is_directory_output(preset: ExportPreset) -> bool {
    matches!(
        preset,
        ExportPreset::Dcp | ExportPreset::Imf | ExportPreset::ImageSequence
    )
}

/// Converts a resolved output path from `resolve_output_path*` into the actual filesystem path
/// written on disk (directory without dummy extension for `Dcp`/`Imf`/`ImageSequence`, file path
/// otherwise).
pub fn effective_output_target(preset: ExportPreset, resolved_path: &Path) -> PathBuf {
    if preset_is_directory_output(preset) {
        resolved_path.with_extension("")
    } else {
        resolved_path.to_path_buf()
    }
}

/// Returns `true` when 2-pass EBU R128 loudness Pass-1 analysis should run for `preset`.
/// Centralizes the exact guard list so UI and MCP never run pointless Pass-1 analysis on
/// stream-copy, silent-video, or package presets.
pub fn preset_supports_two_pass_loudness(preset: ExportPreset, mute_all: bool) -> bool {
    !mute_all
        && !matches!(
            preset,
            ExportPreset::StreamCopy
                | ExportPreset::VideoLoop
                | ExportPreset::AnimatedStill
                | ExportPreset::WaveformVideo
                | ExportPreset::Av2
                | ExportPreset::ImageSequence
                | ExportPreset::Dcp
                | ExportPreset::Imf
        )
}

/// Builds a [`NativeWaveformRenderConfig`] from [`PresetOptions`], shared across UI, headless CLI,
/// and MCP so native waveform video parameters never drift between surfaces.
pub fn native_waveform_config_from_options(options: &PresetOptions) -> NativeWaveformRenderConfig {
    let (w, h) = options.waveform_dimensions();
    let (fr, fg, fb) = options.effective_waveform_fg_rgb();
    let (br, bg, bb) = options.effective_waveform_bg_rgb();
    NativeWaveformRenderConfig {
        style: options.waveform_style,
        width: w,
        height: h,
        fps: options.waveform_fps.clamp(15, 60),
        band_count: options.waveform_bands.clamp(8, 128),
        frequency_distribution: options.waveform_frequency_distribution,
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
    }
}

/// Builds an [`Av2SourceGeometry`] from probed metadata and fallback dimensions/duration,
/// shared across UI, headless CLI, and MCP.
pub fn av2_source_geometry_from_metadata(
    meta: Option<&MediaMetadata>,
    dims: Option<(u32, u32)>,
    duration_secs: Option<f64>,
) -> Av2SourceGeometry {
    let pv = meta.and_then(|m| m.primary_video());
    let (w, h) = dims.unwrap_or((1920, 1080));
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
        duration_secs,
    }
}

/// Probes `input` using `ffprobe` when available and automatically falls back to the pure-Rust
/// `amc-metadata` prober (`probe_file_native`) if `ffprobe` is absent or fails.
pub fn probe_with_native_fallback(
    ffprobe_path: Option<&Path>,
    input: &Path,
) -> Option<MediaMetadata> {
    if let Some(fp) = ffprobe_path
        && let Ok(meta) = probe_file(fp, input)
    {
        return Some(meta);
    }
    probe_file_native(input).ok()
}

/// Builds a temporary BBC `bmxtranswrap --track-mca-labels` text payload for any MXF output
/// based on source audio streams and optional `AudioRoutingConfig`.
pub fn build_mxf_mca_labels_for_output(
    output_path: &Path,
    source_meta: Option<&MediaMetadata>,
    audio_routing: Option<&AudioRoutingConfig>,
) -> Option<String> {
    build_mxf_mca_labels_for_output_with_defaults(output_path, source_meta, audio_routing, None)
}

/// Builds a temporary BBC `bmxtranswrap --track-mca-labels` text payload honoring per-track
/// soundfield/audio-element overrides and opt-in per-channel-count defaults.
pub fn build_mxf_mca_labels_for_output_with_defaults(
    output_path: &Path,
    source_meta: Option<&MediaMetadata>,
    audio_routing: Option<&AudioRoutingConfig>,
    mca_defaults: Option<&McaChannelDefaults>,
) -> Option<String> {
    let is_mxf = output_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
    if !is_mxf {
        return None;
    }

    let meta = source_meta?;
    let mut streams: Vec<McaInputStream> = Vec::new();
    if let Some(routing) = audio_routing.filter(|r| r.is_custom()) {
        if routing.mute_all {
            return None;
        }
        if routing.mixdown_to_stereo {
            streams.push(McaInputStream {
                channels: 2,
                channel_layout: Some("stereo".into()),
                explicit_soundfield: None,
                audio_element: None,
            });
        } else if let Some(op) = &routing.channel_operation {
            match op {
                amc_core::AudioChannelOperation::MergeToStereo(_)
                | amc_core::AudioChannelOperation::SwapChannels(_) => {
                    streams.push(McaInputStream {
                        channels: 2,
                        channel_layout: Some("stereo".into()),
                        explicit_soundfield: None,
                        audio_element: None,
                    });
                }
                amc_core::AudioChannelOperation::SplitToMono { .. } => {
                    for _ in 0..2 {
                        streams.push(McaInputStream {
                            channels: 1,
                            channel_layout: Some("mono".into()),
                            explicit_soundfield: None,
                            audio_element: None,
                        });
                    }
                }
                amc_core::AudioChannelOperation::ExtractChannel { .. } => {
                    streams.push(McaInputStream {
                        channels: 1,
                        channel_layout: Some("mono".into()),
                        explicit_soundfield: None,
                        audio_element: None,
                    });
                }
            }
        } else {
            for route in routing.enabled_tracks() {
                if let Some(src) = meta.audio_streams.get(route.source_audio_index) {
                    let ch = route
                        .downmix
                        .channel_count()
                        .or(src.channels)
                        .unwrap_or(0) as usize;
                    if ch > 0 {
                        let layout = match route.downmix.channel_count() {
                            Some(1) => Some("mono".to_string()),
                            Some(2) => Some("stereo".to_string()),
                            _ => src.channel_layout.clone(),
                        };
                        let explicit_soundfield = match route.mca_override {
                            AudioTrackMcaOverride::Auto => None,
                            AudioTrackMcaOverride::Mono => Some(McaStandardSoundfield::Mono),
                            AudioTrackMcaOverride::Stereo => Some(McaStandardSoundfield::Stereo),
                            AudioTrackMcaOverride::DualMono => Some(McaStandardSoundfield::DualMono),
                            AudioTrackMcaOverride::LtRt => Some(McaStandardSoundfield::LtRt),
                            AudioTrackMcaOverride::Surround51 => {
                                Some(McaStandardSoundfield::Surround51)
                            }
                            AudioTrackMcaOverride::Surround71 => {
                                Some(McaStandardSoundfield::Surround71)
                            }
                            AudioTrackMcaOverride::Clear => {
                                streams.push(McaInputStream {
                                    channels: ch,
                                    channel_layout: Some("none".into()),
                                    explicit_soundfield: None,
                                    audio_element: None,
                                });
                                continue;
                            }
                        };
                        streams.push(McaInputStream {
                            channels: ch,
                            channel_layout: layout,
                            explicit_soundfield,
                            audio_element: route.mca_audio_element,
                        });
                    }
                }
            }
        }
    } else {
        for src in &meta.audio_streams {
            let ch = src.channels.unwrap_or(0) as usize;
            if ch > 0 {
                streams.push(McaInputStream {
                    channels: ch,
                    channel_layout: src.channel_layout.clone(),
                    explicit_soundfield: None,
                    audio_element: None,
                });
            }
        }
    }

    let total_tracks: usize = streams.iter().map(|s| s.channels).sum();
    build_mca_labels_file_with_defaults(&streams, total_tracks, mca_defaults)
}

/// Runs post-encode broadcast MXF fixups (XDCAM MPEG-2 open-GOP first-GOP renumbering, MXF index
/// table temporal-offset patching, and optional BBC `bmxtranswrap` OP1a/RDD9/AS-11/Avid rewrap
/// with MCA audio labels). Returns any non-fatal warning message.
#[allow(clippy::too_many_arguments)]
pub fn apply_post_encode_mxf_processing<F>(
    ffmpeg_path: Option<&Path>,
    bmxtranswrap_path: Option<&Path>,
    preset: ExportPreset,
    options: &PresetOptions,
    output_path: &Path,
    source_meta: Option<&MediaMetadata>,
    audio_routing: Option<&AudioRoutingConfig>,
    timecode_override: Option<&str>,
    clip_title: Option<&str>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<MxfPostProcessResult, crate::bmx::BmxError>
where
    F: FnMut(f64),
{
    apply_post_encode_mxf_processing_with_mca_defaults(
        ffmpeg_path,
        bmxtranswrap_path,
        preset,
        options,
        output_path,
        source_meta,
        audio_routing,
        None,
        timecode_override,
        clip_title,
        cancel,
        on_progress,
    )
}

/// Outcome of broadcast MXF post-processing, including the final output path (which changes to
/// `<stem>.avid_opatom/` for Avid OP-Atom rewraps) and any non-fatal warning.
#[derive(Debug, Clone)]
pub struct MxfPostProcessResult {
    pub output_path: PathBuf,
    pub warning: Option<String>,
}

/// Same as [`apply_post_encode_mxf_processing`], additionally applying optional per-channel-count
/// default MCA labels from `AppSettings.avc_intra_mca_defaults` and returning the final output path.
#[allow(clippy::too_many_arguments)]
pub fn apply_post_encode_mxf_processing_with_mca_defaults<F>(
    ffmpeg_path: Option<&Path>,
    bmxtranswrap_path: Option<&Path>,
    preset: ExportPreset,
    options: &PresetOptions,
    output_path: &Path,
    source_meta: Option<&MediaMetadata>,
    audio_routing: Option<&AudioRoutingConfig>,
    mca_defaults: Option<&McaChannelDefaults>,
    timecode_override: Option<&str>,
    clip_title: Option<&str>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<MxfPostProcessResult, crate::bmx::BmxError>
where
    F: FnMut(f64),
{
    let unchanged = || MxfPostProcessResult {
        output_path: output_path.to_path_buf(),
        warning: None,
    };
    let is_mxf = output_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
    if !is_mxf || !output_path.is_file() {
        return Ok(unchanged());
    }

    // 1. XDCAM HD422 MPEG-2 open-GOP temporal reference renumbering + MXF IndexTable offsets
    if preset == ExportPreset::XdcamHd422 {
        let _ = renumber_mxf_mpeg2_first_gop(output_path);
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(crate::bmx::BmxError::Cancelled);
        }
        if let Some(ffmpeg) = ffmpeg_path
            && let Ok(mut child) = Command::new(ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-i",
                ])
                .arg(output_path)
                .args(["-map", "0:v:0", "-c", "copy", "-f", "framecrc", "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        {
            let stdout = child.stdout.take();
            let stdout_handle = std::thread::spawn(move || {
                let mut buf = String::new();
                if let Some(mut out) = stdout {
                    use std::io::Read as _;
                    let _ = out.read_to_string(&mut buf);
                }
                buf
            });
            let wait_res = crate::converter::wait_child_cancellable(&mut child, &cancel);
            let text = stdout_handle.join().unwrap_or_default();
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(crate::bmx::BmxError::Cancelled);
            }
            if wait_res.is_ok_and(|s| s.success())
                && let Some((_, packets)) = parse_framecrc_packets(&text)
            {
                let pts: Vec<i64> = packets.iter().map(|p| p.pts).collect();
                if let Some(offsets) = compute_mxf_temporal_offsets(&pts) {
                    let _ = write_mxf_index_temporal_offsets(output_path, &offsets);
                }
            }
        }
    }

    // 2. BBC `bmxtranswrap` broadcast rewrap (OP1a / RDD9 / AS-11 / Avid) with optional MCA labels
    let Some(bmx_type) = options.mxf_wrapper.bmx_type_for_preset(preset) else {
        return Ok(unchanged());
    };
    let Some(bmx_bin) = bmxtranswrap_path else {
        return Ok(MxfPostProcessResult {
            output_path: output_path.to_path_buf(),
            warning: Some(format!(
                "bmxtranswrap not found; kept FFmpeg OP1a MXF instead of {} rewrap",
                bmx_type
            )),
        });
    };

    let validated_tc = timecode_override
        .map(str::trim)
        .filter(|tc| validate_timecode(tc));
    let fallback_stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    let effective_clip_name = clip_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(fallback_stem.as_deref());

    let mca_labels = build_mxf_mca_labels_for_output_with_defaults(
        output_path,
        source_meta,
        audio_routing,
        mca_defaults,
    );

    // Try with MCA labels first; if bmxtranswrap rejects MCA labels on this track layout,
    // gracefully fall back to rewrapping without MCA labels while surfacing a warning.
    let mut on_progress = on_progress;
    match rewrap_mxf_in_place_with_mca(
        bmx_bin,
        output_path,
        bmx_type,
        validated_tc,
        effective_clip_name,
        mca_labels.as_deref(),
        cancel.clone(),
        &mut on_progress,
    ) {
        Ok(final_path) => Ok(MxfPostProcessResult {
            output_path: final_path,
            warning: None,
        }),
        Err(crate::bmx::BmxError::Cancelled) => Err(crate::bmx::BmxError::Cancelled),
        Err(first_err) if mca_labels.is_some() => {
            let final_path = rewrap_mxf_in_place_with_mca(
                bmx_bin,
                output_path,
                bmx_type,
                validated_tc,
                effective_clip_name,
                None,
                cancel,
                &mut on_progress,
            )?;
            Ok(MxfPostProcessResult {
                output_path: final_path,
                warning: Some(format!(
                    "BMX rewrap succeeded without MCA labels ({first_err})"
                )),
            })
        }
        Err(err) => Err(err),
    }
}

/// Tool binary paths and broadcast defaults required to execute a [`ConversionJob`].
#[derive(Debug, Clone)]
pub struct ConversionExecTools {
    pub ffmpeg: PathBuf,
    pub avmenc: Option<PathBuf>,
    pub bmxtranswrap: Option<PathBuf>,
    pub mca_defaults: Option<McaChannelDefaults>,
}

/// High-level execution stage emitted by [`execute_conversion_job_with_phase`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionPhase {
    LoudnessPass1,
    Encoding,
    MxfPostProcess,
}

/// Successful conversion result returned by [`execute_conversion_job`].
#[derive(Debug, Clone)]
pub struct ConversionJobOutcome {
    pub output_path: PathBuf,
    pub warnings: Vec<String>,
}

/// Failure or cancellation outcome returned by [`execute_conversion_job`].
#[derive(Debug, Clone, thiserror::Error)]
pub enum ConversionJobError {
    #[error("Conversion cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// Complete, host-agnostic conversion job shared by `amc-ui`, `amc-app` (`--headless`), and
/// `amc-mcp` so preset dispatch, 2-pass loudness, stream-copy end-cut probing, recursive
/// generations, and broadcast MXF post-processing behave identically everywhere.
#[derive(Debug, Clone)]
pub struct ConversionJob {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub preset: ExportPreset,
    pub options: PresetOptions,
    pub trim: TrimPlan,
    pub crop: Option<CropRect>,
    pub adjustments: Option<MediaAdjustments>,
    pub audio_routing: Option<AudioRoutingConfig>,
    pub subtitle_routing: Option<SubtitleRoutingConfig>,
    pub loudness: LoudnessConfig,
    pub metadata_edits: Option<MetadataEdits>,
    pub comment: Option<String>,
    pub subtitle: Option<SubtitleAttachment>,
    pub image_sequence: Option<ImageSequenceImport>,
    pub keep_subtitles: bool,
    pub source_metadata: Option<MediaMetadata>,
    pub source_url: Option<String>,
    pub dims: Option<(u32, u32)>,
    pub duration: Option<f64>,
    pub has_audio: bool,
    pub audio_waveform_av2: bool,
    pub waveform_background_image: Option<PathBuf>,
    pub dcp_config: Option<DcpConfig>,
    pub imf_config: Option<ImfConfig>,
    pub recursive_generations: Option<u32>,
}

impl ConversionJob {
    /// Actual output file or directory target written on disk.
    pub fn effective_target(&self) -> PathBuf {
        effective_output_target(self.preset, &self.output_path)
    }

    /// The matte sidecar pass for a source with alpha whose export drops it, when the preset
    /// asks for one (Swift `FFMPEGConverter`). Not for recursive encodes.
    fn matte_sidecar_command(
        &self,
        main: &FfmpegCommand,
        warnings: &mut Vec<String>,
    ) -> Option<FfmpegCommand> {
        let recursive = self
            .recursive_generations
            .is_some_and(|n| n >= 2 && self.preset.supports_recursive_encoding());
        let source_has_alpha = self
            .source_metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .is_some_and(|v| {
                v.has_alpha || v.pixel_format.as_deref().is_some_and(pixel_format_has_alpha)
            });
        if recursive
            || !self.options.exports_matte_sidecar_for(self.preset)
            || !source_has_alpha
            || output_keeps_alpha(&main.args)
        {
            return None;
        }
        let path = unique_matte_sidecar_path(&self.output_path, &self.input_path);
        let matte = matte_sidecar_command(main, &path);
        if matte.is_none() {
            warnings.push(
                "Matte sidecar skipped: the video is built by a filter graph.".to_string(),
            );
        }
        matte
    }

    /// Builds the FFmpeg command for non-package/non-AV2 presets using the exact shared
    /// [`CommandExtras`] mapping across UI, CLI, and MCP.
    pub fn build_ffmpeg_command(
        &self,
        measured_loudness: Option<&LoudnessMeasurement>,
        stream_copy_end_cut: Option<StreamCopyEndCut>,
    ) -> Result<FfmpegCommand, CommandBuildError> {
        let source_subtitle_codecs: Vec<String> = self
            .source_metadata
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
                loudness_measurement: measured_loudness,
                metadata_edits: self.metadata_edits.as_ref(),
                comment: self.comment.as_deref(),
                subtitle: self.subtitle.as_ref(),
                image_sequence: self.image_sequence.as_ref(),
                keep_subtitles: self.keep_subtitles,
                source_attachment_count: self
                    .source_metadata
                    .as_ref()
                    .map(|m| m.ffmpeg_attachment_stream_count())
                    .filter(|&n| n > 0),
                source_fps: self
                    .source_metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|f| f.as_f64()),
                stream_copy_end_cut,
                source_subtitle_codecs,
                source_metadata: self.source_metadata.as_ref(),
                waveform_background_image: self.waveform_background_image.as_deref(),
            },
            self.dims,
            self.duration,
        )
    }
}

/// Builds a [`DcpConfig`] from preset options, package defaults, and optional per-item/caller overrides.
pub fn build_dcp_config(
    options: &PresetOptions,
    pkg_meta: &PackageMetadataSettings,
    item_override: Option<&amc_core::DcpItemMetadata>,
    input_path: &Path,
) -> DcpConfig {
    let resolved = pkg_meta.resolve_dcp_metadata(item_override, input_path);
    DcpConfig {
        resolution: options.dcp_resolution,
        fps: options.dcp_fps,
        max_bitrate_mbps: options.dcp_max_bitrate_mbps,
        content_title: resolved.content_title,
        content_kind: resolved.content_kind.as_str().to_string(),
        issuer: pkg_meta.issuer.clone(),
        annotation: resolved.annotation,
        rating_label: resolved.rating_label,
        audio_language: resolved.audio_language,
        keep_intermediate_files: options.dcp_keep_intermediate_files,
        scaling_mode: options.dcp_scaling_mode,
        keep_jp2_frames: options.dcp_keep_jp2_frames,
    }
}

/// Builds an [`ImfConfig`] from preset options, package defaults, and optional per-item/caller overrides.
pub fn build_imf_config(
    options: &PresetOptions,
    pkg_meta: &PackageMetadataSettings,
    item_override: Option<&amc_core::ImfItemMetadata>,
    input_path: &Path,
) -> ImfConfig {
    let resolved = pkg_meta.resolve_imf_metadata(item_override, input_path);
    ImfConfig {
        profile: options.imf_profile,
        content_title: resolved.content_title,
        content_kind: resolved.content_kind.as_str().to_string(),
        issuer: pkg_meta.issuer.clone(),
        annotation: resolved.annotation,
        audio_language: resolved.audio_language,
        keep_intermediate_files: options.imf_keep_intermediate_files,
        resolution: options.imf_resolution,
        frame_rate: options.imf_frame_rate,
        color: options.imf_color,
        j2k_bitrate_mbps: options.imf_j2k_bitrate_mbps,
        scaling_mode: options.imf_scaling_mode,
    }
}

/// Executes a [`ConversionJob`] through the appropriate preset pipeline (AV2, Native Waveform,
/// SMPTE DCP/IMF, Image Sequence, or FFmpeg with 2-pass loudness, clean stream-copy end-cut,
/// multi-generation recursive encoding, and broadcast MXF post-processing).
pub fn execute_conversion_job(
    job: &ConversionJob,
    tools: &ConversionExecTools,
    cancel: CancelFlag,
    on_progress: impl FnMut(FfmpegProgress),
) -> Result<ConversionJobOutcome, ConversionJobError> {
    execute_conversion_job_with_phase(job, tools, cancel, |_| {}, on_progress)
}

/// Same as [`execute_conversion_job`], additionally invoking `on_phase` on stage transitions
/// (e.g. Pass-1 LUFS measurement vs encoding vs MXF post-processing).
pub fn execute_conversion_job_with_phase(
    job: &ConversionJob,
    tools: &ConversionExecTools,
    cancel: CancelFlag,
    mut on_phase: impl FnMut(ConversionPhase),
    mut on_progress: impl FnMut(FfmpegProgress),
) -> Result<ConversionJobOutcome, ConversionJobError> {
    let mut warnings = Vec::new();
    let effective_target = job.effective_target();

    match job.preset {
        ExportPreset::Av2 => {
            if job.image_sequence.is_some() {
                return Err(ConversionJobError::Failed(
                    "Image sequence input is not supported directly with AV2 preset; encode to a video preset first."
                        .into(),
                ));
            }
            let avmenc = tools.avmenc.as_deref().ok_or_else(|| {
                ConversionJobError::Failed(
                    "avmenc binary not found (install AVM or configure path in Settings → Tools)"
                        .into(),
                )
            })?;
            on_phase(ConversionPhase::Encoding);
            if job.audio_waveform_av2 {
                let wf_cfg = native_waveform_config_from_options(&job.options);
                return match render_native_waveform_av2(
                    &tools.ffmpeg,
                    avmenc,
                    &job.input_path,
                    &job.output_path,
                    &wf_cfg,
                    &job.options.av2,
                    &job.trim,
                    cancel,
                    on_progress,
                ) {
                    Ok(()) => Ok(ConversionJobOutcome {
                        output_path: job.output_path.clone(),
                        warnings,
                    }),
                    Err(WaveformError::Cancelled) => Err(ConversionJobError::Cancelled),
                    Err(e) => Err(ConversionJobError::Failed(e.to_string())),
                };
            }
            let geometry = av2_source_geometry_from_metadata(
                job.source_metadata.as_ref(),
                job.dims,
                job.duration,
            );
            let trim_plan = Av2TrimPlan::new(job.trim.start, job.trim.end);
            let mkv_meta = if job.metadata_edits.is_some()
                || job.comment.is_some()
                || job.source_url.is_some()
            {
                Some(MatroskaMetadata {
                    comment: job
                        .metadata_edits
                        .as_ref()
                        .and_then(|m| m.comment.clone())
                        .or_else(|| job.comment.clone()),
                    timecode: job
                        .metadata_edits
                        .as_ref()
                        .and_then(|m| m.timecode_override.clone()),
                    description: job
                        .metadata_edits
                        .as_ref()
                        .and_then(|m| m.description.clone()),
                    title: job.metadata_edits.as_ref().and_then(|m| m.title.clone()),
                    artist: job.metadata_edits.as_ref().and_then(|m| m.artist.clone()),
                    source_url: job.source_url.clone(),
                })
            } else {
                None
            };
            match run_av2_conversion(
                &tools.ffmpeg,
                avmenc,
                &job.input_path,
                &job.output_path,
                &geometry,
                trim_plan,
                job.crop.as_ref(),
                &job.options.av2,
                mkv_meta.as_ref(),
                cancel,
                on_progress,
            ) {
                Ok(()) => Ok(ConversionJobOutcome {
                    output_path: job.output_path.clone(),
                    warnings,
                }),
                Err(Av2RunError::Cancelled) => Err(ConversionJobError::Cancelled),
                Err(e) => Err(ConversionJobError::Failed(e.to_string())),
            }
        }
        ExportPreset::WaveformVideo if job.options.waveform_style.is_native() => {
            on_phase(ConversionPhase::Encoding);
            let wf_cfg = native_waveform_config_from_options(&job.options);
            match render_native_waveform_video_with_background(
                &tools.ffmpeg,
                &job.input_path,
                &job.output_path,
                &wf_cfg,
                &job.trim,
                job.waveform_background_image.as_deref(),
                cancel,
                on_progress,
            ) {
                Ok(()) => Ok(ConversionJobOutcome {
                    output_path: job.output_path.clone(),
                    warnings,
                }),
                Err(WaveformError::Cancelled) => Err(ConversionJobError::Cancelled),
                Err(e) => Err(ConversionJobError::Failed(e.to_string())),
            }
        }
        ExportPreset::Dcp => {
            if job.image_sequence.is_some() {
                return Err(ConversionJobError::Failed(
                    "Image sequence input is not supported directly with DCP preset; encode to a video preset first."
                        .into(),
                ));
            }
            on_phase(ConversionPhase::Encoding);
            let cfg = job.dcp_config.clone().unwrap_or_else(|| {
                build_dcp_config(
                    &job.options,
                    &PackageMetadataSettings::default(),
                    None,
                    &job.input_path,
                )
            });
            match run_dcp_package(
                &tools.ffmpeg,
                &job.input_path,
                &effective_target,
                &cfg,
                &job.trim,
                job.has_audio,
                job.duration,
                cancel,
                on_progress,
            ) {
                Ok(out) => Ok(ConversionJobOutcome {
                    output_path: out,
                    warnings,
                }),
                Err(ConversionError::Cancelled) => Err(ConversionJobError::Cancelled),
                Err(e) => Err(ConversionJobError::Failed(e.to_string())),
            }
        }
        ExportPreset::Imf => {
            if job.image_sequence.is_some() {
                return Err(ConversionJobError::Failed(
                    "Image sequence input is not supported directly with IMF preset; encode to a video preset first."
                        .into(),
                ));
            }
            on_phase(ConversionPhase::Encoding);
            let cfg = job.imf_config.clone().unwrap_or_else(|| {
                build_imf_config(
                    &job.options,
                    &PackageMetadataSettings::default(),
                    None,
                    &job.input_path,
                )
            });
            match run_imf_package(
                &tools.ffmpeg,
                &job.input_path,
                &effective_target,
                &cfg,
                &job.trim,
                job.has_audio,
                job.duration,
                cancel,
                on_progress,
            ) {
                Ok(out) => Ok(ConversionJobOutcome {
                    output_path: out,
                    warnings,
                }),
                Err(ConversionError::Cancelled) => Err(ConversionJobError::Cancelled),
                Err(e) => Err(ConversionJobError::Failed(e.to_string())),
            }
        }
        ExportPreset::ImageSequence => {
            if job.image_sequence.is_some() {
                return Err(ConversionJobError::Failed(
                    "Image sequence input is not supported directly with Image Sequence preset; encode to a video preset first."
                        .into(),
                ));
            }
            on_phase(ConversionPhase::Encoding);
            match run_image_sequence_export_full(
                &tools.ffmpeg,
                &job.input_path,
                &effective_target,
                job.options.image_sequence_format,
                job.options.image_sequence_jpeg_quality,
                job.options.image_sequence_padding,
                &job.trim,
                job.crop.as_ref(),
                job.adjustments.as_ref(),
                job.duration,
                cancel,
                on_progress,
            ) {
                Ok(out) => Ok(ConversionJobOutcome {
                    output_path: out,
                    warnings,
                }),
                Err(ConversionError::Cancelled) => Err(ConversionJobError::Cancelled),
                Err(e) => Err(ConversionJobError::Failed(e.to_string())),
            }
        }
        _ => {
            let mute_all = job.audio_routing.as_ref().is_some_and(|r| r.mute_all);
            let source_known_silent = job
                .source_metadata
                .as_ref()
                .is_some_and(|m| !m.has_audio());
            let measured = if job.loudness.is_enabled()
                && job.loudness.two_pass
                && job.image_sequence.is_none()
                && !source_known_silent
                && preset_supports_two_pass_loudness(job.preset, mute_all)
            {
                on_phase(ConversionPhase::LoudnessPass1);
                match analyze_loudness(
                    &tools.ffmpeg,
                    &job.input_path,
                    &job.loudness,
                    Some(&job.trim),
                    cancel.clone(),
                ) {
                    Ok(m) => Some(m),
                    Err(AnalyticsError::Cancelled) => return Err(ConversionJobError::Cancelled),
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
                return Err(ConversionJobError::Cancelled);
            }

            let stream_copy_end_cut = if job.preset == ExportPreset::StreamCopy
                && job.image_sequence.is_none()
                && let Some(end) = job.trim.end
            {
                let req_end = end - job.trim.start.unwrap_or(0.0);
                if req_end.is_finite() && req_end > 0.0 {
                    let seek_args = job
                        .trim
                        .start
                        .map(|s| vec!["-ss".to_string(), format!("{s:.3}")])
                        .unwrap_or_default();
                    Some(probe_stream_copy_clean_end_cut(
                        &tools.ffmpeg,
                        &job.input_path,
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

            let cmd = job
                .build_ffmpeg_command(measured.as_ref(), stream_copy_end_cut)
                .map_err(|e| ConversionJobError::Failed(e.to_string()))?;
            let matte_cmd = job.matte_sidecar_command(&cmd, &mut warnings);

            on_phase(ConversionPhase::Encoding);

            if let Some(total_gens) = job
                .recursive_generations
                .filter(|&n| n >= 2 && job.preset.supports_recursive_encoding())
            {
                let parent_dir = job
                    .output_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."));
                let stem = job
                    .output_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("output");
                let ext = job
                    .output_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("mp4");
                let gen_dir = prepare_recursive_generation_dir(parent_dir, stem)
                    .map_err(|e| ConversionJobError::Failed(e.to_string()))?;
                let mut current_out = recursive_generation_output_path(&gen_dir, stem, 1, ext);

                let mut gen1_cmd = cmd.clone();
                if let Some(last_arg) = gen1_cmd.args.last_mut() {
                    *last_arg = current_out.to_string_lossy().into_owned();
                }
                gen1_cmd.output_path = current_out.clone();
                match run_conversion(&tools.ffmpeg, &gen1_cmd, cancel.clone(), |mut prog| {
                    prog.fraction = prog.fraction.clamp(0.0, 1.0) / total_gens as f64;
                    prog.finished = false;
                    on_progress(prog);
                }) {
                    Ok(()) => {}
                    Err(ConversionError::Cancelled) => return Err(ConversionJobError::Cancelled),
                    Err(e) => return Err(ConversionJobError::Failed(e.to_string())),
                }

                let eff_gen_duration = job.trim.effective_duration(job.duration).or(job.duration);
                for gen_idx in 2..=total_gens {
                    let next_out = recursive_generation_output_path(&gen_dir, stem, gen_idx, ext);
                    let gen_cmd = FfmpegCommandBuilder::build_with_extras(
                        &current_out,
                        &next_out,
                        job.preset,
                        &job.options,
                        &TrimPlan::default(),
                        &CommandExtras::default(),
                        job.dims,
                        eff_gen_duration,
                    )
                    .map_err(|e| ConversionJobError::Failed(e.to_string()))?;
                    match run_conversion(&tools.ffmpeg, &gen_cmd, cancel.clone(), |mut prog| {
                        let base = (gen_idx - 1) as f64 / total_gens as f64;
                        prog.fraction =
                            (base + prog.fraction.clamp(0.0, 1.0) / total_gens as f64)
                                .clamp(0.0, 1.0);
                        prog.finished = gen_idx == total_gens && prog.finished;
                        on_progress(prog);
                    }) {
                        Ok(()) => {}
                        Err(ConversionError::Cancelled) => {
                            return Err(ConversionJobError::Cancelled);
                        }
                        Err(e) => return Err(ConversionJobError::Failed(e.to_string())),
                    }
                    current_out = next_out;
                }
                return Ok(ConversionJobOutcome {
                    output_path: current_out,
                    warnings,
                });
            }

            let is_mxf = job
                .output_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mxf"));
            let has_bmx_pass = is_mxf
                && job.options.mxf_wrapper.bmx_type_for_preset(job.preset).is_some()
                && tools.bmxtranswrap.is_some();

            match run_conversion(&tools.ffmpeg, &cmd, cancel.clone(), |mut prog| {
                if has_bmx_pass {
                    prog.fraction *= 0.90;
                    prog.finished = false;
                }
                if matte_cmd.is_some() {
                    prog.finished = false;
                }
                on_progress(prog);
            }) {
                Ok(()) => {}
                Err(ConversionError::Cancelled) => return Err(ConversionJobError::Cancelled),
                Err(e) => return Err(ConversionJobError::Failed(e.to_string())),
            }

            let mut final_output = job.output_path.clone();
            if is_mxf
                && job.preset == ExportPreset::StreamCopy
                && job.trim.start.is_some_and(|s| s > 0.0005)
            {
                let _ = renumber_mxf_mpeg2_first_gop(&final_output);
            }
            if is_mxf {
                on_phase(ConversionPhase::MxfPostProcess);
                let bmx_strict = job.options.mxf_wrapper != MxfWrapperMode::AutoBmx;
                let tc = job
                    .metadata_edits
                    .as_ref()
                    .and_then(|e| e.timecode_override.as_deref());
                let clip_name = job.metadata_edits.as_ref().and_then(|e| e.title.as_deref());
                match apply_post_encode_mxf_processing_with_mca_defaults(
                    Some(&tools.ffmpeg),
                    tools.bmxtranswrap.as_deref(),
                    job.preset,
                    &job.options,
                    &final_output,
                    job.source_metadata.as_ref(),
                    job.audio_routing.as_ref(),
                    tools.mca_defaults.as_ref(),
                    tc,
                    clip_name,
                    cancel.clone(),
                    |frac| {
                        on_progress(FfmpegProgress {
                            fraction: 0.90 + frac * 0.10,
                            finished: frac >= 1.0 && matte_cmd.is_none(),
                            ..Default::default()
                        });
                    },
                ) {
                    Ok(mxf_out) => {
                        final_output = mxf_out.output_path;
                        if let Some(w) = mxf_out.warning {
                            warnings.push(w);
                        }
                    }
                    Err(crate::bmx::BmxError::Cancelled) => {
                        return Err(ConversionJobError::Cancelled);
                    }
                    Err(err) if bmx_strict => {
                        return Err(ConversionJobError::Failed(err.to_string()));
                    }
                    Err(err) => warnings.push(format!(
                        "Broadcast MXF post-processing failed ({err}); kept FFmpeg MXF output."
                    )),
                }
            }

            if let Some(matte) = matte_cmd {
                let writing = |finished| FfmpegProgress {
                    fraction: 1.0,
                    status_message: Some("Writing matte…".to_string()),
                    finished,
                    ..Default::default()
                };
                match run_conversion(&tools.ffmpeg, &matte, cancel, |_| {
                    on_progress(writing(false))
                }) {
                    Ok(()) => CompletedOutputLedger::update_default(|ledger| {
                        ledger.mark_completed(&matte.output_path);
                    }),
                    Err(ConversionError::Cancelled) => return Err(ConversionJobError::Cancelled),
                    // The export itself is fine; only the matte is missing.
                    Err(err) => warnings.push(format!("Matte sidecar failed: {err}")),
                }
                on_progress(writing(true));
            }

            Ok(ConversionJobOutcome {
                output_path: final_output,
                warnings,
            })
        }
    }
}

/// Measures the byte size of either a regular file or a directory package (DCP/IMF/ImageSequence).
pub fn measure_path_bytes(path: &Path) -> u64 {
    if path.is_dir() {
        measure_dir_bytes(path)
    } else {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    }
}

/// Writes the post-conversion metadata sidecar alongside `output_path` when enabled.
pub fn write_metadata_sidecar_if_enabled(
    enabled: bool,
    format: MetadataSidecarFormat,
    input_path: &Path,
    output_path: &Path,
    preset_display: &str,
    source_meta: Option<&MediaMetadata>,
    comment: Option<&str>,
) {
    if !enabled {
        return;
    }
    let sc_path = sidecar_path_for(output_path, format);
    let content = render_metadata_sidecar(
        input_path,
        output_path,
        preset_display,
        source_meta,
        comment,
        format,
    );
    let _ = std::fs::write(sc_path, content);
}

/// Parameters for recording a completed, failed, or cancelled standalone conversion (headless CLI
/// or MCP) into `CompletedOutputLedger` and `EncodeHistoryStore`.
pub struct StandaloneHistoryRecord<'a> {
    pub input_path: &'a Path,
    pub output_path: Option<&'a Path>,
    pub preset_name: &'a str,
    pub outcome: EncodeOutcome,
    pub media_duration_secs: Option<f64>,
    pub encode_duration_secs: f64,
    pub error_message: Option<String>,
    pub record_history: bool,
    pub history_retention_days: u32,
}

fn standalone_record_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Thread-safely updates `CompletedOutputLedger` (for succeeded file outputs) and appends to
/// `EncodeHistoryStore` with retention pruning for headless CLI and MCP conversions.
pub fn record_standalone_encode_outcome(rec: StandaloneHistoryRecord<'_>) {
    let _guard = standalone_record_lock().lock().ok();
    if rec.outcome == EncodeOutcome::Succeeded
        && let Some(out) = rec.output_path
        && out.is_file()
    {
        CompletedOutputLedger::update_default(|ledger| {
            ledger.mark_completed(out);
        });
    }
    if !rec.record_history {
        return;
    }
    let input_size_bytes = measure_path_bytes(rec.input_path);
    let output_size_bytes = rec
        .output_path
        .map(measure_path_bytes)
        .unwrap_or(0);
    let (device_id, machine_name) = local_history_device_identity();
    let mut history = EncodeHistoryStore::load();
    history.record(EncodeHistoryEntry {
        id: Uuid::new_v4(),
        timestamp_utc: now_utc_secs(),
        source_path: rec.input_path.to_path_buf(),
        output_path: rec.output_path.map(Path::to_path_buf),
        preset_name: rec.preset_name.to_string(),
        outcome: rec.outcome,
        input_size_bytes,
        output_size_bytes,
        media_duration_secs: rec.media_duration_secs,
        encode_duration_secs: rec.encode_duration_secs,
        error_message: rec.error_message,
        device_id: Some(device_id),
        machine_name: Some(machine_name),
        source_paths: Vec::new(),
        is_merge: false,
        package_metadata: None,
        source_url: None,
        session_id: None,
        source_facts: None,
        recipe: None,
        group_name: None,
    });
    if rec.history_retention_days > 0 {
        history.prune_by_retention_days(rec.history_retention_days, now_utc_secs());
    }
    let _ = history.save();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_and_output_target_parity_rules() {
        assert!(!preset_supports_two_pass_loudness(ExportPreset::StreamCopy, false));
        assert!(!preset_supports_two_pass_loudness(ExportPreset::VideoLoop, false));
        assert!(!preset_supports_two_pass_loudness(ExportPreset::AnimatedStill, false));
        assert!(!preset_supports_two_pass_loudness(ExportPreset::Dcp, false));
        assert!(!preset_supports_two_pass_loudness(ExportPreset::Imf, false));
        assert!(!preset_supports_two_pass_loudness(ExportPreset::H264, true));
        assert!(preset_supports_two_pass_loudness(ExportPreset::H264, false));
        assert!(preset_supports_two_pass_loudness(ExportPreset::AudioOnly, false));

        assert_eq!(
            effective_output_target(ExportPreset::Dcp, Path::new("/out/film_dcp.dcp")),
            PathBuf::from("/out/film_dcp")
        );
        assert_eq!(
            effective_output_target(ExportPreset::H264, Path::new("/out/film.mp4")),
            PathBuf::from("/out/film.mp4")
        );
    }

    #[test]
    fn conversion_job_builds_command_and_effective_target() {
        let job = ConversionJob {
            input_path: PathBuf::from("/tmp/in.mov"),
            output_path: PathBuf::from("/tmp/out.mp4"),
            preset: ExportPreset::H264,
            options: PresetOptions::default(),
            trim: TrimPlan::default(),
            crop: None,
            adjustments: None,
            audio_routing: None,
            subtitle_routing: None,
            loudness: LoudnessConfig::default(),
            metadata_edits: None,
            comment: None,
            subtitle: None,
            image_sequence: None,
            keep_subtitles: false,
            source_metadata: None,
            source_url: None,
            dims: Some((1920, 1080)),
            duration: Some(10.0),
            has_audio: true,
            audio_waveform_av2: false,
            waveform_background_image: None,
            dcp_config: None,
            imf_config: None,
            recursive_generations: None,
        };
        assert_eq!(job.effective_target(), PathBuf::from("/tmp/out.mp4"));
        let cmd = job.build_ffmpeg_command(None, None).expect("builds h264 command");
        assert!(cmd.args.iter().any(|a| a == "/tmp/out.mp4"));
    }

    fn sample_job(preset: ExportPreset) -> ConversionJob {
        ConversionJob {
            input_path: PathBuf::from("/tmp/in.mov"),
            output_path: PathBuf::from("/tmp/out.mp4"),
            preset,
            options: PresetOptions::default(),
            trim: TrimPlan::default(),
            crop: None,
            adjustments: None,
            audio_routing: None,
            subtitle_routing: None,
            loudness: LoudnessConfig::default(),
            metadata_edits: None,
            comment: None,
            subtitle: None,
            image_sequence: None,
            keep_subtitles: false,
            source_metadata: None,
            source_url: None,
            dims: Some((1920, 1080)),
            duration: Some(10.0),
            has_audio: true,
            audio_waveform_av2: false,
            waveform_background_image: None,
            dcp_config: None,
            imf_config: None,
            recursive_generations: None,
        }
    }

    fn sample_tools() -> ConversionExecTools {
        ConversionExecTools {
            ffmpeg: PathBuf::from("/nonexistent/ffmpeg"),
            avmenc: None,
            bmxtranswrap: None,
            mca_defaults: None,
        }
    }

    #[test]
    fn execute_conversion_job_rejects_image_sequence_for_unsupported_presets() {
        let seq = ImageSequenceImport {
            pattern_path: PathBuf::from("/tmp/frames/frame_%04d.png"),
            start_number: 1,
            end_number: 24,
            frame_count: 24,
            fps: 24,
            fps_exact: None,
            has_gaps: false,
            total_size_bytes: 0,
            associated_audio_path: None,
            extension: "png".into(),
        };
        let tools = sample_tools();
        for preset in [
            ExportPreset::Av2,
            ExportPreset::Dcp,
            ExportPreset::Imf,
            ExportPreset::ImageSequence,
        ] {
            let mut job = sample_job(preset);
            job.image_sequence = Some(seq.clone());
            let cancel = CancelFlag::new(std::sync::atomic::AtomicBool::new(false));
            let err = execute_conversion_job(&job, &tools, cancel, |_| {})
                .expect_err("image sequence should be rejected");
            assert!(
                matches!(err, ConversionJobError::Failed(ref msg) if msg.contains("Image sequence")),
                "unexpected error for {preset:?}: {err:?}"
            );
        }
    }

    #[test]
    fn execute_conversion_job_reports_missing_avmenc_and_precancellation() {
        let tools = sample_tools();

        // Missing avmenc returns a clear failure before spawning
        let av2_job = sample_job(ExportPreset::Av2);
        let err = execute_conversion_job(
            &av2_job,
            &tools,
            CancelFlag::new(std::sync::atomic::AtomicBool::new(false)),
            |_| {},
        )
        .expect_err("missing avmenc must fail");
        assert!(
            matches!(err, ConversionJobError::Failed(ref msg) if msg.contains("avmenc")),
            "unexpected error: {err:?}"
        );

        // Pre-cancelled job with silent source + 2-pass loudness skips Pass-1 and returns Cancelled
        let mut silent_meta = MediaMetadata::default();
        silent_meta.video_streams.push(Default::default());
        let mut h264_job = sample_job(ExportPreset::H264);
        h264_job.loudness = LoudnessConfig::for_target(amc_core::LoudnessTarget::EbuR128);
        h264_job.source_metadata = Some(silent_meta);
        let mut phases = Vec::new();
        let err = execute_conversion_job_with_phase(
            &h264_job,
            &tools,
            CancelFlag::new(std::sync::atomic::AtomicBool::new(true)),
            |ph| phases.push(ph),
            |_| {},
        )
        .expect_err("pre-cancelled job must return Cancelled");
        assert!(matches!(err, ConversionJobError::Cancelled));
        assert!(
            !phases.contains(&ConversionPhase::LoudnessPass1),
            "silent source must not enter LoudnessPass1"
        );
    }
}

#[cfg(test)]
mod matte_tests {
    use super::*;
    use crate::MediaBinaries;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    /// Mean of the 8-bit gray values in one column of the first frame.
    fn column_mean(ffmpeg: &Path, video: &Path, x: u32, width: u32, height: u32) -> f64 {
        let out = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), (width * height) as usize);
        let column: Vec<f64> = (0..height)
            .map(|y| out.stdout[(y * width + x) as usize] as f64)
            .collect();
        column.iter().sum::<f64>() / column.len() as f64
    }

    #[test]
    fn writes_a_matte_sidecar_when_h264_drops_the_source_alpha() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("alpha.mov");
        // Opaque on the left half, transparent on the right.
        let status = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=c=red:s=160x120:d=1:r=10")
            .args([
                "-vf",
                "format=rgba,geq=r='255':g='0':b='0':a='if(lt(X,80),255,0)'",
                "-c:v",
                "png",
            ])
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());
        let metadata = probe_file(&ffprobe, &source).unwrap();
        assert!(metadata.primary_video().is_some_and(|v| v.has_alpha));

        let mut options = PresetOptions::default();
        options.set_matte_sidecar_for(ExportPreset::H264, true);
        let output = dir.path().join("alpha_h264.mp4");
        let job = ConversionJob {
            input_path: source.clone(),
            output_path: output.clone(),
            preset: ExportPreset::H264,
            options,
            trim: TrimPlan::default(),
            crop: None,
            adjustments: None,
            audio_routing: None,
            subtitle_routing: None,
            loudness: LoudnessConfig::default(),
            metadata_edits: None,
            comment: None,
            subtitle: None,
            image_sequence: None,
            keep_subtitles: false,
            source_metadata: Some(metadata),
            source_url: None,
            dims: Some((160, 120)),
            duration: Some(1.0),
            has_audio: false,
            audio_waveform_av2: false,
            waveform_background_image: None,
            dcp_config: None,
            imf_config: None,
            recursive_generations: None,
        };
        let tools = ConversionExecTools {
            ffmpeg: ffmpeg.clone(),
            avmenc: None,
            bmxtranswrap: None,
            mca_defaults: None,
        };
        let mut finished = Vec::new();
        let outcome = execute_conversion_job(
            &job,
            &tools,
            Arc::new(AtomicBool::new(false)),
            |p| finished.push(p.finished),
        )
        .unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        // Only the matte pass reports the end.
        assert_eq!(finished.iter().filter(|f| **f).count(), 1);
        assert_eq!(finished.last(), Some(&true));

        let matte = dir.path().join("alpha_h264_matte.mp4");
        assert!(output.is_file() && matte.is_file());
        assert!(column_mean(&ffmpeg, &matte, 20, 160, 120) > 200.0);
        assert!(column_mean(&ffmpeg, &matte, 140, 160, 120) < 40.0);
        // The main file is red all over, alpha dropped.
        assert!(column_mean(&ffmpeg, &output, 140, 160, 120) > 40.0);
    }
}

//! Shared conversion planning and post-processing pipeline helpers used by both `amc-ui`
//! and `amc-mcp` so queue UI jobs and headless agent/MCP jobs stay strictly in parity.

use crate::bmx::rewrap_mxf_in_place_with_mca;
use crate::converter::CancelFlag;
use crate::probe::{probe_file, probe_file_native};
use amc_core::{
    AudioRoutingConfig, AudioTrackMcaOverride, Av2SourceGeometry, ExportPreset, McaChannelDefaults,
    McaInputStream, McaStandardSoundfield, MediaMetadata, NativeWaveformRenderConfig,
    PresetOptions, Rgb, build_mca_labels_file_with_defaults, compute_mxf_temporal_offsets,
    parse_framecrc_packets, renumber_mxf_mpeg2_first_gop, validate_timecode,
    write_mxf_index_temporal_offsets,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    let (w, h) = options.waveform_resolution.dimensions();
    let (fr, fg, fb) = options.effective_waveform_fg_rgb();
    let (br, bg, bb) = options.effective_waveform_bg_rgb();
    NativeWaveformRenderConfig {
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
}

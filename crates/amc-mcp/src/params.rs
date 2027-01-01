use amc_core::{
    AudioRoutingConfig, CodecContainer, CodecQualityLevel, CropAspectPreset, ExportPreset,
    HardwareAccel, HdrTonemapAlgorithm, LoudnessTarget, MediaAdjustments, PresetOptions,
    ProResProfile, SubtitleAttachment, SubtitleMode, SubtitleRoutingConfig, TargetFrameRate,
    VideoRotation, Vp9Container, WaveformStyle,
};
use serde_json::Value;
use std::path::PathBuf;

pub(crate) fn mcp_fps_label(meta: Option<&amc_core::MediaMetadata>) -> Option<String> {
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

pub(crate) fn parse_preset(raw: &str, options: &PresetOptions) -> Option<ExportPreset> {
    amc_core::parse_preset_name(raw, options)
}

pub(crate) fn parse_loudness_target(raw: &str) -> Option<LoudnessTarget> {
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

pub(crate) fn parse_crop_aspect(raw: &str) -> Option<CropAspectPreset> {
    match raw.trim() {
        "16:9" => Some(CropAspectPreset::Ratio16x9),
        "9:16" => Some(CropAspectPreset::Ratio9x16),
        "4:5" => Some(CropAspectPreset::Ratio4x5),
        "1:1" => Some(CropAspectPreset::Ratio1x1),
        "4:3" => Some(CropAspectPreset::Ratio4x3),
        "2.39:1" | "2.39" => Some(CropAspectPreset::Ratio239x1),
        "21:9" => Some(CropAspectPreset::Ratio21x9),
        "3:2" => Some(CropAspectPreset::Ratio3x2),
        "3:4" => Some(CropAspectPreset::Ratio3x4),
        "2:3" => Some(CropAspectPreset::Ratio2x3),
        _ => None,
    }
}

pub(crate) fn apply_preset_option_overrides(
    args: &Value,
    options: &mut PresetOptions,
) -> Result<(), String> {
    if let Some(raw) = args.get("container").and_then(Value::as_str) {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mp4" => {
                options.edit_all_web_codecs(|c| c.container = CodecContainer::Mp4);
                options.stream_copy_container = amc_core::StreamCopyContainer::Mp4;
            }
            "mov" => {
                options.edit_all_web_codecs(|c| c.container = CodecContainer::Mov);
                options.stream_copy_container = amc_core::StreamCopyContainer::Mov;
                options.dnxhr_container = amc_core::DnxHrContainer::Mov;
            }
            "mkv" => {
                options.edit_all_web_codecs(|c| c.container = CodecContainer::Mkv);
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
        let quality = match raw.trim().to_ascii_lowercase().as_str() {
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
        options.edit_all_web_codecs(|c| c.quality = quality);
    }
    if let Some(raw) = args.get("hardware_accel").and_then(Value::as_str) {
        let hardware_accel = match raw.trim().to_ascii_lowercase().as_str() {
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
        options.edit_all_web_codecs(|c| c.hardware_accel = hardware_accel);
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
            other => {
                return Err(format!(
                    "Unknown av2_container `{other}` (expected mkv or ivf)"
                ));
            }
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
            "prores_4444_xq" | "prores_4444xq" | "4444_xq" | "4444xq" | "rdd45_4444_xq" => {
                amc_core::ImfProfile::Rdd45ProRes4444Xq
            }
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
        // An explicit preset resolution replaces a custom aspect × short-edge size saved in
        // Settings, which would otherwise take precedence in `waveform_dimensions()`.
        options.waveform_custom_size = false;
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
    if let Some(q) = args
        .get("image_sequence_jpeg_quality")
        .and_then(Value::as_u64)
    {
        options.image_sequence_jpeg_quality = q.clamp(1, 31) as u8;
    }
    if let Some(pad) = args.get("image_sequence_padding").and_then(Value::as_u64) {
        options.image_sequence_padding = pad.clamp(3, 8) as u8;
    }
    Ok(())
}

pub(crate) fn validate_container_for_preset(
    args: &Value,
    preset: ExportPreset,
) -> Result<(), String> {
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
        (_, "mxf")
            if !matches!(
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

pub(crate) fn parse_media_adjustments(args: &Value) -> Result<Option<MediaAdjustments>, String> {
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
        export_volume_enabled: false,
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
            Some(raw) => HdrTonemapAlgorithm::parse_key(raw).ok_or_else(|| {
                format!("Unknown hdr_tonemap `{raw}` (expected off, hable, mobius, reinhard, bt2390)")
            })?,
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
            Some(raw) => TargetFrameRate::parse_key(raw).ok_or_else(|| {
                format!("Unknown target_fps `{raw}` (expected source, 23.976, 24, 25, 29.97, 30, 50, 59.94, 60)")
            })?,
            None => TargetFrameRate::Source,
        },
    };
    Ok(adj.is_active().then_some(adj))
}

pub(crate) fn parse_subtitle_attachment(args: &Value) -> Result<Option<SubtitleAttachment>, String> {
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

pub(crate) fn parse_audio_routing(args: &Value) -> Result<Option<AudioRoutingConfig>, String> {
    let Some(val) = args.get("audio_routing") else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let mut routing = serde_json::from_value::<AudioRoutingConfig>(val.clone())
        .map_err(|e| format!("Invalid `audio_routing` object: {e}"))?;
    if let Some(amc_core::AudioChannelOperation::SplitToMono { ref mut layout, .. }) =
        routing.channel_operation
        && !layout.trim().is_empty()
    {
        let canonical = amc_core::sanitize_ffmpeg_channel_layout(layout).ok_or_else(|| {
            format!(
                "Invalid `audio_routing.channel_operation.SplitToMono.layout` `{layout}`: must be a canonical FFmpeg channel layout (e.g. `mono`, `stereo`, `5.1`, `7.1`)."
            )
        })?;
        *layout = canonical.to_string();
    }
    Ok(Some(routing))
}

pub(crate) fn parse_subtitle_routing(args: &Value) -> Result<Option<SubtitleRoutingConfig>, String> {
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

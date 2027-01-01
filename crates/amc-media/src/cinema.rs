use crate::analytics::ffmpeg_supports_filter;
use crate::converter::{CancelFlag, ConversionError, run_conversion};
use crate::scene_encode::ffmpeg_supports_encoder;
use amc_core::{
    CropRect, DcpConfig, DcpResolution, FfmpegCommand, FfmpegProgress, ImageSequenceFormat,
    ImfConfig, ImfProfile, MediaAdjustments, Sha1Hasher, SmptePackageAsset, TrimPlan,
    build_assetmap_xml_with_issuer, build_cpl_xml_with_aspect, build_pkl_xml_with_metadata,
    build_volindex_xml, dcp_lut_filter_chain, ensure_dcp_lut_file,
};
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn mxf_asset_uuid_or_new(path: &Path) -> Uuid {
    amc_core::inspect_mxf_essence(path)
        .ok()
        .and_then(|e| e.asset_uuid)
        .and_then(|s| Uuid::parse_str(&s).ok())
        .unwrap_or_else(Uuid::new_v4)
}

fn hash_file_asset(
    path: &Path,
    filename: String,
    mime_type: &str,
    uuid: Uuid,
    is_packing_list: bool,
) -> Result<SmptePackageAsset, ConversionError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha1Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut size_bytes = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size_bytes += n as u64;
    }
    let sha1_b64 = hasher.finalize_base64();
    Ok(SmptePackageAsset {
        uuid,
        filename,
        mime_type: mime_type.to_string(),
        size_bytes,
        sha1_b64,
        is_packing_list,
    })
}

fn push_trim_input(args: &mut Vec<String>, input: &Path, trim: &TrimPlan) {
    if let Some(start) = trim.start
        && start > 0.0005
    {
        args.push("-ss".into());
        args.push(format!("{start:.3}"));
    }
    args.push("-i".into());
    args.push(input.to_string_lossy().into_owned());
    if let Some(end) = trim.end
        && end > 0.0005
    {
        let dur = (end - trim.start.unwrap_or(0.0)).max(0.05);
        args.push("-t".into());
        args.push(format!("{dur:.3}"));
    }
}

/// Writes one package manifest, recording its path first so a failed export can remove it.
fn write_manifest(
    written: &mut Vec<PathBuf>,
    path: impl AsRef<Path>,
    contents: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    written.push(path.as_ref().to_path_buf());
    std::fs::write(path, contents)
}

/// Removes what a failed package export wrote: its MXF essence and any manifests.
fn remove_package_files<'a>(files: impl IntoIterator<Item = &'a Path>) {
    for file in files {
        let _ = std::fs::remove_file(file);
    }
}

#[allow(clippy::too_many_arguments)]
fn write_smpte_manifests(
    written: &mut Vec<PathBuf>,
    pkg_dir: &Path,
    title: &str,
    content_kind: &str,
    issuer: &str,
    annotation: &str,
    rating_label: &str,
    audio_language: &str,
    fps: u32,
    screen_aspect_ratio: (u32, u32),
    duration_secs: f64,
    video_mxf: &Path,
    audio_mxf: Option<&Path>,
) -> Result<(), ConversionError> {
    let video_uuid = mxf_asset_uuid_or_new(video_mxf);
    let audio_uuid = audio_mxf.map(mxf_asset_uuid_or_new);
    let cpl_uuid = Uuid::new_v4();
    let pkl_uuid = Uuid::new_v4();
    let map_uuid = Uuid::new_v4();

    let probed_frames = amc_core::dcp_essence::inspect_mxf_essence(video_mxf)
        .ok()
        .and_then(|e| e.container_duration)
        .filter(|&d| d > 0)
        .map(|d| d as u64);
    let duration_frames = probed_frames
        .unwrap_or_else(|| ((duration_secs.max(0.1)) * (fps as f64)).round().max(1.0) as u64);
    let ann_opt = (!annotation.trim().is_empty()).then_some(annotation);
    let rating_opt = (!rating_label.trim().is_empty()).then_some(rating_label);
    let lang_opt = (!audio_language.trim().is_empty()).then_some(audio_language);

    let cpl_name = format!("CPL_{cpl_uuid}.xml");
    let cpl_path = pkg_dir.join(&cpl_name);
    write_manifest(
        written,
        &cpl_path,
        build_cpl_xml_with_aspect(
            cpl_uuid,
            title,
            content_kind,
            issuer,
            ann_opt,
            rating_opt,
            lang_opt,
            fps,
            duration_frames,
            video_uuid,
            audio_uuid,
            screen_aspect_ratio,
        ),
    )?;

    let mut assets = vec![hash_file_asset(
        video_mxf,
        video_mxf
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video.mxf")
            .to_string(),
        "application/mxf",
        video_uuid,
        false,
    )?];

    if let (Some(a_path), Some(a_id)) = (audio_mxf, audio_uuid) {
        assets.push(hash_file_asset(
            a_path,
            a_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("audio.mxf")
                .to_string(),
            "application/mxf",
            a_id,
            false,
        )?);
    }

    assets.push(hash_file_asset(
        &cpl_path,
        cpl_name,
        "text/xml",
        cpl_uuid,
        false,
    )?);

    let pkl_name = format!("PKL_{pkl_uuid}.xml");
    let pkl_path = pkg_dir.join(&pkl_name);
    write_manifest(
        written,
        &pkl_path,
        build_pkl_xml_with_metadata(pkl_uuid, title, issuer, ann_opt, &assets),
    )?;

    assets.push(hash_file_asset(
        &pkl_path,
        pkl_name,
        "text/xml",
        pkl_uuid,
        true,
    )?);

    write_manifest(written, pkg_dir.join("VOLINDEX.xml"), build_volindex_xml())?;
    write_manifest(
        written,
        pkg_dir.join("ASSETMAP.xml"),
        build_assetmap_xml_with_issuer(map_uuid, issuer, &assets),
    )?;
    Ok(())
}

/// Writes SMPTE ST 2067-3 IMF manifests (`CPL_*.xml` with `EssenceDescriptorList` +
/// `SourceEncoding` + rational `EditRate`, `PKL_*.xml`, `VOLINDEX.xml`, `ASSETMAP.xml`).
fn write_imf_smpte_manifests(
    written: &mut Vec<PathBuf>,
    pkg_dir: &Path,
    config: &ImfConfig,
    duration_secs: f64,
    video_mxf: &Path,
    audio_mxf: Option<&Path>,
) -> Result<(), ConversionError> {
    let video_uuid = mxf_asset_uuid_or_new(video_mxf);
    let audio_uuid = audio_mxf.map(mxf_asset_uuid_or_new);
    let cpl_uuid = Uuid::new_v4();
    let pkl_uuid = Uuid::new_v4();
    let map_uuid = Uuid::new_v4();

    let v_meta = amc_metadata::read_mxf_metadata(video_mxf).ok();
    let v_ess = amc_core::inspect_mxf_essence(video_mxf).ok();
    let edit_rate = v_meta
        .as_ref()
        .and_then(|m| m.edit_rate)
        .or_else(|| {
            v_ess.as_ref().and_then(|e| {
                e.edit_rate.and_then(|(n, d)| {
                    (n > 0 && d > 0).then_some((n as u32, d as u32))
                })
            })
        })
        .unwrap_or((24, 1));
    let fps_f = (edit_rate.0 as f64 / edit_rate.1.max(1) as f64).clamp(1.0, 240.0);
    let duration_frames: u64 = v_ess
        .as_ref()
        .and_then(|e| e.container_duration)
        .filter(|&d| d > 0)
        .map(|d| d as u64)
        .unwrap_or_else(|| ((duration_secs.max(0.1)) * fps_f).round().max(1.0) as u64);

    let v_track = v_meta.as_ref().and_then(|m| m.video_tracks.first());
    let video_width = v_track
        .and_then(|v| v.width)
        .or_else(|| v_ess.as_ref().and_then(|e| e.stored_width))
        .unwrap_or(1920);
    let video_height = v_track
        .and_then(|v| v.height)
        .or_else(|| v_ess.as_ref().and_then(|e| e.stored_height))
        .unwrap_or(1080);
    let video_bit_depth = v_track.and_then(|v| v.bit_depth).unwrap_or(10);

    let (audio_channels, audio_sample_rate, audio_bit_depth) = audio_mxf
        .and_then(|p| amc_metadata::read_mxf_metadata(p).ok())
        .and_then(|m| m.audio_tracks.into_iter().next())
        .map(|a| {
            (
                a.channels.unwrap_or(2),
                a.sample_rate.unwrap_or(48_000),
                a.bit_depth.unwrap_or(24),
            )
        })
        .unwrap_or((2, 48_000, 24));

    let ann_opt = (!config.annotation.trim().is_empty()).then_some(config.annotation.clone());
    let cpl_name = format!("CPL_{cpl_uuid}.xml");
    let cpl_path = pkg_dir.join(&cpl_name);
    let cpl_xml = amc_core::build_imf_cpl_xml(&amc_core::ImfCplParams {
        cpl_uuid,
        title: config.content_title.clone(),
        content_kind: config.content_kind.clone(),
        issuer: config.issuer.clone(),
        annotation: ann_opt.clone(),
        edit_rate,
        duration_frames,
        video_track_uuid: video_uuid,
        video_width,
        video_height,
        video_bit_depth,
        video_profile: config.profile,
        audio_track_uuid: audio_uuid,
        audio_channels,
        audio_sample_rate,
        audio_bit_depth,
        audio_language: (!config.audio_language.trim().is_empty())
            .then_some(config.audio_language.clone()),
    });
    write_manifest(written, &cpl_path, cpl_xml)?;

    let mut assets = vec![hash_file_asset(
        video_mxf,
        video_mxf
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video_imf.mxf")
            .to_string(),
        "application/mxf",
        video_uuid,
        false,
    )?];

    if let (Some(a_path), Some(a_id)) = (audio_mxf, audio_uuid) {
        assets.push(hash_file_asset(
            a_path,
            a_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("audio_imf.mxf")
                .to_string(),
            "application/mxf",
            a_id,
            false,
        )?);
    }

    assets.push(hash_file_asset(
        &cpl_path,
        cpl_name,
        "text/xml",
        cpl_uuid,
        false,
    )?);

    let pkl_name = format!("PKL_{pkl_uuid}.xml");
    let pkl_path = pkg_dir.join(&pkl_name);
    write_manifest(
        written,
        &pkl_path,
        build_pkl_xml_with_metadata(
            pkl_uuid,
            &config.content_title,
            &config.issuer,
            ann_opt.as_deref(),
            &assets,
        ),
    )?;

    assets.push(hash_file_asset(
        &pkl_path,
        pkl_name,
        "text/xml",
        pkl_uuid,
        true,
    )?);

    write_manifest(written, pkg_dir.join("VOLINDEX.xml"), build_volindex_xml())?;
    write_manifest(
        written,
        pkg_dir.join("ASSETMAP.xml"),
        build_assetmap_xml_with_issuer(map_uuid, &config.issuer, &assets),
    )?;
    Ok(())
}

/// Encodes audio from `input` into a SMPTE DCP/IMF PCM 48 kHz 24-bit MXF file.
fn raw2bmx_frame_rate_flag(fps: f64) -> Option<&'static str> {
    if (fps - 24000.0 / 1001.0).abs() < 0.05 {
        Some("23976")
    } else if (fps - 24.0).abs() < 0.05 {
        Some("24")
    } else if (fps - 25.0).abs() < 0.05 {
        Some("25")
    } else if (fps - 30000.0 / 1001.0).abs() < 0.05 {
        Some("2997")
    } else if (fps - 30.0).abs() < 0.05 {
        Some("30")
    } else if (fps - 48.0).abs() < 0.05 {
        Some("48")
    } else if (fps - 50.0).abs() < 0.05 {
        Some("50")
    } else if (fps - 60000.0 / 1001.0).abs() < 0.05 {
        Some("5994")
    } else if (fps - 60.0).abs() < 0.05 {
        Some("60")
    } else {
        None
    }
}

/// Uses `raw2bmx` when available to preserve multi-channel (stereo / 5.1 / 7.1) PCM in true
/// SMPTE OPAtom MXF; otherwise falls back to FFmpeg's mono `mxf_opatom` muxer.
#[allow(clippy::too_many_arguments)]
fn encode_cinema_audio_mxf<F>(
    ffmpeg_path: &Path,
    input: &Path,
    a_mxf: &Path,
    trim: &TrimPlan,
    eff_dur: f64,
    fps: f64,
    is_imf: bool,
    keep_intermediate_files: bool,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(), ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    if let Some(raw2bmx) = crate::binaries::resolve_tool_alongside(
        ffmpeg_path.parent(),
        "raw2bmx",
        "AMC_RAW2BMX_PATH",
    ) && let Some(fps_str) = raw2bmx_frame_rate_flag(fps)
    {
        let scratch = tempfile::tempdir()?;
        let wav_path = if keep_intermediate_files
            && let Some(pkg_dir) = a_mxf.parent()
        {
            let inter_dir = pkg_dir.join("intermediates");
            let _ = std::fs::create_dir_all(&inter_dir);
            inter_dir.join("audio_24bit_48k.wav")
        } else {
            scratch.path().join("audio_24bit_48k.wav")
        };
        let mut w_args = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
        ];
        push_trim_input(&mut w_args, input, trim);
        w_args.extend([
            "-map".into(),
            "0:a:0".into(),
            "-vn".into(),
            "-c:a".into(),
            "pcm_s24le".into(),
            "-ar".into(),
            "48000".into(),
            wav_path.to_string_lossy().into_owned(),
        ]);
        let w_cmd = FfmpegCommand {
            args: w_args,
            output_path: wav_path.clone(),
            effective_duration: Some(eff_dur),
            source_fps: None,
        };
        run_conversion(ffmpeg_path, &w_cmd, cancel.clone(), |mut p| {
            p.fraction = 0.85 + p.fraction * 0.08;
            p.finished = false;
            on_progress(p);
        })?;
        // `raw2bmx` does not support `-t dcp`; use `imf` for IMF and `op1a` for DCP PCM audio.
        let bmx_type = if is_imf { "imf" } else { "op1a" };
        let mut child = std::process::Command::new(raw2bmx)
            .args(["-t", bmx_type, "-f", fps_str, "-o"])
            .arg(a_mxf)
            .args(["--wave"])
            .arg(&wav_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = std::fs::remove_file(a_mxf);
            return Err(ConversionError::Cancelled);
        }
        if status.success() && a_mxf.is_file() {
            return Ok(());
        }
        let _ = std::fs::remove_file(a_mxf);
    }

    // Fallback when `raw2bmx` is absent: FFmpeg's `mxf` muxer requires video, so audio-only MXF
    // must use `mxf_opatom` (which FFmpeg restricts to single-channel PCM audio).
    let mut a_args = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-nostdin".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-stats_period".into(),
        "0.25".into(),
    ];
    push_trim_input(&mut a_args, input, trim);
    a_args.extend([
        "-map".into(),
        "0:a:0".into(),
        "-vn".into(),
        "-c:a".into(),
        "pcm_s24le".into(),
        "-ar".into(),
        "48000".into(),
        "-ac".into(),
        "1".into(),
        "-f".into(),
        "mxf_opatom".into(),
        a_mxf.to_string_lossy().into_owned(),
    ]);
    let a_cmd = FfmpegCommand {
        args: a_args,
        output_path: a_mxf.to_path_buf(),
        effective_duration: Some(eff_dur),
        source_fps: None,
    };
    run_conversion(ffmpeg_path, &a_cmd, cancel, |mut p| {
        p.fraction = 0.85 + p.fraction * 0.12;
        p.finished = false;
        on_progress(p);
    })
}

/// `package_dir/jp2/`, the kept JPEG 2000 frames of a DCP export. Created empty, so
/// frames from an earlier export into the same package (a longer trim, say) never mix
/// with the new ones, and removed on drop unless `keep` was set after a successful
/// export, so a failed or cancelled export leaves no frames behind.
struct Jp2FramesDir {
    path: PathBuf,
    keep: bool,
}

impl Jp2FramesDir {
    fn cleared(package_dir: &Path) -> Self {
        let path = package_dir.join("jp2");
        let _ = std::fs::remove_dir_all(&path);
        Self { path, keep: false }
    }
}

impl Drop for Jp2FramesDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Copies the JPEG 2000 codestreams out of a DCP picture MXF into `jp2_dir`
/// (`frame_000001.j2c`, …) without re-encoding, so they can be used as an image sequence.
fn extract_jp2_frames(
    ffmpeg_path: &Path,
    video_mxf: &Path,
    jp2_dir: &Path,
    eff_dur: f64,
    cancel: &CancelFlag,
) -> Result<(), ConversionError> {
    std::fs::create_dir_all(jp2_dir)?;
    let pattern = jp2_dir.join("frame_%06d.j2c");
    let cmd = FfmpegCommand {
        args: vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-stats_period".into(),
            "0.25".into(),
            "-i".into(),
            video_mxf.to_string_lossy().into_owned(),
            "-map".into(),
            "0:v:0".into(),
            "-c:v".into(),
            "copy".into(),
            "-f".into(),
            "image2".into(),
            pattern.to_string_lossy().into_owned(),
        ],
        output_path: pattern,
        effective_duration: Some(eff_dur),
        source_fps: None,
    };
    run_conversion(ffmpeg_path, &cmd, cancel.clone(), |_| {})
}

/// Generates a structured Digital Cinema Package (DCP) directory containing JPEG 2000 XYZ
/// video MXF, 24-bit 48 kHz PCM audio MXF (when audio is present), and SMPTE XML manifests
/// (`ASSETMAP.xml`, `VOLINDEX.xml`, `PKL_*.xml`, `CPL_*.xml`).
#[allow(clippy::too_many_arguments)]
pub fn run_dcp_package<F>(
    ffmpeg_path: &Path,
    input: &Path,
    package_dir: &Path,
    config: &DcpConfig,
    trim: &TrimPlan,
    has_audio: bool,
    source_duration: Option<f64>,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<PathBuf, ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    std::fs::create_dir_all(package_dir)?;
    let mut jp2_frames = Jp2FramesDir::cleared(package_dir);
    let eff_dur = trim.effective_duration(source_duration).unwrap_or(1.0);
    let (w, h) = config.resolution.dimensions();
    let fps = config.fps.clamp(24, 48);
    let max_bps = format!("{}M", config.max_bitrate_mbps.clamp(50, 250));

    let video_mxf = package_dir.join("video.mxf");
    let mut v_args = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-nostdin".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-stats_period".into(),
        "0.25".into(),
    ];
    push_trim_input(&mut v_args, input, trim);
    // Use BT.1886 (2.4) -> DCI X'Y'Z' (2.6, 48/52.37) 3D LUT only with `libopenjpeg` (which
    // accepts `gbrp12le` as DCI XYZ). FFmpeg's built-in `jpeg2000` fallback treats `gbrp12le`
    // as `rgb48le`, so it must receive `format=xyz12le` directly.
    let has_libopenjpeg = ffmpeg_supports_encoder(ffmpeg_path, "libopenjpeg");
    let lut_cache_dir = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        .map(|d| d.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("amc-dcp-lut-cache"));
    let color_filter = if has_libopenjpeg
        && ffmpeg_supports_filter(ffmpeg_path, "lut3d")
        && let Ok(lut_path) = ensure_dcp_lut_file(&lut_cache_dir)
    {
        dcp_lut_filter_chain(&lut_path)
    } else {
        "format=xyz12le".to_string()
    };

    v_args.extend([
        "-map".into(),
        "0:v:0".into(),
        "-an".into(),
        "-vf".into(),
        format!(
            "{},fps={fps},{color_filter}",
            config.scaling_mode.scale_filter(w, h)
        ),
    ]);
    if has_libopenjpeg {
        let cinema_profile = match config.resolution {
            DcpResolution::Scope4K | DcpResolution::Flat4K => "cinema4k",
            _ => "cinema2k",
        };
        v_args.extend([
            "-c:v".into(),
            "libopenjpeg".into(),
            "-profile:v".into(),
            cinema_profile.into(),
        ]);
    } else {
        v_args.extend(["-c:v".into(), "jpeg2000".into()]);
    }
    v_args.extend([
        "-b:v".into(),
        max_bps,
        "-f".into(),
        "mxf".into(),
        video_mxf.to_string_lossy().into_owned(),
    ]);

    let v_cmd = FfmpegCommand {
        args: v_args,
        output_path: video_mxf.clone(),
        effective_duration: Some(eff_dur),
        source_fps: Some(fps as f64),
    };
    if let Err(err) = run_conversion(ffmpeg_path, &v_cmd, cancel.clone(), |mut p| {
        p.fraction *= if has_audio { 0.85 } else { 0.95 };
        p.finished = false;
        on_progress(p);
    }) {
        let _ = std::fs::remove_file(&video_mxf);
        return Err(err);
    }
    if config.keep_jp2_frames
        && let Err(err) =
            extract_jp2_frames(ffmpeg_path, &video_mxf, &jp2_frames.path, eff_dur, &cancel)
    {
        let _ = std::fs::remove_file(&video_mxf);
        return Err(err);
    }

    let audio_mxf_opt = if has_audio {
        let a_mxf = package_dir.join("audio.mxf");
        if let Err(err) = encode_cinema_audio_mxf(
            ffmpeg_path,
            input,
            &a_mxf,
            trim,
            eff_dur,
            fps as f64,
            false,
            config.keep_intermediate_files,
            cancel,
            &mut on_progress,
        ) {
            let _ = std::fs::remove_file(&video_mxf);
            let _ = std::fs::remove_file(&a_mxf);
            return Err(err);
        }
        Some(a_mxf)
    } else {
        None
    };

    let mut manifests = Vec::new();
    if let Err(err) = write_smpte_manifests(
        &mut manifests,
        package_dir,
        &config.content_title,
        &config.content_kind,
        &config.issuer,
        &config.annotation,
        &config.rating_label,
        &config.audio_language,
        fps,
        (w, h),
        eff_dur,
        &video_mxf,
        audio_mxf_opt.as_deref(),
    ) {
        remove_package_files(
            manifests
                .iter()
                .map(PathBuf::as_path)
                .chain([video_mxf.as_path()])
                .chain(audio_mxf_opt.as_deref()),
        );
        return Err(err);
    }
    jp2_frames.keep = config.keep_jp2_frames;

    on_progress(FfmpegProgress {
        fraction: 1.0,
        finished: true,
        ..Default::default()
    });
    Ok(package_dir.to_path_buf())
}

/// Generates a structured Interoperable Master Format (IMF) package directory supporting
/// App 2E (JPEG 2000 MXF) and RDD 45 (ProRes 422 HQ / 4444 MXF) + SMPTE XML manifests.
#[allow(clippy::too_many_arguments)]
pub fn run_imf_package<F>(
    ffmpeg_path: &Path,
    input: &Path,
    package_dir: &Path,
    config: &ImfConfig,
    trim: &TrimPlan,
    has_audio: bool,
    source_duration: Option<f64>,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<PathBuf, ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    std::fs::create_dir_all(package_dir)?;
    let eff_dur = trim.effective_duration(source_duration).unwrap_or(1.0);
    let video_mxf = package_dir.join("video_imf.mxf");

    let mut v_args = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-nostdin".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-stats_period".into(),
        "0.25".into(),
    ];
    push_trim_input(&mut v_args, input, trim);
    v_args.extend(["-map".into(), "0:v:0".into(), "-an".into()]);

    match config.profile {
        ImfProfile::App2eJ2k => {
            let j2k_enc = if ffmpeg_supports_encoder(ffmpeg_path, "libopenjpeg") {
                "libopenjpeg"
            } else {
                "jpeg2000"
            };
            v_args.extend([
                "-c:v".into(),
                j2k_enc.into(),
                "-pix_fmt".into(),
                "yuv422p10le".into(),
                "-b:v".into(),
                format!("{}M", config.j2k_bitrate_mbps.max(1)),
            ]);
        }
        ImfProfile::Rdd45ProResHq => {
            v_args.extend([
                "-c:v".into(),
                "prores_ks".into(),
                "-profile:v".into(),
                "3".into(),
                "-pix_fmt".into(),
                "yuv422p10le".into(),
            ]);
        }
        ImfProfile::Rdd45ProRes4444 => {
            v_args.extend([
                "-c:v".into(),
                "prores_ks".into(),
                "-profile:v".into(),
                "4".into(),
                "-pix_fmt".into(),
                "yuv444p10le".into(),
            ]);
        }
        ImfProfile::Rdd45ProRes4444Xq => {
            v_args.extend([
                "-c:v".into(),
                "prores_ks".into(),
                "-profile:v".into(),
                "5".into(),
                "-pix_fmt".into(),
                "yuv444p10le".into(),
            ]);
        }
    }
    v_args.extend(config.video_output_args());
    v_args.extend([
        "-f".into(),
        "mxf".into(),
        video_mxf.to_string_lossy().into_owned(),
    ]);

    let v_cmd = FfmpegCommand {
        args: v_args,
        output_path: video_mxf.clone(),
        effective_duration: Some(eff_dur),
        source_fps: None,
    };
    if let Err(err) = run_conversion(ffmpeg_path, &v_cmd, cancel.clone(), |mut p| {
        p.fraction *= if has_audio { 0.85 } else { 0.95 };
        p.finished = false;
        on_progress(p);
    }) {
        let _ = std::fs::remove_file(&video_mxf);
        return Err(err);
    }

    let audio_mxf_opt = if has_audio {
        let a_mxf = package_dir.join("audio_imf.mxf");
        // Prefer the edit rate written into `video_imf.mxf` so audio MXF always matches video MXF
        // even when `input` is a container unsupported by `probe_file_native` (e.g. `.ts`/`.avi`).
        let imf_fps = amc_metadata::read_mxf_metadata(&video_mxf)
            .ok()
            .and_then(|m| {
                m.video_tracks
                    .first()
                    .and_then(|v| v.frame_rate)
            })
            .or_else(|| {
                amc_core::dcp_essence::inspect_mxf_essence(&video_mxf)
                    .ok()
                    .and_then(|e| e.edit_rate)
                    .filter(|&(n, d)| n > 0 && d > 0)
                    .map(|(n, d)| n as f64 / d as f64)
            })
            .or_else(|| {
                crate::probe::probe_file_native(input).ok().and_then(|m| {
                    m.primary_video()
                        .and_then(|v| v.frame_rate.as_ref().map(|f| f.as_f64()))
                })
            })
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(24.0);
        if let Err(err) = encode_cinema_audio_mxf(
            ffmpeg_path,
            input,
            &a_mxf,
            trim,
            eff_dur,
            imf_fps,
            true,
            config.keep_intermediate_files,
            cancel,
            &mut on_progress,
        ) {
            let _ = std::fs::remove_file(&video_mxf);
            let _ = std::fs::remove_file(&a_mxf);
            return Err(err);
        }
        Some(a_mxf)
    } else {
        None
    };

    let mut manifests = Vec::new();
    if let Err(err) = write_imf_smpte_manifests(
        &mut manifests,
        package_dir,
        config,
        eff_dur,
        &video_mxf,
        audio_mxf_opt.as_deref(),
    ) {
        remove_package_files(
            manifests
                .iter()
                .map(PathBuf::as_path)
                .chain([video_mxf.as_path()])
                .chain(audio_mxf_opt.as_deref()),
        );
        return Err(err);
    }

    on_progress(FfmpegProgress {
        fraction: 1.0,
        finished: true,
        ..Default::default()
    });
    Ok(package_dir.to_path_buf())
}

/// Exports every video frame into a dedicated directory as a numbered image sequence (`frame_%05d.<ext>`).
#[allow(clippy::too_many_arguments)]
pub fn run_image_sequence_export<F>(
    ffmpeg_path: &Path,
    input: &Path,
    seq_dir: &Path,
    format: ImageSequenceFormat,
    trim: &TrimPlan,
    source_duration: Option<f64>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    run_image_sequence_export_with_options(
        ffmpeg_path,
        input,
        seq_dir,
        format,
        2,
        5,
        trim,
        source_duration,
        cancel,
        on_progress,
    )
}

/// Exports every video frame into a dedicated directory with configurable JPEG quality and frame-number padding.
#[allow(clippy::too_many_arguments)]
pub fn run_image_sequence_export_with_options<F>(
    ffmpeg_path: &Path,
    input: &Path,
    seq_dir: &Path,
    format: ImageSequenceFormat,
    jpeg_quality: u8,
    padding: u8,
    trim: &TrimPlan,
    source_duration: Option<f64>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    run_image_sequence_export_full(
        ffmpeg_path,
        input,
        seq_dir,
        format,
        jpeg_quality,
        padding,
        trim,
        None,
        None,
        source_duration,
        cancel,
        on_progress,
    )
}

/// Exports video frames into a numbered image sequence honoring crop and media adjustments.
#[allow(clippy::too_many_arguments)]
pub fn run_image_sequence_export_full<F>(
    ffmpeg_path: &Path,
    input: &Path,
    seq_dir: &Path,
    format: ImageSequenceFormat,
    jpeg_quality: u8,
    padding: u8,
    trim: &TrimPlan,
    crop: Option<&CropRect>,
    adjustments: Option<&MediaAdjustments>,
    source_duration: Option<f64>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, ConversionError>
where
    F: FnMut(FfmpegProgress),
{
    let existed_before = seq_dir.exists();
    std::fs::create_dir_all(seq_dir)?;
    let pad = padding.clamp(3, 8);
    let pattern = seq_dir.join(format!("frame_%0{pad}d.{}", format.extension()));
    let eff_dur = trim.effective_duration(source_duration);

    let mut args = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-nostdin".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-stats_period".into(),
        "0.25".into(),
    ];
    let has_speed_change = adjustments.is_some_and(|a| a.has_speed_change());
    if let Some(start) = trim.start
        && start > 0.0005
    {
        args.push("-ss".into());
        args.push(format!("{start:.3}"));
    }
    if has_speed_change
        && let Some(end) = trim.end
        && end > 0.0005
    {
        let dur = (end - trim.start.unwrap_or(0.0)).max(0.05);
        args.push("-t".into());
        args.push(format!("{dur:.3}"));
    }
    args.push("-i".into());
    args.push(input.to_string_lossy().into_owned());
    if !has_speed_change
        && let Some(end) = trim.end
        && end > 0.0005
    {
        let dur = (end - trim.start.unwrap_or(0.0)).max(0.05);
        args.push("-t".into());
        args.push(format!("{dur:.3}"));
    }
    args.extend(["-map".into(), "0:v:0".into(), "-an".into()]);

    // Deinterlace MUST run before crop/geometry so opposite fields are never blended.
    let mut vf_parts: Vec<String> = Vec::new();
    if let Some(adj) = adjustments
        && let Some(deint) = adj.deinterlace_video_filter()
    {
        vf_parts.push(deint.to_string());
    }
    if let Some(c) = crop
        && let Some(cf) = c.to_ffmpeg_filter(None)
    {
        vf_parts.push(cf);
    }
    if let Some(adj) = adjustments {
        vf_parts.extend(adj.geometry_video_filters());
        vf_parts.extend(adj.color_video_filters());
        vf_parts.extend(adj.post_subtitle_video_filters(eff_dur));
    }
    if !vf_parts.is_empty() {
        args.extend(["-vf".into(), vf_parts.join(",")]);
    }
    if let Some(adj) = adjustments
        && let Some(fps_val) = adj.target_fps.ffmpeg_rate()
    {
        args.extend([
            "-r".into(),
            fps_val.into(),
            "-fps_mode".into(),
            "cfr".into(),
        ]);
    }

    args.extend(format.ffmpeg_codec_args_with_quality(jpeg_quality));
    args.push(pattern.to_string_lossy().into_owned());

    let cmd = FfmpegCommand {
        args,
        output_path: pattern,
        effective_duration: eff_dur,
        source_fps: None,
    };
    if let Err(err) = run_conversion(ffmpeg_path, &cmd, cancel, on_progress) {
        if matches!(err, ConversionError::Cancelled) && !existed_before {
            let _ = std::fs::remove_dir_all(seq_dir);
        }
        return Err(err);
    }
    Ok(seq_dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::probe::probe_file;
    use amc_core::{
        CommandExtras, DcpResolution, ExportPreset, FfmpegCommandBuilder, PresetOptions,
        detect_image_sequence,
    };
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn failed_dcp_export_removes_stale_jp2_frames() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Film_DCP");
        let stale = package.join("jp2");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("frame_000099.j2c"), b"old").unwrap();
        let cfg = DcpConfig {
            keep_jp2_frames: true,
            ..Default::default()
        };
        // No FFmpeg here, so the picture encode fails right away.
        let result = run_dcp_package(
            &dir.path().join("missing-ffmpeg"),
            &dir.path().join("in.mov"),
            &package,
            &cfg,
            &TrimPlan::default(),
            false,
            Some(1.0),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        );
        assert!(result.is_err());
        assert!(!stale.exists(), "frames from the earlier export must not stay behind");
    }

    #[test]
    fn failed_dcp_manifests_leave_no_package_files() {
        let bins = MediaBinaries::discover();
        let Some(ffmpeg) = bins.ffmpeg else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mp4");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=24:duration=0.3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=0.3",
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
        let package = dir.path().join("Film_DCP");
        // A folder where ASSETMAP.xml goes makes the last manifest write fail.
        std::fs::create_dir_all(package.join("ASSETMAP.xml")).unwrap();
        let cfg = DcpConfig {
            resolution: DcpResolution::Flat2K,
            fps: 24,
            ..Default::default()
        };
        let result = run_dcp_package(
            &ffmpeg,
            &src,
            &package,
            &cfg,
            &TrimPlan::default(),
            true,
            Some(0.3),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        );
        // An I/O error from the manifest write, not an FFmpeg failure earlier on.
        assert!(
            matches!(result, Err(ConversionError::Spawn(_))),
            "{result:?}"
        );
        let left: Vec<String> = std::fs::read_dir(&package)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["ASSETMAP.xml".to_string()], "left behind: {left:?}");
    }

    #[test]
    fn jp2_frames_stay_only_when_kept() {
        let dir = tempfile::tempdir().unwrap();
        let frames = Jp2FramesDir::cleared(dir.path());
        std::fs::create_dir_all(&frames.path).unwrap();
        let path = frames.path.clone();
        drop(frames);
        assert!(!path.exists());

        let mut frames = Jp2FramesDir::cleared(dir.path());
        std::fs::create_dir_all(&frames.path).unwrap();
        std::fs::write(frames.path.join("frame_000001.j2c"), b"new").unwrap();
        frames.keep = true;
        drop(frames);
        assert!(path.join("frame_000001.j2c").is_file());
        // The next export starts from an empty folder.
        let frames = Jp2FramesDir::cleared(dir.path());
        assert!(!frames.path.exists());
    }

    #[test]
    fn exports_image_sequence_reimports_and_builds_dcp_and_imf_packages() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cinema_src.mp4");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=24:duration=0.5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=0.5",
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

        let cancel = Arc::new(AtomicBool::new(false));

        // 1. Export Image Sequence (PNG) -> detect -> re-encode back to MP4
        let seq_dir = dir.path().join("frames_seq");
        run_image_sequence_export(
            &ffmpeg,
            &src,
            &seq_dir,
            ImageSequenceFormat::Png,
            &TrimPlan::default(),
            Some(0.5),
            cancel.clone(),
            |_| {},
        )
        .unwrap();

        let detected = detect_image_sequence(&seq_dir.join("frame_00001.png")).unwrap();
        assert!(detected.frame_count >= 10);

        let reencoded = dir.path().join("from_seq.mp4");
        let seq_cmd = FfmpegCommandBuilder::build_with_extras(
            &seq_dir.join("frame_00001.png"),
            &reencoded,
            ExportPreset::H264,
            &PresetOptions::default(),
            &TrimPlan::default(),
            &CommandExtras {
                image_sequence: Some(&detected),
                ..Default::default()
            },
            None,
            Some(detected.estimated_duration()),
        )
        .unwrap();
        run_conversion(&ffmpeg, &seq_cmd, cancel.clone(), |_| {}).unwrap();
        assert!(probe_file(&ffprobe, &reencoded).unwrap().has_video());

        // 2. Build SMPTE DCP Package (2K Flat JPEG 2000 XYZ + PCM MXF + XML manifests)
        let dcp_dir = dir.path().join("TestFilm_DCP");
        let dcp_cfg = DcpConfig {
            resolution: DcpResolution::Flat2K,
            fps: 24,
            max_bitrate_mbps: 100,
            content_title: "TestFilm_FTR".to_string(),
            scaling_mode: amc_core::DcpScalingMode::Fill,
            keep_jp2_frames: true,
            ..Default::default()
        };
        run_dcp_package(
            &ffmpeg,
            &src,
            &dcp_dir,
            &dcp_cfg,
            &TrimPlan::default(),
            true,
            Some(0.5),
            cancel.clone(),
            |_| {},
        )
        .unwrap();
        assert!(dcp_dir.join("video.mxf").is_file());
        assert!(dcp_dir.join("audio.mxf").is_file());
        assert!(dcp_dir.join("ASSETMAP.xml").is_file());
        assert!(dcp_dir.join("VOLINDEX.xml").is_file());
        let dcp_meta = probe_file(&ffprobe, &dcp_dir.join("video.mxf")).unwrap();
        assert_eq!(
            dcp_meta.primary_video().unwrap().oriented_dimensions(),
            Some((1998, 1080))
        );
        let dcp_report = amc_core::validate_dcp_directory(&dcp_dir, true);
        assert!(dcp_report.is_valid(), "{}", dcp_report.to_plain_text());
        assert_eq!(dcp_report.hashes_verified, 3);
        let jp2_frames = std::fs::read_dir(dcp_dir.join("jp2")).unwrap().count();
        assert_eq!(jp2_frames, 12, "0.5 s at 24 fps");
        assert!(dcp_dir.join("jp2/frame_000001.j2c").is_file());

        // 3. Build SMPTE IMF RDD 45 ProRes HQ Package
        let imf_dir = dir.path().join("TestFilm_IMF");
        let imf_cfg = ImfConfig {
            profile: ImfProfile::Rdd45ProResHq,
            content_title: "TestFilm_IMF".to_string(),
            resolution: amc_core::ImfResolution::Hd1080,
            frame_rate: amc_core::ImfFrameRate::Fps25,
            color: amc_core::ImfColorEncoding::Rec709,
            scaling_mode: amc_core::DcpScalingMode::Fill,
            ..Default::default()
        };
        run_imf_package(
            &ffmpeg,
            &src,
            &imf_dir,
            &imf_cfg,
            &TrimPlan::default(),
            true,
            Some(0.5),
            cancel,
            |_| {},
        )
        .unwrap();
        assert!(imf_dir.join("video_imf.mxf").is_file());
        assert!(imf_dir.join("audio_imf.mxf").is_file());
        assert!(imf_dir.join("ASSETMAP.xml").is_file());
        let imf_pkg = amc_core::parse_imf_package(&imf_dir).unwrap();
        assert_eq!(imf_pkg.title, "TestFilm_IMF");
        assert_eq!(imf_pkg.essence_files.len(), 2);
        let imf_report = amc_core::validate_imf_package(&imf_dir, true);
        assert!(imf_report.valid, "IMF validation issues: {:?}", imf_report.issues);
        assert_eq!(imf_report.descriptor_count, 2);
        assert_eq!(imf_report.hashes_verified, 3);
        let imf_probe = crate::probe::probe_file_native(&imf_dir.join("video_imf.mxf")).unwrap();
        let imf_video = imf_probe.primary_video().unwrap();
        assert_eq!((imf_video.width, imf_video.height), (Some(1920), Some(1080)));
        let imf_fps = imf_video.frame_rate.as_ref().map(|f| f.as_f64()).unwrap();
        assert!((imf_fps - 25.0).abs() < 0.01, "IMF frame rate {imf_fps}");
    }
}

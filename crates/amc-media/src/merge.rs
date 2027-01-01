use crate::bmx::parse_bmx_progress_line;
use crate::converter::{CancelFlag, ConversionError, run_conversion};
use amc_core::{
    ExportPreset, FfmpegProgress, HardwareAccel, MarkerExportFormat, MergeClip, MergeMode,
    MergePlan, MergePlanError, PresetOptions, TimelineMarker, TrimPlan, analyze_conformance,
    build_clip_conformance_command_with_hw,
    export_timeline_markers, offset_timecode_by_seconds,
};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::thread;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MergeError {
    #[error("{0}")]
    Plan(#[from] MergePlanError),
    #[error("Failed to create temporary concat manifest: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Conversion(#[from] ConversionError),
}

/// Executes a `MergePlan` (either lossless concat demuxer stream copy or full
/// filter_complex re-encode with resolution normalization & optional crossfades).
pub fn run_merge<F>(
    ffmpeg_path: &Path,
    plan: &MergePlan,
    options: &PresetOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(), MergeError>
where
    F: FnMut(FfmpegProgress),
{
    run_merge_with_bmx(ffmpeg_path, None, plan, options, cancel, on_progress)
}

/// Additional merge policy options mirrored from SwiftUI `EncodingSettingsView` / `MetadataSettingsView`.
#[derive(Debug, Clone)]
pub struct MergeRunOptions {
    /// When `true` (default), allows native trimmed `bmxtranswrap` MXF merges to preserve camera metadata.
    /// When `false`, trimmed MXF merges fall back to FFmpeg concat demuxer.
    pub native_mxf_trimmed_merge: bool,
    /// When `true`, automatically exports a DaVinci Resolve marker `.edl` sidecar next to the
    /// stitched output file (and embeds FFmpeg chapters into MP4/MOV/M4V/MKV).
    pub export_stitch_markers: bool,
    /// When `true`, ignores the first clip's trim-in offset when computing stitched marker/output start timecode.
    pub ignore_stitch_timecode_trim_offset: bool,
    /// Optional user timeline markers placed in the Stitching Editor.
    pub markers: Vec<TimelineMarker>,
    /// When sources already contain chapters, replace them with clip-boundary chapters
    /// instead of keeping them (Swift asks each time). Defaults to keeping them; headless
    /// and unattended runs must never replace existing chapters.
    pub replace_existing_chapters: bool,
}

impl Default for MergeRunOptions {
    fn default() -> Self {
        Self {
            native_mxf_trimmed_merge: true,
            export_stitch_markers: false,
            ignore_stitch_timecode_trim_offset: false,
            markers: Vec::new(),
            replace_existing_chapters: false,
        }
    }
}

/// Executes a `MergePlan`, preferring native `bmxtranswrap` OP1a concatenation when
/// stream-copying MXF clips (with automatic fallback to FFmpeg concat demuxer).
pub fn run_merge_with_bmx<F>(
    ffmpeg_path: &Path,
    bmxtranswrap_path: Option<&Path>,
    plan: &MergePlan,
    options: &PresetOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(), MergeError>
where
    F: FnMut(FfmpegProgress),
{
    run_merge_with_options(
        ffmpeg_path,
        bmxtranswrap_path,
        plan,
        options,
        &MergeRunOptions::default(),
        cancel,
        on_progress,
    )
}

/// Executes a `MergePlan` with explicit `MergeRunOptions` (native trimmed MXF toggle,
/// automatic Resolve EDL + embedded chapter marker export, and trim-offset timecode policy).
pub fn run_merge_with_options<F>(
    ffmpeg_path: &Path,
    bmxtranswrap_path: Option<&Path>,
    plan: &MergePlan,
    options: &PresetOptions,
    run_opts: &MergeRunOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<(), MergeError>
where
    F: FnMut(FfmpegProgress),
{
    run_merge_reporting(
        ffmpeg_path,
        bmxtranswrap_path,
        plan,
        options,
        run_opts,
        cancel,
        on_progress,
    )
    .map(|_| ())
}

/// Tail shared by notices for MXF merges that fell back to FFmpeg.
const MXF_FALLBACK_SUFFIX: &str = "Merged with FFmpeg instead, without camera metadata.";

/// [`run_merge_with_options`] that also returns a notice when an MXF merge that could
/// have kept camera metadata through `bmxtranswrap` was merged with FFmpeg instead
/// (Swift's group `mergeNotice`): trims with the native trimmed merge turned off, or a
/// native merge that couldn't run.
pub fn run_merge_reporting<F>(
    ffmpeg_path: &Path,
    bmxtranswrap_path: Option<&Path>,
    plan: &MergePlan,
    options: &PresetOptions,
    run_opts: &MergeRunOptions,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<Option<String>, MergeError>
where
    F: FnMut(FfmpegProgress),
{
    let mut notice = None;
    match plan.mode {
        MergeMode::StreamCopy => {
            let native_possible = plan.can_use_native_mxf_merge() && bmxtranswrap_path.is_some();
            let allow_bmx = native_possible && (!plan.has_any_trims() || run_opts.native_mxf_trimmed_merge);
            if native_possible && !allow_bmx {
                notice = Some(
                    "Camera metadata was not kept because clips are trimmed. Turn on \u{201c}Native MXF Trimmed Merge\u{201d} in Settings to keep it."
                        .to_string(),
                );
            }
            if allow_bmx && let Some(bmx) = bmxtranswrap_path {
                match try_bmx_native_mxf_merge(
                    bmx,
                    plan,
                    run_opts.ignore_stitch_timecode_trim_offset,
                    cancel.clone(),
                    &mut on_progress,
                )? {
                    Ok(()) => {
                        if run_opts.export_stitch_markers {
                            let _ = export_stitch_markers_after_merge(ffmpeg_path, plan, run_opts, cancel);
                        }
                        return Ok(None);
                    }
                    Err(reason) => notice = Some(reason),
                }
            }

            let mut list_file = tempfile::Builder::new()
                .prefix("amc_concat_")
                .suffix(".txt")
                .tempfile()?;
            // Concat in/out points are file timestamps while trims count from the file's
            // start, so offset them for clips (MTS, broadcast TS) that don't start at zero.
            let containers: Vec<ContainerInfo> = plan
                .clips
                .iter()
                .map(|clip| {
                    if clip.trim.start.is_some() || clip.trim.end.is_some() {
                        probe_container(ffmpeg_path, &clip.path)
                    } else {
                        ContainerInfo::default()
                    }
                })
                .collect();
            // Kept until the merge has read them.
            let segments =
                remux_trimmed_transport_streams(ffmpeg_path, plan, &containers, &cancel)?;
            let (list_plan, start_times) = match &segments {
                Some(s) => (&s.plan, s.start_times.clone()),
                None => (plan, containers.iter().map(|c| c.start).collect()),
            };
            let content = list_plan.build_concat_list_content_with_start_times(&start_times);
            list_file.write_all(content.as_bytes())?;
            list_file.flush()?;

            let cmd = plan.build_stream_copy_command(list_file.path())?;
            run_conversion(ffmpeg_path, &cmd, cancel.clone(), on_progress)?;
            drop(segments);
        }
        MergeMode::Reencode => {
            let cmd = plan.build_reencode_command(options)?;
            run_conversion(ffmpeg_path, &cmd, cancel.clone(), on_progress)?;
        }
    }

    if run_opts.export_stitch_markers {
        let _ = export_stitch_markers_after_merge(ffmpeg_path, plan, run_opts, cancel);
    }
    Ok(notice)
}

/// What a Stream Copy merge needs to know about a trimmed clip's container.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct ContainerInfo {
    /// Container start time (0 when unknown): trims count from here.
    start: f64,
    /// MPEG transport stream (TS, MTS, M2TS).
    is_mpegts: bool,
}

/// Reads a file's container start time and format from the input info FFmpeg prints.
fn probe_container(ffmpeg_path: &Path, path: &Path) -> ContainerInfo {
    Command::new(ffmpeg_path)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_or_else(
            |_| ContainerInfo::default(),
            |out| {
                let stderr = String::from_utf8_lossy(&out.stderr);
                ContainerInfo {
                    start: parse_ffmpeg_input_start(&stderr),
                    is_mpegts: parse_ffmpeg_input_format(&stderr)
                        .is_some_and(|formats| formats.split(',').any(|f| f.trim() == "mpegts")),
                }
            },
        )
}

/// A file's container start time, read from the `start:` FFmpeg prints for its input;
/// 0 when unknown.
#[cfg(test)]
fn container_start_time(ffmpeg_path: &Path, path: &Path) -> f64 {
    probe_container(ffmpeg_path, path).start
}

/// The demuxer names in FFmpeg's `Input #0, mpegts, from '…':` line.
fn parse_ffmpeg_input_format(stderr: &str) -> Option<&str> {
    stderr.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix("Input #0, ")?;
        rest.split_once(", from ").map(|(formats, _)| formats)
    })
}

/// Trimmed transport stream clips remuxed for a Stream Copy merge, and the plan that reads
/// them instead of the originals.
struct RemuxedSegments {
    plan: MergePlan,
    start_times: Vec<f64>,
    _dir: tempfile::TempDir,
}

/// Remuxes MPEG-TS clips trimmed at the start into segments that begin exactly at the cut.
///
/// The concat demuxer seeks a transport stream by DTS, but a keyframe cut is the
/// keyframe's PTS, which comes later when there are B-frames: the seek then skips to the
/// next keyframe and the clip loses up to a GOP of video. Using the keyframe's DTS as the
/// `inpoint` keeps the video but brings in audio from before the cut, which overlaps the
/// previous clip, because a transport stream stores audio behind the video of the same
/// time. An output-side `-ss` at the keyframe's DTS keeps the keyframe and drops the audio
/// before it. Clips that can't be remuxed keep the `inpoint` cut. Returns `None` when no
/// clip needed it.
fn remux_trimmed_transport_streams(
    ffmpeg_path: &Path,
    plan: &MergePlan,
    containers: &[ContainerInfo],
    cancel: &CancelFlag,
) -> Result<Option<RemuxedSegments>, MergeError> {
    let needs_remux = |(clip, info): &(&MergeClip, &ContainerInfo)| {
        info.is_mpegts && clip.trim.start.is_some_and(|s| s > 0.0005)
    };
    if !plan.clips.iter().zip(containers).any(|pair| needs_remux(&pair)) {
        return Ok(None);
    }
    let ffprobe_path =
        ffmpeg_path.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
    if !ffprobe_path.is_file() {
        return Ok(None);
    }
    // Segments are as large as the trimmed clips: keep them next to the output, not in a
    // temp folder that may be in memory.
    let dir = plan
        .output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .and_then(|parent| tempfile::Builder::new().prefix(".amc_merge_").tempdir_in(parent).ok())
        .map_or_else(tempfile::tempdir, Ok)?;
    let mut remuxed = plan.clone();
    let mut start_times: Vec<f64> = containers.iter().map(|c| c.start).collect();
    let mut any = false;
    for (idx, (clip, info)) in plan.clips.iter().zip(containers).enumerate() {
        if !needs_remux(&(clip, info)) {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(ConversionError::Cancelled.into());
        }
        let segment = dir.path().join(format!("clip{idx}.ts"));
        let remuxed_segment = remux_transport_stream_segment(
            &ffprobe_path,
            ffmpeg_path,
            clip,
            info.start,
            &segment,
            cancel,
        );
        match remuxed_segment {
            Ok(true) => {
                remuxed.clips[idx].path = segment;
                remuxed.clips[idx].trim = TrimPlan::default();
                start_times[idx] = 0.0;
                any = true;
            }
            Ok(false) => {}
            Err(_) if cancel.load(Ordering::Relaxed) => {
                return Err(ConversionError::Cancelled.into());
            }
            Err(err) => {
                eprintln!("[amc-media] Could not remux a trimmed TS clip, cutting with inpoint: {err}");
            }
        }
    }
    Ok(any.then_some(RemuxedSegments {
        plan: remuxed,
        start_times,
        _dir: dir,
    }))
}

/// Cuts `clip` into `segment` from the DTS of the keyframe its trim starts at. Returns
/// `Ok(false)` when the keyframe can't be found or the trim is empty.
fn remux_transport_stream_segment(
    ffprobe_path: &Path,
    ffmpeg_path: &Path,
    clip: &MergeClip,
    container_start: f64,
    segment: &Path,
    cancel: &CancelFlag,
) -> std::io::Result<bool> {
    let Some(trim_start) = clip.trim.start else {
        return Ok(false);
    };
    let cut_pts = container_start + trim_start;
    let listing = Command::new(ffprobe_path)
        .args(["-v", "error", "-select_streams", "v:0", "-read_intervals"])
        .arg(format!("{:.6}%{:.6}", (cut_pts - 10.0).max(0.0), cut_pts + 0.5))
        .args(["-show_entries", "packet=pts_time,dts_time,flags", "-of", "csv=p=0"])
        .arg(&clip.path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let Some(cut_dts) = keyframe_cut_dts(&String::from_utf8_lossy(&listing.stdout), cut_pts) else {
        return Ok(false);
    };
    // ffprobe and ffmpeg print times rounded to the microsecond, but a 90 kHz tick is
    // 11.1 µs: a rounded DTS can land just after the keyframe's, and stream copy drops
    // packets before the seek point, so the keyframe and its whole GOP would go. Seek a
    // little early; packets are milliseconds apart, so nothing earlier comes along.
    const SEEK_MARGIN: f64 = 0.000_02;
    // Times after `-i` count from the container start; seek roughly first so a long
    // file isn't read from the beginning.
    let cut = (cut_dts - container_start - SEEK_MARGIN).max(0.0);
    let coarse = (cut - 10.0).max(0.0);
    let duration = match clip.trim.end {
        Some(end) if end <= cut + SEEK_MARGIN => return Ok(false),
        Some(end) => Some(end - cut),
        None => None,
    };
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    if coarse > 0.0 {
        args.extend(["-ss".into(), format!("{coarse:.6}")]);
    }
    args.extend(["-i".into(), clip.path.to_string_lossy().into_owned()]);
    args.extend(["-ss".into(), format!("{:.6}", cut - coarse)]);
    if let Some(duration) = duration {
        args.extend(["-t".into(), format!("{duration:.6}")]);
    }
    args.extend(["-map", "0", "-c", "copy", "-f", "mpegts"].map(String::from));
    args.push(segment.to_string_lossy().into_owned());
    let mut child = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let status = crate::converter::wait_child_cancellable(&mut child, cancel)?;
    if !status.success() {
        return Err(std::io::Error::other(format!("ffmpeg exited with {status}")));
    }
    Ok(true)
}

/// The DTS to cut at for a trim starting at `cut_pts`: that of the last keyframe at or
/// before it, from `ffprobe -show_entries packet=pts_time,dts_time,flags -of csv=p=0`.
fn keyframe_cut_dts(listing: &str, cut_pts: f64) -> Option<f64> {
    // Trims are snapped to keyframe times printed with microseconds.
    const TOLERANCE: f64 = 0.002;
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.trim().split(',');
            let pts = fields.next()?.parse::<f64>().ok()?;
            let dts = fields.next()?.parse::<f64>().ok().unwrap_or(pts);
            let key = fields.next()?.contains('K');
            (key && pts <= cut_pts + TOLERANCE).then_some((pts, dts))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, dts)| dts)
}

/// Parses `start: 1.480000` from FFmpeg's `Duration: …, start: …, bitrate: …` input line.
fn parse_ffmpeg_input_start(stderr: &str) -> f64 {
    stderr
        .lines()
        .filter(|line| line.trim_start().starts_with("Duration:"))
        .find_map(|line| {
            let rest = line.split("start:").nth(1)?;
            rest.split(',').next()?.trim().parse::<f64>().ok()
        })
        .filter(|t| t.is_finite())
        .unwrap_or(0.0)
}

/// Writes a DaVinci Resolve marker `.edl` sidecar next to the merged output and embeds FFmpeg
/// chapter metadata into MP4/MOV/M4V/MKV outputs when `export_stitch_markers` is enabled.
fn export_stitch_markers_after_merge(
    ffmpeg_path: &Path,
    plan: &MergePlan,
    run_opts: &MergeRunOptions,
    cancel: CancelFlag,
) -> Result<(), std::io::Error> {
    if cancel.load(Ordering::Relaxed) || !plan.output_path.is_file() {
        return Ok(());
    }
    let fps = if plan.fps > 0 {
        plan.fps as f64
    } else {
        plan.clips.first().and_then(|c| c.fps).unwrap_or(25.0)
    };
    if plan.clips.is_empty() && run_opts.markers.is_empty() {
        return Ok(());
    }
    // Honor `ignore_stitch_timecode_trim_offset` when populating clip source start timecodes for markers.
    let adjusted_clips: Vec<MergeClip> = plan
        .clips
        .iter()
        .cloned()
        .map(|mut clip| {
            if !run_opts.ignore_stitch_timecode_trim_offset
                && let Some(src_tc) = &clip.start_timecode
                && let Some(start) = clip.trim.start
                && start > 0.0005
                && let Some(shifted) = offset_timecode_by_seconds(src_tc, start, clip.fps.unwrap_or(fps))
            {
                clip.start_timecode = Some(shifted);
            }
            clip
        })
        .collect();

    let title = plan
        .output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Merged");
    let edl_path = amc_core::non_overwriting_cuts_edl_path(&plan.output_path);
    let edl_body = export_timeline_markers(
        &adjusted_clips,
        &run_opts.markers,
        plan.transition,
        title,
        fps,
        MarkerExportFormat::Cmx3600Edl,
    );
    amc_core::atomic_write_string(&edl_path, &edl_body)?;

    // Also embed FFmpeg chapters into MOV/MP4/M4V/MKV losslessly
    let ext = plan
        .output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "mkv") {
        // Sources with chapters keep them unless the user chose to replace them.
        let source_chapters = if run_opts.replace_existing_chapters {
            Vec::new()
        } else {
            read_source_chapters(ffmpeg_path, &plan.clips)
        };
        let ffmeta_body = if source_chapters.iter().any(|c| !c.is_empty()) {
            let records = amc_core::merge::chapters_keeping_source_chapters(
                &plan.clips,
                &source_chapters,
                &run_opts.markers,
                plan.transition,
            );
            if records.iter().all(|r| r.is_manual) {
                // The trims removed every existing chapter; leave the file's chapters alone
                // rather than replacing them (Swift skips replacement here too).
                return Ok(());
            }
            let overlap = plan.transition.duration_secs() * plan.clips.len().saturating_sub(1) as f64;
            let total = (amc_core::StitchingTimeline::total_duration(&plan.clips) - overlap).max(0.0);
            amc_core::marker_export::render_ffmetadata(&records, title, total)
        } else {
            export_timeline_markers(
                &adjusted_clips,
                &run_opts.markers,
                plan.transition,
                title,
                fps,
                MarkerExportFormat::FfmpegChapters,
            )
        };
        if let Ok(mut meta_file) = tempfile::Builder::new()
            .prefix("amc_chapters_")
            .suffix(".txt")
            .tempfile()
            && meta_file.write_all(ffmeta_body.as_bytes()).is_ok()
            && meta_file.flush().is_ok()
        {
            let parent = plan.output_path.parent().unwrap_or_else(|| Path::new("."));
            let staged = parent.join(format!(
                ".{title}.amc-chap-{}.{ext}",
                uuid::Uuid::new_v4().simple()
            ));
            let mut cmd = Command::new(ffmpeg_path);
            cmd.args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-nostdin",
                "-i",
            ])
            .arg(&plan.output_path)
            .arg("-i")
            .arg(meta_file.path());
            cmd.args(["-map", "0"]);
            if matches!(ext.as_str(), "mp4" | "m4v" | "webm") {
                cmd.args(["-map", "-0:d?"]);
            }
            cmd.args(["-map_metadata", "0", "-map_chapters", "1", "-c", "copy"]);
            if matches!(ext.as_str(), "mp4" | "m4v") {
                cmd.args(["-movflags", "+faststart"]);
            }
            cmd.arg(&staged)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Ok(mut child) = cmd.spawn()
                && let Ok(status) = crate::converter::wait_child_cancellable(&mut child, &cancel)
                && status.success()
                && staged.is_file()
            {
                if std::fs::rename(&staged, &plan.output_path).is_err() {
                    let _ = std::fs::remove_file(&staged);
                }
            } else {
                let _ = std::fs::remove_file(&staged);
            }
        }
    }
    Ok(())
}

/// Reads each clip's chapters with the `ffprobe` next to `ffmpeg_path` (empty when unknown).
fn read_source_chapters(ffmpeg_path: &Path, clips: &[MergeClip]) -> Vec<Vec<amc_core::Chapter>> {
    let Some(ffprobe) =
        crate::binaries::resolve_tool_alongside(ffmpeg_path.parent(), "ffprobe", "AMC_FFPROBE_PATH")
    else {
        return Vec::new();
    };
    clips
        .iter()
        .map(|clip| {
            crate::probe::probe_file(&ffprobe, &clip.path)
                .map(|meta| meta.chapters)
                .unwrap_or_default()
        })
        .collect()
}

/// Encoder used to conform clips to the reference `codec`: H.264 and HEVC use their own
/// per-codec settings, anything else (ProRes on VideoToolbox) the shared field the ProRes
/// and Proxy settings edit.
fn conformance_hardware_accel(options: &PresetOptions, codec: &str) -> HardwareAccel {
    match codec.to_ascii_lowercase().as_str() {
        "h264" | "avc" | "avc1" | "avc3" => options.web_codec(ExportPreset::H264).hardware_accel,
        "hevc" | "h265" | "hvc1" | "hev1" => options.web_codec(ExportPreset::H265).hardware_accel,
        _ => options.hardware_accel,
    }
}

/// Executes a smart conformance merge: keeps clips already matching `reference_index`
/// untouched (lossless), transcodes ONLY non-conforming (or trimmed) clips to match the reference
/// specification, and then concatenates everything losslessly (using native BMX if MXF).
pub fn run_conformance_merge<F>(
    ffmpeg_path: &Path,
    bmxtranswrap_path: Option<&Path>,
    plan: &MergePlan,
    reference_index: usize,
    options: &PresetOptions,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<usize, MergeError>
where
    F: FnMut(FfmpegProgress),
{
    run_conformance_merge_with_options(
        ffmpeg_path,
        bmxtranswrap_path,
        plan,
        reference_index,
        options,
        &MergeRunOptions::default(),
        cancel,
        on_progress,
    )
}

/// Variant of `run_conformance_merge` honoring `MergeRunOptions` (stitch marker EDL/chapter
/// export, native MXF trimmed merge, and start-timecode offset policy) and conforming matching
/// clips that carry active trims (Swift `ConversionManager+ConformanceMerge.swift` parity).
#[allow(clippy::too_many_arguments)]
pub fn run_conformance_merge_with_options<F>(
    ffmpeg_path: &Path,
    bmxtranswrap_path: Option<&Path>,
    plan: &MergePlan,
    reference_index: usize,
    options: &PresetOptions,
    run_opts: &MergeRunOptions,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<usize, MergeError>
where
    F: FnMut(FfmpegProgress),
{
    if plan.clips.len() < 2 {
        return Err(MergeError::Plan(MergePlanError::TooFewClips));
    }

    let report = analyze_conformance(&plan.clips, reference_index);
    let Some(target) = report.target.clone() else {
        return Err(MergeError::Plan(MergePlanError::TooFewClips));
    };

    let non_conforming: Vec<usize> = report
        .clips
        .iter()
        .filter(|c| {
            !c.conforms
                || plan
                    .clips
                    .get(c.clip_index)
                    .is_some_and(|clip| clip.trim.start.is_some() || clip.trim.end.is_some())
        })
        .map(|c| c.clip_index)
        .collect();

    if non_conforming.is_empty() {
        let mut sc_plan = plan.clone();
        sc_plan.mode = if plan.transition.duration_secs() > 0.0 {
            MergeMode::Reencode
        } else {
            MergeMode::StreamCopy
        };
        run_merge_with_options(
            ffmpeg_path,
            bmxtranswrap_path,
            &sc_plan,
            options,
            run_opts,
            cancel,
            on_progress,
        )?;
        return Ok(0);
    }

    let work_dir = tempfile::Builder::new()
        .prefix("amc_conform_")
        .tempdir()?;
    let mut conformed_clips: Vec<MergeClip> = plan.clips.clone();
    let total_steps = non_conforming.len() as f64;
    let total_dur = plan.total_duration();

    for (step_idx, &clip_idx) in non_conforming.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(MergeError::Conversion(ConversionError::Cancelled));
        }
        let clip = &plan.clips[clip_idx];
        let ext = if target.container_ext.is_empty() {
            "mp4"
        } else {
            &target.container_ext
        };
        let out_seg = work_dir
            .path()
            .join(format!("conformed_{clip_idx:03}.{ext}"));
        let cmd = build_clip_conformance_command_with_hw(
            clip,
            &target,
            &out_seg,
            conformance_hardware_accel(options, &target.video_codec),
        );
        let base_frac = (step_idx as f64 / total_steps) * 0.85;
        let span = 0.85 / total_steps;
        run_conversion(ffmpeg_path, &cmd, cancel.clone(), |mut p| {
            p.fraction = (base_frac + p.fraction * span).clamp(0.0, 0.85);
            p.out_time_secs = p.fraction * total_dur;
            p.finished = false;
            on_progress(p);
        })?;

        let mut updated = clip.clone();
        updated.path = out_seg;
        // Trim was already baked into the conformed segment, so update source_duration first.
        let conformed_dur = clip.effective_duration();
        if conformed_dur.is_finite() && conformed_dur > 0.0 {
            updated.source_duration = Some(conformed_dur);
        }
        updated.trim = TrimPlan::default();
        updated.video_codec = Some(target.video_codec.clone());
        updated.dimensions = Some((target.width, target.height));
        updated.fps = Some(target.fps);
        updated.pixel_format = target.pixel_format.clone();
        updated.has_audio = target.has_audio;
        updated.audio_codec = target.audio_codec.clone();
        updated.audio_sample_rate = target.audio_sample_rate;
        updated.audio_channels = target.audio_channels;
        conformed_clips[clip_idx] = updated;
    }

    let sc_mode = if plan.transition.duration_secs() > 0.0 {
        MergeMode::Reencode
    } else {
        MergeMode::StreamCopy
    };
    let sc_plan = MergePlan {
        clips: conformed_clips,
        mode: sc_mode,
        resolution: plan.resolution,
        transition: plan.transition,
        fps: plan.fps,
        output_path: plan.output_path.clone(),
        preset: plan.preset,
    };

    // Defer stitch marker export until after the merge so we export using the ORIGINAL `plan`
    // (preserving source clip filenames and trim-in timecodes instead of temp `conformed_000.mp4`).
    let mut inner_opts = run_opts.clone();
    inner_opts.export_stitch_markers = false;

    run_merge_with_options(
        ffmpeg_path,
        bmxtranswrap_path,
        &sc_plan,
        options,
        &inner_opts,
        cancel.clone(),
        |mut p| {
            p.fraction = (0.85 + p.fraction * 0.15).clamp(0.85, 1.0);
            p.out_time_secs = p.fraction * total_dur;
            on_progress(p);
        },
    )?;

    if run_opts.export_stitch_markers {
        let _ = export_stitch_markers_after_merge(ffmpeg_path, plan, run_opts, cancel);
    }

    Ok(non_conforming.len())
}

/// Verifies via `mxf2raw --info` that an MXF clip uses intra-coded picture essence before
/// attempting a trimmed BMX merge, failing closed (`false`) when `mxf2raw` is unavailable to
/// avoid Long-GOP B-frame corruption.
pub fn is_mxf_intra_coded_for_trim(mxf2raw_path: Option<&Path>, mxf_path: &Path) -> bool {
    let Some(bin) = mxf2raw_path else {
        return false;
    };
    let Ok(out) = Command::new(bin)
        .args(["--info"])
        .arg(mxf_path)
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_ascii_lowercase();
    is_mxf2raw_info_intra_coded(&text)
}

/// Evaluates `mxf2raw --info` output using an explicit intra-only allowlist (plus Long-GOP
/// rejection) so MPEG-2 Long GOP (`MPEG-2 Long GOP`) and Long-GOP AVC/XAVC-L fail closed.
pub(crate) fn is_mxf2raw_info_intra_coded(info_lower: &str) -> bool {
    if info_lower.contains("long gop")
        || info_lower.contains("longgop")
        || info_lower.contains("long_gop")
        || info_lower.contains("mpeg2lg")
        || info_lower.contains("avc_high")
        || info_lower.contains("avc_main")
        || info_lower.contains("avc_baseline")
    {
        return false;
    }
    const INTRA_TOKENS: &[&str] = &[
        "avci",
        "avc_intra",
        "avc-intra",
        "avc intra",
        "dnxhd",
        "dnxhr",
        "vc3",
        "vc-3",
        "prores",
        "rdd36",
        "rdd 36",
        "d10",
        "d-10",
        "imx",
        "dv25",
        "dv50",
        "dv100",
        "dvcpro",
        "jpeg2000",
        "j2k",
        "unc_",
        "uncompressed",
    ];
    INTRA_TOKENS.iter().any(|tok| info_lower.contains(tok))
}

/// Updates a Sony NonRealTimeMeta (`M01.XML`) sidecar `<Duration value="..."/>` to match the
/// merged frame count and strips stale `<BodyUmid*ChangeTable>` blocks (Swift `NativeMXFMerge`).
pub fn update_sony_nrt_xml_for_merge(xml: &str, total_frames: u64) -> String {
    let mut result = xml.to_string();
    // Replace `<Duration value="1234"/>` with merged frame count (bounded to the `<Duration ...>` tag)
    if let Some(dur_pos) = result.find("<Duration ")
        && let Some(tag_end_rel) = result[dur_pos..].find('>')
        && let Some(val_rel) = result[dur_pos..dur_pos + tag_end_rel].find("value=\"")
    {
        let val_start = dur_pos + val_rel + "value=\"".len();
        if let Some(val_end_rel) = result[val_start..dur_pos + tag_end_rel].find('"') {
            result.replace_range(val_start..val_start + val_end_rel, &total_frames.to_string());
        }
    }
    // Strip stale `<BodyUmid...ChangeTable>...</BodyUmid...ChangeTable>` blocks
    for tag in ["BodyUmidChangeTable", "BodyUmidValueChangeTable"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        while let Some(s) = result.find(&open) {
            if let Some(e_rel) = result[s..].find(&close) {
                result.replace_range(s..s + e_rel + close.len(), "");
            } else {
                break;
            }
        }
    }
    result
}

/// Runs the native `bmxtranswrap` MXF merge. `Ok(Err(reason))` means it couldn't, and
/// the caller falls back to FFmpeg; `reason` explains that to the user.
fn try_bmx_native_mxf_merge<F>(
    bmxtranswrap_path: &Path,
    plan: &MergePlan,
    ignore_trim_tc_offset: bool,
    cancel: CancelFlag,
    on_progress: &mut F,
) -> Result<Result<(), String>, MergeError>
where
    F: FnMut(FfmpegProgress),
{
    let total_dur = plan.total_duration();
    let existed_before = plan.output_path.exists();
    let _temp_dir: Option<tempfile::TempDir>;
    let segment_paths: Vec<PathBuf>;

    // When any MXF clip has trim points, verify intra-coded essence via mxf2raw (when available)
    // and pre-rewrap every clip into a normalized OP1a temp segment so bmx's sequence reader sees
    // consistent descriptors without Long-GOP B-frame corruption (Swift NativeMXFMerge).
    if plan.has_any_trims() {
        let mxf2raw = crate::binaries::resolve_tool_alongside(
            bmxtranswrap_path.parent(),
            "mxf2raw",
            "AMC_MXF2RAW_PATH",
        );
        for clip in &plan.clips {
            if !is_mxf_intra_coded_for_trim(mxf2raw.as_deref(), &clip.path) {
                return Ok(Err(format!(
                    "{} uses Long GOP video, which can only be cut on keyframes. {MXF_FALLBACK_SUFFIX}",
                    clip.file_name()
                )));
            }
        }
        let dir = tempfile::Builder::new()
            .prefix("amc_mxf_trim_")
            .tempdir()?;
        let mut paths = Vec::with_capacity(plan.clips.len());
        let n_clips = plan.clips.len() as f64;
        for (idx, clip) in plan.clips.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(MergeError::Conversion(ConversionError::Cancelled));
            }
            let seg_path = dir.path().join(format!("seg_{idx:03}.mxf"));
            let mut seg_cmd = Command::new(bmxtranswrap_path);
            seg_cmd
                .arg("-p")
                .arg("-t")
                .arg("op1a")
                .arg("--pass-anc")
                .arg("all")
                .arg("--no-reorder")
                .arg("--no-precharge")
                .arg("--no-rollout")
                .arg("-o")
                .arg(&seg_path);
            let fps = clip.fps.unwrap_or(25.0).max(1.0);
            if let Some(start) = clip.trim.start
                && start > 0.0005
            {
                let start_frames = (start * fps).round() as u64;
                seg_cmd.arg("--start").arg(start_frames.to_string());
            }
            if let Some(end) = clip.trim.end
                && end > 0.0005
            {
                let dur_secs = (end - clip.trim.start.unwrap_or(0.0)).max(0.05);
                let dur_frames = (dur_secs * fps).round().max(1.0) as u64;
                seg_cmd.arg("--dur").arg(dur_frames.to_string());
            }
            seg_cmd.arg(&clip.path);
            let ok = run_bmx_child_with_progress(
                seg_cmd,
                cancel.clone(),
                |frac| {
                    let overall = ((idx as f64 + frac) / n_clips) * 0.5;
                    on_progress(FfmpegProgress {
                        out_time_secs: overall * total_dur,
                        fraction: overall,
                        ..Default::default()
                    });
                },
            )?;
            if !ok || !seg_path.is_file() {
                return Ok(Err(format!(
                    "bmx could not rewrap {}. {MXF_FALLBACK_SUFFIX}",
                    clip.file_name()
                )));
            }
            paths.push(seg_path);
        }
        segment_paths = paths;
        _temp_dir = Some(dir);
    } else {
        segment_paths = plan.clips.iter().map(|c| c.path.clone()).collect();
        _temp_dir = None;
    }

    // Discover Sony NonRealTimeMeta sidecar (`<stem>M01.XML`) next to first clip if present.
    let sony_nrt_sidecar = plan
        .clips
        .first()
        .and_then(|c| find_sony_nrt_sidecar_path(&c.path));

    if let Some(parent) = plan.output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let mut cmd = Command::new(bmxtranswrap_path);
    cmd.arg("-p")
        .arg("-t")
        .arg("op1a")
        .arg("--pass-anc")
        .arg("all")
        .arg("--no-reorder")
        .arg("--no-precharge")
        .arg("--no-rollout")
        .arg("-o")
        .arg(&plan.output_path);
    if let Some(first_clip) = plan.clips.first()
        && let Some(start_tc) = first_clip
            .start_timecode
            .as_deref()
            .filter(|tc| !tc.trim().is_empty())
    {
        let tc = if !ignore_trim_tc_offset
            && let Some(trim_in) = first_clip.trim.start.filter(|s| *s > 0.0005)
        {
            let fps = first_clip.fps.filter(|f| *f > 0.0).unwrap_or(25.0);
            amc_core::offset_timecode_by_seconds(start_tc.trim(), trim_in, fps)
                .unwrap_or_else(|| start_tc.trim().to_string())
        } else {
            start_tc.trim().to_string()
        };
        cmd.arg("-y").arg(tc);
    }
    let patched_nrt_temp: Option<tempfile::NamedTempFile> = if let Some(nrt_path) = &sony_nrt_sidecar
        && let Ok(raw_xml) = std::fs::read_to_string(nrt_path)
    {
        let fps = plan
            .clips
            .first()
            .and_then(|c| c.fps)
            .filter(|f| *f > 0.0)
            .unwrap_or(25.0);
        let merged_frames = (total_dur * fps).round().max(1.0) as u64;
        let updated = update_sony_nrt_xml_for_merge(&raw_xml, merged_frames);
        tempfile::Builder::new()
            .prefix("amc_nrt_")
            .suffix(".xml")
            .tempfile()
            .ok()
            .and_then(|mut f| {
                f.write_all(updated.as_bytes()).ok()?;
                f.flush().ok()?;
                Some(f)
            })
    } else {
        None
    };
    if let Some(tmp_xml) = &patched_nrt_temp {
        cmd.arg("--embed-xml").arg(tmp_xml.path());
    } else if let Some(nrt_path) = &sony_nrt_sidecar {
        cmd.arg("--embed-xml").arg(nrt_path);
    }
    for seg in &segment_paths {
        cmd.arg(seg);
    }

    let progress_offset = if plan.has_any_trims() { 0.5 } else { 0.0 };
    let progress_span = if plan.has_any_trims() { 0.5 } else { 1.0 };

    let ok = match run_bmx_child_with_progress(cmd, cancel, |frac| {
        let overall = (progress_offset + frac * progress_span).clamp(0.0, 0.99);
        on_progress(FfmpegProgress {
            out_time_secs: overall * total_dur,
            fraction: overall,
            ..Default::default()
        });
    }) {
        Ok(ok) => ok,
        Err(err) => {
            if !existed_before {
                let _ = std::fs::remove_file(&plan.output_path);
            }
            return Err(err);
        }
    };

    if ok && plan.output_path.exists() {
        // Write companion `<stem>M01.XML` sidecar next to merged MXF with updated merged `<Duration>`
        if let Some(nrt_src) = sony_nrt_sidecar
            && let Some(stem) = plan.output_path.file_stem().and_then(|s| s.to_str())
        {
            let sidecar_dst = plan.output_path.with_file_name(format!("{stem}M01.XML"));
            let fps = plan
                .clips
                .first()
                .and_then(|c| c.fps)
                .filter(|f| *f > 0.0)
                .unwrap_or(25.0);
            let merged_frames = (total_dur * fps).round().max(1.0) as u64;
            if let Ok(raw_xml) = std::fs::read_to_string(&nrt_src) {
                let updated = update_sony_nrt_xml_for_merge(&raw_xml, merged_frames);
                let _ = std::fs::write(&sidecar_dst, updated);
            } else {
                let _ = std::fs::copy(&nrt_src, &sidecar_dst);
            }
        }
        on_progress(FfmpegProgress {
            out_time_secs: total_dur,
            fraction: 1.0,
            eta_seconds: Some(0.0),
            finished: true,
            ..Default::default()
        });
        Ok(Ok(()))
    } else {
        if !existed_before {
            let _ = std::fs::remove_file(&plan.output_path);
        }
        Ok(Err(
            "bmx couldn't merge the MXF clips, so they were merged with FFmpeg and camera metadata was not kept."
                .to_string(),
        ))
    }
}

fn run_bmx_child_with_progress<F>(
    mut cmd: Command,
    cancel: CancelFlag,
    mut on_frac: F,
) -> Result<bool, MergeError>
where
    F: FnMut(f64),
{
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return Ok(false),
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    // Always drain stderr on a dedicated thread to prevent pipe buffer deadlock.
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let (finished, watchdog) =
        crate::converter::spawn_cancel_watchdog(child.id(), std::sync::Arc::clone(&cancel));

    if let Some(out) = stdout {
        let mut reader = BufReader::new(out);
        let mut buf = [0u8; 256];
        let mut line = String::new();
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            for &b in &buf[..n] {
                if b == b'\r' || b == b'\n' {
                    if let Some(frac) = parse_bmx_progress_line(&line) {
                        on_frac(frac);
                    }
                    line.clear();
                } else {
                    line.push(b as char);
                }
            }
        }
    }

    finished.store(true, Ordering::Release);
    let _ = watchdog.join();
    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let _ = stderr_handle.join();
    if cancel.load(Ordering::Relaxed) {
        return Err(MergeError::Conversion(ConversionError::Cancelled));
    }
    Ok(status.success())
}

fn find_sony_nrt_sidecar_path(media_path: &Path) -> Option<PathBuf> {
    let stem = media_path.file_stem()?.to_str()?;
    for suffix in ["M01.XML", "M01.xml", ".XML", ".xml"] {
        let candidate = media_path.with_file_name(format!("{stem}{suffix}"));
        if candidate.is_file()
            && let Ok(text) = std::fs::read_to_string(&candidate)
            && text.contains("NonRealTimeMeta")
        {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binaries::MediaBinaries;
    use crate::probe::probe_file;
    use amc_core::{ExportPreset, MergeClip, MergeResolution, MergeTransition, TrimPlan};
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use uuid::Uuid;

    #[test]
    fn conformance_encoder_follows_the_reference_codec_settings() {
        let mut opts = PresetOptions {
            // The ProRes / Proxy settings edit the shared encoder.
            hardware_accel: HardwareAccel::VideoToolbox,
            ..Default::default()
        };
        opts.web_codec_mut(ExportPreset::H264).unwrap().hardware_accel = HardwareAccel::Nvenc;
        opts.web_codec_mut(ExportPreset::H265).unwrap().hardware_accel = HardwareAccel::Qsv;
        assert_eq!(conformance_hardware_accel(&opts, "avc1"), HardwareAccel::Nvenc);
        assert_eq!(conformance_hardware_accel(&opts, "HEVC"), HardwareAccel::Qsv);
        assert_eq!(conformance_hardware_accel(&opts, "prores"), HardwareAccel::VideoToolbox);
    }

    #[test]
    fn tv_hevc_merge_encodes_with_h265_settings() {
        let clip = |name: &str| MergeClip {
            id: Uuid::new_v4(),
            path: PathBuf::from(name),
            trim: TrimPlan::default(),
            source_duration: Some(4.0),
            has_video: true,
            has_audio: true,
            dimensions: Some((1920, 1080)),
            video_codec: Some("h264".into()),
            pixel_format: Some("yuv420p".into()),
            fps: Some(25.0),
            audio_codec: Some("aac".into()),
            audio_sample_rate: Some(48000),
            audio_channels: Some(2),
            start_timecode: None,
            pixel_aspect_ratio: None,
        };
        let plan = MergePlan {
            clips: vec![clip("a.mp4"), clip("b.mp4")],
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Fhd1080p,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: PathBuf::from("/tmp/merged.mov"),
            preset: ExportPreset::TvHevc,
        };
        let crf_after = |opts: &PresetOptions| {
            let args = plan.build_reencode_command(opts).unwrap().args;
            let pos = args.iter().position(|a| a == "-crf").expect("libx265 CRF");
            args[pos + 1].clone()
        };
        let mut opts = PresetOptions::default();
        let before = crf_after(&opts);
        // VP9's settings edit the shared quality; they must not reach TV HEVC.
        opts.quality = amc_core::CodecQualityLevel::Compact;
        assert_eq!(crf_after(&opts), before);
        let h265 = opts.web_codec_mut(ExportPreset::H265).unwrap();
        h265.quality = amc_core::CodecQualityLevel::High;
        assert_eq!(crf_after(&opts), amc_core::CodecQualityLevel::High.h265_crf().to_string());
    }

    fn generate_clip(ffmpeg: &Path, path: &Path, color_expr: &str, freq: u32, dur: u32) {
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                &format!("{color_expr}=size=320x180:rate=25:duration={dur}"),
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={freq}:duration={dur}"),
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn reads_the_container_start_from_ffmpeg_input_info() {
        let stderr = "Input #0, mpegts, from 'a.mts':\n  Duration: 00:00:06.00, start: 1.480000, bitrate: 84 kb/s\n";
        assert_eq!(parse_ffmpeg_input_start(stderr), 1.48);
        assert_eq!(parse_ffmpeg_input_start("  Duration: N/A, bitrate: N/A\n"), 0.0);
        assert_eq!(parse_ffmpeg_input_start(""), 0.0);
    }

    #[test]
    fn finds_the_keyframe_dts_to_cut_a_transport_stream_at() {
        let listing = "1.480000,1.400000,K__\n1.600000,1.440000,___\n2.480000,2.400000,K__\n2.600000,2.440000,___\n";
        assert_eq!(keyframe_cut_dts(listing, 2.48), Some(2.4));
        // A trim between keyframes cuts at the keyframe before it.
        assert_eq!(keyframe_cut_dts(listing, 2.0), Some(1.4));
        assert_eq!(keyframe_cut_dts("1.000000,N/A,K__\n", 1.0), Some(1.0));
        assert_eq!(keyframe_cut_dts(listing, 1.0), None);

        let stderr = "Input #0, mpegts, from 'a.mts':\n  Duration: 00:00:06.00, start: 1.480000\n";
        assert_eq!(parse_ffmpeg_input_format(stderr), Some("mpegts"));
        let stderr = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n";
        assert_eq!(parse_ffmpeg_input_format(stderr), Some("mov,mp4,m4a,3gp,3g2,mj2"));
    }

    #[test]
    fn stream_copy_merges_of_trimmed_transport_streams_keep_the_first_gop() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // B-frames put each keyframe's DTS before its PTS; TS starts past zero.
        let clip_path = dir.path().join("clip.ts");
        let status = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .args(["-i", "testsrc2=s=160x90:r=25:d=6", "-f", "lavfi", "-i", "sine=f=440:d=6"])
            .args(["-c:v", "libx264", "-g", "25", "-keyint_min", "25", "-sc_threshold", "0"])
            .args(["-bf", "2", "-pix_fmt", "yuv420p", "-c:a", "aac", "-f", "mpegts"])
            .arg(&clip_path)
            .status()
            .unwrap();
        assert!(status.success());
        let keyframes = crate::keyframes::probe_keyframes(&ffprobe, &clip_path).unwrap();
        let cut = keyframes.timestamps[1];
        let meta = probe_file(&ffprobe, &clip_path).unwrap();
        let mut clip = MergeClip::from_metadata(Uuid::new_v4(), clip_path.clone(), TrimPlan::default(), Some(&meta));
        clip.trim = TrimPlan { start: Some(cut), end: None };
        let mut second = clip.clone();
        second.id = Uuid::new_v4();
        // The second clip also ends at a keyframe, 3 s after its start.
        second.trim.end = Some(keyframes.timestamps[4]);
        let out = dir.path().join("out.ts");
        let plan = MergePlan {
            clips: vec![clip, second],
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: out.clone(),
            preset: ExportPreset::StreamCopy,
        };
        run_merge(&ffmpeg, &plan, &PresetOptions::default(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();

        let first_packets = |stream: &str| -> (u32, f64) {
            let count = Command::new(&ffprobe)
                .args(["-v", "error", "-count_packets", "-select_streams", stream])
                .args(["-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"])
                .arg(&out)
                .output()
                .unwrap();
            let first = Command::new(&ffprobe)
                .args(["-v", "error", "-select_streams", stream, "-read_intervals", "%+#1"])
                .args(["-show_entries", "packet=pts_time", "-of", "csv=p=0"])
                .arg(&out)
                .output()
                .unwrap();
            (
                String::from_utf8_lossy(&count.stdout).trim().parse().unwrap(),
                String::from_utf8_lossy(&first.stdout).trim().parse().unwrap(),
            )
        };
        let (video_frames, video_start) = first_packets("v:0");
        let (audio_frames, audio_start) = first_packets("a:0");
        // 5 s from the keyframe to the end, then 3 s. Cutting with `inpoint` lost a GOP each.
        assert!((200..=203).contains(&video_frames), "{video_frames} video frames");
        // The audio from each cut on, without audio from before it: 8 s of 1024-sample
        // frames, plus the B-frame delay the cut at the keyframe's DTS adds to each clip.
        assert!((346..=354).contains(&audio_frames), "{audio_frames} audio frames");
        // Video starts with the audio, less the B-frame delay (it started 1 s late).
        assert!((video_start - audio_start).abs() < 0.1, "video {video_start}, audio {audio_start}");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy().starts_with(".amc_merge_"))
            .collect();
        assert!(leftovers.is_empty(), "segments are removed: {leftovers:?}");
    }

    #[test]
    fn transport_stream_remuxes_keep_the_keyframe_when_times_are_rounded() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // NTSC frame durations and a start off the microsecond grid (the audio's, which
        // starts first) make the printed times of some keyframes round past the real ones.
        let clip_path = dir.path().join("ntsc.ts");
        let status = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .args(["-i", "testsrc2=s=160x90:r=60000/1001:d=8", "-f", "lavfi", "-i", "sine=d=8"])
            .args(["-c:v", "libx264", "-g", "23", "-keyint_min", "23", "-sc_threshold", "0"])
            .args(["-bf", "3", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .args(["-output_ts_offset", "0.000011", "-f", "mpegts"])
            .arg(&clip_path)
            .status()
            .unwrap();
        assert!(status.success());
        let container = probe_container(&ffmpeg, &clip_path);
        let keyframes = crate::keyframes::probe_keyframes(&ffprobe, &clip_path).unwrap();
        let meta = probe_file(&ffprobe, &clip_path).unwrap();
        let count_frames = |path: &Path| -> usize {
            let out = Command::new(&ffprobe)
                .args(["-v", "error", "-count_packets", "-select_streams", "v:0"])
                .args(["-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"])
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
        };
        let total = count_frames(&clip_path);
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let mut short = Vec::new();
        for (i, &start) in keyframes.timestamps.iter().enumerate().skip(1) {
            let mut clip = MergeClip::from_metadata(
                Uuid::new_v4(),
                clip_path.clone(),
                TrimPlan::default(),
                Some(&meta),
            );
            clip.trim = TrimPlan { start: Some(start), end: None };
            let segment = dir.path().join(format!("seg{i}.ts"));
            let remuxed = remux_transport_stream_segment(
                &ffprobe,
                &ffmpeg,
                &clip,
                container.start,
                &segment,
                &cancel,
            )
            .unwrap();
            assert!(remuxed);
            let frames = count_frames(&segment);
            if frames != total - i * 23 {
                short.push((i, frames));
            }
        }
        assert!(short.is_empty(), "of {total} frames, segments got {short:?}");
    }

    #[test]
    fn stream_copy_trims_count_from_the_start_of_offset_files() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // Matroska keeps the 1.48 s start offset (like camera MTS) and seeks exactly.
        let clip_path = dir.path().join("offset.mkv");
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=6:size=160x90:rate=25",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-bf",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-output_ts_offset",
                "1.48",
            ])
            .arg(&clip_path)
            .status()
            .unwrap();
        assert!(status.success());
        assert!((container_start_time(&ffmpeg, &clip_path) - 1.48).abs() < 0.01);

        let meta = probe_file(&ffprobe, &clip_path).unwrap();
        let mut clip = MergeClip::from_metadata(Uuid::new_v4(), clip_path.clone(), TrimPlan::default(), Some(&meta));
        // Keyframes every second from the start: 1.0 and 3.0 are keyframe cuts.
        clip.trim = TrimPlan { start: Some(1.0), end: Some(3.0) };
        let out = dir.path().join("out.mkv");
        let plan = MergePlan {
            clips: vec![clip],
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: out.clone(),
            preset: ExportPreset::StreamCopy,
        };
        run_merge(&ffmpeg, &plan, &PresetOptions::default(), Arc::new(AtomicBool::new(false)), |_| {}).unwrap();
        let counted = Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-count_packets",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=nb_read_packets",
                "-of",
                "csv=p=0",
            ])
            .arg(&out)
            .output()
            .unwrap();
        let frames: u32 = String::from_utf8_lossy(&counted.stdout).trim().parse().unwrap();
        // 2 s at 25 fps. Cutting at file time 1.0 instead would keep only 1.5 s.
        assert!((49..=52).contains(&frames), "kept {frames} frames of a 50-frame trim");
    }

    #[test]
    fn merges_clips_with_stream_copy_and_reencode_crossfade() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let c1_path = dir.path().join("c1.mp4");
        let c2_path = dir.path().join("c2.mp4");
        generate_clip(&ffmpeg, &c1_path, "testsrc2", 440, 2);
        generate_clip(&ffmpeg, &c2_path, "smptebars", 660, 2);

        let m1 = probe_file(&ffprobe, &c1_path).ok();
        let m2 = probe_file(&ffprobe, &c2_path).ok();
        let clips = vec![
            MergeClip::from_metadata(Uuid::new_v4(), c1_path.clone(), TrimPlan::default(), m1.as_ref()),
            MergeClip::from_metadata(Uuid::new_v4(), c2_path.clone(), TrimPlan::default(), m2.as_ref()),
        ];

        // 1. Stream Copy merge (~4.0s)
        let copy_out = dir.path().join("merged_copy.mp4");
        let copy_plan = MergePlan {
            clips: clips.clone(),
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: copy_out.clone(),
            preset: ExportPreset::H264,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        run_merge(&ffmpeg, &copy_plan, &PresetOptions::default(), cancel.clone(), |_| {}).unwrap();
        let copy_meta = probe_file(&ffprobe, &copy_out).unwrap();
        assert!(copy_meta.duration.unwrap() >= 3.7);

        // 2. Re-encode merge with 0.5s crossfade (~3.5s) and 720p upscale
        let xfade_out = dir.path().join("merged_xfade.mp4");
        let xfade_plan = MergePlan {
            clips,
            mode: MergeMode::Reencode,
            resolution: MergeResolution::Hd720p,
            transition: MergeTransition::Crossfade05s,
            fps: 25,
            output_path: xfade_out.clone(),
            preset: ExportPreset::H264,
        };
        let mut progress_count = 0usize;
        run_merge(
            &ffmpeg,
            &xfade_plan,
            &PresetOptions::default(),
            cancel,
            |_| progress_count += 1,
        )
        .unwrap();
        assert!(progress_count >= 1);
        let xfade_meta = probe_file(&ffprobe, &xfade_out).unwrap();
        assert_eq!(
            xfade_meta.primary_video().unwrap().oriented_dimensions(),
            Some((1280, 720))
        );
        let dur = xfade_meta.duration.unwrap();
        assert!(
            (dur - 3.5).abs() < 0.35,
            "expected crossfaded duration near 3.5s, got {dur}"
        );
    }

    #[test]
    fn conforms_only_mismatched_clips_and_merges_losslessly() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let c1_path = dir.path().join("ref_320.mp4");
        let c2_path = dir.path().join("other_480.mp4");
        generate_clip(&ffmpeg, &c1_path, "testsrc2", 440, 1);

        // Second clip has different resolution (480x270) and fps (30)
        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "smptebars=size=480x270:rate=30:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:duration=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&c2_path)
            .status()
            .unwrap();
        assert!(status.success());

        let m1 = probe_file(&ffprobe, &c1_path).ok();
        let m2 = probe_file(&ffprobe, &c2_path).ok();
        let clips = vec![
            MergeClip::from_metadata(Uuid::new_v4(), c1_path, TrimPlan::default(), m1.as_ref()),
            MergeClip::from_metadata(Uuid::new_v4(), c2_path, TrimPlan::default(), m2.as_ref()),
        ];

        let report = analyze_conformance(&clips, 0);
        assert_eq!(report.conforming_count(), 1);
        assert_eq!(report.non_conforming_count(), 1);

        let out_path = dir.path().join("conformed_merged.mp4");
        let plan = MergePlan {
            clips,
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: out_path.clone(),
            preset: ExportPreset::H264,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let conformed_n = run_conformance_merge(
            &ffmpeg,
            None,
            &plan,
            0,
            &PresetOptions::default(),
            cancel,
            |_| {},
        )
        .unwrap();
        assert_eq!(conformed_n, 1);

        let merged_meta = probe_file(&ffprobe, &out_path).unwrap();
        assert_eq!(
            merged_meta.primary_video().unwrap().oriented_dimensions(),
            Some((320, 180))
        );
        assert!(merged_meta.duration.unwrap() >= 1.7);
    }

    #[test]
    fn merge_with_export_stitch_markers_writes_edl_and_embeds_chapters() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let c1_path = dir.path().join("shot_a.mp4");
        let c2_path = dir.path().join("shot_b.mp4");
        generate_clip(&ffmpeg, &c1_path, "testsrc2", 440, 1);
        generate_clip(&ffmpeg, &c2_path, "smptebars", 660, 1);

        let m1 = probe_file(&ffprobe, &c1_path).ok();
        let m2 = probe_file(&ffprobe, &c2_path).ok();
        let clips = vec![
            MergeClip::from_metadata(Uuid::new_v4(), c1_path, TrimPlan::default(), m1.as_ref()),
            MergeClip::from_metadata(Uuid::new_v4(), c2_path, TrimPlan::default(), m2.as_ref()),
        ];

        let out_path = dir.path().join("stitched_with_markers.mp4");
        let plan = MergePlan {
            clips,
            mode: MergeMode::StreamCopy,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            output_path: out_path.clone(),
            preset: ExportPreset::H264,
        };
        let opts = MergeRunOptions {
            native_mxf_trimmed_merge: true,
            export_stitch_markers: true,
            ignore_stitch_timecode_trim_offset: false,
            markers: vec![TimelineMarker::new(0.5, "Hero Moment")],
            replace_existing_chapters: false,
        };
        run_merge_with_options(
            &ffmpeg,
            None,
            &plan,
            &PresetOptions::default(),
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();

        let edl_path = dir.path().join("stitched_with_markers.cuts.edl");
        assert!(edl_path.is_file(), "expected non-overwriting Resolve marker .cuts.edl sidecar");
        let edl = std::fs::read_to_string(&edl_path).unwrap();
        assert!(edl.contains("Hero Moment"));
        assert!(edl.contains("shot_a.mp4"));

        let merged_meta = probe_file(&ffprobe, &out_path).unwrap();
        assert!(
            merged_meta.chapters.len() >= 2,
            "expected embedded chapters in stitched MP4, got {:?}",
            merged_meta.chapters
        );
    }

    #[test]
    fn updates_sony_nrt_xml_duration_and_strips_stale_umid_tables() {
        let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<NonRealTimeMeta>
  <Duration value="250"/>
  <BodyUmidChangeTable><Entry/></BodyUmidChangeTable>
  <Device manufacturer="Sony"/>
</NonRealTimeMeta>"#;
        let updated = update_sony_nrt_xml_for_merge(sample, 1250);
        assert!(updated.contains(r#"<Duration value="1250"/>"#));
        assert!(!updated.contains("BodyUmidChangeTable"));
        assert!(updated.contains("Sony"));
    }

    #[test]
    fn mxf2raw_intra_check_rejects_long_gop_with_spaces_and_avc_long_gop() {
        assert!(!is_mxf2raw_info_intra_coded("essence_type : mpeg-2 long gop"));
        assert!(!is_mxf2raw_info_intra_coded("essence_type : avc_high_422_intra_no_wait_avc_high"));
        assert!(!is_mxf2raw_info_intra_coded("essence_type : unknown_essence"));
        assert!(is_mxf2raw_info_intra_coded("essence_type : avci100_1080i"));
        assert!(is_mxf2raw_info_intra_coded("essence_type : prores_422_hq"));
        assert!(is_mxf2raw_info_intra_coded("essence_type : vc3_1080p_1235"));
    }
}

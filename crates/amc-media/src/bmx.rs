use crate::converter::CancelFlag;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BmxError {
    #[error("Failed to start bmx tool: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("MXF transwrap cancelled")]
    Cancelled,
    #[error("{tool} failed (exit {code:?}): {stderr}")]
    ToolFailed {
        tool: &'static str,
        code: Option<i32>,
        stderr: String,
    },
}

/// Structured broadcast MXF summary parsed from `mxf2raw --info`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MxfInspectSummary {
    pub operational_pattern: Option<String>,
    pub clip_name: Option<String>,
    pub edit_rate: Option<String>,
    pub duration: Option<String>,
    pub start_timecode: Option<String>,
    pub track_count: usize,
    pub properties: BTreeMap<String, String>,
    pub raw_info: String,
}

/// Parses `bmxtranswrap -p` progress output (e.g. `42%` or `  42.5%`).
pub fn parse_bmx_progress_line(line: &str) -> Option<f64> {
    let trimmed = line.trim();
    let pct_str = trimmed.strip_suffix('%')?.trim();
    let pct = pct_str.parse::<f64>().ok()?;
    Some((pct / 100.0).clamp(0.0, 1.0))
}

/// Parses `mxf2raw --info` stdout into a structured `MxfInspectSummary`.
pub fn parse_mxf2raw_info(raw: &str) -> MxfInspectSummary {
    let mut summary = MxfInspectSummary {
        raw_info: raw.to_string(),
        ..Default::default()
    };

    let mut top_section = "";
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("Track #") {
            summary.track_count += 1;
            top_section = "Track";
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if trimmed.starts_with("Application") {
                top_section = "Application";
            } else if trimmed.starts_with("Files") {
                top_section = "Files";
            } else if trimmed.starts_with("Clip") {
                top_section = "Clip";
            } else {
                top_section = "";
            }
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }

        match key {
            "op_label" | "operational_pattern" | "OP" => {
                if summary.operational_pattern.is_none() {
                    summary.operational_pattern = Some(val.to_string());
                }
            }
            "name" | "clip_name" if top_section == "Clip" => {
                if summary.clip_name.is_none() {
                    summary.clip_name = Some(val.to_string());
                }
            }
            "edit_rate" if top_section == "Clip" => {
                if summary.edit_rate.is_none() {
                    summary.edit_rate = Some(val.to_string());
                }
            }
            "duration" if top_section == "Clip" => {
                if summary.duration.is_none() {
                    summary.duration = Some(val.to_string());
                }
            }
            "material" | "start_timecode"
                if top_section == "Clip"
                    && summary.start_timecode.is_none()
                    && val.contains(':') =>
            {
                summary.start_timecode = Some(val.to_string());
            }
            _ => {}
        }

        if top_section != "Application"
            && matches!(
                key,
                "op_label"
                    | "name"
                    | "edit_rate"
                    | "duration"
                    | "material"
                    | "file_source"
                    | "essence_type"
                    | "essence_container"
                    | "signal_standard"
                    | "frame_layout"
                    | "aspect_ratio"
            )
        {
            summary
                .properties
                .entry(key.to_string())
                .or_insert_with(|| val.to_string());
        }
    }

    summary
}

/// Inspects an MXF file using `mxf2raw --info --as11`.
pub fn inspect_mxf(mxf2raw_path: &Path, input: &Path) -> Result<MxfInspectSummary, BmxError> {
    let output = Command::new(mxf2raw_path)
        .args(["--info", "--as11"])
        .arg(input)
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() {
        return Err(BmxError::ToolFailed {
            tool: "mxf2raw",
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_mxf2raw_info(&stdout))
}

/// Rewraps an MXF file into a broadcast-compliant flavor (`op1a`, `rdd9`, `as11op1a`, `avid`, `imf`)
/// using `bmxtranswrap`.
#[allow(clippy::too_many_arguments)]
pub fn transwrap_mxf<F>(
    bmxtranswrap_path: &Path,
    input_mxf: &Path,
    output_target: &Path,
    clip_type: &str,
    timecode: Option<&str>,
    clip_name: Option<&str>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, BmxError>
where
    F: FnMut(f64),
{
    transwrap_mxf_with_mca(
        bmxtranswrap_path,
        input_mxf,
        output_target,
        clip_type,
        timecode,
        clip_name,
        None,
        cancel,
        on_progress,
    )
}

/// Rewraps an MXF file using `bmxtranswrap`, optionally attaching SMPTE ST 377-4
/// Multi-Channel Audio (`--track-mca-labels`) metadata generated by `amc_core::build_mca_labels_file`.
#[allow(clippy::too_many_arguments)]
pub fn transwrap_mxf_with_mca<F>(
    bmxtranswrap_path: &Path,
    input_mxf: &Path,
    output_target: &Path,
    clip_type: &str,
    timecode: Option<&str>,
    clip_name: Option<&str>,
    mca_labels_text: Option<&str>,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<PathBuf, BmxError>
where
    F: FnMut(f64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(BmxError::Cancelled);
    }

    if let Some(parent) = output_target.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    // For Avid OP-Atom (`-t avid`), `bmxtranswrap -o <prefix>` emits `<prefix>_v1.mxf`, `<prefix>_a1.mxf`, ...
    let mut avid_dir_created = false;
    let effective_output = if clip_type == "avid" {
        let dir = output_target.with_extension("avid_opatom");
        if !dir.exists() {
            avid_dir_created = true;
        }
        std::fs::create_dir_all(&dir)?;
        let stem = output_target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip");
        dir.join(stem)
    } else {
        output_target.to_path_buf()
    };

    let effective_existed_before = clip_type != "avid" && effective_output.exists();

    let mut args = vec![
        "-p".to_string(),
        "-t".to_string(),
        clip_type.to_string(),
        "-o".to_string(),
        effective_output.to_string_lossy().into_owned(),
    ];

    if let Some(tc) = timecode.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("-y".to_string());
        args.push(tc.to_string());
    }
    if let Some(name) = clip_name.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--clip".to_string());
        args.push(name.to_string());
    }

    // Write optional MCA labels to a temporary file kept alive for the child process lifetime.
    let _mca_temp_file = if let Some(labels) = mca_labels_text.filter(|s| !s.trim().is_empty()) {
        let mut tmp = tempfile::Builder::new()
            .prefix("amc_mca_labels_")
            .suffix(".txt")
            .tempfile()?;
        std::io::Write::write_all(&mut tmp, labels.as_bytes())?;
        std::io::Write::flush(&mut tmp)?;
        args.push("--track-mca-labels".to_string());
        args.push("as11".to_string());
        args.push(tmp.path().to_string_lossy().into_owned());
        Some(tmp)
    } else {
        None
    };

    args.push(input_mxf.to_string_lossy().into_owned());

    let mut child = Command::new(bmxtranswrap_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let (finished, watchdog) =
        crate::converter::spawn_cancel_watchdog(child.id(), Arc::clone(&cancel));

    if let Some(out) = stdout {
        // `bmxtranswrap -p` emits progress updates terminated by either `\r` or `\n`.
        let mut reader = BufReader::new(out);
        let mut chunk = Vec::new();
        let mut byte = [0u8; 1];
        while let Ok(n) = reader.read(&mut byte) {
            if n == 0 {
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            if byte[0] == b'\r' || byte[0] == b'\n' {
                if !chunk.is_empty() {
                    let line = String::from_utf8_lossy(&chunk);
                    if let Some(frac) = parse_bmx_progress_line(&line) {
                        on_progress(frac);
                    }
                    chunk.clear();
                }
            } else {
                chunk.push(byte[0]);
            }
        }
        if !chunk.is_empty() {
            let line = String::from_utf8_lossy(&chunk);
            if let Some(frac) = parse_bmx_progress_line(&line) {
                on_progress(frac);
            }
        }
    }

    // Join watchdog before reaping child so PID cannot be reused and signalled.
    finished.store(true, Ordering::Release);
    let _ = watchdog.join();
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        if clip_type == "avid" {
            if avid_dir_created && let Some(dir) = effective_output.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        } else if !effective_existed_before {
            let _ = std::fs::remove_file(&effective_output);
        }
        return Err(BmxError::Cancelled);
    }

    if !status.success() {
        if clip_type == "avid" {
            if avid_dir_created && let Some(dir) = effective_output.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        } else if !effective_existed_before {
            let _ = std::fs::remove_file(&effective_output);
        }
        return Err(BmxError::ToolFailed {
            tool: "bmxtranswrap",
            code: status.code(),
            stderr: amc_core::extract_wrapper_error_reason("bmxtranswrap", &stderr_text),
        });
    }

    on_progress(1.0);
    Ok(if clip_type == "avid" {
        effective_output
            .parent()
            .unwrap_or(output_target)
            .to_path_buf()
    } else {
        effective_output
    })
}

/// Rewraps an FFmpeg-produced MXF file in-place using `bmxtranswrap`.
/// Leaves the original file untouched if `bmxtranswrap` fails.
#[allow(clippy::too_many_arguments)]
pub fn rewrap_mxf_in_place<F>(
    bmxtranswrap_path: &Path,
    mxf_path: &Path,
    clip_type: &str,
    timecode: Option<&str>,
    clip_name: Option<&str>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, BmxError>
where
    F: FnMut(f64),
{
    rewrap_mxf_in_place_with_mca(
        bmxtranswrap_path,
        mxf_path,
        clip_type,
        timecode,
        clip_name,
        None,
        cancel,
        on_progress,
    )
}

/// Rewraps an FFmpeg-produced MXF file in-place using `bmxtranswrap` with optional MCA labels.
#[allow(clippy::too_many_arguments)]
pub fn rewrap_mxf_in_place_with_mca<F>(
    bmxtranswrap_path: &Path,
    mxf_path: &Path,
    clip_type: &str,
    timecode: Option<&str>,
    clip_name: Option<&str>,
    mca_labels_text: Option<&str>,
    cancel: CancelFlag,
    on_progress: F,
) -> Result<PathBuf, BmxError>
where
    F: FnMut(f64),
{
    if clip_type == "avid" {
        let out_dir = transwrap_mxf_with_mca(
            bmxtranswrap_path,
            mxf_path,
            mxf_path,
            clip_type,
            timecode,
            clip_name,
            mca_labels_text,
            cancel,
            on_progress,
        )?;
        let _ = std::fs::remove_file(mxf_path);
        return Ok(out_dir);
    }

    let tmp_name = format!(
        ".{}.bmx_tmp-{}.mxf",
        mxf_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output"),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_out = mxf_path.with_file_name(tmp_name);
    let res = transwrap_mxf_with_mca(
        bmxtranswrap_path,
        mxf_path,
        &tmp_out,
        clip_type,
        timecode,
        clip_name,
        mca_labels_text,
        cancel,
        on_progress,
    );
    match res {
        Ok(_) => {
            if let Err(err) = std::fs::rename(&tmp_out, mxf_path) {
                let _ = std::fs::remove_file(&tmp_out);
                return Err(err.into());
            }
            Ok(mxf_path.to_path_buf())
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_out);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use crate::binaries::MediaBinaries;
    use crate::converter::run_conversion;
    use amc_core::{ExportPreset, FfmpegCommandBuilder, PresetOptions, TrimPlan};

    #[test]
    fn parses_bmx_progress_and_info_output() {
        assert!((parse_bmx_progress_line(" 45% ").unwrap() - 0.45).abs() < 1e-6);
        assert!(parse_bmx_progress_line("Info: done").is_none());

        let sample = r#"
Clip
  name            : A001_C001
  op_label        : OP1a
  edit_rate       : 25/1
  duration        : 00:00:02:00 (count='50')
  start_timecodes :
    material      : 01:00:00:00
Track #0:
  essence_type    : MPEG-2 Long GOP
Track #1:
  essence_type    : PCM
"#;
        let info = parse_mxf2raw_info(sample);
        assert_eq!(info.clip_name.as_deref(), Some("A001_C001"));
        assert_eq!(info.operational_pattern.as_deref(), Some("OP1a"));
        assert_eq!(info.edit_rate.as_deref(), Some("25/1"));
        assert_eq!(info.start_timecode.as_deref(), Some("01:00:00:00"));
        assert_eq!(info.track_count, 2);
    }

    #[test]
    fn transwraps_xdcam_mxf_to_rdd9_and_inspects_with_mxf2raw() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(bmxtranswrap), Some(mxf2raw)) =
            (bins.ffmpeg, bins.bmxtranswrap, bins.mxf2raw)
        else {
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
                "testsrc2=size=1920x1080:rate=25:duration=0.4",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=0.4",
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

        let mxf_path = dir.path().join("broadcast_xdcam.mxf");
        let cmd = FfmpegCommandBuilder::build(
            &src,
            &mxf_path,
            ExportPreset::XdcamHd422,
            &PresetOptions::default(),
            &TrimPlan::default(),
            Some(0.4),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        run_conversion(&ffmpeg, &cmd, cancel.clone(), |_| {}).unwrap();
        assert!(mxf_path.is_file());

        rewrap_mxf_in_place(
            &bmxtranswrap,
            &mxf_path,
            "rdd9",
            Some("01:00:00:00"),
            Some("AMC_XDCAM_TEST"),
            cancel,
            |_| {},
        )
        .unwrap();

        let summary = inspect_mxf(&mxf2raw, &mxf_path).unwrap();
        assert_eq!(summary.clip_name.as_deref(), Some("AMC_XDCAM_TEST"));
        assert_eq!(summary.start_timecode.as_deref(), Some("01:00:00:00"));
        assert!(summary.track_count >= 2);
    }
}

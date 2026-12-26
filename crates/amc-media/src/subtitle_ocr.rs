use crate::converter::CancelFlag;
use crate::probe::probe_file;
use amc_core::{
    BitmapSubtitleFormat, BitmapSubtitleFrame, BitmapSubtitleTrack, SubtitleOcrConfig,
    SubtitleOcrParseError, TranscriptSegment, cleanup_ocr_text, format_srt, parse_pgs_sup,
    parse_vobsub_idx_sub,
};
use image::{GrayImage, ImageFormat};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SubtitleOcrError {
    #[error("Failed to run helper process: {0}")]
    Io(#[from] std::io::Error),
    #[error("FFprobe error: {0}")]
    Probe(String),
    #[error("Subtitle extraction failed: {0}")]
    ExtractFailed(String),
    #[error("Bitmap subtitle parse error: {0}")]
    Parse(#[from] SubtitleOcrParseError),
    #[error("Tesseract OCR failed: {0}")]
    TesseractFailed(String),
    #[error("No bitmap subtitle tracks (PGS/VOBSUB) found in media file")]
    NoBitmapTracks,
    #[error("Subtitle OCR cancelled")]
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct SubtitleOcrProgress {
    pub fraction: f64,
    pub stage: String,
    pub completed_frames: usize,
    pub total_frames: usize,
}

#[derive(Debug, Clone)]
pub struct SubtitleOcrResult {
    pub srt_path: PathBuf,
    pub segments: Vec<TranscriptSegment>,
    pub total_bitmap_frames: usize,
    pub format: BitmapSubtitleFormat,
}

/// Maps an ISO 639-1 / ISO 639-2 / BCP-47 subtitle stream language tag to a Tesseract traineddata code.
pub fn map_stream_language_to_tesseract(raw: &str) -> Option<&'static str> {
    let base = raw
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match base.as_str() {
        "en" | "eng" => Some("eng"),
        "no" | "nb" | "nn" | "nor" | "nob" | "nno" => Some("nor"),
        "sv" | "swe" => Some("swe"),
        "da" | "dan" => Some("dan"),
        "de" | "deu" | "ger" => Some("deu"),
        "fr" | "fra" | "fre" => Some("fra"),
        "es" | "spa" => Some("spa"),
        "it" | "ita" => Some("ita"),
        "pt" | "por" => Some("por"),
        "nl" | "nld" | "dut" => Some("nld"),
        "pl" | "pol" => Some("pol"),
        "fi" | "fin" => Some("fin"),
        "ru" | "rus" => Some("rus"),
        "ja" | "jpn" => Some("jpn"),
        "ko" | "kor" => Some("kor"),
        "zh" | "zho" | "chi" => Some("chi_sim"),
        "ar" | "ara" => Some("ara"),
        "tr" | "tur" => Some("tur"),
        "cs" | "ces" | "cze" => Some("ces"),
        "hu" | "hun" => Some("hun"),
        "el" | "ell" | "gre" => Some("ell"),
        "uk" | "ukr" => Some("ukr"),
        "is" | "isl" | "ice" => Some("isl"),
        _ => None,
    }
}

/// Lists embedded PGS / VOBSUB bitmap subtitle tracks in a container via `ffprobe`.
pub fn list_bitmap_subtitle_tracks(
    ffprobe_path: &Path,
    input: &Path,
) -> Result<Vec<BitmapSubtitleTrack>, SubtitleOcrError> {
    let meta = probe_file(ffprobe_path, input).map_err(|e| SubtitleOcrError::Probe(e.to_string()))?;
    let mut tracks = Vec::new();
    for (sub_idx, sub) in meta.subtitle_streams.iter().enumerate() {
        let Some(codec) = sub.codec.as_deref() else {
            continue;
        };
        let Some(format) = BitmapSubtitleFormat::from_codec_name(codec) else {
            continue;
        };
        tracks.push(BitmapSubtitleTrack {
            stream_index: sub.index.unwrap_or(sub_idx),
            subtitle_index: sub_idx,
            codec_name: codec.to_string(),
            language: sub.language.clone(),
            title: sub.title.clone(),
            format,
        });
    }
    Ok(tracks)
}

/// Encodes a decoded `BitmapSubtitleFrame` into high-contrast black-on-white PNG bytes for Tesseract.
pub fn encode_frame_for_ocr_png(frame: &BitmapSubtitleFrame) -> Result<Vec<u8>, SubtitleOcrError> {
    let (w, h, luma) = frame.to_ocr_luma_padded(14);
    let img = GrayImage::from_raw(w, h, luma).ok_or_else(|| {
        SubtitleOcrError::ExtractFailed(format!("Invalid OCR bitmap dimensions {w}x{h}"))
    })?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)
        .map_err(|e| SubtitleOcrError::ExtractFailed(format!("PNG encode failed: {e}")))?;
    Ok(out.into_inner())
}

/// Runs bitmap subtitle OCR on either:
/// - a standalone Blu-ray `.sup` file,
/// - a standalone DVD `.idx` (with sibling `.sub`) file, or
/// - an embedded PGS / VOBSUB subtitle track inside a media container (`.mkv`, `.m2ts`, `.ts`, etc.).
#[allow(clippy::too_many_arguments)]
pub fn run_bitmap_subtitle_ocr<F>(
    ffmpeg_path: Option<&Path>,
    ffprobe_path: Option<&Path>,
    tesseract_path: &Path,
    input: &Path,
    subtitle_track_index: Option<usize>,
    config: &SubtitleOcrConfig,
    output_srt_path: &Path,
    cancel_flag: CancelFlag,
    mut on_progress: F,
) -> Result<SubtitleOcrResult, SubtitleOcrError>
where
    F: FnMut(SubtitleOcrProgress),
{
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(SubtitleOcrError::Cancelled);
    }

    on_progress(SubtitleOcrProgress {
        fraction: 0.02,
        stage: "Loading bitmap subtitle stream…".into(),
        completed_frames: 0,
        total_frames: 0,
    });

    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let (format, mut frames, detected_stream_lang) = if ext == "sup" {
        let bytes = fs::read(input)?;
        (BitmapSubtitleFormat::Pgs, parse_pgs_sup(&bytes)?, None)
    } else if ext == "idx" {
        let idx_text = fs::read_to_string(input)?;
        let sub_path = {
            let lower = input.with_extension("sub");
            if lower.is_file() {
                lower
            } else {
                let upper = input.with_extension("SUB");
                if upper.is_file() { upper } else { lower }
            }
        };
        let sub_bytes = fs::read(&sub_path).map_err(|e| {
            SubtitleOcrError::ExtractFailed(format!(
                "Missing sibling .sub file ({}): {e}",
                sub_path.display()
            ))
        })?;
        (
            BitmapSubtitleFormat::VobSub,
            parse_vobsub_idx_sub(&idx_text, &sub_bytes)?,
            None,
        )
    } else {
        let ffmpeg = ffmpeg_path.ok_or_else(|| {
            SubtitleOcrError::ExtractFailed("ffmpeg is required to extract embedded subtitle tracks".into())
        })?;
        let ffprobe = ffprobe_path.ok_or_else(|| {
            SubtitleOcrError::ExtractFailed("ffprobe is required to inspect embedded subtitle tracks".into())
        })?;
        let tracks = list_bitmap_subtitle_tracks(ffprobe, input)?;
        if tracks.is_empty() {
            return Err(SubtitleOcrError::NoBitmapTracks);
        }
        let chosen = if let Some(idx) = subtitle_track_index {
            tracks
                .iter()
                .find(|t| t.subtitle_index == idx)
                .cloned()
                .ok_or_else(|| {
                    SubtitleOcrError::ExtractFailed(format!(
                        "Requested bitmap subtitle track index {idx} not found (available: {})",
                        tracks
                            .iter()
                            .map(|t| t.subtitle_index.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?
        } else {
            tracks[0].clone()
        };
        let tmp_dir = tempfile::tempdir()?;
        match chosen.format {
            BitmapSubtitleFormat::Pgs => {
                let sup_out = tmp_dir.path().join("track.sup");
                let mut cmd = Command::new(ffmpeg);
                cmd.args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-y",
                    "-i",
                ])
                .arg(input)
                .args([
                    "-map",
                    &format!("0:s:{}", chosen.subtitle_index),
                    "-c:s",
                    "copy",
                    "-f",
                    "sup",
                ])
                .arg(&sup_out);
                let out = run_cancellable_command(cmd, &cancel_flag)?;
                if !out.status.success() || !sup_out.is_file() {
                    return Err(SubtitleOcrError::ExtractFailed(
                        String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    ));
                }
                let bytes = fs::read(&sup_out)?;
                (
                    BitmapSubtitleFormat::Pgs,
                    parse_pgs_sup(&bytes)?,
                    chosen.language.clone(),
                )
            }
            BitmapSubtitleFormat::VobSub => {
                // Use bundled or system mkvextract if available, otherwise report clear guidance.
                let mkvextract = crate::binaries::resolve_bundled_or_system_binary(
                    "mkvextract",
                    "AMC_MKVEXTRACT_PATH",
                );
                if let Some(mkv_bin) = mkvextract {
                    let base = tmp_dir.path().join("track");
                    let mut cmd = Command::new(mkv_bin);
                    cmd.arg(input)
                        .arg("tracks")
                        .arg(format!("{}:{}", chosen.stream_index, base.display()));
                    let out = run_cancellable_command(cmd, &cancel_flag)?;
                    let idx_path = base.with_extension("idx");
                    let sub_path = base.with_extension("sub");
                    if out.status.success() && idx_path.is_file() && sub_path.is_file() {
                        let idx_text = fs::read_to_string(&idx_path)?;
                        let sub_bytes = fs::read(&sub_path)?;
                        (
                            BitmapSubtitleFormat::VobSub,
                            parse_vobsub_idx_sub(&idx_text, &sub_bytes)?,
                            chosen.language.clone(),
                        )
                    } else {
                        return Err(SubtitleOcrError::ExtractFailed(
                            "mkvextract failed to extract VOBSUB track".into(),
                        ));
                    }
                } else {
                    return Err(SubtitleOcrError::ExtractFailed(
                        "Extracting embedded DVD VOBSUB tracks requires mkvextract (or pass a standalone .idx + .sub pair)".into(),
                    ));
                }
            }
        }
    };

    // Clip to optional trim range
    if config.trim_start.is_some() || config.trim_end.is_some() {
        let start = config.trim_start.unwrap_or(0.0);
        frames = frames
            .into_iter()
            .filter_map(|f| f.clipped(start, config.trim_end))
            .collect();
    }

    if frames.is_empty() {
        return Err(SubtitleOcrError::Parse(SubtitleOcrParseError::NoFrames));
    }

    let total = frames.len();
    // Respect an explicit user language selection (e.g. `eng+nor` or manual override on a mistagged
    // track). Auto-detect from embedded subtitle stream metadata only when language is empty or "auto".
    let requested_lang = config.language.trim();
    let auto_lang = if requested_lang.is_empty() || requested_lang.eq_ignore_ascii_case("auto") {
        detected_stream_lang
            .as_deref()
            .and_then(map_stream_language_to_tesseract)
            .filter(|code| {
                let installed = list_tesseract_languages(tesseract_path);
                installed.is_empty() || installed.iter().any(|l| l == code)
            })
    } else {
        None
    };
    let lang = if let Some(detected) = auto_lang {
        detected
    } else if requested_lang.is_empty() || requested_lang.eq_ignore_ascii_case("auto") {
        "eng"
    } else {
        requested_lang
    };

    let tmp_dir = tempfile::tempdir()?;
    let tessdata_prefix =
        resolve_tessdata_prefix_for_lang(tesseract_path, lang, Some(tmp_dir.path()));

    // Parallelize Tesseract OCR across a bounded worker pool (up to 4 workers) for 3-4x speedup
    // on feature-length PGS/VOBSUB streams while preserving exact cue ordering and cancellation.
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 4)
        .min(total);
    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let completed = std::sync::atomic::AtomicUsize::new(0);
    let consecutive_failures = std::sync::atomic::AtomicUsize::new(0);
    let fatal_error: std::sync::Mutex<Option<SubtitleOcrError>> = std::sync::Mutex::new(None);
    let results: std::sync::Mutex<Vec<Option<String>>> =
        std::sync::Mutex::new(vec![None; total]);
    let (prog_tx, prog_rx) = std::sync::mpsc::channel::<SubtitleOcrProgress>();
    const MAX_CONSECUTIVE_FAILURES: usize = 5;

    std::thread::scope(|scope| {
        for worker_id in 0..worker_count {
            let frames_ref = &frames;
            let cancel_ref = &cancel_flag;
            let next_ref = &next_idx;
            let completed_ref = &completed;
            let consec_ref = &consecutive_failures;
            let fatal_ref = &fatal_error;
            let results_ref = &results;
            let tx_worker = prog_tx.clone();
            let tessdata_ref = &tessdata_prefix;
            let png_path = tmp_dir.path().join(format!("cue_w{worker_id}.png"));

            scope.spawn(move || {
                loop {
                    if cancel_ref.load(Ordering::Relaxed) {
                        let mut guard = fatal_ref.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(SubtitleOcrError::Cancelled);
                        }
                        break;
                    }
                    if fatal_ref.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= total {
                        break;
                    }
                    let frame = &frames_ref[idx];
                    let png_bytes = match encode_frame_for_ocr_png(frame) {
                        Ok(b) => b,
                        Err(e) => {
                            let mut guard = fatal_ref.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.is_none() {
                                *guard = Some(e);
                            }
                            break;
                        }
                    };
                    if let Err(e) = fs::write(&png_path, &png_bytes) {
                        let mut guard = fatal_ref.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(SubtitleOcrError::Io(e));
                        }
                        break;
                    }

                    let mut cmd = Command::new(tesseract_path);
                    if let Some(prefix) = tessdata_ref {
                        cmd.env("TESSDATA_PREFIX", prefix);
                    }
                    cmd.arg(&png_path)
                        .arg("stdout")
                        .args(["-l", lang, "--psm", "6"]);
                    let out = match run_cancellable_command_with_timeout(
                        cmd,
                        cancel_ref,
                        Some(std::time::Duration::from_secs(10)),
                    ) {
                        Ok(o) => o,
                        Err(e) => {
                            let mut guard = fatal_ref.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.is_none() {
                                *guard = Some(e);
                            }
                            break;
                        }
                    };

                    if !out.status.success() {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        let detail = if err.is_empty() {
                            format!("tesseract exited with status {}", out.status)
                        } else {
                            err
                        };
                        let fails = consec_ref.fetch_add(1, Ordering::Relaxed) + 1;
                        if fails >= MAX_CONSECUTIVE_FAILURES.min(total) {
                            let mut guard = fatal_ref.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.is_none() {
                                *guard = Some(SubtitleOcrError::TesseractFailed(detail));
                            }
                            break;
                        }
                    } else {
                        consec_ref.store(0, Ordering::Relaxed);
                        let text = cleanup_ocr_text(&String::from_utf8_lossy(&out.stdout));
                        if !text.is_empty() {
                            results_ref.lock().unwrap_or_else(|e| e.into_inner())[idx] = Some(text);
                        }
                    }

                    let done = completed_ref.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = tx_worker.send(SubtitleOcrProgress {
                        fraction: 0.05 + 0.90 * (done as f64 / total as f64),
                        stage: format!("OCR cue {done}/{total}…"),
                        completed_frames: done,
                        total_frames: total,
                    });
                }
            });
        }
        drop(prog_tx);
        for prog in prog_rx {
            on_progress(prog);
        }
    });

    if let Some(err) = fatal_error
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
    {
        return Err(err);
    }
    let ordered_texts = results.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut segments = Vec::with_capacity(total);
    for (idx, text_opt) in ordered_texts.into_iter().enumerate() {
        if let Some(text) = text_opt {
            let next_index = segments.len() + 1;
            segments.push(TranscriptSegment {
                index: next_index,
                start_secs: frames[idx].start_secs,
                end_secs: frames[idx].end_secs,
                text,
                words: Vec::new(),
            });
        }
    }

    let (resolved_out_dir, explicit_file_target) = resolve_ocr_output_target(output_srt_path, input);
    std::fs::create_dir_all(&resolved_out_dir)?;
    let srt = format_srt(&segments);
    let final_srt_path = if let Some(explicit) = explicit_file_target {
        // Explicit custom filename requested (e.g. MCP `output_srt`) — honor it atomically.
        amc_core::atomic_write_string(&explicit, &srt)?;
        explicit
    } else {
        let mut ledger = amc_core::SubtitleSrtOwnershipLedger::load_default();
        let published = ledger.publish_srt(
            &resolved_out_dir,
            input,
            amc_core::SubtitleSrtMethod::Ocr,
            &srt,
        )?;
        let _ = ledger.save_default();
        published
    };

    on_progress(SubtitleOcrProgress {
        fraction: 1.0,
        stage: format!("Wrote {} cues to SRT", segments.len()),
        completed_frames: total,
        total_frames: total,
    });

    Ok(SubtitleOcrResult {
        srt_path: final_srt_path,
        segments,
        total_bitmap_frames: total,
        format,
    })
}

/// Resolves `output_srt_path` into `(output_dir, optional_explicit_file_path)`.
///
/// If a caller passes an existing directory (or the canonical `<out_dir>/<stem>.srt`),
/// returns `None` as the explicit target so `SubtitleSrtOwnershipLedger::publish_srt`
/// handles collision-safe publication without failing with `EISDIR`.
fn resolve_ocr_output_target(output_srt_path: &Path, input: &Path) -> (PathBuf, Option<PathBuf>) {
    if output_srt_path.is_dir() {
        return (output_srt_path.to_path_buf(), None);
    }
    let out_dir = output_srt_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let default_stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let default_srt = out_dir.join(format!("{default_stem}.srt"));
    if output_srt_path == default_srt {
        (out_dir, None)
    } else {
        (out_dir, Some(output_srt_path.to_path_buf()))
    }
}

/// Validates a Tesseract language specification (`"auto"` or `+`-separated alphanumeric/underscore
/// language pack identifiers such as `"eng"` or `"eng+nor"`), preventing path traversal or
/// option injection when constructing `<lang>.traineddata` paths or invoking `tesseract -l`.
pub fn is_valid_tesseract_language(lang: &str) -> bool {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.eq_ignore_ascii_case("auto") {
        return true;
    }
    trimmed.split('+').all(|seg| {
        let s = seg.trim();
        !s.is_empty()
            && s.len() <= 32
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// Resolves `TESSDATA_PREFIX` for single or combined (`eng+nor`) language specs.
/// If requested languages are split across `user_tesseract_tessdata_dir()` and system/bundled
/// `tessdata`, stages a merged `tessdata` directory inside `scratch_root` via symlinks/copies
/// so Tesseract can load all requested `.traineddata` packs simultaneously.
fn resolve_tessdata_prefix_for_lang(
    tesseract_path: &Path,
    lang: &str,
    scratch_root: Option<&Path>,
) -> Option<PathBuf> {
    let langs: Vec<&str> = lang
        .split('+')
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .collect();
    let user_dir = user_tesseract_tessdata_dir().filter(|d| d.is_dir());
    let sys_dir = find_tesseract_tessdata_dir(Some(tesseract_path));

    if !langs.is_empty()
        && let Some(ref ud) = user_dir
        && langs
            .iter()
            .all(|l| ud.join(format!("{l}.traineddata")).is_file())
    {
        return Some(ud.clone());
    }
    if !langs.is_empty()
        && let Some(ref sd) = sys_dir
        && langs
            .iter()
            .all(|l| sd.join(format!("{l}.traineddata")).is_file())
    {
        return Some(sd.clone());
    }

    // Combined language spec split across user + system tessdata dirs: assemble a merged dir.
    if langs.len() > 1
        && let Some(scratch) = scratch_root
    {
        let merged = scratch.join("merged_tessdata");
        if fs::create_dir_all(&merged).is_ok() {
            let mut found_all = true;
            for l in &langs {
                let fname = format!("{l}.traineddata");
                let src = user_dir
                    .as_ref()
                    .map(|d| d.join(&fname))
                    .filter(|p| p.is_file())
                    .or_else(|| {
                        sys_dir
                            .as_ref()
                            .map(|d| d.join(&fname))
                            .filter(|p| p.is_file())
                    });
                if let Some(src_path) = src {
                    let dst_path = merged.join(&fname);
                    #[cfg(unix)]
                    let linked = std::os::unix::fs::symlink(&src_path, &dst_path).is_ok();
                    #[cfg(not(unix))]
                    let linked = false;
                    if !linked && fs::copy(&src_path, &dst_path).is_err() {
                        found_all = false;
                        break;
                    }
                } else {
                    found_all = false;
                    break;
                }
            }
            if found_all {
                return Some(merged);
            }
        }
    }

    sys_dir.or(user_dir)
}

fn run_cancellable_command(
    cmd: Command,
    cancel: &CancelFlag,
) -> Result<std::process::Output, SubtitleOcrError> {
    run_cancellable_command_with_timeout(cmd, cancel, None)
}

fn run_cancellable_command_with_timeout(
    mut cmd: Command,
    cancel: &CancelFlag,
    timeout: Option<std::time::Duration>,
) -> Result<std::process::Output, SubtitleOcrError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(SubtitleOcrError::Cancelled);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout {
            let _ = std::io::Read::read_to_end(&mut s, &mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = std::io::Read::read_to_end(&mut s, &mut buf);
        }
        buf
    });
    let (status, timed_out) =
        crate::converter::wait_child_cancellable_with_timeout(&mut child, cancel, timeout)?;
    let stdout_bytes = out_handle.join().unwrap_or_default();
    let mut stderr_bytes = err_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Err(SubtitleOcrError::Cancelled);
    }
    if timed_out && !status.success() && stderr_bytes.is_empty() {
        stderr_bytes = b"tesseract timed out on subtitle frame (>10s)".to_vec();
    }
    Ok(std::process::Output {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
    })
}

/// Locates Tesseract's `tessdata` directory from bundled app directories, `TESSDATA_PREFIX`,
/// `tesseract --list-langs`, or common Linux/macOS system locations.
pub fn find_tesseract_tessdata_dir(tesseract_path: Option<&Path>) -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("TESSDATA_PREFIX") {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Some(exe) = crate::binaries::current_exe_resolved() {
        if let Some(dir) = exe.parent() {
            for candidate in [
                dir.join("tessdata"),
                dir.join("..").join("tessdata"),
                dir.join("..")
                    .join("share")
                    .join("aagedal-media-converter")
                    .join("tessdata"),
                dir.join("..").join("share").join("tessdata"),
                dir.join("..").join("Resources").join("tessdata"),
            ] {
                if candidate.is_dir() {
                    return Some(candidate);
                }
            }
        }
        if let Some(dist) = crate::binaries::dev_media_build_dist_dir(&exe) {
            let cand = dist.join("tessdata");
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    if let Some(bin) = tesseract_path {
        if let Some(dir) = bin.parent() {
            for candidate in [
                dir.join("tessdata"),
                dir.join("..").join("tessdata"),
                dir.join("..").join("share").join("tessdata"),
                dir.join("..")
                    .join("share")
                    .join("aagedal-media-converter")
                    .join("tessdata"),
            ] {
                if candidate.is_dir() {
                    return Some(candidate);
                }
            }
        }
        if let Ok(out) = Command::new(bin)
            .arg("--list-langs")
            .stdin(Stdio::null())
            .output()
        {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            for line in text.lines() {
                if let Some(start) = line.find('"')
                    && let Some(end) = line[start + 1..].find('"')
                {
                    let candidate = PathBuf::from(&line[start + 1..start + 1 + end]);
                    if candidate.is_dir() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    for candidate in [
        "/usr/share/tessdata",
        "/usr/share/tesseract-ocr/5/tessdata",
        "/usr/share/tesseract-ocr/4.00/tessdata",
        "/opt/homebrew/share/tessdata",
        "/usr/local/share/tessdata",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

/// Returns the user-writable tessdata directory fallback (`~/.local/share/AagedalMediaConverter/tessdata`
/// or similar platform data dir), creating it on demand when revealed.
pub fn user_tesseract_tessdata_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        .map(|d| d.data_local_dir().join("tessdata"))
}

/// Returns the first version line reported by `tesseract --version`.
pub fn tesseract_version_string(tesseract_path: &Path) -> Option<String> {
    let out = Command::new(tesseract_path)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    combined
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

/// Lists installed Tesseract language packs (`tesseract --list-langs` + bundled & user `tessdata` dirs).
pub fn list_tesseract_languages(tesseract_path: &Path) -> Vec<String> {
    let mut langs = std::collections::BTreeSet::new();
    let bundled_tessdata = find_tesseract_tessdata_dir(Some(tesseract_path));
    let mut cmd = Command::new(tesseract_path);
    cmd.arg("--list-langs").stdin(Stdio::null());
    if let Some(dir) = bundled_tessdata.as_deref() {
        cmd.env("TESSDATA_PREFIX", dir);
    }
    if let Ok(out) = cmd.output() {
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for line in text.lines().map(str::trim) {
            if !line.is_empty()
                && !line.starts_with("List of available")
                && !line.contains(' ')
                && line != "osd"
            {
                langs.insert(line.to_string());
            }
        }
    }
    for dir_opt in [bundled_tessdata, user_tesseract_tessdata_dir()] {
        if let Some(dir) = dir_opt
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("traineddata")
                    && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                    && stem != "osd"
                {
                    langs.insert(stem.to_string());
                }
            }
        }
    }
    langs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_bitmap_subtitle_frame_to_valid_png() {
        let frame = BitmapSubtitleFrame {
            start_secs: 1.0,
            end_secs: 3.0,
            width: 8,
            height: 4,
            rgba: vec![255u8; 8 * 4 * 4],
        };
        let png = encode_frame_for_ocr_png(&frame).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }

    #[test]
    fn maps_iso_subtitle_languages_to_tesseract_codes() {
        assert_eq!(map_stream_language_to_tesseract("en-US"), Some("eng"));
        assert_eq!(map_stream_language_to_tesseract("nob"), Some("nor"));
        assert_eq!(map_stream_language_to_tesseract("ger"), Some("deu"));
        assert_eq!(map_stream_language_to_tesseract("fre"), Some("fra"));
        assert_eq!(map_stream_language_to_tesseract("zh-Hans"), Some("chi_sim"));
        assert_eq!(map_stream_language_to_tesseract("und"), None);
    }

    #[test]
    fn resolves_directory_and_default_ocr_targets_to_ledger_publication() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("movie.mkv");

        // Passing an existing directory routes through SubtitleSrtOwnershipLedger (no EISDIR)
        let (out_dir, explicit) = resolve_ocr_output_target(dir.path(), &input);
        assert_eq!(out_dir, dir.path());
        assert!(explicit.is_none());

        // Passing canonical <dir>/<stem>.srt also routes through ledger
        let default_srt = dir.path().join("movie.srt");
        let (out_dir2, explicit2) = resolve_ocr_output_target(&default_srt, &input);
        assert_eq!(out_dir2, dir.path());
        assert!(explicit2.is_none());

        // Passing an explicit custom filename honors the explicit target
        let custom_srt = dir.path().join("custom_track.srt");
        let (out_dir3, explicit3) = resolve_ocr_output_target(&custom_srt, &input);
        assert_eq!(out_dir3, dir.path());
        assert_eq!(explicit3.as_deref(), Some(custom_srt.as_path()));
    }
}

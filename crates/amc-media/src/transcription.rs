use crate::analytics::ffmpeg_supports_filter;
use crate::binaries::resolve_silero_vad_model;
use crate::converter::CancelFlag;
use crate::wav2vec2::find_local_wav2vec2_model;
use amc_core::{
    SubtitleSrtMethod, SubtitleSrtOwnershipLedger, TranscriptFormat, TranscriptSegment,
    WhisperConfig, WhisperModel, build_ffmpeg_whisper_filter_with_options,
    build_whisper_cpp_args_with_vad, format_srt_wrapped, format_txt, format_vtt_wrapped, parse_srt,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct WhisperProgress {
    pub fraction: f64,
    pub stage: String,
}

#[derive(Debug, Clone)]
pub struct TranscriptionResult {
    pub output_path: PathBuf,
    pub srt_path: PathBuf,
    pub segments: Vec<TranscriptSegment>,
    pub vad_used: bool,
    pub wav2vec2_aligned_words: usize,
}

#[derive(Debug, Error)]
pub enum TranscriptionError {
    #[error("Failed to start process: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Transcription cancelled")]
    Cancelled,
    #[error("Whisper GGML model file not found. Select a .bin model file (e.g. ggml-base.bin).")]
    MissingModel,
    #[error("Neither Whisper CLI nor FFmpeg built-in af_whisper filter is available.")]
    MissingBackend,
    #[error("FFmpeg audio extraction failed: {0}")]
    AudioExtractFailed(String),
    #[error("Whisper exited with code {code:?}: {stderr}")]
    WhisperFailed { code: Option<i32>, stderr: String },
}

/// Returns true when the given FFmpeg binary includes the built-in `whisper` (`af_whisper`) filter.
pub fn ffmpeg_supports_whisper(ffmpeg_path: &Path) -> bool {
    ffmpeg_supports_filter(ffmpeg_path, "whisper")
}

/// Returns true when the FFmpeg `whisper` filter exposes the `initial_prompt` option (present in
/// Aagedal's patched FFmpeg 9.1 build, absent in stock upstream FFmpeg 8.0+).
pub fn ffmpeg_whisper_supports_initial_prompt(ffmpeg_path: &Path) -> bool {
    let Ok(out) = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-h", "filter=whisper"])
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
    );
    text.contains("initial_prompt")
}

/// Parses `whisper.cpp` progress lines like `whisper_print_progress_callback: progress = 42%`.
/// Parses FFmpeg stderr progress timestamps (`time=HH:MM:SS.xx`) into seconds.
pub fn parse_ffmpeg_time_secs(line: &str) -> Option<f64> {
    let idx = line.find("time=")?;
    let rest = &line[idx + 5..];
    let tok = rest.split_whitespace().next()?;
    let parts: Vec<&str> = tok.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h = parts[0].parse::<f64>().ok()?;
    let m = parts[1].parse::<f64>().ok()?;
    let s = parts[2].parse::<f64>().ok()?;
    if h.is_finite() && m.is_finite() && s.is_finite() && h >= 0.0 && m >= 0.0 && s >= 0.0 {
        Some(h * 3600.0 + m * 60.0 + s)
    } else {
        None
    }
}

pub fn parse_whisper_progress_line(line: &str) -> Option<f64> {
    let idx = line.find("progress =")?;
    let rest = line[idx + "progress =".len()..].trim();
    let pct_str = rest.trim_end_matches('%').split_whitespace().next()?;
    let pct = pct_str.trim_end_matches('%').parse::<f64>().ok()?;
    Some((pct / 100.0).clamp(0.0, 1.0))
}

/// Extracts 16 kHz mono 16-bit PCM WAV required by `whisper.cpp` (default audio track).
pub fn extract_whisper_wav(
    ffmpeg_path: &Path,
    input: &Path,
    wav_out: &Path,
    cancel: CancelFlag,
) -> Result<(), TranscriptionError> {
    extract_whisper_wav_track(ffmpeg_path, input, wav_out, None, cancel)
}

/// Extracts 16 kHz mono 16-bit PCM WAV required by `whisper.cpp` from an optional 0-based
/// audio track index (`0:a:<idx>`).
pub fn extract_whisper_wav_track(
    ffmpeg_path: &Path,
    input: &Path,
    wav_out: &Path,
    audio_stream_index: Option<usize>,
    cancel: CancelFlag,
) -> Result<(), TranscriptionError> {
    extract_whisper_wav_track_trimmed(
        ffmpeg_path,
        input,
        wav_out,
        audio_stream_index,
        None,
        None,
        cancel,
    )
}

pub fn extract_whisper_wav_track_trimmed(
    ffmpeg_path: &Path,
    input: &Path,
    wav_out: &Path,
    audio_stream_index: Option<usize>,
    trim_start: Option<f64>,
    trim_end: Option<f64>,
    cancel: CancelFlag,
) -> Result<(), TranscriptionError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-nostdin"]);
    let start = trim_start.filter(|s| s.is_finite() && *s > 0.0);
    if let Some(s) = start {
        cmd.args(["-ss", &format!("{s:.3}")]);
    }
    cmd.arg("-i").arg(input);
    if let Some(e) = trim_end.filter(|e| e.is_finite() && *e > start.unwrap_or(0.0)) {
        let dur = e - start.unwrap_or(0.0);
        if dur > 0.05 {
            cmd.args(["-t", &format!("{dur:.3}")]);
        }
    }
    if let Some(idx) = audio_stream_index {
        cmd.args(["-map", &format!("0:a:{idx}")]);
    }
    let mut child = cmd
        .args(["-vn", "-acodec", "pcm_s16le", "-ar", "16000", "-ac", "1"])
        .arg(wav_out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            use std::io::Read as _;
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(wav_out);
        return Err(TranscriptionError::Cancelled);
    }

    if !status.success() {
        return Err(TranscriptionError::AudioExtractFailed(
            stderr_text.trim().to_string(),
        ));
    }
    Ok(())
}

/// Returns the canonical user-writable directory where downloaded Whisper GGML models are stored.
pub fn whisper_models_dir() -> PathBuf {
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        #[cfg(target_os = "macos")]
        {
            return home.join("Library/Application Support/AagedalMediaConverter/whisper");
        }
        #[cfg(not(target_os = "macos"))]
        {
            return home.join(".local/share/whisper");
        }
    }
    PathBuf::from("whisper-models")
}

/// Searches standard local cache directories for a specific `WhisperModel` `.bin` file.
pub fn find_local_whisper_model_by_variant(model: WhisperModel) -> Option<PathBuf> {
    let filename = model.ggml_filename();
    let primary = whisper_models_dir().join(filename);
    if primary.is_file() {
        return Some(primary);
    }
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        let candidates = [
            home.join(".local/share/whisper").join(filename),
            home.join(".cache/whisper").join(filename),
            home.join("Models").join(filename),
            home.join("Library/Application Support/AagedalMediaConverter/whisper")
                .join(filename),
        ];
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

/// Installed status & disk size of a Whisper GGML model (Swift `WhisperModelManager`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperModelStatus {
    pub model: WhisperModel,
    pub installed_path: Option<PathBuf>,
    pub size_bytes: Option<u64>,
}

/// Lists installation status and on-disk sizes for all supported `WhisperModel` variants.
pub fn list_installed_whisper_models() -> Vec<WhisperModelStatus> {
    WhisperModel::ALL
        .iter()
        .copied()
        .map(|model| {
            let installed_path = find_local_whisper_model_by_variant(model);
            let size_bytes = installed_path
                .as_deref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| m.len());
            WhisperModelStatus {
                model,
                installed_path,
                size_bytes,
            }
        })
        .collect()
}

/// Total disk bytes used by all installed Whisper GGML models.
pub fn total_whisper_models_bytes() -> u64 {
    list_installed_whisper_models()
        .into_iter()
        .filter_map(|s| s.size_bytes)
        .sum()
}

/// Deletes an installed Whisper model `.bin` file ONLY from AMC's managed models directory
/// (never touches external user models in `~/Models/` or `~/.cache/whisper/`).
pub fn delete_whisper_model(model: WhisperModel) -> Result<bool, std::io::Error> {
    let managed_path = whisper_models_dir().join(model.ggml_filename());
    if managed_path.is_file() {
        std::fs::remove_file(managed_path)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Deletes all downloaded Whisper models in the managed models directory.
pub fn delete_all_whisper_models() -> Result<usize, std::io::Error> {
    let mut removed = 0usize;
    for model in WhisperModel::ALL {
        if delete_whisper_model(*model)? {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Downloads a Whisper GGML model from Hugging Face into `whisper_models_dir()` using `curl`,
/// streaming live byte progress and atomically renaming on completion so cancelled/failed
/// downloads never leave corrupted weights behind.
pub fn download_whisper_model<F>(
    model: WhisperModel,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<PathBuf, TranscriptionError>
where
    F: FnMut(f64, u64, u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }
    let dir = whisper_models_dir();
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(model.ggml_filename());
    let temp = dir.join(format!(
        ".{}.amc-dl-{}.part",
        model.ggml_filename(),
        uuid::Uuid::new_v4().simple()
    ));
    let expected = model.approx_bytes().max(1);

    let mut child = Command::new("curl")
        .args([
            "-fL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "20",
            "--silent",
            "--show-error",
            "-o",
        ])
        .arg(&temp)
        .arg("--")
        .arg(model.download_url())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            use std::io::Read as _;
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    on_progress(0.0, 0, expected);
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&temp);
            return Err(TranscriptionError::Cancelled);
        }
        if let Ok(meta) = std::fs::metadata(&temp) {
            let bytes = meta.len();
            let frac = (bytes as f64 / expected as f64).clamp(0.0, 0.99);
            on_progress(frac, bytes, expected);
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => thread::sleep(std::time::Duration::from_millis(120)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_handle.join();
                let _ = std::fs::remove_file(&temp);
                return Err(err.into());
            }
        }
    };

    let err_text = stderr_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&temp);
        return Err(TranscriptionError::Cancelled);
    }
    if !status.success() {
        let _ = std::fs::remove_file(&temp);
        return Err(TranscriptionError::WhisperFailed {
            code: status.code(),
            stderr: if err_text.trim().is_empty() {
                "Model download failed (curl returned non-zero exit status).".to_string()
            } else {
                err_text.trim().to_string()
            },
        });
    }

    let final_bytes = std::fs::metadata(&temp).map(|m| m.len()).unwrap_or(0);
    if final_bytes < 1024 * 1024 {
        let _ = std::fs::remove_file(&temp);
        return Err(TranscriptionError::WhisperFailed {
            code: None,
            stderr: format!(
                "Downloaded file is unexpectedly small ({final_bytes} bytes); aborting."
            ),
        });
    }
    if let Err(err) = std::fs::rename(&temp, &dest) {
        let _ = std::fs::remove_file(&temp);
        return Err(err.into());
    }
    on_progress(1.0, final_bytes, final_bytes);
    Ok(dest)
}

/// Searches standard local cache directories for a Whisper GGML model `.bin` file.
pub fn find_local_whisper_model(config: &WhisperConfig) -> Option<PathBuf> {
    if let Some(p) = config.model_path.as_deref()
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }
    find_local_whisper_model_by_variant(config.model)
}

/// The wav2vec2 model that re-times a transcript's words: the installed catalog aligner for the
/// transcript's language, else a model the user chose or installed by hand.
fn word_aligner_for(config: &WhisperConfig, detected_language: Option<&str>) -> Option<PathBuf> {
    amc_core::word_aligners::transcript_language(
        &config.language,
        config.translate_to_english,
        detected_language,
    )
    .and_then(|language| crate::word_aligners::installed_word_aligner_for_language(&language))
    .or_else(|| find_local_wav2vec2_model(config.wav2vec2_model_dir.as_deref()))
}

/// Runs Whisper speech-to-text transcription on a media file and writes SRT (plus VTT/TXT if requested).
/// Uses external `whisper_path` if provided, or falls back automatically to FFmpeg's built-in `af_whisper` filter.
pub fn run_transcription<F>(
    ffmpeg_path: &Path,
    whisper_path: Option<&Path>,
    input: &Path,
    output_dir: &Path,
    config: &WhisperConfig,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<TranscriptionResult, TranscriptionError>
where
    F: FnMut(WhisperProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }

    std::fs::create_dir_all(output_dir)?;

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("transcript");
    // Stage raw Whisper output in a private temp dir so cancellation or failure never clobbers
    // an existing or user-edited SRT in `output_dir`.
    let stage_dir = tempfile::tempdir()?;
    let staged_srt = stage_dir.path().join("staged.srt");
    let vad_model = if config.vad_enabled {
        resolve_silero_vad_model(config.vad_model_path.as_deref())
    } else {
        None
    };
    let mut vad_used = vad_model.is_some();
    // The spoken language Whisper reports when asked to auto-detect; picks the word aligner.
    let mut detected_language: Option<String> = None;

    if let Some(whisper_bin) = whisper_path {
        let bin_name = whisper_bin
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_python_whisper = bin_name == "whisper";
        if is_python_whisper {
            vad_used = false;
        }

        let model_path = if is_python_whisper {
            None
        } else {
            Some(find_local_whisper_model(config).ok_or(TranscriptionError::MissingModel)?)
        };

        on_progress(WhisperProgress {
            fraction: 0.05,
            stage: "Extracting 16 kHz mono audio…".to_string(),
        });

        let wav_path = stage_dir.path().join("whisper_input.wav");
        extract_whisper_wav_track_trimmed(
            ffmpeg_path,
            input,
            &wav_path,
            config.audio_stream_index,
            config.trim_start,
            config.trim_end,
            cancel.clone(),
        )?;

        let out_prefix = stage_dir.path().join("staged");
        let args: Vec<String> = if is_python_whisper {
            let mut a = vec![
                wav_path.to_string_lossy().into_owned(),
                "--model".into(),
                config.model.openai_name().into(),
                "--output_dir".into(),
                stage_dir.path().to_string_lossy().into_owned(),
                "--output_format".into(),
                "srt".into(),
            ];
            if config.language != "auto" && !config.language.trim().is_empty() {
                a.extend(["--language".into(), config.language.trim().to_string()]);
            }
            if config.translate_to_english {
                a.extend(["--task".into(), "translate".into()]);
            }
            a
        } else {
            build_whisper_cpp_args_with_vad(
                &wav_path,
                &out_prefix,
                config,
                model_path.as_deref().expect("checked above"),
                vad_model.as_deref(),
            )
        };

        on_progress(WhisperProgress {
            fraction: 0.12,
            stage: format!("Running Whisper CLI ({})…", config.model.label()),
        });

        let mut child = Command::new(whisper_bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let (finished, watchdog) =
            crate::converter::spawn_cancel_watchdog(child.id(), Arc::clone(&cancel));

        let stdout = child.stdout.take();
        let stdout_handle = thread::spawn(move || {
            let mut lines = Vec::new();
            if let Some(out) = stdout {
                let mut reader = BufReader::new(out);
                let mut raw = Vec::new();
                loop {
                    raw.clear();
                    match reader.read_until(b'\n', &mut raw) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&raw)
                                .trim_end_matches(['\r', '\n'])
                                .to_string();
                            lines.push(line);
                        }
                    }
                }
            }
            lines
        });

        let mut stderr_tail = Vec::new();
        if let Some(err) = child.stderr.take() {
            let mut reader = BufReader::new(err);
            let mut raw = Vec::new();
            loop {
                raw.clear();
                match reader.read_until(b'\n', &mut raw) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    break;
                }
                let line = String::from_utf8_lossy(&raw)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                if detected_language.is_none() {
                    detected_language = amc_core::word_aligners::parse_detected_language(&line);
                }
                if let Some(p) = parse_whisper_progress_line(&line) {
                    on_progress(WhisperProgress {
                        fraction: 0.12 + p * 0.85,
                        stage: format!("Transcribing ({:.0}%)…", p * 100.0),
                    });
                }
                if stderr_tail.len() >= 12 {
                    stderr_tail.remove(0);
                }
                stderr_tail.push(line);
            }
        }

        // Stop watchdog before reaping `child` so PID cannot be recycled and signalled.
        finished.store(true, Ordering::Release);
        let _ = watchdog.join();
        let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
        let stdout_lines = stdout_handle.join().unwrap_or_default();
        if detected_language.is_none() {
            detected_language = stdout_lines
                .iter()
                .find_map(|line| amc_core::word_aligners::parse_detected_language(line));
        }

        if cancel.load(Ordering::Relaxed) {
            return Err(TranscriptionError::Cancelled);
        }

        if !status.success() {
            return Err(TranscriptionError::WhisperFailed {
                code: status.code(),
                stderr: stderr_tail.join("\n"),
            });
        }

        // Python whisper writes `<wav_stem>.srt`; normalize to `staged_srt`.
        let py_srt = stage_dir.path().join("whisper_input.srt");
        if is_python_whisper && py_srt.is_file() {
            let _ = std::fs::rename(&py_srt, &staged_srt);
        }
    } else if ffmpeg_supports_whisper(ffmpeg_path) {
        let model_path = find_local_whisper_model(config).ok_or(TranscriptionError::MissingModel)?;
        let supports_prompt = ffmpeg_whisper_supports_initial_prompt(ffmpeg_path);
        let filter = build_ffmpeg_whisper_filter_with_options(
            &model_path,
            &staged_srt,
            config,
            vad_model.as_deref(),
            supports_prompt,
        );

        on_progress(WhisperProgress {
            fraction: 0.10,
            stage: format!(
                "Transcribing via FFmpeg built-in whisper ({}{})…",
                config.model.label(),
                if vad_used { " + Silero VAD" } else { "" }
            ),
        });

        let mut ff_cmd = Command::new(ffmpeg_path);
        ff_cmd.args(["-hide_banner", "-y", "-nostdin"]);
        let trim_start = config.trim_start.filter(|s| s.is_finite() && *s > 0.0);
        if let Some(s) = trim_start {
            ff_cmd.args(["-ss", &format!("{s:.3}")]);
        }
        ff_cmd.arg("-i").arg(input);
        if let Some(e) = config
            .trim_end
            .filter(|e| e.is_finite() && *e > trim_start.unwrap_or(0.0))
        {
            let dur = e - trim_start.unwrap_or(0.0);
            if dur > 0.05 {
                ff_cmd.args(["-t", &format!("{dur:.3}")]);
            }
        }
        if let Some(idx) = config.audio_stream_index {
            ff_cmd.args(["-map", &format!("0:a:{idx}")]);
        }
        let mut child = ff_cmd
            .args(["-vn", "-af", &filter, "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;

        let (finished, watchdog) =
            crate::converter::spawn_cancel_watchdog(child.id(), Arc::clone(&cancel));

        let expected_dur_secs = match (trim_start, config.trim_end) {
            (Some(s), Some(e)) if e > s => Some(e - s),
            (None, Some(e)) if e > 0.0 => Some(e),
            _ => crate::probe::probe_file_native(input)
                .ok()
                .and_then(|m| m.duration)
                .map(|d| (d - trim_start.unwrap_or(0.0)).max(0.1)),
        };

        let mut stderr_tail = Vec::new();
        if let Some(mut err) = child.stderr.take() {
            use std::io::Read;
            let mut chunk = [0u8; 1024];
            let mut line_buf = Vec::new();
            let mut handle_line = |raw_line: &str| {
                let line = raw_line.trim().to_string();
                if line.is_empty() {
                    return;
                }
                if detected_language.is_none() {
                    detected_language = amc_core::word_aligners::parse_detected_language(&line);
                }
                let progress_opt = parse_whisper_progress_line(&line).or_else(|| {
                    let total = expected_dur_secs.filter(|d| d.is_finite() && *d > 0.1)?;
                    parse_ffmpeg_time_secs(&line).map(|t| (t / total).clamp(0.0, 0.99))
                });
                if let Some(p) = progress_opt {
                    on_progress(WhisperProgress {
                        fraction: 0.10 + p * 0.85,
                        stage: format!("Transcribing via FFmpeg ({:.0}%)…", p * 100.0),
                    });
                }
                if stderr_tail.len() >= 12 {
                    stderr_tail.remove(0);
                }
                stderr_tail.push(line);
            };
            while let Ok(n) = err.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    break;
                }
                for &b in &chunk[..n] {
                    if b == b'\r' || b == b'\n' {
                        if !line_buf.is_empty() {
                            let s = String::from_utf8_lossy(&line_buf);
                            handle_line(&s);
                            line_buf.clear();
                        }
                    } else if line_buf.len() < 4096 {
                        line_buf.push(b);
                    }
                }
            }
            if !line_buf.is_empty() {
                let s = String::from_utf8_lossy(&line_buf);
                handle_line(&s);
            }
        }

        finished.store(true, Ordering::Release);
        let _ = watchdog.join();
        let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;

        if cancel.load(Ordering::Relaxed) {
            return Err(TranscriptionError::Cancelled);
        }
        if !status.success() {
            return Err(TranscriptionError::WhisperFailed {
                code: status.code(),
                stderr: stderr_tail.join("\n"),
            });
        }
    } else {
        return Err(TranscriptionError::MissingBackend);
    }

    if !staged_srt.is_file() {
        return Err(TranscriptionError::WhisperFailed {
            code: Some(0),
            stderr: format!(
                "Whisper exited cleanly but did not produce {}",
                staged_srt.display()
            ),
        });
    }
    let raw_srt = std::fs::read_to_string(&staged_srt)?;
    let mut segments = parse_srt(&raw_srt);

    // Optional post-transcription wav2vec2 CTC forced alignment for word-level timestamps.
    // Reuse the trimmed 16 kHz WAV when available (or extract it for trimmed af_whisper runs)
    // so alignment operates on the exact same trimmed audio slice as Whisper.
    let mut wav2vec2_aligned_words = 0usize;
    if config.wav2vec2_enabled
        && !segments.is_empty()
        && let Some(w2v_dir) = word_aligner_for(config, detected_language.as_deref())
    {
        let staged_wav = stage_dir.path().join("whisper_input.wav");
        let (align_input, align_stream_idx) = if staged_wav.is_file() {
            (staged_wav.as_path(), None)
        } else if config.trim_start.is_some() || config.trim_end.is_some() {
            match extract_whisper_wav_track_trimmed(
                ffmpeg_path,
                input,
                &staged_wav,
                config.audio_stream_index,
                config.trim_start,
                config.trim_end,
                cancel.clone(),
            ) {
                Ok(()) if staged_wav.is_file() => (staged_wav.as_path(), None),
                Err(TranscriptionError::Cancelled) => return Err(TranscriptionError::Cancelled),
                _ => (input, config.audio_stream_index),
            }
        } else {
            (input, config.audio_stream_index)
        };
        match crate::wav2vec2::align_segments_with_wav2vec2_track(
            ffmpeg_path,
            &w2v_dir,
            align_input,
            align_stream_idx,
            &mut segments,
            cancel.clone(),
            |frac, stage| {
                on_progress(WhisperProgress {
                    fraction: 0.85 + frac * 0.14,
                    stage,
                });
            },
        ) {
            Ok(n) => wav2vec2_aligned_words = n,
            Err(crate::wav2vec2::Wav2Vec2Error::Cancelled) => {
                return Err(TranscriptionError::Cancelled);
            }
            Err(err) => {
                eprintln!("[amc-media] wav2vec2 alignment skipped (keeping Whisper timings): {err}");
            }
        }
    }

    // Publish normalized SRT atomically with ownership tracking so external/user-edited SRTs are preserved.
    // Route through `SubtitleCueBuilder` so reading-speed CPS minimum durations, non-overlapping
    // cue gaps, bottom-heavy 2-line balancing, and `config.speaker_style` are honored.
    let max_line_len = config.max_line_length.clamp(16, 120);
    let (srt_content, vtt_content) = if !segments.is_empty() {
        let all_text: String = segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let script = amc_core::TranscriptScript::detect(Some(&config.language), &all_text);
        let words = amc_core::words_from_segments(&segments);
        let builder = amc_core::SubtitleCueBuilder {
            max_line_length: max_line_len,
            script,
            speaker_style: config.speaker_style,
            ..Default::default()
        };
        let cues = builder.build_cues(&words);
        if !cues.is_empty() {
            let srt = amc_core::SubtitleCueBuilder::format_cues_srt(&cues);
            let vtt = amc_core::SubtitleCueBuilder::format_cues_vtt(&cues);
            (srt, vtt)
        } else {
            (
                format_srt_wrapped(&segments, Some(&config.language), max_line_len),
                format_vtt_wrapped(&segments, Some(&config.language), max_line_len),
            )
        }
    } else {
        (
            raw_srt,
            format_vtt_wrapped(&segments, Some(&config.language), max_line_len),
        )
    };
    let sanitized_override = config
        .output_stem_override
        .as_deref()
        .and_then(SubtitleSrtOwnershipLedger::sanitize_stem);
    let effective_stem = sanitized_override.as_deref().unwrap_or(stem);
    let clean_suffix: Option<String> = config
        .output_suffix
        .as_deref()
        .map(|s| {
            s.trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());
    let output_stem_with_suffix = match &clean_suffix {
        Some(suf) => format!("{effective_stem}.{suf}"),
        None => effective_stem.to_string(),
    };

    let write_companion_srt = |stem_label: &str, srt: &str| -> PathBuf {
        let cache_dir = crate::system::preview_cache_dir().join("amc_transcript_srt");
        let _ = std::fs::create_dir_all(&cache_dir);
        let companion_srt = cache_dir.join(format!(
            "{stem_label}_{}.srt",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = amc_core::atomic_write_string(&companion_srt, srt);
        companion_srt
    };

    let (output_path, srt_path) = match config.format {
        TranscriptFormat::Srt => {
            let mut srt_ledger = SubtitleSrtOwnershipLedger::load_default();
            let srt_path = srt_ledger.publish_srt_with_suffix(
                output_dir,
                input,
                SubtitleSrtMethod::Whisper,
                sanitized_override.as_deref(),
                config.output_suffix.as_deref(),
                &srt_content,
            )?;
            let _ = srt_ledger.save_default();
            (srt_path.clone(), srt_path)
        }
        TranscriptFormat::Vtt => {
            // Write the primary `.vtt` first so a write failure never leaks a companion `.srt`.
            let p = output_dir.join(format!("{output_stem_with_suffix}.vtt"));
            amc_core::atomic_write_string(&p, &vtt_content)?;
            let companion_srt = write_companion_srt(&output_stem_with_suffix, &srt_content);
            (p, companion_srt)
        }
        TranscriptFormat::Txt => {
            let p = output_dir.join(format!("{output_stem_with_suffix}.txt"));
            amc_core::atomic_write_string(&p, &format_txt(&segments))?;
            let companion_srt = write_companion_srt(&output_stem_with_suffix, &srt_content);
            (p, companion_srt)
        }
    };

    on_progress(WhisperProgress {
        fraction: 1.0,
        stage: if wav2vec2_aligned_words > 0 {
            format!(
                "Done ({} segments, {} words aligned)",
                segments.len(),
                wav2vec2_aligned_words
            )
        } else {
            format!("Done ({} segments)", segments.len())
        },
    });

    Ok(TranscriptionResult {
        output_path,
        srt_path,
        segments,
        vad_used,
        wav2vec2_aligned_words,
    })
}

/// Counts existing subtitle streams in `video_path` using sibling `ffprobe` (or `ffmpeg -i` fallback)
/// so `embed_subtitle_into_video` only transcodes & tags the newly appended subtitle stream.
fn count_existing_subtitle_streams(ffmpeg_path: &Path, video_path: &Path) -> usize {
    let ffprobe_candidate = ffmpeg_path.with_file_name(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    });
    if ffprobe_candidate.is_file()
        && let Ok(out) = Command::new(&ffprobe_candidate)
            .args([
                "-v",
                "error",
                "-select_streams",
                "s",
                "-show_entries",
                "stream=index",
                "-of",
                "csv=p=0",
            ])
            .arg(video_path)
            .stdin(Stdio::null())
            .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
    }
    if let Ok(out) = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(video_path)
        .stdin(Stdio::null())
        .output()
    {
        return String::from_utf8_lossy(&out.stderr)
            .lines()
            .filter(|l| l.contains("Stream #0:") && l.contains(": Subtitle:"))
            .count();
    }
    0
}

/// Container-appropriate FFmpeg subtitle codec for embedding an external `.srt` file.
pub fn subtitle_embed_codec_for_video(video_path: &Path) -> Option<&'static str> {
    let ext = video_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    match ext.as_str() {
        "mp4" | "m4v" | "mov" => Some("mov_text"),
        "mkv" | "mks" => Some("subrip"),
        "webm" => Some("webvtt"),
        _ => None,
    }
}

/// Specification for one external `.srt` subtitle track to embed atomically into a video container.
#[derive(Debug, Clone)]
pub struct SubtitleEmbedTrack {
    pub srt_path: PathBuf,
    /// Optional ISO 639-1/639-2/Whisper language code (normalized to ISO 639-2 when tagging FFmpeg).
    pub language: Option<String>,
    /// Optional stream title metadata (`-metadata:s:s:N title=...`).
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
}

/// Atomically muxes an external `.srt` subtitle track into `video_path` without re-encoding
/// video or audio (Swift 4.8 `ConversionManager+SubtitleEmbedding.swift`).
///
/// Stages the remuxed file next to `video_path` and replaces `video_path` only after FFmpeg
/// exits cleanly so cancellation or failure never corrupts the encoded output.
pub fn embed_subtitle_into_video(
    ffmpeg_path: &Path,
    video_path: &Path,
    srt_path: &Path,
    language: Option<&str>,
    cancel: CancelFlag,
) -> Result<&'static str, TranscriptionError> {
    embed_subtitles_into_video(
        ffmpeg_path,
        video_path,
        &[SubtitleEmbedTrack {
            srt_path: srt_path.to_path_buf(),
            language: language.map(ToOwned::to_owned),
            title: None,
            is_default: false,
            is_forced: false,
        }],
        cancel,
    )
}

/// Atomically muxes one or more external `.srt` subtitle tracks into `video_path` in a single
/// FFmpeg remux pass without re-encoding video or audio, preserving pre-existing subtitle tracks
/// and tagging each appended track with ISO 639-2 language, title, and disposition metadata.
pub fn embed_subtitles_into_video(
    ffmpeg_path: &Path,
    video_path: &Path,
    tracks: &[SubtitleEmbedTrack],
    cancel: CancelFlag,
) -> Result<&'static str, TranscriptionError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }
    let Some(sub_codec) = subtitle_embed_codec_for_video(video_path) else {
        return Err(TranscriptionError::WhisperFailed {
            code: None,
            stderr: format!(
                "Container '{}' does not support soft subtitle embedding (use MP4, MOV, MKV, or WebM).",
                video_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("unknown")
            ),
        });
    };
    if tracks.is_empty() {
        return Ok(sub_codec);
    }
    if !video_path.is_file() || tracks.iter().any(|t| !t.srt_path.is_file()) {
        return Err(TranscriptionError::WhisperFailed {
            code: None,
            stderr: "Video or SRT subtitle file does not exist.".to_string(),
        });
    }

    let parent = video_path
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let ext = video_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");
    let staged = parent.join(format!(
        ".{stem}.amc-sub-embed-{}.{ext}",
        uuid::Uuid::new_v4().simple()
    ));

    // Count existing subtitle streams in `video_path` so we only encode & tag the newly appended tracks
    // without breaking pre-existing bitmap (PGS/VOBSUB) subtitle tracks.
    let existing_sub_count = count_existing_subtitle_streams(ffmpeg_path, video_path);

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-nostdin",
        "-i",
    ])
    .arg(video_path);

    for track in tracks {
        cmd.arg("-i").arg(&track.srt_path);
    }

    cmd.args(["-map", "0"]);
    // MP4/M4V/WebM muxers reject raw `tmcd` / camera data streams (`codec none`) under `-map 0 -c copy`.
    if matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "webm") {
        cmd.args(["-map", "-0:d?"]);
    }
    for idx in 0..tracks.len() {
        cmd.args(["-map", &format!("{}:0", idx + 1)]);
    }
    cmd.args(["-c", "copy"]);

    for (idx, track) in tracks.iter().enumerate() {
        let out_sub_idx = existing_sub_count + idx;
        cmd.args([&format!("-c:s:{out_sub_idx}"), sub_codec]);

        if let Some(raw_lang) = track
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        {
            let iso_lang = amc_core::normalize_subtitle_language_iso639_2(raw_lang);
            if !iso_lang.is_empty() {
                cmd.args([
                    &format!("-metadata:s:s:{out_sub_idx}"),
                    &format!("language={iso_lang}"),
                ]);
            }
        }
        if let Some(title) = track
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cmd.args([
                &format!("-metadata:s:s:{out_sub_idx}"),
                &format!("title={title}"),
            ]);
        }
        let disp = match (track.is_default, track.is_forced) {
            (true, true) => Some("default+forced"),
            (true, false) => Some("default"),
            (false, true) => Some("forced"),
            (false, false) => None,
        };
        if let Some(d) = disp {
            cmd.args([&format!("-disposition:s:{out_sub_idx}"), d]);
        }
    }

    if matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "mov") {
        cmd.args(["-movflags", "+faststart"]);
    }
    cmd.arg(&staged)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            use std::io::Read as _;
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&staged);
        return Err(TranscriptionError::Cancelled);
    }

    if !status.success() || !staged.is_file() {
        let _ = std::fs::remove_file(&staged);
        return Err(TranscriptionError::WhisperFailed {
            code: status.code(),
            stderr: stderr_text.trim().to_string(),
        });
    }

    if let Err(err) = std::fs::rename(&staged, video_path) {
        let _ = std::fs::remove_file(&staged);
        return Err(err.into());
    }
    Ok(sub_codec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use crate::binaries::MediaBinaries;
    use crate::probe::probe_file;

    #[test]
    fn parses_whisper_progress_lines() {
        assert!(
            (parse_whisper_progress_line("whisper_print_progress_callback: progress =  65%")
                .unwrap()
                - 0.65)
                .abs()
                < 1e-6
        );
        assert!(parse_whisper_progress_line("random log line").is_none());
    }

    #[test]
    fn extracts_16khz_mono_wav_for_whisper() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("stereo.mp4");
        let wav = dir.path().join("whisper_16k.wav");

        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=1",
                "-ac",
                "2",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        extract_whisper_wav(&ffmpeg, &src, &wav, Arc::new(AtomicBool::new(false))).unwrap();
        let meta = probe_file(&ffprobe, &wav).unwrap();
        assert_eq!(meta.audio_streams.len(), 1);
        assert_eq!(meta.audio_streams[0].channels, Some(1));
        assert_eq!(meta.audio_streams[0].sample_rate, Some(16000));
    }

    #[test]
    fn embeds_srt_atomically_into_mp4_as_mov_text() {
        let bins = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (bins.ffmpeg, bins.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let srt = dir.path().join("clip.srt");

        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=160x90:r=25:d=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::write(
            &srt,
            "1\n00:00:00,000 --> 00:00:00,800\nHello embedded world\n",
        )
        .unwrap();

        let codec = embed_subtitle_into_video(
            &ffmpeg,
            &video,
            &srt,
            Some("eng"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(codec, "mov_text");

        let meta = probe_file(&ffprobe, &video).unwrap();
        assert_eq!(meta.video_streams.len(), 1);
        assert_eq!(meta.subtitle_streams.len(), 1);
        assert_eq!(meta.subtitle_streams[0].codec.as_deref(), Some("mov_text"));
    }

    #[test]
    fn embeds_multiple_srt_tracks_with_language_title_and_disposition_into_mkv() {
        let binaries = MediaBinaries::discover();
        let (Some(ffmpeg), Some(ffprobe)) = (binaries.ffmpeg, binaries.ffprobe) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("multi.mkv");
        let srt_en = dir.path().join("multi.eng.srt");
        let srt_no = dir.path().join("multi.nor.srt");

        let status = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=160x90:r=25:d=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::write(&srt_en, "1\n00:00:00,000 --> 00:00:00,800\nHello world\n").unwrap();
        std::fs::write(&srt_no, "1\n00:00:00,000 --> 00:00:00,800\nHei verden\n").unwrap();

        let codec = embed_subtitles_into_video(
            &ffmpeg,
            &video,
            &[
                SubtitleEmbedTrack {
                    srt_path: srt_en,
                    language: Some("en".into()),
                    title: Some("English".into()),
                    is_default: true,
                    is_forced: false,
                },
                SubtitleEmbedTrack {
                    srt_path: srt_no,
                    language: Some("nb".into()),
                    title: Some("Norwegian".into()),
                    is_default: false,
                    is_forced: true,
                },
            ],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(codec, "subrip");

        let meta = probe_file(&ffprobe, &video).unwrap();
        assert_eq!(meta.subtitle_streams.len(), 2);
        assert_eq!(meta.subtitle_streams[0].language.as_deref(), Some("eng"));
        assert_eq!(meta.subtitle_streams[0].title.as_deref(), Some("English"));
        assert!(meta.subtitle_streams[0].is_default);
        assert!(!meta.subtitle_streams[0].is_forced);
        assert_eq!(meta.subtitle_streams[1].language.as_deref(), Some("nor"));
        assert_eq!(meta.subtitle_streams[1].title.as_deref(), Some("Norwegian"));
        assert!(!meta.subtitle_streams[1].is_default);
        assert!(meta.subtitle_streams[1].is_forced);
    }
}

use crate::converter::CancelFlag;
use amc_core::{
    TranscriptFormat, TranscriptSegment, WhisperConfig, build_whisper_cpp_args, format_srt,
    format_txt, format_vtt, parse_srt,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
}

#[derive(Debug, Error)]
pub enum TranscriptionError {
    #[error("Failed to start process: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Transcription cancelled")]
    Cancelled,
    #[error("Whisper GGML model file not found. Select a .bin model file (e.g. ggml-base.bin).")]
    MissingModel,
    #[error("FFmpeg audio extraction failed: {0}")]
    AudioExtractFailed(String),
    #[error("Whisper exited with code {code:?}: {stderr}")]
    WhisperFailed { code: Option<i32>, stderr: String },
}

/// Parses `whisper.cpp` progress lines like `whisper_print_progress_callback: progress = 42%`.
pub fn parse_whisper_progress_line(line: &str) -> Option<f64> {
    let idx = line.find("progress =")?;
    let rest = line[idx + "progress =".len()..].trim();
    let pct_str = rest.trim_end_matches('%').split_whitespace().next()?;
    let pct = pct_str.trim_end_matches('%').parse::<f64>().ok()?;
    Some((pct / 100.0).clamp(0.0, 1.0))
}

/// Extracts 16 kHz mono 16-bit PCM WAV required by `whisper.cpp`.
pub fn extract_whisper_wav(
    ffmpeg_path: &Path,
    input: &Path,
    wav_out: &Path,
    cancel: CancelFlag,
) -> Result<(), TranscriptionError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }

    let output = Command::new(ffmpeg_path)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-nostdin",
            "-i",
        ])
        .arg(input)
        .args(["-vn", "-acodec", "pcm_s16le", "-ar", "16000", "-ac", "1"])
        .arg(wav_out)
        .output()?;

    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(TranscriptionError::AudioExtractFailed(stderr));
    }
    Ok(())
}

/// Searches standard local cache directories for a Whisper GGML model `.bin` file.
pub fn find_local_whisper_model(config: &WhisperConfig) -> Option<PathBuf> {
    if let Some(p) = config.model_path.as_deref()
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }
    let filename = config.model.ggml_filename();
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

/// Runs Whisper speech-to-text transcription on a media file and writes SRT (plus VTT/TXT if requested).
pub fn run_transcription<F>(
    ffmpeg_path: &Path,
    whisper_path: &Path,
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

    let bin_name = whisper_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_python_whisper = bin_name == "whisper";

    let model_path = if is_python_whisper {
        None
    } else {
        Some(find_local_whisper_model(config).ok_or(TranscriptionError::MissingModel)?)
    };

    on_progress(WhisperProgress {
        fraction: 0.05,
        stage: "Extracting 16 kHz mono audio…".to_string(),
    });

    let tmp_dir = tempfile::tempdir()?;
    let wav_path = tmp_dir.path().join("whisper_input.wav");
    extract_whisper_wav(ffmpeg_path, input, &wav_path, cancel.clone())?;

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("transcript");
    let out_prefix = output_dir.join(stem);
    let srt_path = output_dir.join(format!("{stem}.srt"));

    let args: Vec<String> = if is_python_whisper {
        let mut a = vec![
            wav_path.to_string_lossy().into_owned(),
            "--model".into(),
            config.model.openai_name().into(),
            "--output_dir".into(),
            output_dir.to_string_lossy().into_owned(),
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
        build_whisper_cpp_args(
            &wav_path,
            &out_prefix,
            config,
            model_path.as_deref().expect("checked above"),
        )
    };

    on_progress(WhisperProgress {
        fraction: 0.12,
        stage: format!("Running Whisper ({})…", config.model.label()),
    });

    let mut child = Command::new(whisper_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let child_id = child.id();
    let cancel_watch = Arc::clone(&cancel);
    let finished = Arc::new(AtomicBool::new(false));
    let finished_watch = Arc::clone(&finished);

    let watchdog = thread::spawn(move || {
        while !finished_watch.load(Ordering::Relaxed) {
            if cancel_watch.load(Ordering::Relaxed) {
                terminate_pid(child_id);
                break;
            }
            thread::sleep(std::time::Duration::from_millis(60));
        }
    });

    let stdout = child.stdout.take();
    let stdout_handle = thread::spawn(move || {
        let mut lines = Vec::new();
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                lines.push(line);
            }
        }
        lines
    });

    let mut stderr_tail = Vec::new();
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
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

    let status = child.wait()?;
    finished.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    let _ = stdout_handle.join();

    if cancel.load(Ordering::Relaxed) {
        return Err(TranscriptionError::Cancelled);
    }

    if !status.success() {
        return Err(TranscriptionError::WhisperFailed {
            code: status.code(),
            stderr: stderr_tail.join("\n"),
        });
    }

    // Python whisper writes `<wav_stem>.srt`; normalize to `<input_stem>.srt`
    let py_srt = output_dir.join("whisper_input.srt");
    if is_python_whisper && py_srt.is_file() && !srt_path.is_file() {
        let _ = std::fs::rename(&py_srt, &srt_path);
    }

    let raw_srt = std::fs::read_to_string(&srt_path).unwrap_or_default();
    let segments = parse_srt(&raw_srt);

    // Ensure normalized SRT exists and also write requested target format (VTT / TXT)
    let output_path = match config.format {
        TranscriptFormat::Srt => {
            if !segments.is_empty() {
                let _ = std::fs::write(&srt_path, format_srt(&segments));
            }
            srt_path.clone()
        }
        TranscriptFormat::Vtt => {
            let p = output_dir.join(format!("{stem}.vtt"));
            std::fs::write(&p, format_vtt(&segments))?;
            p
        }
        TranscriptFormat::Txt => {
            let p = output_dir.join(format!("{stem}.txt"));
            std::fs::write(&p, format_txt(&segments))?;
            p
        }
    };

    on_progress(WhisperProgress {
        fraction: 1.0,
        stage: format!("Done ({} segments)", segments.len()),
    });

    Ok(TranscriptionResult {
        output_path,
        srt_path,
        segments,
    })
}

#[cfg(unix)]
fn terminate_pid(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    unsafe {
        let _ = kill(pid as i32, SIGTERM);
    }
}

#[cfg(not(unix))]
fn terminate_pid(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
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
}

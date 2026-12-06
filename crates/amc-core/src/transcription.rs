use crate::alignment::AlignedWord;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WhisperModel {
    Tiny,
    #[default]
    Base,
    Small,
    Medium,
    LargeV3,
    LargeV3Turbo,
}

impl WhisperModel {
    pub const ALL: &'static [Self] = &[
        Self::Tiny,
        Self::Base,
        Self::Small,
        Self::Medium,
        Self::LargeV3,
        Self::LargeV3Turbo,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tiny => "Tiny",
            Self::Base => "Base",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::LargeV3 => "Large v3",
            Self::LargeV3Turbo => "Large v3 Turbo",
        }
    }

    pub fn ggml_filename(self) -> &'static str {
        match self {
            Self::Tiny => "ggml-tiny.bin",
            Self::Base => "ggml-base.bin",
            Self::Small => "ggml-small.bin",
            Self::Medium => "ggml-medium.bin",
            Self::LargeV3 => "ggml-large-v3.bin",
            Self::LargeV3Turbo => "ggml-large-v3-turbo.bin",
        }
    }

    pub fn openai_name(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Base => "base",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::LargeV3 => "large-v3",
            Self::LargeV3Turbo => "turbo",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TranscriptFormat {
    #[default]
    Srt,
    Vtt,
    Txt,
}

impl TranscriptFormat {
    pub const ALL: &'static [Self] = &[Self::Srt, Self::Vtt, Self::Txt];

    pub fn label(self) -> &'static str {
        match self {
            Self::Srt => "SRT Subtitles",
            Self::Vtt => "WebVTT",
            Self::Txt => "Plain Text",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Txt => "txt",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WhisperConfig {
    pub model: WhisperModel,
    pub model_path: Option<PathBuf>,
    pub language: String,
    pub translate_to_english: bool,
    pub format: TranscriptFormat,
    /// Enable Silero VAD speech gating to prevent hallucinations during silence/music.
    #[serde(default = "default_true")]
    pub vad_enabled: bool,
    /// Optional explicit Silero VAD GGML `.bin` model path (falls back to bundled `ggml-silero-v6.2.0.bin`).
    #[serde(default)]
    pub vad_model_path: Option<PathBuf>,
    /// Silero VAD speech probability threshold (`0.0`–`1.0`, default `0.5`).
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    /// Minimum speech segment duration in milliseconds (default `100`).
    #[serde(default = "default_vad_min_speech_ms")]
    pub vad_min_speech_ms: u32,
    /// Minimum silence duration in milliseconds (default `500`).
    #[serde(default = "default_vad_min_silence_ms")]
    pub vad_min_silence_ms: u32,
    /// Enable post-transcription wav2vec2 CTC forced alignment for word-level timestamps.
    #[serde(default)]
    pub wav2vec2_enabled: bool,
    /// Directory containing HuggingFace wav2vec2 files (`config.json`, `vocab.json`, `model.safetensors`).
    #[serde(default)]
    pub wav2vec2_model_dir: Option<PathBuf>,
}

fn default_true() -> bool {
    true
}

fn default_vad_threshold() -> f32 {
    0.5
}

fn default_vad_min_speech_ms() -> u32 {
    100
}

fn default_vad_min_silence_ms() -> u32 {
    500
}

impl Default for WhisperConfig {
    fn default() -> Self {
        Self {
            model: WhisperModel::Base,
            model_path: None,
            language: "auto".to_string(),
            translate_to_english: false,
            format: TranscriptFormat::Srt,
            vad_enabled: true,
            vad_model_path: None,
            vad_threshold: 0.5,
            vad_min_speech_ms: 100,
            vad_min_silence_ms: 500,
            wav2vec2_enabled: false,
            wav2vec2_model_dir: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub index: usize,
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<AlignedWord>,
}

pub fn format_srt_timestamp(secs: f64) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

pub fn format_vtt_timestamp(secs: f64) -> String {
    format_srt_timestamp(secs).replace(',', ".")
}

pub fn parse_timestamp_secs(raw: &str) -> Option<f64> {
    let clean = raw.trim().replace(',', ".");
    let mut parts = clean.split(':');
    let a = parts.next()?.parse::<f64>().ok()?;
    let b = parts.next()?.parse::<f64>().ok()?;
    let secs = match parts.next() {
        Some(c_str) => {
            let c = c_str.parse::<f64>().ok()?;
            a * 3600.0 + b * 60.0 + c
        }
        None => a * 60.0 + b,
    };
    if secs.is_finite() && secs >= 0.0 {
        Some(secs)
    } else {
        None
    }
}

/// Parses an SRT subtitle file into structured `TranscriptSegment`s.
pub fn parse_srt(raw: &str) -> Vec<TranscriptSegment> {
    let normalized = raw.replace("\r\n", "\n");
    let mut segments = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() < 2 {
            continue;
        }
        let Some(arrow_idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let timing = lines[arrow_idx];
        let mut parts = timing.split("-->");
        let Some(start_str) = parts.next() else {
            continue;
        };
        let Some(end_str) = parts.next() else {
            continue;
        };
        let Some(start_secs) = parse_timestamp_secs(start_str) else {
            continue;
        };
        let Some(end_secs) = parse_timestamp_secs(end_str.split_whitespace().next().unwrap_or(""))
        else {
            continue;
        };
        let text = lines[arrow_idx + 1..].join("\n").trim().to_string();
        if text.is_empty() {
            continue;
        }
        segments.push(TranscriptSegment {
            index: segments.len() + 1,
            start_secs,
            end_secs,
            text,
            words: Vec::new(),
        });
    }
    segments
}

pub fn format_srt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::new();
    for (idx, seg) in segments.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            format_srt_timestamp(seg.start_secs),
            format_srt_timestamp(seg.end_secs),
            seg.text.trim(),
        ));
    }
    out
}

pub fn format_vtt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for seg in segments {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            format_vtt_timestamp(seg.start_secs),
            format_vtt_timestamp(seg.end_secs),
            seg.text.trim(),
        ));
    }
    out
}

/// Writing script convention for subtitle line-length scaling and wrapping
/// (ported from Swift `TranscriptScript.swift`).
///
/// Follows Netflix Timed Text Style Guides: Japanese scales 42 Latin chars to ~13 full-width
/// characters per line; Chinese and Korean scale 42 Latin chars to ~16 characters per line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TranscriptScript {
    #[default]
    Spaced,
    Japanese,
    Chinese,
    Korean,
}

impl TranscriptScript {
    /// Detects the dominant script from an optional ISO language code and transcript text.
    pub fn detect(language: Option<&str>, text: &str) -> Self {
        if let Some(lang) = language {
            let norm = lang.trim().to_ascii_lowercase();
            let base = norm.split(['-', '_']).next().unwrap_or("");
            match base {
                "ja" | "jpn" | "japanese" => return Self::Japanese,
                "zh" | "yue" | "zho" | "chi" | "chinese" => return Self::Chinese,
                "ko" | "kor" | "korean" => return Self::Korean,
                _ => {}
            }
        }
        let (mut kana, mut han, mut hangul, mut other) = (0usize, 0usize, 0usize, 0usize);
        for ch in text.chars().filter(|c| c.is_alphabetic()).take(500) {
            let u = ch as u32;
            if (0x3040..=0x30FF).contains(&u) || (0x31F0..=0x31FF).contains(&u) {
                kana += 1;
            } else if (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u) {
                han += 1;
            } else if (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u) {
                hangul += 1;
            } else {
                other += 1;
            }
        }
        if hangul > other + kana + han {
            return Self::Korean;
        }
        if kana + han > other + hangul {
            return if kana > 0 { Self::Japanese } else { Self::Chinese };
        }
        Self::Spaced
    }

    /// Scales a Latin-script maximum character count per line (typically 42) to this script.
    pub fn line_length(self, latin_max: usize) -> usize {
        let base = latin_max.max(12) as f64;
        match self {
            Self::Spaced => latin_max.max(12),
            Self::Japanese => ((base * 13.0 / 42.0).round() as usize).max(8),
            Self::Chinese | Self::Korean => ((base * 16.0 / 42.0).round() as usize).max(10),
        }
    }
}

/// Wraps a subtitle cue cleanly into at most `max_lines` balanced lines according to `script`.
pub fn wrap_subtitle_lines(
    text: &str,
    script: TranscriptScript,
    max_latin_chars: usize,
    max_lines: usize,
) -> String {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let max_chars = script.line_length(max_latin_chars);
    let max_lines = max_lines.max(1);
    let char_count = cleaned.chars().count();
    if char_count <= max_chars || max_lines == 1 {
        return cleaned;
    }

    match script {
        TranscriptScript::Japanese | TranscriptScript::Chinese => {
            // Character-level balanced wrap (no inter-word spaces)
            let compact: String = cleaned.chars().filter(|c| !c.is_whitespace()).collect();
            let chars: Vec<char> = compact.chars().collect();
            if chars.len() <= max_chars {
                return compact;
            }
            let lines_needed = chars.len().div_ceil(max_chars).min(max_lines);
            let target = chars.len().div_ceil(lines_needed);
            let mut out_lines = Vec::with_capacity(lines_needed);
            let mut start = 0usize;
            for line_idx in 0..lines_needed {
                if start >= chars.len() {
                    break;
                }
                let end = if line_idx + 1 == lines_needed {
                    chars.len()
                } else {
                    (start + target).min(chars.len())
                };
                out_lines.push(chars[start..end].iter().collect::<String>());
                start = end;
            }
            out_lines.join("\n")
        }
        TranscriptScript::Spaced | TranscriptScript::Korean => {
            let words: Vec<&str> = cleaned.split_whitespace().collect();
            if words.len() <= 1 {
                return cleaned;
            }
            let mut lines: Vec<String> = Vec::new();
            let mut current = String::new();
            for word in words {
                let candidate_len = if current.is_empty() {
                    word.chars().count()
                } else {
                    current.chars().count() + 1 + word.chars().count()
                };
                if !current.is_empty() && candidate_len > max_chars && lines.len() + 1 < max_lines {
                    lines.push(std::mem::take(&mut current));
                }
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(word);
            }
            if !current.is_empty() {
                lines.push(current);
            }
            lines.join("\n")
        }
    }
}

/// Formats segments as SRT with automatic CJK/Latin script-aware line wrapping.
pub fn format_srt_wrapped(
    segments: &[TranscriptSegment],
    language: Option<&str>,
    max_latin_chars: usize,
) -> String {
    let sample: String = segments
        .iter()
        .take(20)
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let script = TranscriptScript::detect(language, &sample);
    let mut out = String::new();
    for (idx, seg) in segments.iter().enumerate() {
        let wrapped = wrap_subtitle_lines(seg.text.trim(), script, max_latin_chars, 2);
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            format_srt_timestamp(seg.start_secs),
            format_srt_timestamp(seg.end_secs),
            wrapped,
        ));
    }
    out
}

/// Formats segments as WebVTT with automatic CJK/Latin script-aware line wrapping.
pub fn format_vtt_wrapped(
    segments: &[TranscriptSegment],
    language: Option<&str>,
    max_latin_chars: usize,
) -> String {
    let sample: String = segments
        .iter()
        .take(20)
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let script = TranscriptScript::detect(language, &sample);
    let mut out = String::from("WEBVTT\n\n");
    for seg in segments {
        let wrapped = wrap_subtitle_lines(seg.text.trim(), script, max_latin_chars, 2);
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            format_vtt_timestamp(seg.start_secs),
            format_vtt_timestamp(seg.end_secs),
            wrapped,
        ));
    }
    out
}

pub fn format_txt(segments: &[TranscriptSegment]) -> String {
    segments
        .iter()
        .map(|s| s.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Builds CLI arguments for `whisper-cli` / `whisper-cpp`.
pub fn build_whisper_cpp_args(
    wav_path: &Path,
    output_prefix: &Path,
    config: &WhisperConfig,
    model_path: &Path,
) -> Vec<String> {
    build_whisper_cpp_args_with_vad(wav_path, output_prefix, config, model_path, None)
}

/// Builds CLI arguments for `whisper-cli` / `whisper-cpp` with optional Silero VAD model.
pub fn build_whisper_cpp_args_with_vad(
    wav_path: &Path,
    output_prefix: &Path,
    config: &WhisperConfig,
    model_path: &Path,
    vad_model_path: Option<&Path>,
) -> Vec<String> {
    let mut args = vec![
        "-m".into(),
        model_path.to_string_lossy().into_owned(),
        "-f".into(),
        wav_path.to_string_lossy().into_owned(),
        "-l".into(),
        if config.language.trim().is_empty() {
            "auto".into()
        } else {
            config.language.trim().to_string()
        },
        "-osrt".into(),
        "-pp".into(),
        "-of".into(),
        output_prefix.to_string_lossy().into_owned(),
    ];
    if config.translate_to_english {
        args.push("-tr".into());
    }
    if config.vad_enabled
        && let Some(vad) = vad_model_path
    {
        args.push("--vad".into());
        args.push("-vm".into());
        args.push(vad.to_string_lossy().into_owned());
        args.push("-vt".into());
        args.push(format!("{:.2}", config.vad_threshold.clamp(0.05, 0.95)));
    }
    args
}

/// Escapes a path value for a single-quoted FFmpeg filtergraph option (`af_whisper`).
/// Inside `'...'`, FFmpeg Level-1 parsing treats all characters literally except `'` (`'\\\''` emits `\'`);
/// Level-2 option parsing unescapes `\\`, `\:`, and `\'`.
fn escape_ffmpeg_filter_value(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str("'\\\\\\''"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds an FFmpeg `af_whisper` audio filter string for built-in whisper.cpp transcription,
/// optionally enabling Silero VAD (`vad_model`, `vad_threshold`, speech/silence durations).
pub fn build_ffmpeg_whisper_filter(
    model_path: &Path,
    destination_srt: &Path,
    config: &WhisperConfig,
) -> String {
    build_ffmpeg_whisper_filter_with_vad(model_path, destination_srt, config, None)
}

pub fn build_ffmpeg_whisper_filter_with_vad(
    model_path: &Path,
    destination_srt: &Path,
    config: &WhisperConfig,
    vad_model_path: Option<&Path>,
) -> String {
    let lang = if config.language.trim().is_empty() {
        "auto"
    } else {
        config.language.trim()
    };
    let model = escape_ffmpeg_filter_value(model_path);
    let dest = escape_ffmpeg_filter_value(destination_srt);
    let mut flt = format!("whisper=model='{model}':language={lang}:destination='{dest}':format=srt");
    if config.vad_enabled
        && let Some(vad) = vad_model_path
    {
        let vad_esc = escape_ffmpeg_filter_value(vad);
        let thresh = config.vad_threshold.clamp(0.05, 0.95);
        let min_speech_ms = config.vad_min_speech_ms.clamp(20, 10_000);
        let min_silence_ms = config.vad_min_silence_ms.clamp(0, 10_000);
        flt.push_str(&format!(
            ":vad_model='{vad_esc}':vad_threshold={thresh:.2}:vad_min_speech_duration={min_speech_ms}ms:vad_min_silence_duration={min_silence_ms}ms"
        ));
    }
    flt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_srt_and_formats_vtt_txt() {
        let srt = "1\n00:00:01,250 --> 00:00:04,500\nHello world\n\n2\n00:00:05,000 --> 00:00:07,100\nSecond line\n";
        let segs = parse_srt(srt);
        assert_eq!(segs.len(), 2);
        assert!((segs[0].start_secs - 1.25).abs() < 1e-6);
        assert_eq!(segs[0].text, "Hello world");
        assert!((segs[1].end_secs - 7.1).abs() < 1e-6);

        let vtt = format_vtt(&segs);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.250 --> 00:00:04.500"));
        assert_eq!(format_txt(&segs), "Hello world\nSecond line");
    }

    #[test]
    fn builds_whisper_cpp_cli_args() {
        let cfg = WhisperConfig {
            language: "nb".into(),
            translate_to_english: true,
            ..Default::default()
        };
        let args = build_whisper_cpp_args(
            Path::new("/tmp/in.wav"),
            Path::new("/tmp/out"),
            &cfg,
            Path::new("/models/ggml-base.bin"),
        );
        assert!(args.contains(&"-m".to_string()));
        assert!(args.contains(&"nb".to_string()));
        assert!(args.contains(&"-tr".to_string()));
        assert!(args.contains(&"-osrt".to_string()));
    }

    #[test]
    fn builds_ffmpeg_af_whisper_filter_with_escaping() {
        let cfg = WhisperConfig {
            language: "en".into(),
            ..Default::default()
        };
        let flt = build_ffmpeg_whisper_filter(
            Path::new("/models/ggml:base.bin"),
            Path::new("/tmp/out's [1].srt"),
            &cfg,
        );
        assert!(flt.starts_with("whisper=model='/models/ggml\\:base.bin'"));
        assert!(flt.contains("language=en"));
        assert!(flt.contains(r"destination='/tmp/out'\\\''s [1].srt'"));
        assert!(flt.ends_with(":format=srt"));
        assert!(parse_timestamp_secs("NaN:00").is_none());
        assert!(parse_timestamp_secs("inf:00").is_none());

        let flt_vad = build_ffmpeg_whisper_filter_with_vad(
            Path::new("/models/ggml-base.bin"),
            Path::new("/tmp/out.srt"),
            &cfg,
            Some(Path::new("/models/ggml-silero-v6.2.0.bin")),
        );
        assert!(flt_vad.contains("vad_model='/models/ggml-silero-v6.2.0.bin'"));
        assert!(flt_vad.contains("vad_threshold=0.50"));
    }

    #[test]
    fn detects_cjk_and_latin_scripts_and_wraps_subtitles() {
        assert_eq!(
            TranscriptScript::detect(Some("ja"), ""),
            TranscriptScript::Japanese
        );
        assert_eq!(
            TranscriptScript::detect(None, "これは日本語の字幕テストです。"),
            TranscriptScript::Japanese
        );
        assert_eq!(
            TranscriptScript::detect(None, "这是中文字幕测试内容。"),
            TranscriptScript::Chinese
        );
        assert_eq!(
            TranscriptScript::detect(None, "한국어 자막 테스트 문장입니다."),
            TranscriptScript::Korean
        );
        assert_eq!(TranscriptScript::Japanese.line_length(42), 13);
        assert_eq!(TranscriptScript::Chinese.line_length(42), 16);
        assert_eq!(TranscriptScript::Spaced.line_length(42), 42);

        let wrapped_jp = wrap_subtitle_lines(
            "今日はとても良い天気なので散歩に行きましょう",
            TranscriptScript::Japanese,
            42,
            2,
        );
        assert!(wrapped_jp.contains('\n'));
        assert_eq!(wrapped_jp.lines().count(), 2);

        let wrapped_en = wrap_subtitle_lines(
            "This is a longer English subtitle cue that should break cleanly into two balanced lines.",
            TranscriptScript::Spaced,
            42,
            2,
        );
        assert_eq!(wrapped_en.lines().count(), 2);
    }
}

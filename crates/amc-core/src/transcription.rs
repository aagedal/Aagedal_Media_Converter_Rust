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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhisperConfig {
    pub model: WhisperModel,
    pub model_path: Option<PathBuf>,
    pub language: String,
    pub translate_to_english: bool,
    pub format: TranscriptFormat,
}

impl Default for WhisperConfig {
    fn default() -> Self {
        Self {
            model: WhisperModel::Base,
            model_path: None,
            language: "auto".to_string(),
            translate_to_english: false,
            format: TranscriptFormat::Srt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub index: usize,
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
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
    match parts.next() {
        Some(c_str) => {
            let c = c_str.parse::<f64>().ok()?;
            Some(a * 3600.0 + b * 60.0 + c)
        }
        None => Some(a * 60.0 + b),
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
    args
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
}

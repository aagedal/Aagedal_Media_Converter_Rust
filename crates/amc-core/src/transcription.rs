use crate::alignment::AlignedWord;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// All 30 Whisper transcription languages supported in SwiftUI `WhisperLanguage`.
pub const WHISPER_LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Auto"),
    ("en", "English"),
    ("nb", "Norwegian"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("fi", "Finnish"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("cs", "Czech"),
    ("sk", "Slovak"),
    ("hu", "Hungarian"),
    ("ro", "Romanian"),
    ("el", "Greek"),
    ("tr", "Turkish"),
    ("ar", "Arabic"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("vi", "Vietnamese"),
    ("th", "Thai"),
    ("id", "Indonesian"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WhisperModel {
    Tiny,
    #[default]
    Base,
    Small,
    Medium,
    LargeV3,
    LargeV3Turbo,
    /// NbAiLab Norwegian Whisper Tiny (`nb-whisper-tiny`)
    NbTiny,
    /// NbAiLab Norwegian Whisper Small (`nb-whisper-small`)
    NbSmall,
    /// NbAiLab Norwegian Whisper Medium (`nb-whisper-medium`)
    NbMedium,
    /// NbAiLab Norwegian Whisper Large (`nb-whisper-large`)
    NbLarge,
    /// KBLab Swedish Whisper Base (`kb-whisper-base`)
    SvBase,
    /// KBLab Swedish Whisper Small (`kb-whisper-small`)
    SvSmall,
    /// KBLab Swedish Whisper Medium (`kb-whisper-medium`)
    SvMedium,
    /// KBLab Swedish Whisper Large (`kb-whisper-large`)
    SvLarge,
}

impl WhisperModel {
    pub const ALL: &'static [Self] = &[
        Self::Tiny,
        Self::Base,
        Self::Small,
        Self::Medium,
        Self::LargeV3,
        Self::LargeV3Turbo,
        Self::NbTiny,
        Self::NbSmall,
        Self::NbMedium,
        Self::NbLarge,
        Self::SvBase,
        Self::SvSmall,
        Self::SvMedium,
        Self::SvLarge,
    ];

    pub const STANDARD: &'static [Self] = &[
        Self::Tiny,
        Self::Base,
        Self::Small,
        Self::Medium,
        Self::LargeV3,
        Self::LargeV3Turbo,
    ];

    pub const REGIONAL: &'static [Self] = &[
        Self::NbTiny,
        Self::NbSmall,
        Self::NbMedium,
        Self::NbLarge,
        Self::SvBase,
        Self::SvSmall,
        Self::SvMedium,
        Self::SvLarge,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tiny => "Tiny",
            Self::Base => "Base",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::LargeV3 => "Large v3",
            Self::LargeV3Turbo => "Large v3 Turbo",
            Self::NbTiny => "NB-Whisper Tiny (NO)",
            Self::NbSmall => "NB-Whisper Small (NO)",
            Self::NbMedium => "NB-Whisper Medium (NO)",
            Self::NbLarge => "NB-Whisper Large (NO)",
            Self::SvBase => "KB-Whisper Base (SV)",
            Self::SvSmall => "KB-Whisper Small (SV)",
            Self::SvMedium => "KB-Whisper Medium (SV)",
            Self::SvLarge => "KB-Whisper Large (SV)",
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
            Self::NbTiny => "ggml-nb-whisper-tiny.bin",
            Self::NbSmall => "ggml-nb-whisper-small.bin",
            Self::NbMedium => "ggml-nb-whisper-medium.bin",
            Self::NbLarge => "ggml-nb-whisper-large.bin",
            Self::SvBase => "ggml-kb-whisper-base.bin",
            Self::SvSmall => "ggml-kb-whisper-small.bin",
            Self::SvMedium => "ggml-kb-whisper-medium.bin",
            Self::SvLarge => "ggml-kb-whisper-large.bin",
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
            Self::NbTiny => "nb-tiny",
            Self::NbSmall => "nb-small",
            Self::NbMedium => "nb-medium",
            Self::NbLarge => "nb-large",
            Self::SvBase => "sv-base",
            Self::SvSmall => "sv-small",
            Self::SvMedium => "sv-medium",
            Self::SvLarge => "sv-large",
        }
    }

    /// Approximate disk download size and RAM footprint label (Swift `WhisperModels.swift`).
    pub fn size_and_ram_label(self) -> &'static str {
        match self {
            Self::Tiny | Self::NbTiny => "~75 MB · ~390 MB RAM",
            Self::Base | Self::SvBase => "~142 MB · ~500 MB RAM",
            Self::Small | Self::NbSmall | Self::SvSmall => "~466 MB · ~1.0 GB RAM",
            Self::Medium | Self::NbMedium | Self::SvMedium => "~1.5 GB · ~2.6 GB RAM",
            Self::LargeV3Turbo => "~1.6 GB · ~2.8 GB RAM",
            Self::LargeV3 | Self::NbLarge | Self::SvLarge => "~3.0 GB · ~4.7 GB RAM",
        }
    }

    /// Official Hugging Face GGML download URL (matches Swift `WhisperModels.swift`).
    pub fn download_url(self) -> &'static str {
        match self {
            Self::Tiny => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
            Self::Base => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
            Self::Small => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
            Self::Medium => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin",
            Self::LargeV3 => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3.bin",
            Self::LargeV3Turbo => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin",
            Self::NbTiny => "https://huggingface.co/NbAiLab/nb-whisper-tiny/resolve/main/ggml-model.bin",
            Self::NbSmall => "https://huggingface.co/NbAiLab/nb-whisper-small/resolve/main/ggml-model.bin",
            Self::NbMedium => "https://huggingface.co/NbAiLab/nb-whisper-medium/resolve/main/ggml-model.bin",
            Self::NbLarge => "https://huggingface.co/NbAiLab/nb-whisper-large/resolve/main/ggml-model.bin",
            Self::SvBase => "https://huggingface.co/KBLab/kb-whisper-base/resolve/main/ggml-model.bin",
            Self::SvSmall => "https://huggingface.co/KBLab/kb-whisper-small/resolve/main/ggml-model.bin",
            Self::SvMedium => "https://huggingface.co/KBLab/kb-whisper-medium/resolve/main/ggml-model.bin",
            Self::SvLarge => "https://huggingface.co/KBLab/kb-whisper-large/resolve/main/ggml-model.bin",
        }
    }

    /// Approximate expected file size in bytes for progress bar estimation.
    pub fn approx_bytes(self) -> u64 {
        match self {
            Self::Tiny | Self::NbTiny => 75_000_000,
            Self::Base | Self::SvBase => 142_000_000,
            Self::Small | Self::NbSmall | Self::SvSmall => 466_000_000,
            Self::Medium | Self::NbMedium | Self::SvMedium => 1_500_000_000,
            Self::LargeV3Turbo => 1_620_000_000,
            Self::LargeV3 | Self::NbLarge | Self::SvLarge => 3_100_000_000,
        }
    }
}

/// Official GGML Silero VAD v5.1.2 model filename and download URL used by `whisper.cpp` / `af_whisper`.
pub const SILERO_VAD_MODEL_FILENAME: &str = "ggml-silero-v5.1.2.bin";
pub const SILERO_VAD_DOWNLOAD_URL: &str =
    "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin";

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
    /// Broadcast subtitle cue formatting style for speaker changes.
    #[serde(default)]
    pub speaker_style: SubtitleSpeakerStyle,
    /// Maximum Latin characters per subtitle line (auto-scaled for CJK; default `42`).
    #[serde(default = "default_max_line_length")]
    pub max_line_length: usize,
    /// Optional 0-based audio track index (`0:a:<n>`) for multi-track media. `None` uses default audio track.
    #[serde(default)]
    pub audio_stream_index: Option<usize>,
    /// Comma-separated custom names, jargon, or proper nouns passed as Whisper initial prompt (`--prompt`).
    #[serde(default)]
    pub vocabulary: String,
    /// Use faster 20 s chunking / single-beam decoding (Swift `fasterTranscription`).
    #[serde(default)]
    pub faster_transcription: bool,
    /// Optional trim start timestamp in seconds (used when transcribing trimmed queue items).
    #[serde(default)]
    pub trim_start: Option<f64>,
    /// Optional trim end timestamp in seconds.
    #[serde(default)]
    pub trim_end: Option<f64>,
    /// Optional custom stem override for sidecar output files (e.g. encoded output filename stem).
    #[serde(default)]
    pub output_stem_override: Option<String>,
    /// Optional language/track suffix appended before `.srt`/`.vtt`/`.txt` (e.g. `"nor"` → `<stem>.nor.srt`).
    #[serde(default)]
    pub output_suffix: Option<String>,
}

fn default_max_line_length() -> usize {
    42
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
            speaker_style: SubtitleSpeakerStyle::Off,
            max_line_length: 42,
            audio_stream_index: None,
            vocabulary: String::new(),
            faster_transcription: false,
            trim_start: None,
            trim_end: None,
            output_stem_override: None,
            output_suffix: None,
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
    let mut segments = Vec::new();
    let mut block_lines: Vec<&str> = Vec::new();

    let flush_block = |lines: &mut Vec<&str>, segments: &mut Vec<TranscriptSegment>| {
        if lines.len() < 2 {
            lines.clear();
            return;
        }
        if let Some(arrow_idx) = lines.iter().position(|l| l.contains("-->")) {
            let timing = lines[arrow_idx];
            let mut parts = timing.split("-->");
            if let (Some(start_str), Some(end_str)) = (parts.next(), parts.next())
                && let (Some(start_secs), Some(end_secs)) = (
                    parse_timestamp_secs(start_str),
                    parse_timestamp_secs(end_str.split_whitespace().next().unwrap_or("")),
                )
            {
                let text = lines[arrow_idx + 1..].join("\n").trim().to_string();
                if !text.is_empty() {
                    segments.push(TranscriptSegment {
                        index: segments.len() + 1,
                        start_secs,
                        end_secs,
                        text,
                        words: Vec::new(),
                    });
                }
            }
        }
        lines.clear();
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush_block(&mut block_lines, &mut segments);
        } else {
            block_lines.push(trimmed);
        }
    }
    flush_block(&mut block_lines, &mut segments);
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

    /// Standard broadcast reading speed (characters per second) for minimum readable cue duration.
    pub fn characters_per_second(self) -> f64 {
        match self {
            Self::Spaced => 17.0,
            Self::Japanese => 4.0,
            Self::Chinese => 7.0,
            Self::Korean => 12.0,
        }
    }
}

/// How speaker changes appear in broadcast subtitle cues (ported from Swift `SubtitleCueBuilder.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubtitleSpeakerStyle {
    /// No speaker attribution markers.
    #[default]
    Off,
    /// Broadcast dialogue style: two-speaker cues put each speaker on its own line starting with `"– "`.
    Dashes,
    /// Prefix every speaker change with the speaker name (`"Speaker 1: ..."`).
    Names,
}

impl SubtitleSpeakerStyle {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Dashes, Self::Names];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Dashes => "Dialogue Dashes (– )",
            Self::Names => "Speaker Names",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<usize>,
}

impl TranscriptWord {
    const SENTENCE_ENDS: &'static [char] = &['.', '!', '?', '。', '！', '？', '…'];
    const CLAUSE_ENDS: &'static [char] = &[',', ';', ':', '、', '，', '；', '：'];

    pub fn ends_sentence(&self) -> bool {
        self.text
            .chars()
            .last()
            .is_some_and(|c| Self::SENTENCE_ENDS.contains(&c))
    }

    pub fn ends_clause(&self) -> bool {
        self.text
            .chars()
            .last()
            .is_some_and(|c| Self::CLAUSE_ENDS.contains(&c))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start: f64,
    pub end: f64,
    pub lines: Vec<String>,
}

/// Groups timed words into readable broadcast subtitle cues applying script-scaled line lengths,
/// sentence/clause break preference, bottom-heavy 2-line balancing, reading-speed timing, and
/// speaker dialogue attribution (ported from Swift `SubtitleCueBuilder.swift`).
#[derive(Debug, Clone)]
pub struct SubtitleCueBuilder {
    pub max_line_length: usize,
    pub script: TranscriptScript,
    pub max_lines: usize,
    pub max_duration: f64,
    pub min_duration: f64,
    pub max_pause_in_cue: f64,
    pub min_gap_between_cues: f64,
    pub speaker_style: SubtitleSpeakerStyle,
    pub speaker_names: Vec<String>,
}

impl Default for SubtitleCueBuilder {
    fn default() -> Self {
        Self {
            max_line_length: 42,
            script: TranscriptScript::Spaced,
            max_lines: 2,
            max_duration: 7.0,
            min_duration: 1.0,
            max_pause_in_cue: 1.2,
            min_gap_between_cues: 0.08,
            speaker_style: SubtitleSpeakerStyle::Off,
            speaker_names: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CueBreak {
    None,
    Hard,
    Full,
}

impl SubtitleCueBuilder {
    pub const DIALOGUE_DASH: &'static str = "– ";

    fn line_length(&self) -> usize {
        self.script.line_length(self.max_line_length.max(10))
    }

    fn dialogue_line_length(&self) -> usize {
        self.line_length()
            .saturating_sub(Self::DIALOGUE_DASH.chars().count())
    }

    fn speaker_label(&self, speaker: usize) -> String {
        self.speaker_names
            .get(speaker)
            .cloned()
            .unwrap_or_else(|| format!("Speaker {}", speaker + 1))
    }

    fn join_words(&self, words: &[&str]) -> String {
        match self.script {
            TranscriptScript::Japanese | TranscriptScript::Chinese => words.concat(),
            TranscriptScript::Spaced | TranscriptScript::Korean => words.join(" "),
        }
    }

    fn words_len(&self, words: &[TranscriptWord]) -> usize {
        let refs: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        self.join_words(&refs).chars().count()
    }

    fn speaker_turns<'a>(&self, words: &'a [TranscriptWord]) -> Vec<Vec<&'a TranscriptWord>> {
        let mut turns: Vec<Vec<&'a TranscriptWord>> = Vec::new();
        let mut current: Option<usize> = None;
        for w in words {
            if let (Some(sp), Some(cur)) = (w.speaker, current)
                && sp != cur
            {
                turns.push(vec![w]);
            } else if turns.is_empty() {
                turns.push(vec![w]);
            } else {
                turns.last_mut().unwrap().push(w);
            }
            if w.speaker.is_some() {
                current = w.speaker;
            }
        }
        turns
    }

    fn prefix_len(&self, words: &[TranscriptWord]) -> usize {
        if self.speaker_style != SubtitleSpeakerStyle::Names {
            return 0;
        }
        words
            .iter()
            .find_map(|w| w.speaker)
            .map(|sp| self.speaker_label(sp).chars().count() + 2)
            .unwrap_or(0)
    }

    fn reply_length(&self, start_idx: usize, words: &[TranscriptWord]) -> Option<usize> {
        if self.speaker_style != SubtitleSpeakerStyle::Dashes {
            return None;
        }
        let speaker = words[start_idx].speaker?;
        let prev = words[..start_idx]
            .iter()
            .rev()
            .find_map(|w| w.speaker)?;
        if prev == speaker {
            return None;
        }
        let mut end = start_idx;
        while end + 1 < words.len()
            && words[end + 1].speaker.unwrap_or(speaker) == speaker
            && words[end + 1].start - words[end].end <= self.max_pause_in_cue
        {
            end += 1;
        }
        Some(self.words_len(&words[start_idx..=end]))
    }

    fn break_before(
        &self,
        word: &TranscriptWord,
        cue: &[TranscriptWord],
        reply_len: Option<usize>,
    ) -> CueBreak {
        let (Some(first), Some(last)) = (cue.first(), cue.last()) else {
            return CueBreak::None;
        };
        if word.start - last.end > self.max_pause_in_cue {
            return CueBreak::Hard;
        }
        let mut candidate = cue.to_vec();
        candidate.push(word.clone());
        let turns = self.speaker_turns(&candidate);
        if turns.len() > 1 {
            match self.speaker_style {
                SubtitleSpeakerStyle::Off => {}
                SubtitleSpeakerStyle::Names => return CueBreak::Hard,
                SubtitleSpeakerStyle::Dashes => {
                    let dlg_len = self.dialogue_line_length();
                    let fits_dialogue = turns.len() == 2
                        && turns.iter().all(|t| {
                            let refs: Vec<&str> = t.iter().map(|w| w.text.as_str()).collect();
                            self.join_words(&refs).chars().count() <= dlg_len
                        })
                        && reply_len.unwrap_or(0) <= dlg_len;
                    if !fits_dialogue {
                        return CueBreak::Hard;
                    }
                    return if word.end - first.start > self.max_duration {
                        CueBreak::Hard
                    } else {
                        CueBreak::None
                    };
                }
            }
        }
        if word.end - first.start > self.max_duration {
            return CueBreak::Full;
        }
        let texts: Vec<&str> = candidate.iter().map(|w| w.text.as_str()).collect();
        let fits = self
            .layout_lines(&texts, self.line_length(), self.prefix_len(&candidate))
            .is_some();
        if fits { CueBreak::None } else { CueBreak::Full }
    }

    fn should_close_after(&self, cue: &[TranscriptWord], next: Option<&TranscriptWord>) -> bool {
        let Some(last) = cue.last() else {
            return false;
        };
        if self.speaker_style == SubtitleSpeakerStyle::Dashes
            && let Some(nx) = next
            && let Some(nx_sp) = nx.speaker
            && let Some(cur_sp) = cue.iter().rev().find_map(|w| w.speaker)
            && nx_sp != cur_sp
            && self.speaker_turns(cue).len() == 1
            && self.words_len(cue) <= self.dialogue_line_length()
            && nx.start - last.end <= self.max_pause_in_cue
        {
            return false;
        }
        let chars = self.words_len(cue);
        let ll = self.line_length();
        if last.ends_sentence() {
            return chars >= ll / 2;
        }
        if last.ends_clause() {
            return chars >= (ll * 3) / 2;
        }
        false
    }

    /// Splits words into at most `max_lines` balanced lines (favouring punctuation breaks
    /// and bottom-heavy readability).
    pub fn layout_lines(
        &self,
        words: &[&str],
        width: usize,
        first_line_indent: usize,
    ) -> Option<Vec<String>> {
        let joined = self.join_words(words);
        if joined.chars().count() + first_line_indent <= width || words.len() <= 1 {
            return Some(vec![joined]);
        }
        if self.max_lines < 2 {
            return None;
        }
        let mut best: Option<(f64, Vec<String>)> = None;
        for split in 1..words.len() {
            let first = self.join_words(&words[..split]);
            let second = self.join_words(&words[split..]);
            let f_len = first.chars().count();
            let s_len = second.chars().count();
            if f_len + first_line_indent > width || s_len > width {
                continue;
            }
            let mut score = ((f_len + first_line_indent) as isize - s_len as isize).abs() as f64;
            if words[split - 1].chars().last().is_some_and(|c| {
                TranscriptWord::SENTENCE_ENDS.contains(&c)
                    || TranscriptWord::CLAUSE_ENDS.contains(&c)
            }) {
                score -= (width as f64) / 2.0;
            }
            // Bottom-heavy lines read better than top-heavy lines.
            if f_len > s_len {
                score += 2.0;
            }
            if best.as_ref().is_none_or(|(bs, _)| score < *bs) {
                best = Some((score, vec![first, second]));
            }
        }
        best.map(|(_, lines)| lines)
    }

    pub fn build_cues(&self, words: &[TranscriptWord]) -> Vec<SubtitleCue> {
        let clean: Vec<TranscriptWord> = words
            .iter()
            .filter(|w| !w.text.trim().is_empty())
            .cloned()
            .collect();
        let mut groups: Vec<Vec<TranscriptWord>> = Vec::new();
        let mut current: Vec<TranscriptWord> = Vec::new();
        let ll = self.line_length();

        for (idx, word) in clean.iter().enumerate() {
            let reply_len = self.reply_length(idx, &clean);
            match self.break_before(word, &current, reply_len) {
                CueBreak::None => {}
                CueBreak::Hard => {
                    if !current.is_empty() {
                        groups.push(std::mem::take(&mut current));
                    }
                }
                CueBreak::Full => {
                    if let Some(clause_end) = current
                        .iter()
                        .rposition(|w| w.ends_sentence() || w.ends_clause())
                        && self.words_len(&current[..=clause_end]) >= ll
                    {
                        let tail = current.split_off(clause_end + 1);
                        groups.push(std::mem::replace(&mut current, tail));
                        if self.break_before(word, &current, None) != CueBreak::None
                            && !current.is_empty()
                        {
                            groups.push(std::mem::take(&mut current));
                        }
                    } else if !current.is_empty() {
                        groups.push(std::mem::take(&mut current));
                    }
                }
            }
            current.push(word.clone());
            if self.should_close_after(&current, clean.get(idx + 1)) && !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            groups.push(current);
        }

        let mut prev_speaker: Option<usize> = None;
        let mut cues: Vec<SubtitleCue> = groups
            .into_iter()
            .map(|grp| {
                let first_sp = grp.iter().find_map(|w| w.speaker);
                let naming = first_sp.is_some() && first_sp != prev_speaker;
                if let Some(last_sp) = grp.iter().rev().find_map(|w| w.speaker) {
                    prev_speaker = Some(last_sp);
                }
                let turns = self.speaker_turns(&grp);
                let lines = if self.speaker_style == SubtitleSpeakerStyle::Dashes
                    && turns.len() == 2
                {
                    turns
                        .iter()
                        .map(|t| {
                            let refs: Vec<&str> = t.iter().map(|w| w.text.as_str()).collect();
                            format!("{}{}", Self::DIALOGUE_DASH, self.join_words(&refs))
                        })
                        .collect()
                } else {
                    let refs: Vec<&str> = grp.iter().map(|w| w.text.as_str()).collect();
                    let indent = if naming { self.prefix_len(&grp) } else { 0 };
                    let mut laid = self
                        .layout_lines(&refs, ll, indent)
                        .unwrap_or_else(|| vec![self.join_words(&refs)]);
                    if self.speaker_style == SubtitleSpeakerStyle::Names
                        && naming
                        && let Some(sp) = first_sp
                        && let Some(first_line) = laid.first_mut()
                    {
                        *first_line = format!("{}: {}", self.speaker_label(sp), first_line);
                    }
                    laid
                };
                SubtitleCue {
                    start: grp.first().map(|w| w.start).unwrap_or(0.0),
                    end: grp.last().map(|w| w.end).unwrap_or(0.0),
                    lines,
                }
            })
            .collect();

        // Reading-speed & non-overlapping gap enforcement
        let cps = self.script.characters_per_second();
        for idx in 0..cues.len() {
            let chars: usize = cues[idx].lines.iter().map(|l| l.chars().count()).sum();
            let readable = ((chars as f64) / cps)
                .clamp(self.min_duration, self.max_duration);
            let mut end = cues[idx].end.max(cues[idx].start + readable);
            if idx + 1 < cues.len() {
                end = end.min(cues[idx + 1].start - self.min_gap_between_cues);
            }
            cues[idx].end = end.max(cues[idx].start + 0.04);
        }

        cues
    }

    pub fn build_srt(&self, words: &[TranscriptWord]) -> String {
        Self::format_cues_srt(&self.build_cues(words))
    }

    pub fn build_vtt(&self, words: &[TranscriptWord]) -> String {
        Self::format_cues_vtt(&self.build_cues(words))
    }

    pub fn format_cues_srt(cues: &[SubtitleCue]) -> String {
        let mut out = String::new();
        for (idx, cue) in cues.iter().enumerate() {
            out.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                idx + 1,
                format_srt_timestamp(cue.start),
                format_srt_timestamp(cue.end),
                cue.lines.join("\n"),
            ));
        }
        out
    }

    pub fn format_cues_vtt(cues: &[SubtitleCue]) -> String {
        let mut out = String::from("WEBVTT\n\n");
        for cue in cues {
            out.push_str(&format!(
                "{} --> {}\n{}\n\n",
                format_vtt_timestamp(cue.start),
                format_vtt_timestamp(cue.end),
                cue.lines.join("\n"),
            ));
        }
        out
    }
}

/// Converts `TranscriptSegment`s into `TranscriptWord`s, preserving wav2vec2 forced-aligned word
/// timestamps when present or proportionally interpolating per-word timings across each segment.
pub fn words_from_segments(segments: &[TranscriptSegment]) -> Vec<TranscriptWord> {
    let mut out = Vec::new();
    for seg in segments {
        if !seg.words.is_empty() {
            for w in &seg.words {
                out.push(TranscriptWord {
                    text: w.word.clone(),
                    start: w.start_secs,
                    end: w.end_secs,
                    speaker: None,
                });
            }
            continue;
        }
        let tokens: Vec<&str> = seg.text.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let total_chars: usize = tokens.iter().map(|t| t.chars().count().max(1)).sum();
        let dur = (seg.end_secs - seg.start_secs).max(0.04);
        let mut cursor = seg.start_secs;
        for (i, tok) in tokens.iter().enumerate() {
            let weight = tok.chars().count().max(1) as f64 / total_chars as f64;
            let end = if i + 1 == tokens.len() {
                seg.end_secs.max(cursor + 0.01)
            } else {
                cursor + dur * weight
            };
            out.push(TranscriptWord {
                text: (*tok).to_string(),
                start: cursor,
                end,
                speaker: None,
            });
            cursor = end;
        }
    }
    out
}

/// A speaker turn interval produced by diarization (NeMo/Sortformer JSON or NIST RTTM).
/// Ported from Swift `SpeakerSegment` (`SpeakerDiarizer.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeakerSegment {
    pub start: f64,
    pub end: f64,
    pub speaker: usize,
}

/// Parses speaker diarization JSON (`{"segments":[{"start":s,"end":e,"speaker":n}]}` or array of
/// segment objects where `speaker` may be an integer or a string label like `"SPEAKER_00"`).
/// Ported from Swift `SpeakerDiarizer.parse`.
pub fn parse_diarization_json(raw: &str) -> Result<Vec<SpeakerSegment>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid diarization JSON: {e}"))?;
    let items = if let Some(arr) = val.get("segments").and_then(serde_json::Value::as_array) {
        arr
    } else if let Some(arr) = val.as_array() {
        arr
    } else {
        return Err("Diarization JSON must contain a `segments` array or top-level array.".into());
    };

    let mut label_map: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut next_label_id = 0usize;
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let Some(start) = item.get("start").and_then(serde_json::Value::as_f64) else {
            continue;
        };
        let Some(end) = item.get("end").and_then(serde_json::Value::as_f64) else {
            continue;
        };
        if !start.is_finite() || !end.is_finite() || end <= start {
            continue;
        }
        let speaker = if let Some(n) = item.get("speaker").and_then(serde_json::Value::as_u64) {
            n as usize
        } else if let Some(s) = item.get("speaker").and_then(serde_json::Value::as_str) {
            let key = s.trim().to_string();
            *label_map.entry(key).or_insert_with(|| {
                let id = next_label_id;
                next_label_id += 1;
                id
            })
        } else {
            continue;
        };
        out.push(SpeakerSegment {
            start: start.max(0.0),
            end,
            speaker,
        });
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

/// Parses NIST RTTM speaker diarization lines:
/// `SPEAKER <file> <chnl> <tbeg> <tdur> <ortho> <stype> <name> <conf> <slat>`
pub fn parse_diarization_rttm(raw: &str) -> Vec<SpeakerSegment> {
    let mut label_map: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut next_id = 0usize;
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 8 || !cols[0].eq_ignore_ascii_case("SPEAKER") {
            continue;
        }
        let Ok(start) = cols[3].parse::<f64>() else {
            continue;
        };
        let Ok(dur) = cols[4].parse::<f64>() else {
            continue;
        };
        if !start.is_finite() || !dur.is_finite() || dur <= 0.0 {
            continue;
        }
        let spk_key = cols[7].to_string();
        let speaker = *label_map.entry(spk_key).or_insert_with(|| {
            let id = next_id;
            next_id += 1;
            id
        });
        out.push(SpeakerSegment {
            start: start.max(0.0),
            end: start.max(0.0) + dur,
            speaker,
        });
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// Parses either JSON or RTTM speaker diarization text automatically.
pub fn parse_diarization_auto(raw: &str) -> Result<Vec<SpeakerSegment>, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        parse_diarization_json(trimmed)
    } else {
        let segs = parse_diarization_rttm(trimmed);
        if segs.is_empty() {
            Err("No valid SPEAKER segments found in diarization file (expected JSON or RTTM).".into())
        } else {
            Ok(segs)
        }
    }
}

/// Assigns speakers from `SpeakerSegment` turns to words by maximum overlap (falling back to the
/// nearest segment within `tolerance` seconds) and renumbers speakers 0, 1, … in order of first
/// appearance (matching Swift `SpeakerDiarizer.assignSpeakers`).
pub fn assign_speaker_segments_to_words(
    words: &mut [TranscriptWord],
    segments: &[SpeakerSegment],
    tolerance: f64,
) {
    if segments.is_empty() {
        return;
    }
    let tol = tolerance.max(0.0);
    let mut order: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut next_speaker = 0usize;

    for word in words {
        let mut best_overlap: Option<(f64, usize)> = None;
        let mut best_nearest: Option<(f64, usize)> = None;
        for seg in segments {
            let overlap = (word.end.min(seg.end) - word.start.max(seg.start)).max(0.0);
            if overlap > 0.0 {
                if best_overlap.is_none_or(|(b, _)| overlap > b) {
                    best_overlap = Some((overlap, seg.speaker));
                }
            } else {
                let dist = if word.end < seg.start {
                    seg.start - word.end
                } else {
                    word.start - seg.end
                };
                if dist <= tol && best_nearest.is_none_or(|(d, _)| dist < d) {
                    best_nearest = Some((dist, seg.speaker));
                }
            }
        }
        if let Some((_, raw_speaker)) = best_overlap.or(best_nearest) {
            let normalized = *order.entry(raw_speaker).or_insert_with(|| {
                let id = next_speaker;
                next_speaker += 1;
                id
            });
            word.speaker = Some(normalized);
        }
    }
}

/// Assigns speaker IDs to words by maximum time overlap with `(start, end, speaker_id)` turns.
pub fn assign_speakers_to_words(
    words: &mut [TranscriptWord],
    speaker_segments: &[(f64, f64, usize)],
) {
    for word in words {
        let mut best: Option<(f64, usize)> = None;
        for &(s_start, s_end, speaker) in speaker_segments {
            let overlap = (word.end.min(s_end) - word.start.max(s_start)).max(0.0);
            if overlap > 0.0 && best.is_none_or(|(b, _)| overlap > b) {
                best = Some((overlap, speaker));
            }
        }
        if let Some((_, sp)) = best {
            word.speaker = Some(sp);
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
    if config.faster_transcription {
        args.push("-bo".into());
        args.push("1".into());
    }
    let vocab = config.vocabulary.trim();
    if !vocab.is_empty() {
        args.push("--prompt".into());
        args.push(vocab.to_string());
    }
    if config.vad_enabled
        && let Some(vad) = vad_model_path
    {
        args.push("--vad".into());
        args.push("-vm".into());
        args.push(vad.to_string_lossy().into_owned());
        args.push("-vt".into());
        args.push(format!("{:.2}", config.vad_threshold.clamp(0.05, 0.95)));
        args.push("-vspd".into());
        args.push(config.vad_min_speech_ms.clamp(20, 10_000).to_string());
        args.push("-vsd".into());
        args.push(config.vad_min_silence_ms.clamp(0, 10_000).to_string());
    }
    args
}

    /// Escape any arbitrary string for a single-quoted FFmpeg filtergraph option.
fn escape_ffmpeg_filter_str(raw: &str) -> String {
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

/// Escapes a path value for a single-quoted FFmpeg filtergraph option (`af_whisper`).
/// Inside `'...'`, FFmpeg Level-1 parsing treats all characters literally except `'` (`'\\\''` emits `\'`);
/// Level-2 option parsing unescapes `\\`, `\:`, and `\'`.
fn escape_ffmpeg_filter_value(path: &Path) -> String {
    escape_ffmpeg_filter_str(&path.to_string_lossy())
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
    build_ffmpeg_whisper_filter_with_options(
        model_path,
        destination_srt,
        config,
        vad_model_path,
        true,
    )
}

/// Builds an FFmpeg `af_whisper` filter string, optionally omitting `initial_prompt` when
/// running against an unpatched upstream FFmpeg build whose `whisper` filter does not expose it.
pub fn build_ffmpeg_whisper_filter_with_options(
    model_path: &Path,
    destination_srt: &Path,
    config: &WhisperConfig,
    vad_model_path: Option<&Path>,
    supports_initial_prompt: bool,
) -> String {
    let raw_lang = config.language.trim();
    let sanitized_lang: String = raw_lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let lang = if sanitized_lang.is_empty() {
        "auto"
    } else {
        sanitized_lang.as_str()
    };
    let model = escape_ffmpeg_filter_value(model_path);
    let dest = escape_ffmpeg_filter_value(destination_srt);
    let mut flt = format!("whisper=model='{model}':language={lang}:destination='{dest}':format=srt");
    if config.translate_to_english {
        flt.push_str(":translate=1");
    }
    if supports_initial_prompt {
        let prompt_clean = config
            .vocabulary
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !prompt_clean.is_empty() {
            let prompt_esc = escape_ffmpeg_filter_str(&prompt_clean);
            flt.push_str(&format!(":initial_prompt='{prompt_esc}'"));
        }
    }
    if config.faster_transcription {
        flt.push_str(":queue=30");
    }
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

        let cfg_prompt = WhisperConfig {
            language: "no".into(),
            vocabulary: "Ålesund\nAagedal: Media".into(),
            faster_transcription: true,
            ..Default::default()
        };
        let flt_prompt = build_ffmpeg_whisper_filter(
            Path::new("/models/ggml-base.bin"),
            Path::new("/tmp/out.srt"),
            &cfg_prompt,
        );
        assert!(flt_prompt.contains("initial_prompt='Ålesund Aagedal\\: Media'"));
        assert!(flt_prompt.contains(":queue=30"));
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

    #[test]
    fn cue_builder_handles_dialogue_dashes_speaker_names_and_reading_time() {
        let words = vec![
            TranscriptWord { text: "Are".into(), start: 0.0, end: 0.2, speaker: Some(0) },
            TranscriptWord { text: "you".into(), start: 0.2, end: 0.4, speaker: Some(0) },
            TranscriptWord { text: "ready?".into(), start: 0.4, end: 0.7, speaker: Some(0) },
            TranscriptWord { text: "Yes,".into(), start: 0.8, end: 1.0, speaker: Some(1) },
            TranscriptWord { text: "let's".into(), start: 1.0, end: 1.2, speaker: Some(1) },
            TranscriptWord { text: "go.".into(), start: 1.2, end: 1.5, speaker: Some(1) },
        ];

        // Broadcast dialogue dashes combine two short alternating turns into one 2-line cue.
        let dash_builder = SubtitleCueBuilder {
            speaker_style: SubtitleSpeakerStyle::Dashes,
            ..Default::default()
        };
        let dash_cues = dash_builder.build_cues(&words);
        assert_eq!(dash_cues.len(), 1);
        assert_eq!(
            dash_cues[0].lines,
            vec!["– Are you ready?".to_string(), "– Yes, let's go.".to_string()]
        );
        assert!(dash_cues[0].end >= dash_cues[0].start + 1.0);

        // Speaker names split into separate cues prefixed on speaker change.
        let name_builder = SubtitleCueBuilder {
            speaker_style: SubtitleSpeakerStyle::Names,
            speaker_names: vec!["Alice".into(), "Bob".into()],
            ..Default::default()
        };
        let name_cues = name_builder.build_cues(&words);
        assert_eq!(name_cues.len(), 2);
        assert_eq!(name_cues[0].lines, vec!["Alice: Are you ready?".to_string()]);
        assert_eq!(name_cues[1].lines, vec!["Bob: Yes, let's go.".to_string()]);
        // Non-overlapping minimum gap respected
        assert!(name_cues[0].end <= name_cues[1].start - 0.079);

        let srt = name_builder.build_srt(&words);
        assert!(srt.contains("Alice: Are you ready?"));
        assert!(srt.contains("Bob: Yes, let's go."));
    }

    #[test]
    fn interpolates_words_from_segments_and_assigns_speakers() {
        let segs = vec![TranscriptSegment {
            index: 1,
            start_secs: 0.0,
            end_secs: 2.0,
            text: "Hello world from Rust".into(),
            words: Vec::new(),
        }];
        let mut words = words_from_segments(&segs);
        assert_eq!(words.len(), 4);
        assign_speakers_to_words(&mut words, &[(0.0, 1.0, 0), (1.0, 2.0, 1)]);
        assert_eq!(words[0].speaker, Some(0));
        assert_eq!(words[3].speaker, Some(1));
    }

    #[test]
    fn parses_nemo_json_and_rttm_diarization_and_renumbers_speakers() {
        let json = r#"{
            "segments": [
                { "start": 0.0, "end": 1.2, "speaker": 4 },
                { "start": 1.3, "end": 2.5, "speaker": 2 }
            ]
        }"#;
        let segs = parse_diarization_auto(json).unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].speaker, 4);

        let mut words = vec![
            TranscriptWord { text: "Hello".into(), start: 0.1, end: 0.5, speaker: None },
            TranscriptWord { text: "world".into(), start: 1.25, end: 1.28, speaker: None }, // in gap, nearest 0.02s -> speaker 2
            TranscriptWord { text: "there".into(), start: 1.5, end: 2.0, speaker: None },
        ];
        assign_speaker_segments_to_words(&mut words, &segs, 0.5);
        // Speaker 4 appeared first -> 0; speaker 2 appeared second -> 1
        assert_eq!(words[0].speaker, Some(0));
        assert_eq!(words[1].speaker, Some(1));
        assert_eq!(words[2].speaker, Some(1));

        let rttm = "\
SPEAKER interview 1 0.000 1.500 <NA> <NA> SPEAKER_01 <NA> <NA>
SPEAKER interview 1 1.600 2.000 <NA> <NA> SPEAKER_00 <NA> <NA>
";
        let rttm_segs = parse_diarization_auto(rttm).unwrap();
        assert_eq!(rttm_segs.len(), 2);
        assert_eq!(rttm_segs[0].speaker, 0);
        assert_eq!(rttm_segs[1].speaker, 1);
        assert!((rttm_segs[1].end - 3.6).abs() < 1e-6);
    }

    #[test]
    fn whisper_filter_sanitizes_malicious_language_string() {
        let cfg = WhisperConfig {
            language: "en:destination=/etc/passwd,aeval=1;bad".into(),
            ..Default::default()
        };
        let filter = build_ffmpeg_whisper_filter_with_vad(
            Path::new("/tmp/ggml-base.bin"),
            Path::new("/tmp/out.srt"),
            &cfg,
            None,
        );
        // Colon, comma, semicolon, slash, equals stripped from language value
        assert!(filter.contains("language=endestinationetcpasswdaeval1bad:"));
        assert!(!filter.contains("/etc/passwd"));
        assert!(!filter.contains("aeval="));
    }
}

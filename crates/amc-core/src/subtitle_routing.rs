use crate::metadata::{AudioStream, SubtitleStream};
use crate::preset::ExportPreset;
use crate::subtitles::{SubtitleAttachment, SubtitleBurnStyle, SubtitleMode, is_bitmap_subtitle_codec};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Supported subtitle / transcription languages mapping `(iso639_2, whisper_code, display_name)`.
pub const SUBTITLE_LANGUAGES: &[(&str, &str, &str)] = &[
    ("eng", "en", "English"),
    ("nor", "nb", "Norwegian"),
    ("swe", "sv", "Swedish"),
    ("dan", "da", "Danish"),
    ("fin", "fi", "Finnish"),
    ("deu", "de", "German"),
    ("fra", "fr", "French"),
    ("spa", "es", "Spanish"),
    ("ita", "it", "Italian"),
    ("por", "pt", "Portuguese"),
    ("nld", "nl", "Dutch"),
    ("pol", "pl", "Polish"),
    ("rus", "ru", "Russian"),
    ("ukr", "uk", "Ukrainian"),
    ("ces", "cs", "Czech"),
    ("slk", "sk", "Slovak"),
    ("hun", "hu", "Hungarian"),
    ("ron", "ro", "Romanian"),
    ("ell", "el", "Greek"),
    ("tur", "tr", "Turkish"),
    ("ara", "ar", "Arabic"),
    ("heb", "he", "Hebrew"),
    ("hin", "hi", "Hindi"),
    ("zho", "zh", "Chinese"),
    ("jpn", "ja", "Japanese"),
    ("kor", "ko", "Korean"),
    ("vie", "vi", "Vietnamese"),
    ("tha", "th", "Thai"),
    ("ind", "id", "Indonesian"),
    ("und", "auto", "Undetermined"),
];

/// Normalizes an ISO 639-1, ISO 639-2/B, ISO 639-2/T, BCP-47, or Whisper language tag into
/// a container-friendly 3-letter ISO 639-2 language code (e.g. `"en-US"` → `"eng"`, `"nb"` → `"nor"`).
pub fn normalize_subtitle_language_iso639_2(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "auto" {
        return "und".to_string();
    }
    let base = trimmed.split(['-', '_']).next().unwrap_or(&trimmed);
    let mapped = match base {
        "en" | "eng" | "english" => Some("eng"),
        "no" | "nb" | "nn" | "nor" | "nob" | "nno" | "norwegian" => Some("nor"),
        "sv" | "swe" | "swedish" => Some("swe"),
        "da" | "dan" | "danish" => Some("dan"),
        "fi" | "fin" | "finnish" => Some("fin"),
        "de" | "deu" | "ger" | "german" => Some("deu"),
        "fr" | "fra" | "fre" | "french" => Some("fra"),
        "es" | "spa" | "spanish" => Some("spa"),
        "it" | "ita" | "italian" => Some("ita"),
        "pt" | "por" | "portuguese" => Some("por"),
        "nl" | "nld" | "dut" | "dutch" => Some("nld"),
        "pl" | "pol" | "polish" => Some("pol"),
        "ru" | "rus" | "russian" => Some("rus"),
        "uk" | "ukr" | "ukrainian" => Some("ukr"),
        "cs" | "ces" | "cze" | "czech" => Some("ces"),
        "sk" | "slk" | "slo" | "slovak" => Some("slk"),
        "hu" | "hun" | "hungarian" => Some("hun"),
        "ro" | "ron" | "rum" | "romanian" => Some("ron"),
        "el" | "ell" | "gre" | "greek" => Some("ell"),
        "tr" | "tur" | "turkish" => Some("tur"),
        "ar" | "ara" | "arabic" => Some("ara"),
        "he" | "iw" | "heb" | "hebrew" => Some("heb"),
        "hi" | "hin" | "hindi" => Some("hin"),
        "zh" | "zho" | "chi" | "yue" | "cmn" | "chinese" => Some("zho"),
        "ja" | "jpn" | "japanese" => Some("jpn"),
        "ko" | "kor" | "korean" => Some("kor"),
        "vi" | "vie" | "vietnamese" => Some("vie"),
        "th" | "tha" | "thai" => Some("tha"),
        "id" | "in" | "ind" | "indonesian" => Some("ind"),
        "und" | "unknown" => Some("und"),
        _ => None,
    };
    if let Some(code) = mapped {
        return code.to_string();
    }
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(3)
        .collect();
    if clean.len() == 3 {
        clean
    } else {
        "und".to_string()
    }
}

/// Converts an ISO 639-1 / ISO 639-2 / BCP-47 language code to the corresponding Whisper language code
/// (or `"auto"` when undetermined/unknown).
pub fn iso_to_whisper_language(raw: &str) -> &'static str {
    let iso = normalize_subtitle_language_iso639_2(raw);
    SUBTITLE_LANGUAGES
        .iter()
        .find(|(code, _, _)| *code == iso)
        .map(|(_, whisper, _)| *whisper)
        .unwrap_or("auto")
}

/// Converts a Whisper 2-letter language code (e.g. `"en"`, `"nb"`, `"auto"`) to ISO 639-2 (`"eng"`, `"nor"`, `"und"`).
pub fn whisper_to_iso639_2(whisper_code: &str) -> &'static str {
    let norm = whisper_code.trim().to_ascii_lowercase();
    SUBTITLE_LANGUAGES
        .iter()
        .find(|(_, w, _)| *w == norm)
        .map(|(iso, _, _)| *iso)
        .unwrap_or("und")
}

/// Human-readable display name for a language tag (ISO 639-1, 639-2, or Whisper code).
pub fn language_display_name(raw: &str) -> &'static str {
    let iso = normalize_subtitle_language_iso639_2(raw);
    SUBTITLE_LANGUAGES
        .iter()
        .find(|(code, _, _)| *code == iso)
        .map(|(_, _, name)| *name)
        .unwrap_or("Undetermined")
}

/// Cycles to the next common subtitle language code for quick button cycling.
pub fn next_subtitle_language_iso639_2(current: &str) -> &'static str {
    let norm = normalize_subtitle_language_iso639_2(current);
    let idx = SUBTITLE_LANGUAGES
        .iter()
        .position(|(code, _, _)| *code == norm)
        .unwrap_or(SUBTITLE_LANGUAGES.len() - 1);
    SUBTITLE_LANGUAGES[(idx + 1) % SUBTITLE_LANGUAGES.len()].0
}

/// Infers an ISO 639-2 language code from a subtitle filename such as `movie.nor.srt` or `clip_en.vtt`.
/// Only matches recognized ISO 639-1 / ISO 639-2 / BCP-47 language tokens so common 3-letter words
/// (`new`, `cut`, `raw`, `sub`, `old`, `fix`, `end`, etc.) are not misclassified as languages.
pub fn infer_language_from_subtitle_filename(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    for sep in ['.', '_', '-'] {
        if let Some((_, suffix)) = stem.rsplit_once(sep) {
            let trimmed = suffix.trim().to_ascii_lowercase();
            let base = trimmed.split(['-', '_']).next().unwrap_or("");
            if base.len() >= 2 && base.len() <= 3 {
                let iso = normalize_subtitle_language_iso639_2(&trimmed);
                let is_known = SUBTITLE_LANGUAGES.iter().any(|(code, _, _)| *code == iso && *code != "und");
                if is_known {
                    return Some(iso);
                }
            }
        }
    }
    None
}

fn default_und_language() -> String {
    "und".to_string()
}

fn default_true() -> bool {
    true
}

/// Origin of a routed output subtitle track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtitleTrackSource {
    /// Existing embedded subtitle stream `0:s:{stream_index}` in the source media.
    Embedded { stream_index: usize },
    /// External subtitle file (`.srt`, `.vtt`, `.ass`, `.ssa`, `.sub`).
    ExternalFile { path: PathBuf },
    /// Generate a subtitle track via Whisper speech-to-text from audio stream `0:a:{audio_stream_index}`.
    TranscribeAudio {
        audio_stream_index: usize,
        /// Whisper language code (`"auto"`, `"en"`, `"nb"`, `"sv"`, etc.).
        whisper_language: String,
        #[serde(default)]
        translate_to_english: bool,
    },
    /// Generate a text subtitle track via Tesseract OCR from embedded bitmap subtitle stream `0:s:{subtitle_stream_index}`.
    BitmapOcr {
        subtitle_stream_index: usize,
        /// Tesseract 3-letter language code (e.g. `"eng"`, `"nor"`).
        ocr_language: String,
    },
}

impl SubtitleTrackSource {
    pub fn is_generated(&self) -> bool {
        matches!(self, Self::TranscribeAudio { .. } | Self::BitmapOcr { .. })
    }

    pub fn is_embedded(&self) -> bool {
        matches!(self, Self::Embedded { .. })
    }

    pub fn is_external(&self) -> bool {
        matches!(self, Self::ExternalFile { .. })
    }
}

/// One configured output subtitle track in `SubtitleRoutingConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrackRoute {
    pub source: SubtitleTrackSource,
    pub enabled: bool,
    /// Soft-mux into output container vs hard burn-in onto video frames.
    #[serde(default)]
    pub mode: SubtitleMode,
    /// ISO 639-2 3-letter language metadata tag (`-metadata:s:s:N language=...`), e.g. `"eng"`, `"nor"`, `"und"`.
    #[serde(default = "default_und_language")]
    pub language: String,
    /// Optional stream title metadata (`-metadata:s:s:N title=...`).
    #[serde(default)]
    pub title: Option<String>,
    /// Set stream `default` disposition flag (`-disposition:s:N default`).
    #[serde(default)]
    pub is_default: bool,
    /// Set stream `forced` disposition flag (`-disposition:s:N forced`).
    #[serde(default)]
    pub is_forced: bool,
    /// Styling applied when `mode == SubtitleMode::BurnIn`.
    #[serde(default)]
    pub burn_style: SubtitleBurnStyle,
    /// For generated tracks (`TranscribeAudio`/`BitmapOcr`), keep the sidecar `.srt` file next to output.
    #[serde(default = "default_true")]
    pub keep_sidecar: bool,
    /// For generated tracks (`TranscribeAudio`/`BitmapOcr`), mux the generated track into the encoded output.
    #[serde(default = "default_true")]
    pub embed_in_output: bool,
}

impl SubtitleTrackRoute {
    pub fn from_embedded(stream_index: usize, stream: &SubtitleStream) -> Self {
        let language = stream
            .language
            .as_deref()
            .map(normalize_subtitle_language_iso639_2)
            .unwrap_or_else(default_und_language);
        Self {
            source: SubtitleTrackSource::Embedded { stream_index },
            enabled: true,
            mode: SubtitleMode::SoftMux,
            language,
            title: stream.title.clone().filter(|t| !t.trim().is_empty()),
            is_default: stream.is_default,
            is_forced: stream.is_forced,
            burn_style: SubtitleBurnStyle::default(),
            keep_sidecar: false,
            embed_in_output: true,
        }
    }

    pub fn from_external_file(
        path: PathBuf,
        language: Option<&str>,
        title: Option<String>,
    ) -> Self {
        let iso = language
            .map(normalize_subtitle_language_iso639_2)
            .or_else(|| infer_language_from_subtitle_filename(&path))
            .unwrap_or_else(|| "eng".to_string());
        let resolved_title = title.filter(|t| !t.trim().is_empty()).or_else(|| {
            (iso != "und").then(|| language_display_name(&iso).to_string())
        });
        Self {
            source: SubtitleTrackSource::ExternalFile { path },
            enabled: true,
            mode: SubtitleMode::SoftMux,
            language: iso,
            title: resolved_title,
            is_default: false,
            is_forced: false,
            burn_style: SubtitleBurnStyle::default(),
            keep_sidecar: false,
            embed_in_output: true,
        }
    }

    pub fn from_audio_transcription(
        audio_stream_index: usize,
        stream: Option<&AudioStream>,
        fallback_whisper_language: &str,
    ) -> Self {
        let stream_iso = stream
            .and_then(|s| s.language.as_deref())
            .map(normalize_subtitle_language_iso639_2)
            .filter(|l| l != "und");
        let whisper_lang = if let Some(iso) = &stream_iso {
            iso_to_whisper_language(iso).to_string()
        } else {
            let clean = fallback_whisper_language.trim();
            if clean.is_empty() {
                "auto".to_string()
            } else {
                clean.to_string()
            }
        };
        let iso = stream_iso.unwrap_or_else(|| whisper_to_iso639_2(&whisper_lang).to_string());
        let title = stream
            .and_then(|s| s.title.as_deref())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| (iso != "und").then(|| language_display_name(&iso).to_string()));
        Self {
            source: SubtitleTrackSource::TranscribeAudio {
                audio_stream_index,
                whisper_language: whisper_lang,
                translate_to_english: false,
            },
            enabled: true,
            mode: SubtitleMode::SoftMux,
            language: iso,
            title,
            is_default: false,
            is_forced: false,
            burn_style: SubtitleBurnStyle::default(),
            keep_sidecar: true,
            embed_in_output: true,
        }
    }

    pub fn from_bitmap_ocr(
        subtitle_stream_index: usize,
        stream: Option<&SubtitleStream>,
        fallback_ocr_language: &str,
    ) -> Self {
        let iso = stream
            .and_then(|s| s.language.as_deref())
            .map(normalize_subtitle_language_iso639_2)
            .filter(|l| l != "und")
            .unwrap_or_else(|| {
                let norm = normalize_subtitle_language_iso639_2(fallback_ocr_language);
                if norm == "und" {
                    "eng".to_string()
                } else {
                    norm
                }
            });
        let title = stream
            .and_then(|s| s.title.as_deref())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| (iso != "und").then(|| language_display_name(&iso).to_string()));
        Self {
            source: SubtitleTrackSource::BitmapOcr {
                subtitle_stream_index,
                ocr_language: iso.clone(),
            },
            enabled: true,
            mode: SubtitleMode::SoftMux,
            language: iso,
            title,
            is_default: stream.map(|s| s.is_default).unwrap_or(false),
            is_forced: stream.map(|s| s.is_forced).unwrap_or(false),
            burn_style: SubtitleBurnStyle::default(),
            keep_sidecar: true,
            embed_in_output: true,
        }
    }

    pub fn from_legacy_attachment(att: &SubtitleAttachment) -> Self {
        let iso = normalize_subtitle_language_iso639_2(&att.language);
        let source = if let Some(stream_index) = att.embedded_stream_index {
            SubtitleTrackSource::Embedded { stream_index }
        } else {
            SubtitleTrackSource::ExternalFile {
                path: att.path.clone(),
            }
        };
        Self {
            source,
            enabled: true,
            mode: att.mode,
            language: iso.clone(),
            title: (iso != "und").then(|| language_display_name(&iso).to_string()),
            is_default: false,
            is_forced: false,
            burn_style: att.burn_style.clone(),
            keep_sidecar: false,
            embed_in_output: true,
        }
    }

    /// Converts an `Embedded` or `ExternalFile` route into a `SubtitleAttachment` for FFmpeg burn-in filter generation.
    pub fn to_burn_attachment(&self) -> Option<SubtitleAttachment> {
        match &self.source {
            SubtitleTrackSource::Embedded { stream_index } => Some(SubtitleAttachment {
                path: PathBuf::new(),
                mode: SubtitleMode::BurnIn,
                language: self.language.clone(),
                burn_style: self.burn_style.clone(),
                embedded_stream_index: Some(*stream_index),
            }),
            SubtitleTrackSource::ExternalFile { path } => Some(SubtitleAttachment {
                path: path.clone(),
                mode: SubtitleMode::BurnIn,
                language: self.language.clone(),
                burn_style: self.burn_style.clone(),
                embedded_stream_index: None,
            }),
            SubtitleTrackSource::TranscribeAudio { .. } | SubtitleTrackSource::BitmapOcr { .. } => {
                None
            }
        }
    }

    /// FFmpeg disposition string for this track (`"default+forced"`, `"default"`, `"forced"`, or `"0"`).
    pub fn ffmpeg_disposition(&self) -> &'static str {
        match (self.is_default, self.is_forced) {
            (true, true) => "default+forced",
            (true, false) => "default",
            (false, true) => "forced",
            (false, false) => "0",
        }
    }

    /// Normalized 3-letter ISO 639-2 language tag suitable for FFmpeg `-metadata:s:s:N language=...`.
    pub fn normalized_language(&self) -> String {
        normalize_subtitle_language_iso639_2(&self.language)
    }

    /// Sets the track language from an ISO 639-2 code and keeps Whisper/OCR source language synchronized.
    pub fn set_language_iso(&mut self, iso_code: &str) {
        let prev_auto_title = language_display_name(&self.language);
        let iso = normalize_subtitle_language_iso639_2(iso_code);
        let new_auto_title = language_display_name(&iso);
        // Update title automatically only if it was empty or matched the previous language's default display name.
        if self.title.as_deref().is_none_or(|t| t.eq_ignore_ascii_case(prev_auto_title)) {
            self.title = (iso != "und").then(|| new_auto_title.to_string());
        }
        self.language = iso.clone();
        match &mut self.source {
            SubtitleTrackSource::TranscribeAudio {
                whisper_language,
                translate_to_english,
                ..
            } => {
                if !*translate_to_english {
                    *whisper_language = iso_to_whisper_language(&iso).to_string();
                }
            }
            SubtitleTrackSource::BitmapOcr { ocr_language, .. } => {
                if iso != "und" {
                    *ocr_language = iso;
                }
            }
            SubtitleTrackSource::Embedded { .. } | SubtitleTrackSource::ExternalFile { .. } => {}
        }
    }

    /// Display label for the right-hand Output Tracks column.
    pub fn display_title(&self, embedded_streams: &[SubtitleStream], audio_streams: &[AudioStream]) -> String {
        if let Some(t) = self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            return t.trim().to_string();
        }
        match &self.source {
            SubtitleTrackSource::Embedded { stream_index } => embedded_streams
                .get(*stream_index)
                .map(|s| s.display_label(stream_index + 1))
                .unwrap_or_else(|| format!("Embedded Track {}", stream_index + 1)),
            SubtitleTrackSource::ExternalFile { path } => path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("External Subtitles")
                .to_string(),
            SubtitleTrackSource::TranscribeAudio {
                audio_stream_index,
                ..
            } => {
                let lang = language_display_name(&self.language);
                if self.language != "und" {
                    format!("{lang} (Whisper ← Audio #{})", audio_stream_index + 1)
                } else {
                    audio_streams
                        .get(*audio_stream_index)
                        .map(|a| format!("Whisper ← {}", a.display_label(audio_stream_index + 1)))
                        .unwrap_or_else(|| format!("Whisper ← Audio #{}", audio_stream_index + 1))
                }
            }
            SubtitleTrackSource::BitmapOcr {
                subtitle_stream_index,
                ..
            } => format!("OCR ← Subtitle #{}", subtitle_stream_index + 1),
        }
    }

    /// Secondary technical metadata line for the Output Tracks column.
    pub fn source_summary(&self, embedded_streams: &[SubtitleStream]) -> String {
        let lang = self.normalized_language().to_uppercase();
        match &self.source {
            SubtitleTrackSource::Embedded { stream_index } => {
                let codec = embedded_streams
                    .get(*stream_index)
                    .and_then(|s| s.codec.as_deref())
                    .map(|c| c.to_uppercase())
                    .unwrap_or_else(|| "SUB".to_string());
                format!("Embedded #{} • {codec} • {lang}", stream_index + 1)
            }
            SubtitleTrackSource::ExternalFile { path } => {
                let file = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("subtitles.srt");
                format!("File: {file} • {lang}")
            }
            SubtitleTrackSource::TranscribeAudio {
                audio_stream_index,
                whisper_language,
                translate_to_english,
            } => {
                let mut parts = vec![format!("Whisper ← Audio #{}", audio_stream_index + 1)];
                if *translate_to_english {
                    parts.push(format!("{} → EN", whisper_language.to_uppercase()));
                } else {
                    parts.push(format!("ASR: {}", whisper_language.to_uppercase()));
                }
                parts.push(format!("Tag: {lang}"));
                let out_kind = match (self.embed_in_output, self.keep_sidecar) {
                    (true, true) => "Embed + SRT",
                    (true, false) => "Embed only",
                    (false, true) => "SRT sidecar",
                    (false, false) => "SRT sidecar",
                };
                parts.push(out_kind.to_string());
                parts.join(" • ")
            }
            SubtitleTrackSource::BitmapOcr {
                subtitle_stream_index,
                ocr_language,
            } => {
                let out_kind = match (self.embed_in_output, self.keep_sidecar) {
                    (true, true) => "Embed + SRT",
                    (true, false) => "Embed only",
                    (false, true) | (false, false) => "SRT sidecar",
                };
                format!(
                    "OCR ← Sub #{} • Tess: {} • Tag: {lang} • {out_kind}",
                    subtitle_stream_index + 1,
                    ocr_language.to_uppercase()
                )
            }
        }
    }
}

/// Complete per-clip subtitle routing configuration (mirrors `AudioRoutingConfig`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleRoutingConfig {
    /// Strip all subtitle tracks from the output (mirrors `AudioRoutingConfig::mute_all`).
    pub strip_all: bool,
    /// Ordered list of output subtitle tracks (embedded, external files, Whisper transcriptions, OCR).
    pub tracks: Vec<SubtitleTrackRoute>,
}

impl SubtitleRoutingConfig {
    /// Initializes routing from probed source subtitle streams (all enabled by default when `include_embedded` is true).
    pub fn from_streams(streams: &[SubtitleStream], include_embedded: bool) -> Self {
        Self {
            strip_all: false,
            tracks: streams
                .iter()
                .enumerate()
                .map(|(idx, s)| {
                    let mut route = SubtitleTrackRoute::from_embedded(idx, s);
                    route.enabled = include_embedded;
                    route
                })
                .collect(),
        }
    }

    pub fn enabled_tracks(&self) -> Vec<&SubtitleTrackRoute> {
        if self.strip_all {
            return Vec::new();
        }
        self.tracks.iter().filter(|t| t.enabled).collect()
    }

    /// Enabled `SoftMux` tracks backed by embedded streams or external files (muxed during primary FFmpeg encode).
    pub fn direct_mux_tracks(&self) -> Vec<&SubtitleTrackRoute> {
        if self.strip_all {
            return Vec::new();
        }
        self.tracks
            .iter()
            .filter(|t| t.enabled && t.mode == SubtitleMode::SoftMux && !t.source.is_generated())
            .collect()
    }

    /// Optional enabled `BurnIn` track backed by an embedded stream or external file.
    pub fn burn_in_track(&self) -> Option<&SubtitleTrackRoute> {
        if self.strip_all {
            return None;
        }
        self.tracks
            .iter()
            .find(|t| t.enabled && t.mode == SubtitleMode::BurnIn && !t.source.is_generated())
    }

    /// Enabled tracks that require post-conversion generation (Whisper speech-to-text or Bitmap OCR).
    pub fn generated_tracks(&self) -> Vec<&SubtitleTrackRoute> {
        if self.strip_all {
            return Vec::new();
        }
        self.tracks
            .iter()
            .filter(|t| t.enabled && t.source.is_generated())
            .collect()
    }

    pub fn has_generated_tracks(&self) -> bool {
        !self.generated_tracks().is_empty()
    }

    pub fn has_embedded_generated_tracks(&self) -> bool {
        self.generated_tracks().iter().any(|t| t.embed_in_output)
    }

    pub fn is_custom(&self) -> bool {
        if self.strip_all {
            return true;
        }
        !self.tracks.is_empty()
    }

    pub fn toggle_track(&mut self, pos: usize) {
        if let Some(track) = self.tracks.get_mut(pos) {
            track.enabled = !track.enabled;
            if track.enabled {
                self.strip_all = false;
            }
        }
    }

    pub fn remove_track(&mut self, pos: usize) {
        if pos < self.tracks.len() {
            if self.tracks[pos].source.is_embedded() {
                self.tracks[pos].enabled = false;
            } else {
                self.tracks.remove(pos);
            }
        }
    }

    pub fn move_up(&mut self, pos: usize) {
        if pos > 0 && pos < self.tracks.len() {
            self.tracks.swap(pos - 1, pos);
        }
    }

    pub fn move_down(&mut self, pos: usize) {
        if pos + 1 < self.tracks.len() {
            self.tracks.swap(pos, pos + 1);
        }
    }

    /// Toggles `BurnIn` on track `pos`, ensuring at most one track is burned in at a time.
    /// Generated tracks cannot be burned in directly during the first pass (they are soft-muxed/sidecar).
    pub fn toggle_burn_in(&mut self, pos: usize) {
        let Some(target) = self.tracks.get(pos) else {
            return;
        };
        if target.source.is_generated() {
            return;
        }
        let turning_on = target.mode != SubtitleMode::BurnIn;
        if turning_on {
            for t in &mut self.tracks {
                if t.mode == SubtitleMode::BurnIn {
                    t.mode = SubtitleMode::SoftMux;
                }
            }
        }
        if let Some(t) = self.tracks.get_mut(pos) {
            t.mode = if turning_on {
                SubtitleMode::BurnIn
            } else {
                SubtitleMode::SoftMux
            };
        }
    }

    /// Toggles `is_default` on track `pos`, clearing `is_default` on sibling tracks when enabling.
    pub fn toggle_default(&mut self, pos: usize) {
        let Some(turning_on) = self.tracks.get(pos).map(|t| !t.is_default) else {
            return;
        };
        if turning_on {
            for t in &mut self.tracks {
                t.is_default = false;
            }
        }
        if let Some(t) = self.tracks.get_mut(pos) {
            t.is_default = turning_on;
        }
    }

    pub fn toggle_forced(&mut self, pos: usize) {
        if let Some(t) = self.tracks.get_mut(pos) {
            t.is_forced = !t.is_forced;
        }
    }

    pub fn add_embedded_stream(&mut self, stream_index: usize, stream: &SubtitleStream) {
        self.strip_all = false;
        if let Some(existing) = self.tracks.iter_mut().find(|t| {
            matches!(t.source, SubtitleTrackSource::Embedded { stream_index: idx } if idx == stream_index)
                && !t.enabled
        }) {
            existing.enabled = true;
        } else {
            self.tracks
                .push(SubtitleTrackRoute::from_embedded(stream_index, stream));
        }
    }

    pub fn add_external_file(
        &mut self,
        path: PathBuf,
        language: Option<&str>,
        title: Option<String>,
    ) {
        self.strip_all = false;
        // Replace existing entry for the exact same file path if present; otherwise append.
        if let Some(existing) = self.tracks.iter_mut().find(|t| {
            matches!(&t.source, SubtitleTrackSource::ExternalFile { path: p } if p == &path)
        }) {
            existing.enabled = true;
            if let Some(lang) = language {
                existing.set_language_iso(lang);
            }
            if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
                existing.title = Some(t);
            }
        } else {
            self.tracks
                .push(SubtitleTrackRoute::from_external_file(path, language, title));
        }
    }

    pub fn add_audio_transcription(
        &mut self,
        audio_stream_index: usize,
        stream: Option<&AudioStream>,
        fallback_whisper_language: &str,
    ) {
        self.strip_all = false;
        self.tracks.push(SubtitleTrackRoute::from_audio_transcription(
            audio_stream_index,
            stream,
            fallback_whisper_language,
        ));
    }

    /// Adds a Whisper transcription subtitle track for every decodable audio stream not yet scheduled.
    pub fn add_all_audio_transcriptions(
        &mut self,
        audio_streams: &[AudioStream],
        fallback_whisper_language: &str,
    ) {
        self.strip_all = false;
        for (idx, stream) in audio_streams.iter().enumerate() {
            if !stream.is_decodable() {
                continue;
            }
            let already_scheduled = self.tracks.iter().any(|t| {
                t.enabled
                    && matches!(
                        t.source,
                        SubtitleTrackSource::TranscribeAudio {
                            audio_stream_index,
                            ..
                        } if audio_stream_index == idx
                    )
            });
            if !already_scheduled {
                self.tracks.push(SubtitleTrackRoute::from_audio_transcription(
                    idx,
                    Some(stream),
                    fallback_whisper_language,
                ));
            }
        }
    }

    pub fn add_bitmap_ocr(
        &mut self,
        subtitle_stream_index: usize,
        stream: Option<&SubtitleStream>,
        fallback_ocr_language: &str,
    ) {
        self.strip_all = false;
        self.tracks.push(SubtitleTrackRoute::from_bitmap_ocr(
            subtitle_stream_index,
            stream,
            fallback_ocr_language,
        ));
    }

    /// Validates subtitle routing against the active preset, output container, and source streams.
    pub fn validate_for_preset(
        &self,
        preset: ExportPreset,
        output_ext: &str,
        embedded_streams: &[SubtitleStream],
        has_speed_change: bool,
    ) -> Vec<String> {
        let mut messages = Vec::new();
        if self.strip_all {
            messages.push("Note: All subtitle tracks will be stripped from the output.".into());
            return messages;
        }
        let enabled = self.enabled_tracks();
        if enabled.is_empty() {
            return messages;
        }
        let ext_lower = output_ext.trim().to_ascii_lowercase();
        let container_supports_soft = matches!(
            ext_lower.as_str(),
            "mkv" | "mks" | "mp4" | "m4v" | "mov" | "webm"
        );
        let preset_supports_soft = !matches!(
            preset,
            ExportPreset::AudioOnly
                | ExportPreset::VideoLoop
                | ExportPreset::AnimatedStill
                | ExportPreset::WaveformVideo
                | ExportPreset::ImageSequence
                | ExportPreset::Dcp
                | ExportPreset::Imf
        );

        let soft_count = self.direct_mux_tracks().len();
        let gen_embed_count = self
            .generated_tracks()
            .iter()
            .filter(|t| t.embed_in_output)
            .count();

        if (soft_count > 0 || gen_embed_count > 0) && (!preset_supports_soft || !container_supports_soft) {
            messages.push(format!(
                "Warning: {} (.{ext_lower}) does not support soft subtitle muxing (use MP4, MOV, MKV, or WebM).",
                preset.display_name()
            ));
        }

        if has_speed_change && (soft_count > 0 || gen_embed_count > 0) {
            messages.push(
                "Warning: Speed change invalidates soft subtitle timestamps; soft tracks will be omitted."
                    .into(),
            );
        }

        if self.burn_in_track().is_some() && !preset.supports_video_filters() {
            messages.push(format!(
                "Warning: {} preset cannot apply hard Burn-In video filters.",
                preset.display_name()
            ));
        }

        if let Some(burn) = self.burn_in_track()
            && let SubtitleTrackSource::Embedded { stream_index } = burn.source
            && embedded_streams
                .get(stream_index)
                .is_some_and(SubtitleStream::is_bitmap)
        {
            messages.push(
                "Warning: Embedded bitmap subtitles (PGS/VOBSUB) cannot be text-burned with libass; add an OCR track instead."
                    .into(),
            );
        }

        if matches!(ext_lower.as_str(), "mp4" | "m4v" | "mov" | "webm") {
            let bitmap_direct = self
                .direct_mux_tracks()
                .iter()
                .filter(|t| {
                    matches!(
                        t.source,
                        SubtitleTrackSource::Embedded { stream_index }
                            if embedded_streams
                                .get(stream_index)
                                .and_then(|s| s.codec.as_deref())
                                .is_some_and(is_bitmap_subtitle_codec)
                    )
                })
                .count();
            if bitmap_direct > 0 {
                messages.push(format!(
                    "Warning: {bitmap_direct} bitmap subtitle track(s) (PGS/VOBSUB) cannot be muxed into .{ext_lower} and will be skipped. Use MKV or click '+ OCR' to convert to text."
                ));
            }
        }

        let gen_tracks = self.generated_tracks();
        if !gen_tracks.is_empty() {
            let whisper_n = gen_tracks
                .iter()
                .filter(|t| matches!(t.source, SubtitleTrackSource::TranscribeAudio { .. }))
                .count();
            let ocr_n = gen_tracks.len() - whisper_n;
            let mut summary = Vec::new();
            if whisper_n > 0 {
                summary.push(format!("{whisper_n} Whisper"));
            }
            if ocr_n > 0 {
                summary.push(format!("{ocr_n} OCR"));
            }
            messages.push(format!(
                "Note: {} subtitle track(s) will be generated after conversion with language metadata.",
                summary.join(" + ")
            ));
        }

        messages
    }

    pub fn short_badge(&self) -> Option<String> {
        if self.strip_all {
            return Some("Subs: Stripped".to_string());
        }
        let enabled = self.enabled_tracks();
        if enabled.is_empty() {
            return None;
        }
        let burn = self.burn_in_track().is_some();
        let generated = self.generated_tracks().len();
        let direct_soft = self.direct_mux_tracks().len();

        if burn && direct_soft == 0 && generated == 0 {
            return Some("Sub (Burn)".to_string());
        }
        if generated > 0 && direct_soft == 0 && !burn {
            return Some(if generated == 1 {
                "Sub: 1 Transcribe".to_string()
            } else {
                format!("Subs: {generated} Transcribe")
            });
        }
        if generated > 0 {
            let total = direct_soft + usize::from(burn);
            return Some(format!("Subs: {total} + {generated} Gen"));
        }
        if burn {
            return Some(format!("Subs: {} + Burn", direct_soft));
        }
        if direct_soft == 1 {
            let lang = enabled[0].normalized_language();
            if lang != "und" {
                return Some(format!("Sub ({})", lang.to_uppercase()));
            }
            return Some("Sub (Mux)".to_string());
        }
        Some(format!("Subs: {direct_soft} tracks"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_iso_and_whisper_language_codes_roundtrip() {
        assert_eq!(normalize_subtitle_language_iso639_2("en"), "eng");
        assert_eq!(normalize_subtitle_language_iso639_2("en-US"), "eng");
        assert_eq!(normalize_subtitle_language_iso639_2("nb"), "nor");
        assert_eq!(normalize_subtitle_language_iso639_2("nob"), "nor");
        assert_eq!(normalize_subtitle_language_iso639_2("ger"), "deu");
        assert_eq!(normalize_subtitle_language_iso639_2("fre"), "fra");
        assert_eq!(normalize_subtitle_language_iso639_2("auto"), "und");

        assert_eq!(iso_to_whisper_language("nor"), "nb");
        assert_eq!(iso_to_whisper_language("ger"), "de");
        assert_eq!(iso_to_whisper_language("eng"), "en");
        assert_eq!(iso_to_whisper_language("und"), "auto");

        assert_eq!(whisper_to_iso639_2("nb"), "nor");
        assert_eq!(whisper_to_iso639_2("sv"), "swe");
        assert_eq!(whisper_to_iso639_2("auto"), "und");

        assert_eq!(
            infer_language_from_subtitle_filename(Path::new("/tmp/movie.nor.srt")).as_deref(),
            Some("nor")
        );
        assert_eq!(
            infer_language_from_subtitle_filename(Path::new("/tmp/clip_en.vtt")).as_deref(),
            Some("eng")
        );
        assert_eq!(
            infer_language_from_subtitle_filename(Path::new("/tmp/plain.srt")),
            None
        );
    }

    #[test]
    fn multi_audio_transcription_inherits_language_metadata_and_manages_burn_in() {
        let audio = vec![
            AudioStream {
                language: Some("eng".into()),
                title: Some("English Original".into()),
                channels: Some(2),
                codec: Some("aac".into()),
                ..Default::default()
            },
            AudioStream {
                language: Some("nob".into()),
                channels: Some(2),
                codec: Some("aac".into()),
                ..Default::default()
            },
        ];

        let mut cfg = SubtitleRoutingConfig::default();
        cfg.add_all_audio_transcriptions(&audio, "auto");
        assert_eq!(cfg.generated_tracks().len(), 2);

        assert_eq!(cfg.tracks[0].language, "eng");
        assert_eq!(cfg.tracks[0].title.as_deref(), Some("English Original"));
        assert!(matches!(
            &cfg.tracks[0].source,
            SubtitleTrackSource::TranscribeAudio {
                audio_stream_index: 0,
                whisper_language,
                ..
            } if whisper_language == "en"
        ));

        assert_eq!(cfg.tracks[1].language, "nor");
        assert_eq!(cfg.tracks[1].title.as_deref(), Some("Norwegian"));
        assert!(matches!(
            &cfg.tracks[1].source,
            SubtitleTrackSource::TranscribeAudio {
                audio_stream_index: 1,
                whisper_language,
                ..
            } if whisper_language == "nb"
        ));

        assert_eq!(cfg.short_badge().as_deref(), Some("Subs: 2 Transcribe"));

        // External file burn-in toggles cleanly and stays exclusive
        cfg.add_external_file(PathBuf::from("/tmp/movie.deu.srt"), None, None);
        cfg.add_external_file(PathBuf::from("/tmp/movie.fra.srt"), None, None);
        assert_eq!(cfg.tracks[2].language, "deu");
        assert_eq!(cfg.tracks[3].language, "fra");

        cfg.toggle_burn_in(2);
        assert_eq!(cfg.tracks[2].mode, SubtitleMode::BurnIn);
        cfg.toggle_burn_in(3);
        assert_eq!(cfg.tracks[2].mode, SubtitleMode::SoftMux);
        assert_eq!(cfg.tracks[3].mode, SubtitleMode::BurnIn);
    }

    #[test]
    fn validates_bitmap_subs_and_container_compatibility() {
        let streams = vec![
            SubtitleStream {
                codec: Some("hdmv_pgs_subtitle".into()),
                language: Some("eng".into()),
                ..Default::default()
            },
            SubtitleStream {
                codec: Some("subrip".into()),
                language: Some("nor".into()),
                ..Default::default()
            },
        ];
        let cfg = SubtitleRoutingConfig::from_streams(&streams, true);
        let mp4_msgs = cfg.validate_for_preset(ExportPreset::H264, "mp4", &streams, false);
        assert!(mp4_msgs.iter().any(|m| m.contains("bitmap subtitle")));

        let mkv_msgs = cfg.validate_for_preset(ExportPreset::H264, "mkv", &streams, false);
        assert!(mkv_msgs.is_empty());
    }
}

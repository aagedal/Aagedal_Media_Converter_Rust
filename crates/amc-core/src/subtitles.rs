use crate::av2_audio::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Per-item post-conversion subtitle generation method (ported from Swift `SubtitleConversionMethod.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubtitleConversionMethod {
    #[default]
    Whisper,
    BitmapOcr,
}

impl SubtitleConversionMethod {
    pub const ALL: &'static [Self] = &[Self::Whisper, Self::BitmapOcr];

    pub fn label(self) -> &'static str {
        match self {
            Self::Whisper => "Whisper Speech-to-Text",
            Self::BitmapOcr => "Bitmap Subtitle OCR (Tesseract)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Whisper => "Whisper",
            Self::BitmapOcr => "OCR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubtitleMode {
    #[default]
    SoftMux,
    BurnIn,
}

impl SubtitleMode {
    pub const ALL: &'static [Self] = &[Self::SoftMux, Self::BurnIn];

    pub fn label(self) -> &'static str {
        match self {
            Self::SoftMux => "Soft Track (Mux)",
            Self::BurnIn => "Hard Burn-In",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::SoftMux => "Mux",
            Self::BurnIn => "Burn",
        }
    }
}

/// Vertical alignment for burned-in subtitles (ASS `Alignment`: `2` = bottom-center, `5` = middle-center, `8` = top-center).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubtitleBurnPosition {
    #[default]
    Bottom,
    Middle,
    Top,
}

impl SubtitleBurnPosition {
    pub const ALL: &'static [Self] = &[Self::Bottom, Self::Middle, Self::Top];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bottom => "Bottom",
            Self::Middle => "Middle",
            Self::Top => "Top",
        }
    }

    pub fn ass_alignment(self) -> u8 {
        match self {
            Self::Bottom => 2,
            Self::Middle => 5,
            Self::Top => 8,
        }
    }
}

fn default_outline_width() -> u8 {
    2
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleBurnStyle {
    pub font_size: u16,
    pub margin_v: u16,
    /// Render a translucent dark opaque box behind burned-in captions (`BorderStyle=3`).
    #[serde(default)]
    pub background_box: bool,
    /// Caption vertical anchor (`Bottom`, `Middle`, or `Top`).
    #[serde(default)]
    pub position: SubtitleBurnPosition,
    /// Outline width in pixels when `background_box` is off (`0..=6`, default `2`).
    #[serde(default = "default_outline_width")]
    pub outline_width: u8,
}

impl Default for SubtitleBurnStyle {
    fn default() -> Self {
        Self {
            font_size: 24,
            margin_v: 28,
            background_box: false,
            position: SubtitleBurnPosition::Bottom,
            outline_width: default_outline_width(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleAttachment {
    pub path: PathBuf,
    pub mode: SubtitleMode,
    pub language: String,
    #[serde(default)]
    pub burn_style: SubtitleBurnStyle,
    /// When `Some(idx)`, targets embedded text subtitle stream `0:s:{idx}` of the source video
    /// instead of an external subtitle file (ported from Swift `MediaAdjustmentsView.swift`).
    #[serde(default)]
    pub embedded_stream_index: Option<usize>,
}

impl SubtitleAttachment {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            mode: SubtitleMode::SoftMux,
            language: "eng".to_string(),
            burn_style: SubtitleBurnStyle::default(),
            embedded_stream_index: None,
        }
    }

    /// Creates a burn-in subtitle attachment targeting an embedded text subtitle stream `0:s:{idx}`.
    pub fn from_embedded_stream(stream_index: usize, language: Option<&str>) -> Self {
        Self {
            path: PathBuf::new(),
            mode: SubtitleMode::BurnIn,
            language: language.unwrap_or("eng").to_string(),
            burn_style: SubtitleBurnStyle::default(),
            embedded_stream_index: Some(stream_index),
        }
    }

    pub fn is_embedded(&self) -> bool {
        self.embedded_stream_index.is_some()
    }

    pub fn file_name(&self) -> String {
        if let Some(idx) = self.embedded_stream_index {
            return format!("Embedded Track #{} ({})", idx + 1, self.language);
        }
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("subtitles.srt")
            .to_string()
    }

    pub fn short_badge(&self) -> String {
        if let Some(idx) = self.embedded_stream_index {
            format!("Sub #{} ({})", idx + 1, self.mode.short_label())
        } else {
            format!("Sub ({})", self.mode.short_label())
        }
    }

    fn escape_filter_path(path: &Path) -> String {
        let raw = path.to_string_lossy();
        let mut escaped = String::with_capacity(raw.len() + 8);
        for ch in raw.chars() {
            match ch {
                '\\' => escaped.push_str("\\\\"),
                ':' => escaped.push_str("\\:"),
                '\'' => escaped.push_str("'\\\\\\''"),
                _ => escaped.push(ch),
            }
        }
        escaped
    }

    fn force_style_string(&self) -> String {
        let mut parts = vec![
            format!("FontSize={}", self.burn_style.font_size.clamp(10, 96)),
            format!("MarginV={}", self.burn_style.margin_v.clamp(0, 200)),
        ];
        if self.burn_style.position != SubtitleBurnPosition::Bottom {
            parts.push(format!(
                "Alignment={}",
                self.burn_style.position.ass_alignment()
            ));
        }
        if self.burn_style.background_box {
            parts.push("BorderStyle=3".into());
            parts.push("BackColour=&H80000000&".into());
            parts.push("Outline=1".into());
        } else if self.burn_style.outline_width != default_outline_width() {
            parts.push(format!("Outline={}", self.burn_style.outline_width.min(6)));
        }
        parts.join(",")
    }

    /// Escapes a subtitle file path for FFmpeg's single-quoted `subtitles='...'` libass filter syntax.
    pub fn ffmpeg_burn_filter(&self) -> String {
        self.ffmpeg_burn_filter_for_input(None)
    }

    /// Builds the `subtitles=filename='...'` burn-in filter, using `source_input` + `:si=N` when
    /// burning in an embedded text subtitle stream. Explicit `filename=` ensures paths containing
    /// `=` (e.g. `watch?v=...`) are never misinterpreted as filter option keys by `av_opt_set_from_string`.
    pub fn ffmpeg_burn_filter_for_input(&self, source_input: Option<&Path>) -> String {
        let style = self.force_style_string();
        if let Some(si) = self.embedded_stream_index {
            let target = source_input.unwrap_or(&self.path);
            let escaped = Self::escape_filter_path(target);
            format!("subtitles=filename='{escaped}':si={si}:force_style='{style}'")
        } else {
            let escaped = Self::escape_filter_path(&self.path);
            format!("subtitles=filename='{escaped}':force_style='{style}'")
        }
    }

    /// Returns the appropriate soft-subtitle codec for the target container extension.
    pub fn soft_codec_for_extension(ext: &str) -> &'static str {
        match ext.to_ascii_lowercase().as_str() {
            "mp4" | "mov" | "m4v" => "mov_text",
            "webm" => "webvtt",
            _ => "srt",
        }
    }
}

/// Returns `true` when a subtitle codec is bitmap-based (PGS, VOBSUB, DVB, XSUB) and cannot
/// be transcoded directly to text-based `mov_text` or `webvtt`.
pub fn is_bitmap_subtitle_codec(codec: &str) -> bool {
    matches!(
        codec.trim().to_ascii_lowercase().as_str(),
        "hdmv_pgs_subtitle"
            | "pgssub"
            | "dvd_subtitle"
            | "dvdsub"
            | "vobsub"
            | "dvb_subtitle"
            | "dvbsub"
            | "xsub"
            | "hdmv_text_subtitle"
    )
}

/// Plans optional source subtitle stream preservation together with a container-compatible
/// encoder (ported from Swift `SubtitleExportSettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleMappingPlan {
    Omit,
    Copy,
    QuickTimeText,
    WebVtt,
}

impl SubtitleMappingPlan {
    pub fn for_output(keep_subtitles: bool, output_extension: &str) -> Self {
        if !keep_subtitles {
            return Self::Omit;
        }
        match output_extension.to_ascii_lowercase().as_str() {
            "mkv" => Self::Copy,
            "mp4" | "mov" | "m4v" => Self::QuickTimeText,
            "webm" => Self::WebVtt,
            _ => Self::Omit,
        }
    }

    /// Plans subtitle mapping taking probed source subtitle codecs into account so bitmap
    /// subtitles (PGS/VOBSUB/DVB) are never fed to text-only `mov_text`/`webvtt` encoders.
    pub fn for_output_with_codecs(
        keep_subtitles: bool,
        output_extension: &str,
        source_subtitle_codecs: &[String],
    ) -> Self {
        let base = Self::for_output(keep_subtitles, output_extension);
        if matches!(base, Self::QuickTimeText | Self::WebVtt)
            && !source_subtitle_codecs.is_empty()
            && source_subtitle_codecs
                .iter()
                .all(|c| is_bitmap_subtitle_codec(c))
        {
            return Self::Omit;
        }
        base
    }

    pub fn arguments(self) -> Vec<String> {
        self.arguments_for_codecs(&[])
    }

    /// Builds FFmpeg `-map` and `-c:s` arguments, skipping bitmap subtitle streams when
    /// encoding to text-only containers (`mov_text` / `webvtt`).
    pub fn arguments_for_codecs(self, source_subtitle_codecs: &[String]) -> Vec<String> {
        match self {
            Self::Omit => Vec::new(),
            Self::Copy => vec!["-map".into(), "0:s?".into(), "-c:s".into(), "copy".into()],
            Self::QuickTimeText | Self::WebVtt => {
                let codec = if self == Self::QuickTimeText {
                    "mov_text"
                } else {
                    "webvtt"
                };
                if source_subtitle_codecs.is_empty()
                    || !source_subtitle_codecs
                        .iter()
                        .any(|c| is_bitmap_subtitle_codec(c))
                {
                    vec!["-map".into(), "0:s?".into(), "-c:s".into(), codec.into()]
                } else {
                    let mut out = Vec::new();
                    for (idx, sub_codec) in source_subtitle_codecs.iter().enumerate() {
                        if !is_bitmap_subtitle_codec(sub_codec) {
                            out.push("-map".into());
                            out.push(format!("0:s:{idx}?"));
                        }
                    }
                    if !out.is_empty() {
                        out.push("-c:s".into());
                        out.push(codec.into());
                    }
                    out
                }
            }
        }
    }
}

/// Preserves Matroska font attachments alongside ASS/SSA subtitles, restoring required
/// `filename`/`mimetype` stream tags when `-map_metadata -1` is active (ported from Swift
/// `SubtitleAttachmentPlan` in `SubtitleExportSettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleAttachmentPlan {
    Omit,
    /// Stream tags survive, so all attachment streams can be copied verbatim.
    CopyAll,
    /// `-map_metadata -1` drops required attachment tags; map and restore each probed index.
    CopyRestoringTags { count: usize },
}

impl SubtitleAttachmentPlan {
    const FFMPEG_ATTACHED_PICTURE_MIME_PREFIXES: &'static [&'static str] =
        &["image/gif", "image/jpeg", "image/png", "image/tiff"];

    pub fn new(
        subtitle_plan: SubtitleMappingPlan,
        strips_stream_metadata: bool,
        attachment_count: Option<usize>,
    ) -> Self {
        if subtitle_plan != SubtitleMappingPlan::Copy {
            return Self::Omit;
        }
        if !strips_stream_metadata {
            return Self::CopyAll;
        }
        match attachment_count {
            Some(count) if count > 0 => Self::CopyRestoringTags { count },
            _ => Self::Omit,
        }
    }

    /// Counts how many `0:t:<n>` streams FFmpeg exposes for Matroska attachments with these MIME
    /// types (excluding image MIME prefixes that FFmpeg converts to attached-picture video streams).
    pub fn ffmpeg_attachment_stream_count<S: AsRef<str>>(mime_types: &[S]) -> usize {
        mime_types
            .iter()
            .filter(|mime| {
                let lower = mime.as_ref().to_ascii_lowercase();
                !Self::FFMPEG_ATTACHED_PICTURE_MIME_PREFIXES
                    .iter()
                    .any(|prefix| lower.starts_with(prefix))
            })
            .count()
    }

    /// Returns true if `arguments` already disable FFmpeg's automatic per-stream tag copying.
    pub fn strips_stream_metadata(arguments: &[String]) -> bool {
        arguments.windows(2).any(|pair| {
            pair[1] == "-1"
                && (pair[0] == "-map_metadata" || pair[0].starts_with("-map_metadata:s"))
        })
    }

    pub fn arguments(self) -> Vec<String> {
        match self {
            Self::Omit => Vec::new(),
            Self::CopyAll => vec!["-map".into(), "0:t?".into(), "-c:t".into(), "copy".into()],
            Self::CopyRestoringTags { count } => {
                let mut args = Vec::with_capacity(count * 4 + 2);
                for idx in 0..count {
                    args.push("-map".into());
                    args.push(format!("0:t:{idx}"));
                }
                args.push("-c:t".into());
                args.push("copy".into());
                for idx in 0..count {
                    args.push(format!("-map_metadata:s:t:{idx}"));
                    args.push(format!("0:s:t:{idx}"));
                }
                args
            }
        }
    }
}

/// Subtitle generation engine method for collision-safe SRT naming & ownership
/// (ported from Swift `SubtitleSRTMethod` / `SubtitleSRTNaming.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleSrtMethod {
    Ocr,
    Whisper,
    Parakeet,
    Nemotron,
}

impl SubtitleSrtMethod {
    pub fn suffix_tag(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::Whisper => "whisper",
            Self::Parakeet => "parakeet",
            Self::Nemotron => "nemotron",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleSrtOwnershipEntry {
    pub source_identity_digest: String,
    pub method: SubtitleSrtMethod,
    pub destination_name: String,
    pub content_sha256: String,
}

/// Tracks AMC-generated SRT sidecar files by `(source_identity_digest, method, content_sha256)`.
/// An existing SRT is reused only when it belongs to the same source + engine AND its contents
/// have not been modified since AMC wrote it; external or user-edited SRTs are never overwritten.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubtitleSrtOwnershipLedger {
    #[serde(default)]
    pub entries: BTreeMap<String, SubtitleSrtOwnershipEntry>,
}

impl SubtitleSrtOwnershipLedger {
    pub fn default_path() -> PathBuf {
        if let Some(proj) = directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        {
            proj.cache_dir().join("subtitle_srt_ownership.json")
        } else {
            std::env::temp_dir().join("amc_subtitle_srt_ownership.json")
        }
    }

    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)
    }

    pub fn save_default(&self) -> std::io::Result<()> {
        self.save_to(&Self::default_path())
    }

    fn path_key(path: &Path) -> String {
        fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .into_owned()
    }

    fn source_digest(source_file: &Path) -> String {
        sha256_hex(Self::path_key(source_file).as_bytes())
    }

    fn is_unmodified_owned(
        &self,
        candidate: &Path,
        source_digest: &str,
        method: SubtitleSrtMethod,
    ) -> bool {
        let Ok(meta) = fs::symlink_metadata(candidate) else {
            return false;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            return false;
        }
        let key = Self::path_key(candidate);
        let Some(entry) = self.entries.get(&key) else {
            return false;
        };
        let Some(file_name) = candidate.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if entry.source_identity_digest != source_digest
            || entry.method != method
            || entry.destination_name != file_name
        {
            return false;
        }
        let Ok(bytes) = fs::read(candidate) else {
            return false;
        };
        sha256_hex(&bytes) == entry.content_sha256
    }

    /// Selects a collision-safe destination `.srt` path in `directory` for `source_file` and `method`.
    /// Reuses a previously generated unmodified file owned by the same `(source, method)`;
    /// otherwise selects the first unused slot from `<stem>.srt`, `<stem>.<method>.srt`,
    /// `<stem>.<method>-2.srt`, ... without clobbering user-edited or external SRTs.
    pub fn plan_destination(
        &self,
        directory: &Path,
        source_file: &Path,
        method: SubtitleSrtMethod,
    ) -> PathBuf {
        self.plan_destination_with_suffix(directory, source_file, method, None, None)
    }

    /// Sanitizes an untrusted subtitle filename stem to a single safe path component,
    /// preventing directory traversal (`/`, `\`, `\0`, `..`, Windows drive prefixes).
    pub fn sanitize_stem(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let cleaned: String = trimmed
            .chars()
            .filter(|c| !matches!(c, '/' | '\\' | '\0' | ':') && !c.is_control())
            .collect();
        let collapsed = cleaned.replace("..", "_");
        let trimmed_dots = collapsed.trim_matches(|c: char| c == '.' || c.is_whitespace());
        if trimmed_dots.is_empty() {
            None
        } else {
            Some(trimmed_dots.to_string())
        }
    }

    /// Selects a collision-safe destination `.srt` path with an optional custom output stem and
    /// language/track suffix (e.g. `suffix = Some("nor")` → `<stem>.nor.srt`).
    pub fn plan_destination_with_suffix(
        &self,
        directory: &Path,
        source_file: &Path,
        method: SubtitleSrtMethod,
        stem_override: Option<&str>,
        suffix: Option<&str>,
    ) -> PathBuf {
        let sanitized_override = stem_override.and_then(Self::sanitize_stem);
        let base_stem = sanitized_override
            .as_deref()
            .or_else(|| {
                source_file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("subtitles");
        let clean_suffix: Option<String> = suffix
            .map(|s| {
                s.trim()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty());
        let stem_with_suffix = match &clean_suffix {
            Some(suf) => format!("{base_stem}.{suf}"),
            None => base_stem.to_string(),
        };
        let source_digest = match &clean_suffix {
            Some(suf) => sha256_hex(format!("{}::{suf}", Self::path_key(source_file)).as_bytes()),
            None => Self::source_digest(source_file),
        };
        let tag = method.suffix_tag();

        let bare = directory.join(format!("{stem_with_suffix}.srt"));
        let suffixed = directory.join(format!("{stem_with_suffix}.{tag}.srt"));

        let mut reusable_candidates = vec![bare.clone(), suffixed.clone()];
        if let Ok(read_dir) = fs::read_dir(directory) {
            let mut extras: Vec<PathBuf> = read_dir
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("srt"))
                        && p != &bare
                        && p != &suffixed
                })
                .collect();
            extras.sort();
            reusable_candidates.extend(extras);
        }

        for candidate in reusable_candidates {
            if self.is_unmodified_owned(&candidate, &source_digest, method) {
                return candidate;
            }
        }

        for index in 0..10_000usize {
            let candidate = match index {
                0 => bare.clone(),
                1 => suffixed.clone(),
                n => directory.join(format!("{stem_with_suffix}.{tag}-{n}.srt")),
            };
            // symlink_metadata also detects dangling symlinks
            if fs::symlink_metadata(&candidate).is_err() {
                return candidate;
            }
        }

        directory.join(format!(
            "{stem_with_suffix}.{tag}-{}.srt",
            uuid::Uuid::new_v4()
        ))
    }

    /// Atomically publishes `content` to a collision-safe SRT path in `directory`
    /// and records its ownership entry so future re-runs from the same engine can update it safely.
    pub fn publish_srt(
        &mut self,
        directory: &Path,
        source_file: &Path,
        method: SubtitleSrtMethod,
        content: &str,
    ) -> std::io::Result<PathBuf> {
        self.publish_srt_with_suffix(directory, source_file, method, None, None, content)
    }

    /// Atomically publishes `content` to a collision-safe SRT path using an optional custom stem
    /// and language/track suffix (e.g. `interview.nor.srt`).
    pub fn publish_srt_with_suffix(
        &mut self,
        directory: &Path,
        source_file: &Path,
        method: SubtitleSrtMethod,
        stem_override: Option<&str>,
        suffix: Option<&str>,
        content: &str,
    ) -> std::io::Result<PathBuf> {
        fs::create_dir_all(directory)?;
        let dest = self.plan_destination_with_suffix(
            directory,
            source_file,
            method,
            stem_override,
            suffix,
        );
        let tmp = directory.join(format!(".amc_srt_{}.tmp", uuid::Uuid::new_v4()));
        fs::write(&tmp, content.as_bytes())?;
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        let key = Self::path_key(&dest);
        let destination_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("subtitles.srt")
            .to_string();
        let clean_suffix: Option<String> = suffix
            .map(|s| {
                s.trim()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty());
        let source_identity_digest = match &clean_suffix {
            Some(suf) => sha256_hex(format!("{}::{suf}", Self::path_key(source_file)).as_bytes()),
            None => Self::source_digest(source_file),
        };
        self.entries.insert(
            key,
            SubtitleSrtOwnershipEntry {
                source_identity_digest,
                method,
                destination_name,
                content_sha256: sha256_hex(content.as_bytes()),
            },
        );
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_subtitle_filter_path_and_picks_codecs() {
        let sub = SubtitleAttachment::new(PathBuf::from("/tmp/my:clip's [1].srt"));
        let filter = sub.ffmpeg_burn_filter();
        assert!(filter.contains(r"/tmp/my\:clip'\\\''s [1].srt"));
        assert!(filter.contains("FontSize=24"));

        assert_eq!(SubtitleAttachment::soft_codec_for_extension("mp4"), "mov_text");
        assert_eq!(SubtitleAttachment::soft_codec_for_extension("mkv"), "srt");
        assert_eq!(SubtitleAttachment::soft_codec_for_extension("webm"), "webvtt");
    }

    #[test]
    fn plans_source_subtitle_preservation_and_matroska_font_attachments() {
        assert_eq!(
            SubtitleMappingPlan::for_output(false, "mkv"),
            SubtitleMappingPlan::Omit
        );
        let mkv_plan = SubtitleMappingPlan::for_output(true, "MKV");
        assert_eq!(mkv_plan, SubtitleMappingPlan::Copy);
        assert_eq!(mkv_plan.arguments(), vec!["-map", "0:s?", "-c:s", "copy"]);

        let mp4_plan = SubtitleMappingPlan::for_output(true, "mp4");
        assert_eq!(mp4_plan, SubtitleMappingPlan::QuickTimeText);
        assert_eq!(
            mp4_plan.arguments(),
            vec!["-map", "0:s?", "-c:s", "mov_text"]
        );

        assert_eq!(
            SubtitleAttachmentPlan::ffmpeg_attachment_stream_count(&[
                "application/x-truetype-font",
                "font/otf",
                "image/jpeg",
                "image/png",
            ]),
            2
        );

        let args_strip: Vec<String> = vec!["-map_metadata".into(), "-1".into()];
        assert!(SubtitleAttachmentPlan::strips_stream_metadata(&args_strip));

        let restore = SubtitleAttachmentPlan::new(mkv_plan, true, Some(2));
        assert_eq!(
            restore.arguments(),
            vec![
                "-map",
                "0:t:0",
                "-map",
                "0:t:1",
                "-c:t",
                "copy",
                "-map_metadata:s:t:0",
                "0:s:t:0",
                "-map_metadata:s:t:1",
                "0:s:t:1",
            ]
        );
        assert_eq!(
            SubtitleAttachmentPlan::new(mkv_plan, false, None).arguments(),
            vec!["-map", "0:t?", "-c:t", "copy"]
        );
        assert_eq!(
            SubtitleAttachmentPlan::new(mp4_plan, false, Some(2)),
            SubtitleAttachmentPlan::Omit
        );
    }

    #[test]
    fn srt_ownership_reuses_unmodified_own_file_and_protects_external_or_edited_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("interview.mp4");
        fs::write(&source, b"fake video").unwrap();

        let mut ledger = SubtitleSrtOwnershipLedger::default();

        // 1. First Whisper publish takes bare `interview.srt`
        let p1 = ledger
            .publish_srt(dir.path(), &source, SubtitleSrtMethod::Whisper, "1\n00:00:00,000 --> 00:00:01,000\nHello\n")
            .unwrap();
        assert_eq!(p1.file_name().unwrap(), "interview.srt");

        // 2. Re-running Whisper while unmodified reuses `interview.srt`
        let p2 = ledger
            .publish_srt(dir.path(), &source, SubtitleSrtMethod::Whisper, "1\n00:00:00,000 --> 00:00:01,000\nHello v2\n")
            .unwrap();
        assert_eq!(p2, p1);

        // 3. Running a DIFFERENT engine (OCR) does NOT clobber Whisper's SRT -> `interview.ocr.srt`
        let p_ocr = ledger
            .publish_srt(dir.path(), &source, SubtitleSrtMethod::Ocr, "1\n00:00:00,000 --> 00:00:01,000\nOCR\n")
            .unwrap();
        assert_eq!(p_ocr.file_name().unwrap(), "interview.ocr.srt");

        // 4. User manually edits `interview.srt` -> next Whisper run preserves user edits and writes `interview.whisper.srt`
        fs::write(&p1, "1\n00:00:00,000 --> 00:00:01,000\nUser edited!\n").unwrap();
        let p3 = ledger
            .publish_srt(dir.path(), &source, SubtitleSrtMethod::Whisper, "1\n00:00:00,000 --> 00:00:01,000\nFresh\n")
            .unwrap();
        assert_eq!(p3.file_name().unwrap(), "interview.whisper.srt");
        assert!(fs::read_to_string(&p1).unwrap().contains("User edited!"));
    }
}

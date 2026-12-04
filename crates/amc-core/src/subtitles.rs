use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleBurnStyle {
    pub font_size: u16,
    pub margin_v: u16,
}

impl Default for SubtitleBurnStyle {
    fn default() -> Self {
        Self {
            font_size: 24,
            margin_v: 24,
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
}

impl SubtitleAttachment {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            mode: SubtitleMode::SoftMux,
            language: "eng".to_string(),
            burn_style: SubtitleBurnStyle::default(),
        }
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("subtitles.srt")
            .to_string()
    }

    pub fn short_badge(&self) -> String {
        format!("Sub ({})", self.mode.short_label())
    }

    /// Escapes a subtitle file path for FFmpeg's single-quoted `subtitles='...'` libass filter syntax.
    /// Level 1 (filtergraph parser) treats single quotes as verbatim except `'` itself (`'\\\''` emits `\'`);
    /// Level 2 (`av_opt_set_from_string`) unescapes `\\`, `\:`, and `\'`.
    pub fn ffmpeg_burn_filter(&self) -> String {
        let raw = self.path.to_string_lossy();
        let mut escaped = String::with_capacity(raw.len() + 8);
        for ch in raw.chars() {
            match ch {
                '\\' => escaped.push_str("\\\\"),
                ':' => escaped.push_str("\\:"),
                '\'' => escaped.push_str("'\\\\\\''"),
                _ => escaped.push(ch),
            }
        }
        format!(
            "subtitles='{escaped}':force_style='FontSize={},MarginV={}'",
            self.burn_style.font_size.clamp(10, 96),
            self.burn_style.margin_v.clamp(0, 200),
        )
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
}

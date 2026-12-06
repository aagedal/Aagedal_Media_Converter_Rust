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

/// Plans optional source subtitle stream preservation together with a container-compatible
/// encoder (ported from Swift `SubtitleExportSettings.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleMappingPlan {
    Omit,
    Copy,
    QuickTimeText,
}

impl SubtitleMappingPlan {
    pub fn for_output(keep_subtitles: bool, output_extension: &str) -> Self {
        if !keep_subtitles {
            return Self::Omit;
        }
        match output_extension.to_ascii_lowercase().as_str() {
            "mkv" => Self::Copy,
            "mp4" | "mov" | "m4v" => Self::QuickTimeText,
            _ => Self::Omit,
        }
    }

    pub fn arguments(self) -> Vec<String> {
        match self {
            Self::Omit => Vec::new(),
            Self::Copy => vec!["-map".into(), "0:s?".into(), "-c:s".into(), "copy".into()],
            Self::QuickTimeText => vec![
                "-map".into(),
                "0:s?".into(),
                "-c:s".into(),
                "mov_text".into(),
            ],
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
}

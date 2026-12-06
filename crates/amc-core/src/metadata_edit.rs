use crate::metadata::{MediaMetadata, format_bitrate, format_bytes, format_duration};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Sidecar format written alongside converted output when enabled (Swift `MetadataSidecarGenerator.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MetadataSidecarFormat {
    #[default]
    Json,
    Markdown,
}

impl MetadataSidecarFormat {
    pub const ALL: &'static [Self] = &[Self::Json, Self::Markdown];

    pub fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON (.metadata.json)",
            Self::Markdown => "Markdown (.metadata.md)",
        }
    }

    pub fn extension_suffix(self) -> &'static str {
        match self {
            Self::Json => "metadata.json",
            Self::Markdown => "metadata.md",
        }
    }
}

/// Renders a metadata sidecar document for a media file.
pub fn render_metadata_sidecar(
    source_path: &Path,
    output_path: &Path,
    preset_name: &str,
    metadata: Option<&MediaMetadata>,
    comment: Option<&str>,
    format: MetadataSidecarFormat,
) -> String {
    match format {
        MetadataSidecarFormat::Json => {
            let payload = serde_json::json!({
                "source_path": source_path,
                "output_path": output_path,
                "preset": preset_name,
                "comment": comment,
                "metadata": metadata,
            });
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
        }
        MetadataSidecarFormat::Markdown => {
            let mut md = format!(
                "# Media Metadata Sidecar\n\n- **Source**: `{}`\n- **Output**: `{}`\n- **Preset**: {}\n",
                source_path.display(),
                output_path.display(),
                preset_name
            );
            if let Some(c) = comment.map(str::trim).filter(|s| !s.is_empty()) {
                md.push_str(&format!("- **Comment**: {c}\n"));
            }
            if let Some(m) = metadata {
                if let Some(fmt) = &m.format_name {
                    md.push_str(&format!("- **Container**: {fmt}\n"));
                }
                if let Some(dur) = m.duration {
                    md.push_str(&format!("- **Duration**: {}\n", format_duration(dur)));
                }
                if let Some(sz) = m.size_bytes {
                    md.push_str(&format!("- **File Size**: {}\n", format_bytes(sz)));
                }
                if let Some(br) = m.bit_rate {
                    md.push_str(&format!("- **Bitrate**: {}\n", format_bitrate(br)));
                }
                if let Some(tc) = &m.timecode {
                    md.push_str(&format!("- **Start Timecode**: {tc}\n"));
                }
                if let Some(v) = m.primary_video() {
                    let dim = v
                        .oriented_dimensions()
                        .map(|(w, h)| format!("{w}x{h}"))
                        .unwrap_or_else(|| "?".into());
                    md.push_str(&format!(
                        "- **Video**: {} ({}, {})\n",
                        v.codec.as_deref().unwrap_or("unknown"),
                        dim,
                        v.pixel_format.as_deref().unwrap_or("?")
                    ));
                }
                if !m.audio_streams.is_empty() {
                    md.push_str(&format!("- **Audio Streams**: {}\n", m.audio_streams.len()));
                }
            }
            md
        }
    }
}

/// Computes the sidecar file path for an output media file.
pub fn sidecar_path_for(output_path: &Path, format: MetadataSidecarFormat) -> std::path::PathBuf {
    let mut name = output_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    name.push('.');
    name.push_str(format.extension_suffix());
    output_path.with_file_name(name)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataEdits {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub comment: Option<String>,
    pub copyright: Option<String>,
    pub genre: Option<String>,
    pub creation_time: Option<String>,
    /// Optional SMPTE start timecode override (e.g. `01:00:00:00` or `01:00:00;00`).
    pub timecode_override: Option<String>,
    #[serde(default)]
    pub strip_existing_metadata: bool,
}

impl MetadataEdits {
    pub fn is_empty(&self) -> bool {
        !self.strip_existing_metadata
            && self.title.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.artist.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.album.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.comment.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.copyright.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.genre.as_deref().is_none_or(|s| s.trim().is_empty())
            && self
                .creation_time
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && self
                .timecode_override
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
    }

    pub fn short_badge(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        if let Some(tc) = self
            .timecode_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(format!("TC {tc}"));
        }
        Some("Meta Edit".to_string())
    }

    pub fn append_ffmpeg_args(&self, args: &mut Vec<String>) {
        let pairs: [(&str, Option<&str>); 7] = [
            ("title", self.title.as_deref()),
            ("artist", self.artist.as_deref()),
            ("album", self.album.as_deref()),
            ("comment", self.comment.as_deref()),
            ("copyright", self.copyright.as_deref()),
            ("genre", self.genre.as_deref()),
            ("creation_time", self.creation_time.as_deref()),
        ];

        for (key, val) in pairs {
            if let Some(v) = val.map(str::trim).filter(|s| !s.is_empty()) {
                args.push("-metadata".into());
                args.push(format!("{key}={v}"));
            }
        }

        if let Some(tc) = self
            .timecode_override
            .as_deref()
            .map(str::trim)
            .filter(|s| validate_timecode(s))
        {
            args.push("-timecode".into());
            args.push(tc.to_string());
        }
    }
}

/// Renders a clean plain-text metadata summary suitable for copying to the clipboard.
pub fn render_metadata_plain_text(file_name: &str, meta: &crate::metadata::MediaMetadata) -> String {
    let mut out = String::new();
    out.push_str(&format!("File: {file_name}\n"));
    if let Some(fmt) = &meta.format_long_name {
        out.push_str(&format!("Container: {fmt}\n"));
    } else if let Some(fmt) = &meta.format_name {
        out.push_str(&format!("Container: {fmt}\n"));
    }
    if let Some(d) = meta.duration {
        out.push_str(&format!("Duration: {}\n", crate::metadata::format_duration(d)));
    }
    if let Some(b) = meta.size_bytes {
        out.push_str(&format!("Size: {}\n", crate::metadata::format_bytes(b)));
    }
    if let Some(br) = meta.bit_rate {
        out.push_str(&format!("Bitrate: {}\n", crate::metadata::format_bitrate(br)));
    }
    if let Some(tc) = &meta.timecode {
        out.push_str(&format!("Timecode: {tc}\n"));
    }
    for (idx, v) in meta.video_streams.iter().enumerate() {
        let dims = v
            .oriented_dimensions()
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_else(|| "—".into());
        let fps = v
            .frame_rate
            .as_ref()
            .map(|f| format!("{:.3} fps", f.as_f64()))
            .unwrap_or_else(|| "—".into());
        out.push_str(&format!(
            "Video #{}: {} | {} | {} | {}\n",
            idx + 1,
            v.codec.as_deref().unwrap_or("unknown"),
            dims,
            fps,
            v.pixel_format.as_deref().unwrap_or("—")
        ));
    }
    for (idx, a) in meta.audio_streams.iter().enumerate() {
        out.push_str(&format!(
            "Audio #{}: {} | {} ch | {} Hz | {}\n",
            idx + 1,
            a.codec.as_deref().unwrap_or("unknown"),
            a.channels.map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
            a.sample_rate
                .map(|sr| sr.to_string())
                .unwrap_or_else(|| "?".into()),
            a.language.as_deref().unwrap_or("und")
        ));
    }
    for (idx, s) in meta.subtitle_streams.iter().enumerate() {
        out.push_str(&format!(
            "Subtitle #{}: {} | {}\n",
            idx + 1,
            s.codec.as_deref().unwrap_or("unknown"),
            s.language.as_deref().unwrap_or("und")
        ));
    }
    for (idx, att) in meta.attachments.iter().enumerate() {
        let size = att
            .size_bytes
            .map(crate::metadata::format_bytes)
            .unwrap_or_else(|| "—".into());
        out.push_str(&format!(
            "Attachment #{}: {} | {} | {}\n",
            idx + 1,
            att.file_name.as_deref().unwrap_or("unnamed"),
            att.mime_type.as_deref().unwrap_or("unknown"),
            size
        ));
    }
    if let Some(c2pa) = &meta.c2pa_data
        && let Some(m) = c2pa.active_manifest()
    {
        out.push_str(&format!(
            "C2PA Content Credentials: claim_generator={} | actions={}\n",
            if m.claim.claim_generator.is_empty() {
                "unknown"
            } else {
                &m.claim.claim_generator
            },
            m.actions.len()
        ));
    }
    if !meta.tags.is_empty() {
        out.push_str("\nTags:\n");
        let mut pairs: Vec<(&String, &String)> = meta.tags.iter().collect();
        pairs.sort_by(|a, b| a.0.cmp(b.0));
        for (k, v) in pairs {
            out.push_str(&format!("  {k}: {v}\n"));
        }
    }
    out
}

/// Renders a standalone printable HTML metadata report (Swift `MetadataExporter.swift`).
pub fn render_metadata_report_html(file_name: &str, meta: &crate::metadata::MediaMetadata) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let mut rows = String::new();
    let mut add_row = |k: &str, v: String| {
        rows.push_str(&format!(
            "<tr><th>{}</th><td>{}</td></tr>\n",
            esc(k),
            esc(&v)
        ));
    };
    add_row("File", file_name.to_string());
    if let Some(fmt) = meta.format_long_name.as_deref().or(meta.format_name.as_deref()) {
        add_row("Container", fmt.to_string());
    }
    if let Some(d) = meta.duration {
        add_row("Duration", crate::metadata::format_duration(d));
    }
    if let Some(b) = meta.size_bytes {
        add_row("File Size", crate::metadata::format_bytes(b));
    }
    if let Some(br) = meta.bit_rate {
        add_row("Bitrate", crate::metadata::format_bitrate(br));
    }
    if let Some(tc) = &meta.timecode {
        add_row("Start Timecode", tc.clone());
    }
    for (i, v) in meta.video_streams.iter().enumerate() {
        let dims = v
            .oriented_dimensions()
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_else(|| "—".into());
        let fps = v
            .frame_rate
            .as_ref()
            .map(|f| format!("{:.3} fps", f.as_f64()))
            .unwrap_or_else(|| "—".into());
        add_row(
            &format!("Video Stream #{}", i + 1),
            format!(
                "{} · {} · {} · {}",
                v.codec.as_deref().unwrap_or("unknown"),
                dims,
                fps,
                v.pixel_format.as_deref().unwrap_or("—")
            ),
        );
    }
    for (i, a) in meta.audio_streams.iter().enumerate() {
        add_row(
            &format!("Audio Stream #{}", i + 1),
            format!(
                "{} · {} ch · {} Hz · {}",
                a.codec.as_deref().unwrap_or("unknown"),
                a.channels.map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
                a.sample_rate
                    .map(|sr| sr.to_string())
                    .unwrap_or_else(|| "?".into()),
                a.language.as_deref().unwrap_or("und")
            ),
        );
    }
    for (i, att) in meta.attachments.iter().enumerate() {
        let size = att
            .size_bytes
            .map(crate::metadata::format_bytes)
            .unwrap_or_else(|| "—".into());
        add_row(
            &format!("Attachment #{}", i + 1),
            format!(
                "{} · {} · {}",
                att.file_name.as_deref().unwrap_or("unnamed"),
                att.mime_type.as_deref().unwrap_or("unknown"),
                size
            ),
        );
    }
    let mut tags: Vec<(&String, &String)> = meta.tags.iter().collect();
    tags.sort_by(|a, b| a.0.cmp(b.0));
    for (k, v) in tags {
        add_row(&format!("Tag: {k}"), v.clone());
    }

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Metadata Report — {title}</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; background: #111216; color: #e5e7eb; padding: 28px; max-width: 900px; margin: 0 auto; }}
  h1 {{ font-size: 20px; margin: 0 0 6px; }}
  .sub {{ color: #9ca3af; font-size: 13px; margin-bottom: 18px; }}
  table {{ width: 100%; border-collapse: collapse; background: #181a20; border-radius: 8px; overflow: hidden; }}
  th, td {{ text-align: left; padding: 9px 12px; border-bottom: 1px solid #262934; font-size: 13px; }}
  th {{ color: #9ca3af; width: 220px; font-weight: 600; }}
  td {{ font-family: ui-monospace, SFMono-Regular, monospace; word-break: break-word; }}
  @media print {{ body {{ background: #fff; color: #111; }} table {{ background: #fff; }} th {{ color: #444; }} th, td {{ border-color: #ddd; }} }}
</style>
</head>
<body>
  <h1>Media Metadata Report</h1>
  <div class="sub">{title} — Generated by Aagedal Media Converter 5.0</div>
  <table>
    {rows}
  </table>
</body>
</html>
"#,
        title = esc(file_name),
        rows = rows
    )
}

/// Validates SMPTE timecode format `HH:MM:SS:FF` or drop-frame `HH:MM:SS;FF`.
pub fn validate_timecode(tc: &str) -> bool {
    let bytes = tc.as_bytes();
    if bytes.len() != 11 {
        return false;
    }
    let sep_ok = bytes[2] == b':' && bytes[5] == b':' && (bytes[8] == b':' || bytes[8] == b';');
    if !sep_ok {
        return false;
    }
    let digits = [
        bytes[0], bytes[1], bytes[3], bytes[4], bytes[6], bytes[7], bytes[9], bytes[10],
    ];
    if !digits.iter().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mm: u8 = tc[3..5].parse().unwrap_or(99);
    let ss: u8 = tc[6..8].parse().unwrap_or(99);
    mm < 60 && ss < 60
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_smpte_timecodes() {
        assert!(validate_timecode("01:00:00:00"));
        assert!(validate_timecode("23:59:59;29"));
        assert!(!validate_timecode("01:65:00:00"));
        assert!(!validate_timecode("not-a-tc"));
    }

    #[test]
    fn appends_metadata_and_timecode_args() {
        let edits = MetadataEdits {
            title: Some("Master Cut".into()),
            artist: Some("Truls".into()),
            timecode_override: Some("01:00:00:00".into()),
            ..Default::default()
        };
        let mut args = Vec::new();
        edits.append_ffmpeg_args(&mut args);
        assert!(args.contains(&"title=Master Cut".to_string()));
        assert!(args.contains(&"artist=Truls".to_string()));
        assert!(args.contains(&"-timecode".to_string()));
        assert!(args.contains(&"01:00:00:00".to_string()));
    }
}

use crate::metadata::{MediaMetadata, format_bitrate, format_bytes, format_duration};
use crate::settings::PlayerTimecodeDisplayMode;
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

/// Controls how start timecode metadata is written on output
/// (ported from Swift `TimecodeConfig.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TimecodeMode {
    /// Keep the source file's start timecode (offset by trim-in when trimmed).
    #[default]
    PreserveSource,
    /// Write an explicit manual SMPTE start timecode (`HH:MM:SS:FF` or `HH:MM:SS;FF`).
    Manual,
    /// Explicitly omit/disable start timecode metadata on the output.
    Disable,
}

impl TimecodeMode {
    pub const ALL: &'static [Self] = &[Self::PreserveSource, Self::Manual, Self::Disable];

    pub fn label(self) -> &'static str {
        match self {
            Self::PreserveSource => "Preserve Source",
            Self::Manual => "Manual Override",
            Self::Disable => "Disable",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::PreserveSource => "SRC",
            Self::Manual => "MAN",
            Self::Disable => "NO TC",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataEdits {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub comment: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    pub copyright: Option<String>,
    pub genre: Option<String>,
    pub creation_time: Option<String>,
    /// Master toggle for writing edited text tags (Swift `MetadataEditorSettings.writeEditedMetadata`).
    #[serde(default = "crate::default_true")]
    pub write_edited_metadata: bool,
    /// Per-field write overrides (`Some(true)` = write even if empty to clear; `Some(false)` = preserve source; `None` = write if non-empty).
    #[serde(default)]
    pub write_title: Option<bool>,
    #[serde(default)]
    pub write_artist: Option<bool>,
    #[serde(default)]
    pub write_comment: Option<bool>,
    #[serde(default)]
    pub write_description: Option<bool>,
    /// Timecode handling mode (`PreserveSource`, `Manual`, or `Disable`).
    #[serde(default)]
    pub timecode_mode: TimecodeMode,
    /// Optional SMPTE start timecode override (e.g. `01:00:00:00` or `01:00:00;00`).
    pub timecode_override: Option<String>,
    #[serde(default)]
    pub strip_existing_metadata: bool,
}

impl Default for MetadataEdits {
    fn default() -> Self {
        Self {
            title: None,
            artist: None,
            album: None,
            comment: None,
            description: None,
            copyright: None,
            genre: None,
            creation_time: None,
            write_edited_metadata: true,
            write_title: None,
            write_artist: None,
            write_comment: None,
            write_description: None,
            timecode_mode: TimecodeMode::PreserveSource,
            timecode_override: None,
            strip_existing_metadata: false,
        }
    }
}

impl MetadataEdits {
    /// Effective timecode mode, preserving backward compatibility with legacy configs that
    /// populated `timecode_override` while `timecode_mode` defaulted to `PreserveSource`.
    pub fn effective_timecode_mode(&self) -> TimecodeMode {
        match self.timecode_mode {
            TimecodeMode::Disable => TimecodeMode::Disable,
            TimecodeMode::Manual => TimecodeMode::Manual,
            TimecodeMode::PreserveSource => {
                if self
                    .timecode_override
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    TimecodeMode::Manual
                } else {
                    TimecodeMode::PreserveSource
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.strip_existing_metadata
            && self.effective_timecode_mode() == TimecodeMode::PreserveSource
            && self.write_title != Some(true)
            && self.write_artist != Some(true)
            && self.write_comment != Some(true)
            && self.write_description != Some(true)
            && self.title.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.artist.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.album.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.comment.as_deref().is_none_or(|s| s.trim().is_empty())
            && self
                .description
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && self
                .copyright
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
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
        match self.effective_timecode_mode() {
            TimecodeMode::Disable => return Some("No TC".to_string()),
            TimecodeMode::Manual => {
                if let Some(tc) = self
                    .timecode_override
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(format!("TC {tc}"));
                }
            }
            TimecodeMode::PreserveSource => {}
        }
        Some("Meta Edit".to_string())
    }

    pub fn append_ffmpeg_args(&self, args: &mut Vec<String>) {
        if self.write_edited_metadata {
            let controlled: [(&str, Option<&str>, Option<bool>); 4] = [
                ("title", self.title.as_deref(), self.write_title),
                ("artist", self.artist.as_deref(), self.write_artist),
                ("comment", self.comment.as_deref(), self.write_comment),
                ("description", self.description.as_deref(), self.write_description),
            ];
            for (key, val, mode) in controlled {
                let trimmed = val.map(str::trim).unwrap_or("");
                match mode {
                    Some(false) => {}
                    Some(true) => {
                        args.push("-metadata".into());
                        args.push(format!("{key}={trimmed}"));
                    }
                    None => {
                        if !trimmed.is_empty() {
                            args.push("-metadata".into());
                            args.push(format!("{key}={trimmed}"));
                        }
                    }
                }
            }
            let extra: [(&str, Option<&str>); 4] = [
                ("album", self.album.as_deref()),
                ("copyright", self.copyright.as_deref()),
                ("genre", self.genre.as_deref()),
                ("creation_time", self.creation_time.as_deref()),
            ];
            for (key, val) in extra {
                if let Some(v) = val.map(str::trim).filter(|s| !s.is_empty()) {
                    args.push("-metadata".into());
                    args.push(format!("{key}={v}"));
                }
            }
        }

        match self.effective_timecode_mode() {
            TimecodeMode::Manual => {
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
            TimecodeMode::Disable => {
                args.push("-metadata".into());
                args.push("timecode=".into());
            }
            TimecodeMode::PreserveSource => {}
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
        && c2pa.active_manifest().is_some()
    {
        out.push_str("\nContent Authenticity (C2PA):\n");
        for (label, value) in crate::c2pa_display::c2pa_display_rows(c2pa) {
            // Continuation lines of multi-line values (actions, history) stay indented.
            out.push_str(&format!("  {label}: {}\n", value.replace('\n', "\n    ")));
        }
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
    if let Some(c2pa) = &meta.c2pa_data {
        for (label, value) in crate::c2pa_display::c2pa_display_rows(c2pa) {
            add_row(&format!("C2PA: {label}"), value);
        }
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
  td {{ font-family: ui-monospace, SFMono-Regular, monospace; word-break: break-word; white-space: pre-line; }}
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
    let hh: u8 = tc[0..2].parse().unwrap_or(99);
    let mm: u8 = tc[3..5].parse().unwrap_or(99);
    let ss: u8 = tc[6..8].parse().unwrap_or(99);
    hh < 24 && mm < 60 && ss < 60
}

/// Returns `true` for standard NTSC drop-frame rates (`29.97` or `59.94` fps).
/// Uses tight tolerances (`< 0.015` / `< 0.03`) so integer `30.0` and `60.0` fps remain non-drop-frame.
pub fn is_drop_frame_rate(fps: f64) -> bool {
    (fps - 29.97).abs() < 0.015 || (fps - 59.94).abs() < 0.03
}

/// Nominal integer timebase for SMPTE timecode math (e.g. `29.97 -> 30`, `23.976 -> 24`).
fn nominal_fps(fps: f64) -> i64 {
    if !fps.is_finite() || fps <= 0.5 {
        return 25;
    }
    (fps.round() as i64).clamp(1, 240)
}

/// Drop-frame count skipped at the start of every non-10th minute (`2` for 29.97, `4` for 59.94).
fn drop_frames_per_minute(fps: f64) -> i64 {
    if (fps - 59.94).abs() < 0.03 {
        4
    } else if (fps - 29.97).abs() < 0.015 {
        2
    } else {
        0
    }
}

/// Validates a SMPTE timecode against an optional frame rate, checking frame bounds and
/// drop-frame legality (rejecting `;` on non-DF rates and skipped frame numbers like `00:01:00;00`).
pub fn validate_timecode_with_fps(tc: &str, fps: Option<f64>) -> Result<(), String> {
    let trimmed = tc.trim();
    if !validate_timecode(trimmed) {
        return Err("Expected HH:MM:SS:FF or drop-frame HH:MM:SS;FF (00–23h, 00–59m/s).".into());
    }
    let is_df = trimmed.as_bytes()[8] == b';';
    let mm: i64 = trimmed[3..5].parse().unwrap_or(0);
    let ss: i64 = trimmed[6..8].parse().unwrap_or(0);
    let ff: i64 = trimmed[9..11].parse().unwrap_or(0);

    if let Some(rate) = fps.filter(|r| r.is_finite() && *r > 0.5) {
        let nom = nominal_fps(rate);
        if ff >= nom {
            return Err(format!(
                "Frame number {ff:02} exceeds maximum {:02} for {rate:.3} fps.",
                nom - 1
            ));
        }
        if is_df {
            let drop = drop_frames_per_minute(rate);
            if drop == 0 {
                return Err(format!(
                    "Drop-frame (;) is only valid for 29.97 or 59.94 fps (clip is {rate:.3} fps)."
                ));
            }
            if ss == 0 && (mm % 10) != 0 && ff < drop {
                return Err(format!(
                    "Drop-frame timecode skips frames 00–{:02} on non-10th minutes.",
                    drop - 1
                ));
            }
        }
    }
    Ok(())
}

/// Parses a SMPTE timecode into an integer frame number from `00:00:00:00`.
pub fn parse_timecode_to_frames(tc: &str, fps: f64) -> Option<i64> {
    let trimmed = tc.trim();
    if !validate_timecode(trimmed) {
        return None;
    }
    let is_df = trimmed.as_bytes()[8] == b';';
    let hh: i64 = trimmed[0..2].parse().ok()?;
    let mm: i64 = trimmed[3..5].parse().ok()?;
    let ss: i64 = trimmed[6..8].parse().ok()?;
    let ff: i64 = trimmed[9..11].parse().ok()?;
    let nom = nominal_fps(fps);
    let total_minutes = hh * 60 + mm;
    let mut frames = ((total_minutes * 60) + ss) * nom + ff;
    if is_df {
        let drop = drop_frames_per_minute(fps);
        if drop > 0 {
            let dropped = drop * (total_minutes - (total_minutes / 10));
            frames -= dropped;
        }
    }
    Some(frames.max(0))
}

/// Formats an integer frame count into a SMPTE `HH:MM:SS:FF` (or `HH:MM:SS;FF` when `drop_frame`)
/// string, wrapping safely within 24 hours.
pub fn format_frames_to_timecode(frames: i64, fps: f64, drop_frame: bool) -> String {
    let nom = nominal_fps(fps);
    let drop = if drop_frame {
        drop_frames_per_minute(fps)
    } else {
        0
    };
    let frames_per_day = if drop > 0 {
        let total_minutes = 24 * 60;
        total_minutes * 60 * nom - drop * (total_minutes - total_minutes / 10)
    } else {
        24 * 3600 * nom
    };
    let mut f = frames.rem_euclid(frames_per_day.max(1));

    let sep = if drop > 0 { ';' } else { ':' };
    if drop > 0 {
        let frames_per_10min = 10 * 60 * nom - 9 * drop;
        let frames_per_min = 60 * nom - drop;
        let ten_min_blocks = f / frames_per_10min;
        let rem = f % frames_per_10min;
        let extra_mins = if rem >= 60 * nom {
            1 + (rem - 60 * nom) / frames_per_min
        } else {
            0
        };
        let total_dropped = drop * (9 * ten_min_blocks + extra_mins);
        f += total_dropped;
    }

    let ff = f % nom;
    let total_secs = f / nom;
    let ss = total_secs % 60;
    let total_mins = total_secs / 60;
    let mm = total_mins % 60;
    let hh = (total_mins / 60) % 24;
    format!("{hh:02}:{mm:02}:{ss:02}{sep}{ff:02}")
}

/// Nudges a valid SMPTE timecode forward or backward by `delta_frames`, honoring drop-frame rules.
pub fn step_timecode(tc: &str, delta_frames: i64, fps: f64) -> Option<String> {
    let trimmed = tc.trim();
    let is_df = trimmed.as_bytes().get(8).copied() == Some(b';') && is_drop_frame_rate(fps);
    let current = parse_timecode_to_frames(trimmed, fps)?;
    let next = (current + delta_frames).max(0);
    Some(format_frames_to_timecode(next, fps, is_df))
}

/// Offsets a source SMPTE timecode by `offset_secs` seconds (used for Source Timecode display
/// in the Trim / Fullscreen players and trim-in timecode shifts).
pub fn offset_timecode_by_seconds(tc: &str, offset_secs: f64, fps: f64) -> Option<String> {
    let rate = if fps.is_finite() && fps > 0.5 {
        fps
    } else {
        25.0
    };
    let delta_frames = (offset_secs * rate).round() as i64;
    step_timecode(tc, delta_frames, rate)
}

/// Parses a typed timecode jump into a timeline position in seconds, the way Swift's
/// `PreviewTrimControls.parseTimecodeToSeconds` does for the player's current display `mode`.
/// Fields may be separated by `:`, `;` or `.`.
///
/// - Frames mode: `N` jumps to frame N; `+N` / `-N` step N frames.
/// - `..N` jumps to frame N within the current second (N must be below the frame rate).
/// - `+..N` / `-..N` step N frames.
/// - `+X` / `-X` step by an offset: `S`, `MM.SS` (or `SS.FF` once a field reaches 60),
///   `HH.MM.SS` or `HH:MM:SS:FF`.
/// - Anything else is an absolute time: `S`, `MM.SS`, `HH.MM.SS` or `HH:MM:SS:FF`, with every
///   field in range. In Source Timecode mode it is read as a source timecode, so `source_tc` is
///   subtracted; in the other modes it counts from zero.
/// - `fN` (a Rust addition) jumps to frame N in any mode.
///
/// Absolute entries count frames at the nominal rate, which makes them the exact inverse of the
/// player's SMPTE and SRC readouts (including drop-frame source timecodes). The result is clamped
/// to `0..=duration_secs`.
pub fn parse_timecode_jump(
    raw: &str,
    mode: PlayerTimecodeDisplayMode,
    current_secs: f64,
    duration_secs: f64,
    fps: f64,
    source_tc: Option<&str>,
) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let rate = if fps.is_finite() && fps > 0.5 {
        fps
    } else {
        25.0
    };
    let nom = nominal_fps(rate);
    let clamp_pos = |pos: f64| {
        if duration_secs > 0.0 {
            pos.clamp(0.0, duration_secs)
        } else {
            pos.max(0.0)
        }
    };
    let sign_of = |text: &str| if text.starts_with('-') { -1.0 } else { 1.0 };
    let signed_rest = s.strip_prefix('+').or_else(|| s.strip_prefix('-'));

    if mode == PlayerTimecodeDisplayMode::Frames {
        if let Some(rest) = signed_rest
            && let Ok(frames) = rest.parse::<i64>()
            && frames >= 0
        {
            return Some(clamp_pos(current_secs + sign_of(s) * frames as f64 / rate));
        }
        if let Ok(frame) = s.parse::<i64>()
            && frame >= 0
        {
            return Some(clamp_pos(frame as f64 / rate));
        }
    }

    if let Some(f_str) = s.strip_prefix('f').or_else(|| s.strip_prefix('F')) {
        let frames: i64 = f_str.trim().parse().ok()?;
        return Some(clamp_pos(frames.max(0) as f64 / rate));
    }

    if let Some(ff_str) = s.strip_prefix("..") {
        let ff: i64 = ff_str.parse().ok()?;
        if ff < 0 || ff >= nom {
            return None;
        }
        return Some(clamp_pos(current_secs.floor() + ff as f64 / rate));
    }

    if let Some(rest) = signed_rest {
        let delta = if let Some(ff_str) = rest.strip_prefix("..") {
            let ff: i64 = ff_str.parse().ok()?;
            if ff < 0 {
                return None;
            }
            ff as f64 / rate
        } else {
            parse_timecode_offset_secs(rest, rate)?
        };
        return Some(clamp_pos(current_secs + sign_of(s) * delta));
    }

    let [hh, mm, ss, ff] = timecode_entry_fields(s)?;
    let in_range = (0..24).contains(&hh)
        && (0..60).contains(&mm)
        && (0..60).contains(&ss)
        && (0..nom).contains(&ff);
    if !in_range {
        return None;
    }
    if mode == PlayerTimecodeDisplayMode::SourceTimecode
        && let Some(src) = source_tc.map(str::trim)
        && let Some(src_frames) = parse_timecode_to_frames(src, rate)
    {
        let sep = if src.as_bytes()[8] == b';' { ';' } else { ':' };
        let label = format!("{hh:02}:{mm:02}:{ss:02}{sep}{ff:02}");
        let frames = parse_timecode_to_frames(&label, rate)?;
        return Some(clamp_pos((frames - src_frames) as f64 / rate));
    }
    let frames = (hh * 3600 + mm * 60 + ss) * nom + ff;
    Some(clamp_pos(frames as f64 / rate))
}

/// Splits a typed timecode on `:`, `;` and `.` into `[hours, minutes, seconds, frames]` for an
/// absolute entry (`S`, `MM.SS`, `HH.MM.SS` or `HH:MM:SS:FF`).
fn timecode_entry_fields(s: &str) -> Option<[i64; 4]> {
    let parts = split_timecode_fields(s)?;
    Some(match parts[..] {
        [ss] => [0, 0, ss, 0],
        [mm, ss] => [0, mm, ss, 0],
        [hh, mm, ss] => [hh, mm, ss, 0],
        [hh, mm, ss, ff] => [hh, mm, ss, ff],
        _ => return None,
    })
}

/// Reads a relative jump offset in seconds (Swift `parseTimecodeOffset`). Two fields are
/// `MM.SS` while both are below 60, otherwise `SS.FF`.
fn parse_timecode_offset_secs(s: &str, rate: f64) -> Option<f64> {
    let parts = split_timecode_fields(s)?;
    let [hh, mm, ss, ff] = match parts[..] {
        [ss] => [0, 0, ss, 0],
        [a, b] if a < 60 && b < 60 => [0, a, b, 0],
        [ss, ff] => [0, 0, ss, ff],
        [hh, mm, ss] => [hh, mm, ss, 0],
        [hh, mm, ss, ff] => [hh, mm, ss, ff],
        _ => return None,
    };
    Some((hh * 3600 + mm * 60 + ss) as f64 + ff as f64 / rate)
}

/// Splits on `:`, `;` and `.`, skipping empty fields like Swift's `split`; at most four fields.
fn split_timecode_fields(s: &str) -> Option<Vec<i64>> {
    let parts = s
        .split([':', ';', '.'])
        .filter(|p| !p.is_empty())
        .map(|p| p.parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty() && parts.len() <= 4).then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_smpte_timecodes() {
        assert!(validate_timecode("01:00:00:00"));
        assert!(validate_timecode("23:59:59;29"));
        assert!(!validate_timecode("01:65:00:00"));
        assert!(!validate_timecode("25:00:00:00"));
        assert!(!validate_timecode("not-a-tc"));
    }

    #[test]
    fn validates_drop_frame_rules_and_steps_timecode() {
        assert!(validate_timecode_with_fps("00:01:00;02", Some(29.97)).is_ok());
        assert!(validate_timecode_with_fps("00:01:00;00", Some(29.97)).is_err());
        assert!(validate_timecode_with_fps("00:10:00;00", Some(29.97)).is_ok());
        assert!(validate_timecode_with_fps("00:01:00;02", Some(25.0)).is_err());
        assert!(validate_timecode_with_fps("00:00:00:25", Some(25.0)).is_err());

        // Stepping across non-10th minute boundary in 29.97 DF skips ;00 and ;01
        assert_eq!(
            step_timecode("00:00:59;29", 1, 29.97).as_deref(),
            Some("00:01:00;02")
        );
        assert_eq!(
            step_timecode("00:01:00;02", -1, 29.97).as_deref(),
            Some("00:00:59;29")
        );
        // 10th minute does NOT skip
        assert_eq!(
            step_timecode("00:09:59;29", 1, 29.97).as_deref(),
            Some("00:10:00;00")
        );
        // Non-drop-frame stepping
        assert_eq!(
            step_timecode("01:00:00:00", 10, 25.0).as_deref(),
            Some("01:00:00:10")
        );
    }

    #[test]
    fn parses_timecode_jump_expressions() {
        use PlayerTimecodeDisplayMode::{Frames, RelativeSmpte as Rel, SourceTimecode as Src};
        let jump = |raw: &str, mode, current: f64, fps: f64, src: Option<&str>| {
            parse_timecode_jump(raw, mode, current, 120.0, fps, src)
        };
        let close = |got: Option<f64>, want: f64| {
            let got = got.unwrap_or(f64::NAN);
            assert!((got - want).abs() < 1e-6, "got {got}, want {want}");
        };

        close(jump("+10", Rel, 15.0, 25.0, None), 25.0);
        close(jump("-01:00", Rel, 80.0, 25.0, None), 20.0);
        close(jump("f50", Rel, 0.0, 25.0, None), 2.0);
        close(jump("..12", Rel, 5.0, 24.0, None), 5.5);

        // "." separates fields: MM.SS, HH.MM.SS, and SS.FF for offsets once a field reaches 60.
        close(jump("1.30", Rel, 0.0, 25.0, None), 90.0);
        close(jump("+1.30", Rel, 0.0, 25.0, None), 90.0);
        close(jump("+75.10", Rel, 0.0, 25.0, None), 75.4);
        close(jump("0.1.5", Rel, 0.0, 25.0, None), 65.0);
        close(jump("00.00.10.12", Rel, 0.0, 25.0, None), 10.48);
        close(jump("+00:00:01:05", Rel, 10.0, 25.0, None), 11.2);

        // "+..N" / "-..N" step by frames; "..N" must stay inside the second.
        close(jump("+..5", Rel, 10.0, 25.0, None), 10.2);
        close(jump("-..25", Rel, 10.0, 25.0, None), 9.0);
        assert_eq!(jump("..25", Rel, 10.0, 25.0, None), None);

        // Frames mode: "N" is a frame number and "+N" / "-N" step frames.
        close(jump("50", Frames, 0.0, 25.0, None), 2.0);
        close(jump("+5", Frames, 2.0, 25.0, None), 2.2);
        close(jump("-50", Frames, 3.0, 25.0, None), 1.0);
        // The same entries are seconds in the other modes.
        close(jump("+5", Rel, 2.0, 25.0, None), 7.0);
        close(jump("50", Rel, 0.0, 25.0, None), 50.0);

        // Source TC is subtracted only in SRC mode.
        close(jump("01:00:10:00", Src, 0.0, 25.0, Some("01:00:00:00")), 10.0);
        close(jump("01.00.10.00", Src, 0.0, 25.0, Some("01:00:00:00")), 10.0);
        close(jump("00:00:10:00", Rel, 0.0, 25.0, Some("01:00:00:00")), 10.0);
        // Before the source start clamps to the first frame.
        close(jump("00:59:00:00", Src, 30.0, 25.0, Some("01:00:00:00")), 0.0);
        // Drop-frame source TC: the inverse of the SRC readout.
        let src_df = "00:00:59;00";
        let pos = jump("00:01:00;02", Src, 0.0, 29.97, Some(src_df)).unwrap();
        assert_eq!(
            offset_timecode_by_seconds(src_df, pos, 29.97).as_deref(),
            Some("00:01:00;02")
        );

        // Fields must be in range for absolute entries.
        assert_eq!(jump("90", Rel, 0.0, 25.0, None), None);
        assert_eq!(jump("00:00:00:25", Rel, 0.0, 25.0, None), None);
        assert_eq!(jump("24:00:00:00", Rel, 0.0, 25.0, None), None);
        assert_eq!(jump("1:2:3:4:5", Rel, 0.0, 25.0, None), None);
        assert_eq!(jump("+", Rel, 0.0, 25.0, None), None);
        assert_eq!(jump("abc", Frames, 0.0, 25.0, None), None);

        // Results clamp to the clip.
        close(jump("+500", Rel, 10.0, 25.0, None), 120.0);
        close(jump("-500", Frames, 1.0, 25.0, None), 0.0);
    }

    #[test]
    fn appends_metadata_and_timecode_args() {
        let edits = MetadataEdits {
            title: Some("Master Cut".into()),
            artist: Some("Truls".into()),
            description: Some("Broadcast grade".into()),
            timecode_mode: TimecodeMode::Manual,
            timecode_override: Some("01:00:00:00".into()),
            ..Default::default()
        };
        let mut args = Vec::new();
        edits.append_ffmpeg_args(&mut args);
        assert!(args.contains(&"title=Master Cut".to_string()));
        assert!(args.contains(&"artist=Truls".to_string()));
        assert!(args.contains(&"description=Broadcast grade".to_string()));
        assert!(args.contains(&"-timecode".to_string()));
        assert!(args.contains(&"01:00:00:00".to_string()));

        let disabled = MetadataEdits {
            timecode_mode: TimecodeMode::Disable,
            ..Default::default()
        };
        assert!(!disabled.is_empty());
        assert_eq!(disabled.short_badge().as_deref(), Some("No TC"));
        let mut dargs = Vec::new();
        disabled.append_ffmpeg_args(&mut dargs);
        assert!(dargs.contains(&"timecode=".to_string()));
    }

    #[test]
    fn metadata_edits_respects_master_and_per_field_write_flags() {
        // Explicit clear (`write_title = Some(true)` with empty title) emits `title=`,
        // while `write_artist = Some(false)` suppresses writing even when artist is non-empty.
        let edits = MetadataEdits {
            write_edited_metadata: true,
            title: None,
            write_title: Some(true),
            artist: Some("Ignored Artist".into()),
            write_artist: Some(false),
            comment: Some("Written Comment".into()),
            write_comment: None,
            ..Default::default()
        };
        let mut args = Vec::new();
        edits.append_ffmpeg_args(&mut args);
        assert!(args.contains(&"title=".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("artist=")));
        assert!(args.contains(&"comment=Written Comment".to_string()));

        // Master toggle `write_edited_metadata = false` suppresses all tag writes
        let suppressed = MetadataEdits {
            write_edited_metadata: false,
            title: Some("Should Not Write".into()),
            comment: Some("Should Not Write".into()),
            ..Default::default()
        };
        let mut sargs = Vec::new();
        suppressed.append_ffmpeg_args(&mut sargs);
        assert!(!sargs.iter().any(|a| a.starts_with("title=")));
        assert!(!sargs.iter().any(|a| a.starts_with("comment=")));
    }

    #[test]
    fn drop_frame_rate_distinguishes_ntsc_from_integer_rates() {
        assert!(is_drop_frame_rate(29.97));
        assert!(is_drop_frame_rate(30000.0 / 1001.0));
        assert!(is_drop_frame_rate(59.94));
        assert!(is_drop_frame_rate(60000.0 / 1001.0));

        assert!(!is_drop_frame_rate(23.976));
        assert!(!is_drop_frame_rate(24.0));
        assert!(!is_drop_frame_rate(25.0));
        assert!(!is_drop_frame_rate(30.0));
        assert!(!is_drop_frame_rate(50.0));
        assert!(!is_drop_frame_rate(60.0));

        assert_eq!(drop_frames_per_minute(29.97), 2);
        assert_eq!(drop_frames_per_minute(59.94), 4);
        assert_eq!(drop_frames_per_minute(30.0), 0);
        assert_eq!(drop_frames_per_minute(60.0), 0);
    }
}

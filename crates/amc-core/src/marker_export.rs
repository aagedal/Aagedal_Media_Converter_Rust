use crate::merge::{MergeClip, MergeTransition, StitchingTimeline, TimelineMarker};
use crate::metadata::format_timecode;
use serde::{Deserialize, Serialize};

/// Supported timeline/stitch marker export formats (ported from Swift `StitchMarkerExport.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkerExportFormat {
    Cmx3600Edl,
    ResolveCsv,
    Fcpxml,
    FfmpegChapters,
}

impl MarkerExportFormat {
    pub const ALL: &'static [Self] = &[
        Self::Cmx3600Edl,
        Self::ResolveCsv,
        Self::Fcpxml,
        Self::FfmpegChapters,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cmx3600Edl => "CMX 3600 EDL",
            Self::ResolveCsv => "DaVinci Resolve CSV",
            Self::Fcpxml => "Final Cut Pro XML",
            Self::FfmpegChapters => "FFmpeg Chapters",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Cmx3600Edl => "edl",
            Self::ResolveCsv => "csv",
            Self::Fcpxml => "fcpxml",
            Self::FfmpegChapters => "ffmeta",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportMarkerRecord {
    pub label: String,
    pub start_secs: f64,
    pub duration_secs: f64,
    pub source_timecode: Option<String>,
    pub is_manual: bool,
    #[serde(default)]
    pub color: Option<String>,
}

/// Collects clip boundary cut markers and manual timeline markers.
pub fn collect_timeline_markers(
    clips: &[MergeClip],
    markers: &[TimelineMarker],
    transition: MergeTransition,
) -> Vec<ExportMarkerRecord> {
    let mut records = Vec::new();
    let crossfade = transition.duration_secs();
    let mut cursor = 0.0;

    for (idx, clip) in clips.iter().enumerate() {
        let dur = clip.effective_duration();
        records.push(ExportMarkerRecord {
            label: clip.file_name(),
            start_secs: cursor,
            duration_secs: dur,
            source_timecode: clip.start_timecode.clone(),
            is_manual: false,
            color: None,
        });
        cursor += dur;
        if idx + 1 < clips.len() && crossfade > 0.0 {
            cursor = (cursor - crossfade).max(0.0);
        }
    }

    for marker in markers {
        let src_tc = marker
            .clip_id
            .and_then(|cid| clips.iter().find(|c| c.id == cid))
            .and_then(|c| {
                c.start_timecode.as_deref().map(|tc| {
                    let rate = c.fps.filter(|f| *f > 0.0).unwrap_or(25.0);
                    let local = marker.source_time.unwrap_or(0.0);
                    crate::metadata_edit::offset_timecode_by_seconds(tc, local, rate)
                })
            });
        records.push(ExportMarkerRecord {
            label: marker.label.clone(),
            start_secs: marker.sequence_time,
            duration_secs: 0.0,
            source_timecode: src_tc.flatten(),
            is_manual: true,
            color: (!marker.color.trim().is_empty()).then(|| marker.color.clone()),
        });
    }

    records.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    records
}

/// Renders timeline markers in the requested NLE/chapter format.
pub fn export_timeline_markers(
    clips: &[MergeClip],
    markers: &[TimelineMarker],
    transition: MergeTransition,
    title: &str,
    fps: f64,
    format: MarkerExportFormat,
) -> String {
    let rate = if fps.is_finite() && fps > 0.0 {
        fps
    } else {
        clips
            .first()
            .and_then(|c| c.fps)
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(25.0)
    };
    let records = collect_timeline_markers(clips, markers, transition);
    let overlap_secs = transition.duration_secs() * clips.len().saturating_sub(1) as f64;
    let total_dur = (StitchingTimeline::total_duration(clips) - overlap_secs).max(0.0);

    match format {
        MarkerExportFormat::Cmx3600Edl => render_edl(&records, title, rate),
        MarkerExportFormat::ResolveCsv => render_resolve_csv(&records, rate),
        MarkerExportFormat::Fcpxml => render_fcpxml(&records, title, rate, total_dur),
        MarkerExportFormat::FfmpegChapters => render_ffmetadata(&records, title, total_dur),
    }
}

use crate::metadata_edit::is_drop_frame_rate;

/// Formats seconds into SMPTE timecode using rounded frame math consistently across both
/// non-drop-frame (`:`) and drop-frame (`;` for 29.97 / 59.94 fps) rates so EDL source and
/// record spans match frame-for-frame.
pub fn format_edl_timecode(secs: f64, fps: f64) -> String {
    let clamped = secs.max(0.0);
    let safe_fps = if fps.is_finite() && fps > 0.0 { fps } else { 25.0 };
    if !is_drop_frame_rate(safe_fps) {
        let nominal = safe_fps.round().max(1.0) as u64;
        let total_frames = (clamped * safe_fps).round() as u64;
        return format_ndf_frames(total_frames, nominal);
    }
    let nominal = if safe_fps > 45.0 { 60u64 } else { 30u64 };
    let frame_num = (clamped * safe_fps).round() as u64;
    format_df_frames(frame_num, nominal)
}

fn format_ndf_frames(total_frames: u64, nominal: u64) -> String {
    let f = total_frames % nominal;
    let total_secs = total_frames / nominal;
    let s = total_secs % 60;
    let min = (total_secs / 60) % 60;
    let h = (total_secs / 3600) % 24;
    format!("{h:02}:{min:02}:{s:02}:{f:02}")
}

fn format_df_frames(mut frame_num: u64, nominal: u64) -> String {
    let drop_frames = if nominal == 60 { 4u64 } else { 2u64 };
    let frames_per_min = nominal * 60 - drop_frames;
    let frames_per_10min = nominal * 600 - drop_frames * 9;
    let d = frame_num / frames_per_10min;
    let m = frame_num % frames_per_10min;
    if m >= drop_frames {
        frame_num += drop_frames * 9 * d + drop_frames * ((m - drop_frames) / frames_per_min);
    } else {
        frame_num += drop_frames * 9 * d;
    }
    let f = frame_num % nominal;
    let s = (frame_num / nominal) % 60;
    let min = (frame_num / (nominal * 60)) % 60;
    let h = (frame_num / (nominal * 3600)) % 24;
    format!("{h:02}:{min:02}:{s:02};{f:02}")
}

pub(crate) fn sanitize_edl_label(label: &str) -> String {
    label
        .replace(['\r', '\n'], " ")
        .replace('|', "/")
        .trim()
        .to_string()
}

/// Returns a non-overwriting `.cuts.edl` sidecar path beside `media_output`.
pub fn non_overwriting_cuts_edl_path(media_output: &std::path::Path) -> std::path::PathBuf {
    let stem = media_output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let dir = media_output.parent().unwrap_or_else(|| std::path::Path::new("."));
    let primary = dir.join(format!("{stem}.cuts.edl"));
    if !primary.exists() {
        return primary;
    }
    for n in 2..=999u32 {
        let candidate = dir.join(format!("{stem}_{n}.cuts.edl"));
        if !candidate.exists() {
            return candidate;
        }
    }
    primary
}

fn render_edl(markers: &[ExportMarkerRecord], title: &str, fps: f64) -> String {
    let safe_fps = if fps.is_finite() && fps > 0.0 { fps } else { 25.0 };
    let drop = is_drop_frame_rate(safe_fps);
    let nominal = if drop {
        if safe_fps > 45.0 { 60u64 } else { 30u64 }
    } else {
        safe_fps.round().max(1.0) as u64
    };
    let fcm = if drop { "DROP FRAME" } else { "NON-DROP FRAME" };
    let safe_title = sanitize_edl_label(title);
    let mut out = format!("TITLE: {safe_title}\r\nFCM: {fcm}\r\n\r\n");

    // Coalesce markers landing on the exact same timeline frame (Swift StitchMarkerExport parity)
    let mut coalesced: Vec<ExportMarkerRecord> = Vec::with_capacity(markers.len());
    for m in markers {
        let m_frame = (m.start_secs * safe_fps).round() as u64;
        if let Some(prev) = coalesced.last_mut() {
            let p_frame = (prev.start_secs * safe_fps).round() as u64;
            if p_frame == m_frame {
                if !m.label.trim().is_empty() && !prev.label.contains(m.label.trim()) {
                    prev.label = format!("{} / {}", prev.label, m.label.trim());
                }
                prev.is_manual = prev.is_manual || m.is_manual;
                prev.duration_secs = prev.duration_secs.max(m.duration_secs);
                continue;
            }
        }
        coalesced.push(m.clone());
    }

    for (idx, m) in coalesced.iter().take(999).enumerate() {
        let rec_in_frames = (m.start_secs.max(0.0) * safe_fps).round() as u64;
        let span_frames = ((m.duration_secs.max(0.0) * safe_fps).round() as u64).max(1);
        let rec_out_frames = rec_in_frames + span_frames;
        let rec_in = if drop {
            format_df_frames(rec_in_frames, nominal)
        } else {
            format_ndf_frames(rec_in_frames, nominal)
        };
        let rec_out = if drop {
            format_df_frames(rec_out_frames, nominal)
        } else {
            format_ndf_frames(rec_out_frames, nominal)
        };
        let src_in = m
            .source_timecode
            .clone()
            .unwrap_or_else(|| if drop { "00:00:00;00".into() } else { "00:00:00:00".into() });
        // Compute src_out from the exact same `span_frames` count so `src_dur == rec_dur` by construction.
        let exact_span_secs = (span_frames as f64) / safe_fps;
        let src_out = crate::metadata_edit::offset_timecode_by_seconds(&src_in, exact_span_secs, safe_fps)
            .unwrap_or_else(|| {
                if drop {
                    format_df_frames(span_frames, nominal)
                } else {
                    format_ndf_frames(span_frames, nominal)
                }
            });
        let color = resolve_edl_color(m.color.as_deref(), m.is_manual);
        let safe_label = sanitize_edl_label(&m.label);
        out.push_str(&format!(
            "{:03}  001      V     C        {src_in} {src_out} {rec_in} {rec_out}\r\n",
            idx + 1
        ));
        out.push_str(&format!(
            "* FROM CLIP NAME: {safe_label}\r\n |C:{color} |M:{safe_label} |D:1\r\n\r\n"
        ));
    }
    out
}

fn resolve_edl_color(color: Option<&str>, is_manual: bool) -> &'static str {
    match color.map(|c| c.trim().to_ascii_lowercase()).as_deref() {
        Some("red") => "ResolveColorRed",
        Some("green") => "ResolveColorGreen",
        Some("yellow") | Some("amber") => "ResolveColorYellow",
        Some("magenta") | Some("purple") | Some("pink") => "ResolveColorFuchsia",
        Some("cyan") => "ResolveColorCyan",
        Some("blue") => "ResolveColorBlue",
        _ if is_manual => "ResolveColorBlue",
        _ => "ResolveColorGreen",
    }
}

fn resolve_csv_color(color: Option<&str>, is_manual: bool) -> &'static str {
    match color.map(|c| c.trim().to_ascii_lowercase()).as_deref() {
        Some("red") => "Red",
        Some("green") => "Green",
        Some("yellow") | Some("amber") => "Yellow",
        Some("magenta") | Some("purple") | Some("pink") => "Fuchsia",
        Some("cyan") => "Cyan",
        Some("blue") => "Blue",
        _ if is_manual => "Blue",
        _ => "Green",
    }
}

fn render_resolve_csv(markers: &[ExportMarkerRecord], fps: f64) -> String {
    let mut out = String::from(
        "#,Record In,Record Out,Duration,Color,Name,Notes,Source Timecode\n",
    );
    for (idx, m) in markers.iter().enumerate() {
        let tc_in = format_timecode(m.start_secs, fps);
        let tc_out = format_timecode(m.start_secs + m.duration_secs, fps);
        let color = resolve_csv_color(m.color.as_deref(), m.is_manual);
        let note = if m.is_manual { "Marker" } else { "Clip Cut" };
        let src = m.source_timecode.as_deref().unwrap_or("");
        out.push_str(&format!(
            "{},{},{},{:.3},{},{},{},{}\n",
            idx + 1,
            tc_in,
            tc_out,
            m.duration_secs,
            color,
            csv_escape(&m.label),
            note,
            src
        ));
    }
    out
}

fn fcpxml_frame_fraction(fps: f64) -> (u64, u64) {
    if (fps - 23.976).abs() < 0.02 {
        (1001, 24000)
    } else if (fps - 29.97).abs() < 0.02 {
        (1001, 30000)
    } else if (fps - 59.94).abs() < 0.04 {
        (1001, 60000)
    } else {
        (1, fps.round().max(1.0) as u64)
    }
}

fn render_fcpxml(markers: &[ExportMarkerRecord], title: &str, fps: f64, total_dur: f64) -> String {
    let (fd_num, fd_den) = fcpxml_frame_fraction(fps);
    let total_frames = (total_dur * fps).round().max(1.0) as u64;
    let total_num = total_frames * fd_num;
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10">
  <resources>
    <format id="r1" frameDuration="{fd_num}/{fd_den}s"/>
  </resources>
  <library>
    <event name="{title}">
      <project name="{title}">
        <sequence format="r1" duration="{total_num}/{fd_den}s">
          <spine>
            <gap name="{title}" offset="0s" duration="{total_num}/{fd_den}s">
"#,
        title = xml_escape(title),
    );
    for m in markers {
        let start_f = (m.start_secs * fps).round().max(0.0) as u64;
        let start_num = start_f * fd_num;
        out.push_str(&format!(
            "              <marker start=\"{start_num}/{fd_den}s\" duration=\"{fd_num}/{fd_den}s\" value=\"{}\"/>\n",
            xml_escape(&m.label)
        ));
    }
    out.push_str(
        r#"            </gap>
          </spine>
        </sequence>
      </project>
    </event>
  </library>
</fcpxml>
"#,
    );
    out
}

fn ffmetadata_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    for ch in raw.chars() {
        match ch {
            '\\' | '=' | ';' | '#' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

pub fn render_ffmetadata(markers: &[ExportMarkerRecord], title: &str, total_dur: f64) -> String {
    let mut out = format!(";FFMETADATA1\ntitle={}\n\n", ffmetadata_escape(title));
    for (idx, m) in markers.iter().enumerate() {
        let start_ms = (m.start_secs * 1000.0).round().max(0.0) as u64;
        let end_secs = if m.duration_secs > 0.001 {
            m.start_secs + m.duration_secs
        } else if let Some(next) = markers.get(idx + 1) {
            next.start_secs.max(m.start_secs + 0.001)
        } else {
            total_dur.max(m.start_secs + 0.001)
        };
        let end_ms = (end_secs * 1000.0).round().max(start_ms as f64 + 1.0) as u64;
        out.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={start_ms}\nEND={end_ms}\ntitle={}\n\n",
            ffmetadata_escape(&m.label)
        ));
    }
    out
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

use crate::xml_escape;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::TrimPlan;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn sample_clips() -> Vec<MergeClip> {
        vec![
            MergeClip {
                id: Uuid::new_v4(),
                path: PathBuf::from("/media/scene1.mov"),
                trim: TrimPlan::default(),
                source_duration: Some(10.0),
                has_video: true,
                has_audio: true,
                dimensions: Some((1920, 1080)),
                video_codec: Some("h264".into()),
                pixel_format: Some("yuv420p".into()),
                fps: Some(25.0),
                audio_codec: Some("aac".into()),
                audio_sample_rate: Some(48000),
                audio_channels: Some(2),
                start_timecode: Some("01:00:00:00".into()),
                pixel_aspect_ratio: None,
            },
            MergeClip {
                id: Uuid::new_v4(),
                path: PathBuf::from("/media/scene2.mov"),
                trim: TrimPlan::default(),
                source_duration: Some(8.0),
                has_video: true,
                has_audio: true,
                dimensions: Some((1920, 1080)),
                video_codec: Some("h264".into()),
                pixel_format: Some("yuv420p".into()),
                fps: Some(25.0),
                audio_codec: Some("aac".into()),
                audio_sample_rate: Some(48000),
                audio_channels: Some(2),
                start_timecode: Some("01:00:10:00".into()),
                pixel_aspect_ratio: None,
            },
        ]
    }

    #[test]
    fn exports_all_four_marker_formats() {
        let clips = sample_clips();
        let markers = vec![TimelineMarker::new(5.0, "Note 1")];

        let edl = export_timeline_markers(
            &clips,
            &markers,
            MergeTransition::Cut,
            "EDIT_01",
            25.0,
            MarkerExportFormat::Cmx3600Edl,
        );
        assert!(edl.contains("TITLE: EDIT_01"));
        assert!(edl.contains("scene1.mov"));
        assert!(edl.contains("Note 1"));

        let csv = export_timeline_markers(
            &clips,
            &markers,
            MergeTransition::Cut,
            "EDIT_01",
            25.0,
            MarkerExportFormat::ResolveCsv,
        );
        assert!(csv.contains("Record In,Record Out"));
        assert!(csv.contains("01:00:00:00"));

        let fcpxml = export_timeline_markers(
            &clips,
            &markers,
            MergeTransition::Cut,
            "EDIT_01",
            25.0,
            MarkerExportFormat::Fcpxml,
        );
        assert!(fcpxml.contains("<fcpxml version=\"1.10\">"));
        assert!(fcpxml.contains("value=\"Note 1\""));

        let ffmeta = export_timeline_markers(
            &clips,
            &markers,
            MergeTransition::Cut,
            "EDIT_01",
            25.0,
            MarkerExportFormat::FfmpegChapters,
        );
        assert!(ffmeta.contains(";FFMETADATA1"));
        assert!(ffmeta.contains("START=10000"));
    }

    #[test]
    fn edl_uses_drop_frame_coalescing_crlf_and_ffmetadata_escaping() {
        let clips = sample_clips();
        // Two markers on the exact same frame coalesce into one event
        let markers = vec![
            TimelineMarker::new(60.0, "Scene=1; #A\\B"),
            TimelineMarker::new(60.0, "Second Note"),
        ];
        let edl = export_timeline_markers(
            &clips,
            &markers,
            MergeTransition::Cut,
            "DF_TEST",
            29.97,
            MarkerExportFormat::Cmx3600Edl,
        );
        assert!(edl.contains("FCM: DROP FRAME\r\n"));
        assert!(edl.contains("Scene=1; #A\\B / Second Note"));
        // SMPTE 29.97 drop-frame boundary: frame 1799 is 00:00:59;29 and frame 1800 skips ;00/;01 -> 00:01:00;02
        assert_eq!(format_edl_timecode(1799.0 / 29.97, 29.97), "00:00:59;29");
        assert_eq!(format_edl_timecode(1800.0 / 29.97, 29.97), "00:01:00;02");

        let ffmeta = export_timeline_markers(
            &clips,
            &markers,
            MergeTransition::Cut,
            "Title=With;Chars#1",
            25.0,
            MarkerExportFormat::FfmpegChapters,
        );
        assert!(ffmeta.contains(r"title=Title\=With\;Chars\#1"));
        assert!(ffmeta.contains(r"title=Scene\=1\; \#A\\B"));
    }

    #[test]
    fn edl_computes_source_out_from_source_timecode_and_fcpxml_uses_ntsc_fraction() {
        let mut clips = sample_clips();
        clips[0].start_timecode = Some("01:00:00:00".into());
        let edl = export_timeline_markers(
            &clips,
            &[],
            MergeTransition::Cut,
            "SRC_OUT_TEST",
            25.0,
            MarkerExportFormat::Cmx3600Edl,
        );
        assert!(
            edl.contains("01:00:00:00 01:00:10:00 00:00:00:00 00:00:10:00"),
            "Expected src_out = src_in + clip_duration, got:\n{edl}"
        );

        let fcpxml = export_timeline_markers(
            &clips,
            &[],
            MergeTransition::Crossfade05s,
            "NTSC_TEST",
            29.97,
            MarkerExportFormat::Fcpxml,
        );
        assert!(fcpxml.contains(r#"frameDuration="1001/30000s""#));

        // 23.976 fps EDL src_out must advance forward past 01:00:00:00 (not jump backwards)
        let edl_23976 = export_timeline_markers(
            &clips,
            &[],
            MergeTransition::Cut,
            "NTSC_23976",
            23.976,
            MarkerExportFormat::Cmx3600Edl,
        );
        assert!(
            edl_23976.contains("01:00:00:00 01:00:10:00 00:00:00:00 00:00:10:00"),
            "Expected 23.976fps src and rec durations to match frame-for-frame, got:\n{edl_23976}"
        );

        // Pipe / newline characters in marker labels must be sanitized in EDL comments
        let dirty_marker = TimelineMarker::new(1.0, "Note | with | pipes\nand newline");
        let dirty_edl = export_timeline_markers(
            &clips,
            &[dirty_marker],
            MergeTransition::Cut,
            "DIRTY | TITLE\nLINE2",
            25.0,
            MarkerExportFormat::Cmx3600Edl,
        );
        assert!(dirty_edl.contains("|M:Note / with / pipes and newline |D:1"));
    }

    #[test]
    fn edl_treats_30fps_and_60fps_as_non_drop_frame() {
        let clips = sample_clips();
        for fps in [30.0, 60.0] {
            let edl = export_timeline_markers(
                &clips,
                &[],
                MergeTransition::Cut,
                "INT_FPS",
                fps,
                MarkerExportFormat::Cmx3600Edl,
            );
            assert!(
                edl.contains("FCM: NON-DROP FRAME\r\n"),
                "expected NON-DROP FRAME for {fps}fps, got:\n{edl}"
            );
            assert_eq!(format_edl_timecode(60.0, fps), "00:01:00:00");
        }
        assert_eq!(format_edl_timecode(3600.0 / 59.94, 59.94), "00:01:00;04");
    }
}

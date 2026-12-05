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
        });
        cursor += dur;
        if idx + 1 < clips.len() && crossfade > 0.0 {
            cursor = (cursor - crossfade).max(0.0);
        }
    }

    for marker in markers {
        records.push(ExportMarkerRecord {
            label: marker.label.clone(),
            start_secs: marker.sequence_time,
            duration_secs: 0.0,
            source_timecode: None,
            is_manual: true,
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
    let total_dur = StitchingTimeline::total_duration(clips);

    match format {
        MarkerExportFormat::Cmx3600Edl => render_edl(&records, title, rate),
        MarkerExportFormat::ResolveCsv => render_resolve_csv(&records, rate),
        MarkerExportFormat::Fcpxml => render_fcpxml(&records, title, rate, total_dur),
        MarkerExportFormat::FfmpegChapters => render_ffmetadata(&records, title, total_dur),
    }
}

fn render_edl(markers: &[ExportMarkerRecord], title: &str, fps: f64) -> String {
    let mut out = format!("TITLE: {}\nFCM: NON-DROP FRAME\n\n", title.trim());
    let frame_step = 1.0 / fps.max(1.0);
    for (idx, m) in markers.iter().enumerate() {
        let rec_in = format_timecode(m.start_secs, fps);
        let rec_out = format_timecode(
            m.start_secs + m.duration_secs.max(frame_step),
            fps,
        );
        let src_in = m
            .source_timecode
            .clone()
            .unwrap_or_else(|| "00:00:00:00".into());
        let color = if m.is_manual {
            "ResolveColorBlue"
        } else {
            "ResolveColorGreen"
        };
        out.push_str(&format!(
            "{:03}  001      V     C        {src_in} {rec_out} {rec_in} {rec_out}\n",
            idx + 1
        ));
        out.push_str(&format!(
            "* FROM CLIP NAME: {}\n |C:{color} |M:{} |D:1\n\n",
            m.label, m.label
        ));
    }
    out
}

fn render_resolve_csv(markers: &[ExportMarkerRecord], fps: f64) -> String {
    let mut out = String::from(
        "#,Record In,Record Out,Duration,Color,Name,Notes,Source Timecode\n",
    );
    for (idx, m) in markers.iter().enumerate() {
        let tc_in = format_timecode(m.start_secs, fps);
        let tc_out = format_timecode(m.start_secs + m.duration_secs, fps);
        let color = if m.is_manual { "Blue" } else { "Green" };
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

fn render_fcpxml(markers: &[ExportMarkerRecord], title: &str, fps: f64, total_dur: f64) -> String {
    let fps_int = fps.round().max(1.0) as u64;
    let total_frames = (total_dur * fps).round().max(1.0) as u64;
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10">
  <resources>
    <format id="r1" frameDuration="1/{fps_int}s"/>
  </resources>
  <library>
    <event name="{title}">
      <project name="{title}">
        <sequence format="r1" duration="{total_frames}/{fps_int}s">
          <spine>
            <gap name="{title}" offset="0s" duration="{total_frames}/{fps_int}s">
"#,
        title = xml_escape(title),
    );
    for m in markers {
        let start_f = (m.start_secs * fps).round().max(0.0) as u64;
        out.push_str(&format!(
            "              <marker start=\"{start_f}/{fps_int}s\" duration=\"1/{fps_int}s\" value=\"{}\"/>\n",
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

fn render_ffmetadata(markers: &[ExportMarkerRecord], title: &str, total_dur: f64) -> String {
    let mut out = format!(";FFMETADATA1\ntitle={}\n\n", title.replace('\n', " "));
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
            m.label.replace('\n', " ")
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

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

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
}

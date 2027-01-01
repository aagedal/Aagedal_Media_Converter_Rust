//! Direct NLE timeline project exporters for DaVinci Resolve (`.drp`), Adobe Premiere Pro
//! (`.prproj`), and Final Cut Pro (`.fcpxml`).
//!
//! Writer implementations in `core`, `fcpxml`, `premiere`, and `resolve` are adapted from
//! `aagedal-nle-project-converter` (GPL-3.0-or-later).

#[allow(dead_code, unused_imports, clippy::all)]
mod core;
#[allow(dead_code, unused_imports, clippy::all)]
mod fcpxml;
#[allow(dead_code, unused_imports, clippy::all)]
mod premiere;
#[allow(dead_code, unused_imports, clippy::all)]
mod resolve;

use crate::core::{
    AlphaMode, Clip, ClipSourceKind, ColorConfig, ConversionOptions, DataLevels, Marker,
    MarkerScope, MediaAsset, MediaKind, NleFormat, Project, ProjectBin, Rational, Sequence,
    SequenceKind, Track, TrackKind, Transition, timecode_to_frames,
};
use amc_core::{MergeClip, MergeTransition, TimelineMarker};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use thiserror::Error;

/// Supported native NLE project export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NleExportFormat {
    DaVinciResolveDrp,
    PremiereProPrproj,
    FinalCutProXml,
}

impl NleExportFormat {
    pub const ALL: &'static [Self] = &[
        Self::DaVinciResolveDrp,
        Self::PremiereProPrproj,
        Self::FinalCutProXml,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::DaVinciResolveDrp => "DaVinci Resolve Project (.drp)",
            Self::PremiereProPrproj => "Adobe Premiere Pro Project (.prproj)",
            Self::FinalCutProXml => "Final Cut Pro XML (.fcpxml)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::DaVinciResolveDrp => "DRP",
            Self::PremiereProPrproj => "PRPROJ",
            Self::FinalCutProXml => "FCPXML",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::DaVinciResolveDrp => "drp",
            Self::PremiereProPrproj => "prproj",
            Self::FinalCutProXml => "fcpxml",
        }
    }

    fn to_core_format(self) -> NleFormat {
        match self {
            Self::DaVinciResolveDrp => NleFormat::DaVinciResolve,
            Self::PremiereProPrproj => NleFormat::PremierePro,
            Self::FinalCutProXml => NleFormat::FinalCutPro,
        }
    }
}

/// Inputs describing an AMC timeline to export as a native NLE project.
pub struct NleTimelineInput<'a> {
    pub title: &'a str,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub clips: &'a [MergeClip],
    pub markers: &'a [TimelineMarker],
    pub transition: MergeTransition,
}

/// Summary returned after writing an NLE timeline project file.
#[derive(Debug, Clone)]
pub struct NleExportReport {
    pub format: NleExportFormat,
    pub video_clips: usize,
    pub audio_clips: usize,
    pub markers: usize,
}

#[derive(Debug, Error)]
pub enum NleExportError {
    #[error("{0}")]
    Write(String),
}

fn normalize_marker_color(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "red" => "Red".into(),
        "green" => "Green".into(),
        "yellow" | "amber" => "Yellow".into(),
        "orange" => "Orange".into(),
        "magenta" | "purple" | "pink" | "fuchsia" => "Purple".into(),
        "cyan" => "Cyan".into(),
        "blue" | "" => "Blue".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "Blue".into(),
            }
        }
    }
}

fn build_nle_project(input: &NleTimelineInput<'_>) -> Project {
    let title = if input.title.trim().is_empty() {
        "Merged Timeline"
    } else {
        input.title.trim()
    };
    let safe_fps = if input.fps.is_finite() && input.fps > 0.0 {
        input.fps
    } else {
        input
            .clips
            .first()
            .and_then(|c| c.fps)
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(25.0)
    };
    let seq_fps = Rational::from_fps_approx(safe_fps);
    let seq_fps_f64 = seq_fps.as_f64().max(1.0);
    let (seq_w, seq_h) = (
        input.width.max(2),
        input.height.max(2),
    );

    let mut media_assets: Vec<MediaAsset> = Vec::new();
    let mut asset_id_by_path: HashMap<String, String> = HashMap::new();
    let mut bin_media_paths: Vec<String> = Vec::new();

    for clip in input.clips {
        let path_str = clip.path.to_string_lossy().into_owned();
        if asset_id_by_path.contains_key(&path_str) {
            continue;
        }
        let asset_id = format!("m{}", media_assets.len() + 1);
        let src_fps = Rational::from_fps_approx(
            clip.fps
                .filter(|f| f.is_finite() && *f > 0.0)
                .unwrap_or(safe_fps),
        );
        let src_fps_f64 = src_fps.as_f64().max(1.0);
        let src_dur_secs = clip
            .source_duration
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or_else(|| clip.effective_duration().max(1.0 / src_fps_f64));
        let duration_frames = (src_dur_secs * src_fps_f64).round().max(1.0) as i64;
        let (source_tc_string, source_tc_frame) = clip
            .start_timecode
            .as_deref()
            .map(str::trim)
            .filter(|tc| !tc.is_empty())
            .and_then(|tc| timecode_to_frames(tc, src_fps).map(|f| (tc.to_string(), f)))
            .unwrap_or_else(|| ("00:00:00:00".to_string(), 0));
        let (w, h) = clip.dimensions.unwrap_or((seq_w, seq_h));
        let media_kind = if clip.has_video {
            MediaKind::Video
        } else if clip.has_audio {
            MediaKind::Audio
        } else {
            MediaKind::Video
        };
        let audio_channels = if clip.has_audio {
            clip.audio_channels.unwrap_or(2).max(1)
        } else {
            0
        };
        media_assets.push(MediaAsset {
            id: asset_id.clone(),
            name: clip.file_name(),
            path: path_str.clone(),
            proxy_path: None,
            audio_track_mappings: Vec::new(),
            media_kind,
            width: w.max(2),
            height: h.max(2),
            frame_rate: src_fps,
            duration_frames,
            source_tc_frame,
            source_tc_string,
            audio_channels,
            audio_sample_rate: clip.audio_sample_rate.unwrap_or(48_000),
            color_space: None,
            video_codec: clip.video_codec.clone(),
            audio_codec: clip.audio_codec.clone(),
            alpha_mode: AlphaMode::Default,
            data_levels: DataLevels::Auto,
            pixel_aspect_ratio: None,
            rotation_deg: None,
            metadata: BTreeMap::new(),
            custom_metadata: BTreeMap::new(),
        });
        bin_media_paths.push(path_str.clone());
        asset_id_by_path.insert(path_str, asset_id);
    }

    let mut video_clips: Vec<Clip> = Vec::new();
    let mut audio_clips: Vec<Clip> = Vec::new();
    let mut video_transitions: Vec<Transition> = Vec::new();
    let mut audio_transitions: Vec<Transition> = Vec::new();

    let crossfade_frames = (input.transition.duration_secs() * seq_fps_f64).round() as i64;
    let mut cursor_frames: i64 = 0;
    let mut prev_clip_dur: Option<i64> = None;
    let mut prev_had_video = false;
    let mut prev_had_audio = false;
    let mut audio_track_channels: u32 = 2;

    for (idx, clip) in input.clips.iter().enumerate() {
        let path_str = clip.path.to_string_lossy().into_owned();
        let asset_id = asset_id_by_path
            .get(&path_str)
            .cloned()
            .unwrap_or_else(|| format!("m{}", idx + 1));
        let src_fps = Rational::from_fps_approx(
            clip.fps
                .filter(|f| f.is_finite() && *f > 0.0)
                .unwrap_or(safe_fps),
        );
        let src_fps_f64 = src_fps.as_f64().max(1.0);
        let src_in_secs = clip.trim.start.unwrap_or(0.0).max(0.0);
        let eff_dur_secs = clip.effective_duration().max(1.0 / seq_fps_f64);
        let dur_frames = (eff_dur_secs * seq_fps_f64).round().max(1.0) as i64;
        let src_in_frame = (src_in_secs * src_fps_f64).round().max(0.0) as i64;
        let src_dur_frames = (eff_dur_secs * src_fps_f64).round().max(1.0) as i64;
        let src_out_frame = src_in_frame + src_dur_frames;
        let (w, h) = clip.dimensions.unwrap_or((seq_w, seq_h));

        let start_frame = cursor_frames;
        let end_frame = start_frame + dur_frames;

        let link_group_id = (clip.has_video && clip.has_audio).then(|| format!("link-{}", idx + 1));

        if clip.has_video {
            video_clips.push(Clip {
                id: format!("v{}", idx + 1),
                name: clip.file_name(),
                media_id: asset_id.clone(),
                media_path: path_str.clone(),
                media_kind: MediaKind::Video,
                source_kind: ClipSourceKind::Media,
                start_frame,
                end_frame,
                source_in_frame: src_in_frame,
                source_out_frame: src_out_frame,
                source_fps: src_fps,
                source_width: w.max(2),
                source_height: h.max(2),
                link_group_id: link_group_id.clone(),
                ..Default::default()
            });
        }

        if clip.has_audio {
            if let Some(ch) = clip.audio_channels.filter(|&c| c > 0) {
                audio_track_channels = audio_track_channels.max(ch);
            }
            audio_clips.push(Clip {
                id: format!("a{}", idx + 1),
                name: clip.file_name(),
                media_id: asset_id,
                media_path: path_str,
                media_kind: MediaKind::Audio,
                source_kind: ClipSourceKind::Media,
                start_frame,
                end_frame,
                source_in_frame: src_in_frame,
                source_out_frame: src_out_frame,
                source_fps: src_fps,
                source_width: w.max(2),
                source_height: h.max(2),
                audio_channel: 0,
                link_group_id,
                ..Default::default()
            });
        }

        if let Some(prev_dur) = prev_clip_dur
            && crossfade_frames >= 2
        {
            let max_tr = (prev_dur - 1).min(dur_frames - 1);
            let tr_len = crossfade_frames.min(max_tr);
            if tr_len >= 2 {
                let half = tr_len / 2;
                let tr_start = (start_frame - half).max(0);
                let tr_end = tr_start + tr_len;
                if prev_had_video && clip.has_video {
                    video_transitions.push(Transition {
                        name: "Cross Dissolve".into(),
                        effect_id: "AE.ADBE Cross Dissolve".into(),
                        start_frame: tr_start,
                        end_frame: tr_end,
                        alignment: "center".into(),
                    });
                }
                if prev_had_audio && clip.has_audio {
                    audio_transitions.push(Transition {
                        name: "Constant Power".into(),
                        effect_id: "Constant Power".into(),
                        start_frame: tr_start,
                        end_frame: tr_end,
                        alignment: "center".into(),
                    });
                }
            }
        }

        cursor_frames = end_frame;
        prev_clip_dur = Some(dur_frames);
        prev_had_video = clip.has_video;
        prev_had_audio = clip.has_audio;
    }

    let markers: Vec<Marker> = input
        .markers
        .iter()
        .map(|m| Marker {
            frame: (m.sequence_time.max(0.0) * seq_fps_f64).round() as i64,
            duration_frames: 0,
            name: m.label.clone(),
            comment: String::new(),
            color: normalize_marker_color(&m.color),
            scope: MarkerScope::Sequence,
        })
        .collect();

    let max_marker_frame = markers.iter().map(|m| m.frame).max().unwrap_or(0);
    let duration_frames = cursor_frames.max(max_marker_frame + 1).max(1);

    let video_tracks = vec![Track {
        index: 1,
        kind: TrackKind::Video,
        name: "V1".into(),
        enabled: true,
        locked: false,
        muted: false,
        solo: false,
        audio_channels: 0,
        output_bus_id: None,
        extra_output_bus_ids: Vec::new(),
        send_bus_ids: Vec::new(),
        clips: video_clips,
        transitions: video_transitions,
        markers: Vec::new(),
    }];

    let audio_tracks = if !audio_clips.is_empty() {
        vec![Track {
            index: 1,
            kind: TrackKind::Audio,
            name: "A1".into(),
            enabled: true,
            locked: false,
            muted: false,
            solo: false,
            audio_channels: audio_track_channels.clamp(1, 8),
            output_bus_id: None,
            extra_output_bus_ids: Vec::new(),
            send_bus_ids: Vec::new(),
            clips: audio_clips,
            transitions: audio_transitions,
            markers: Vec::new(),
        }]
    } else {
        Vec::new()
    };

    let seq_id = "seq-1".to_string();
    let sequence = Sequence {
        id: seq_id.clone(),
        name: title.to_string(),
        kind: SequenceKind::Timeline,
        width: seq_w,
        height: seq_h,
        frame_rate: seq_fps,
        duration_frames,
        start_tc_frame: 0,
        mark_in: None,
        mark_out: None,
        video_tracks,
        audio_tracks,
        audio_buses: Vec::new(),
        subtitle_tracks: Vec::new(),
        markers,
        metadata: BTreeMap::new(),
    };

    let bins = if bin_media_paths.is_empty() {
        Vec::new()
    } else {
        vec![ProjectBin {
            id: "bin-media".into(),
            name: "Media".into(),
            parent_id: None,
            media_paths: bin_media_paths,
            sequence_ids: vec![seq_id],
            custom_metadata: BTreeMap::new(),
        }]
    };

    Project {
        name: title.to_string(),
        source_format: NleFormat::Edl,
        source_path: None,
        color_config: ColorConfig {
            working_space: Some("Rec. 709".into()),
            output_space: Some("Rec. 709".into()),
        },
        scale_to_frame_size: true,
        bins,
        media_assets,
        sequences: vec![sequence],
        metadata: BTreeMap::new(),
        custom_metadata_schema: BTreeMap::new(),
    }
}

/// Writes an AMC timeline directly as a native DaVinci Resolve `.drp`, Adobe Premiere Pro
/// `.prproj`, or Final Cut Pro `.fcpxml` project file.
pub fn export_nle_timeline(
    input: &NleTimelineInput<'_>,
    format: NleExportFormat,
    output_path: &Path,
) -> Result<NleExportReport, NleExportError> {
    let project = build_nle_project(input);
    let options = ConversionOptions {
        target_format: format.to_core_format(),
        project_name: Some(project.name.clone()),
        include_bins: true,
        include_unused_media: true,
        include_markers: true,
        include_clip_colors: false,
        include_lumetri_grades: false,
        inject_effect_review_markers: false,
        flatten_nested_and_multicam: false,
        ..Default::default()
    };

    let report = match format {
        NleExportFormat::DaVinciResolveDrp => {
            resolve::write_drp_file(&project, output_path, &options)
        }
        NleExportFormat::PremiereProPrproj => {
            premiere::write_prproj_file(&project, output_path, &options)
        }
        NleExportFormat::FinalCutProXml => {
            fcpxml::write_fcpxml_file(&project, output_path, &options)
        }
    }
    .map_err(|e| NleExportError::Write(e.to_string()))?;

    Ok(NleExportReport {
        format,
        video_clips: report.video_clips_converted,
        audio_clips: report.audio_clips_converted,
        markers: report.markers_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use amc_core::TrimPlan;
    use flate2::read::GzDecoder;
    use std::io::Read;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn sample_clips() -> Vec<MergeClip> {
        vec![
            MergeClip {
                id: Uuid::new_v4(),
                path: PathBuf::from("/Media/A001_Interview.mov"),
                trim: TrimPlan {
                    start: Some(2.0),
                    end: Some(12.0),
                },
                source_duration: Some(30.0),
                has_video: true,
                has_audio: true,
                dimensions: Some((3840, 2160)),
                video_codec: Some("prores".into()),
                pixel_format: Some("yuv422p10le".into()),
                fps: Some(25.0),
                audio_codec: Some("pcm_s24le".into()),
                audio_sample_rate: Some(48_000),
                audio_channels: Some(2),
                start_timecode: Some("01:00:00:00".into()),
                pixel_aspect_ratio: None,
            },
            MergeClip {
                id: Uuid::new_v4(),
                path: PathBuf::from("/Media/B002_Broll.mp4"),
                trim: TrimPlan::default(),
                source_duration: Some(8.0),
                has_video: true,
                has_audio: true,
                dimensions: Some((1920, 1080)),
                video_codec: Some("h264".into()),
                pixel_format: Some("yuv420p".into()),
                fps: Some(25.0),
                audio_codec: Some("aac".into()),
                audio_sample_rate: Some(48_000),
                audio_channels: Some(2),
                start_timecode: Some("10:00:00:00".into()),
                pixel_aspect_ratio: None,
            },
        ]
    }

    #[test]
    fn exports_drp_prproj_and_fcpxml_with_clips_transitions_and_markers() {
        let clips = sample_clips();
        let mut marker = TimelineMarker::new(5.0, "Sound Bite");
        marker.color = "Yellow".into();
        let markers = vec![marker];
        let input = NleTimelineInput {
            title: "Episode 01 Assembly",
            fps: 25.0,
            width: 1920,
            height: 1080,
            clips: &clips,
            markers: &markers,
            transition: MergeTransition::Crossfade10s,
        };

        let dir = tempfile::tempdir().expect("tempdir");

        // 1. DaVinci Resolve (.drp) — valid ZIP archive with project & timeline XML
        let drp_path = dir.path().join("assembly.drp");
        let drp_rep = export_nle_timeline(&input, NleExportFormat::DaVinciResolveDrp, &drp_path)
            .expect("export .drp");
        assert_eq!(drp_rep.video_clips, 2);
        assert_eq!(drp_rep.audio_clips, 2);
        assert_eq!(drp_rep.markers, 1);
        let drp_file = std::fs::File::open(&drp_path).expect("open drp");
        let mut zip = zip::ZipArchive::new(drp_file).expect("valid drp zip");
        let mut pool_xml_all = String::new();
        let mut seq_xml_all = String::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).expect("zip entry");
            let name = entry.name().expect("zip entry name").into_owned();
            if name.starts_with("MediaPool/") && name.ends_with("/MpFolder.xml") {
                let mut xml = String::new();
                entry.read_to_string(&mut xml).expect("read pool xml");
                pool_xml_all.push_str(&xml);
            } else if name.starts_with("SeqContainer/") && name.ends_with(".xml") {
                let mut xml = String::new();
                entry.read_to_string(&mut xml).expect("read seq xml");
                seq_xml_all.push_str(&xml);
            }
        }
        assert!(pool_xml_all.contains("A001_Interview.mov"));
        assert!(pool_xml_all.contains("B002_Broll.mp4"));
        assert!(pool_xml_all.contains("Episode 01 Assembly"));
        assert!(seq_xml_all.contains("A001_Interview.mov"));
        assert!(seq_xml_all.contains("B002_Broll.mp4"));

        // 2. Adobe Premiere Pro (.prproj) — valid gzipped XML referencing both clips & dissolve
        let pr_path = dir.path().join("assembly.prproj");
        let pr_rep = export_nle_timeline(&input, NleExportFormat::PremiereProPrproj, &pr_path)
            .expect("export .prproj");
        assert_eq!(pr_rep.video_clips, 2);
        assert_eq!(pr_rep.audio_clips, 2);
        let pr_bytes = std::fs::read(&pr_path).expect("read prproj");
        let mut gz = GzDecoder::new(&pr_bytes[..]);
        let mut pr_xml = String::new();
        gz.read_to_string(&mut pr_xml).expect("gunzip prproj");
        assert!(pr_xml.contains("<PremiereData"));
        assert!(pr_xml.contains("A001_Interview.mov"));
        assert!(pr_xml.contains("B002_Broll.mp4"));
        assert!(pr_xml.contains("Cross Dissolve"));
        assert!(pr_xml.contains("Sound Bite"));

        // 3. Final Cut Pro XML (.fcpxml) — media-referencing FCPXML 1.11 with assets, clips, dissolve, marker
        let fcp_path = dir.path().join("assembly.fcpxml");
        let fcp_rep = export_nle_timeline(&input, NleExportFormat::FinalCutProXml, &fcp_path)
            .expect("export .fcpxml");
        assert_eq!(fcp_rep.video_clips, 2);
        assert_eq!(fcp_rep.markers, 1);
        let fcp_xml = std::fs::read_to_string(&fcp_path).expect("read fcpxml");
        assert!(fcp_xml.contains("<fcpxml"));
        assert!(fcp_xml.contains("file:///Media/A001_Interview.mov"));
        assert!(fcp_xml.contains("file:///Media/B002_Broll.mp4"));
        assert!(fcp_xml.contains("Cross Dissolve"));
        assert!(fcp_xml.contains("Sound Bite"));
    }

    #[test]
    fn exports_marker_only_timeline_without_clips() {
        let markers = vec![TimelineMarker::new(10.0, "Chapter 1")];
        let input = NleTimelineInput {
            title: "Markers Only",
            fps: 29.97,
            width: 1920,
            height: 1080,
            clips: &[],
            markers: &markers,
            transition: MergeTransition::Cut,
        };
        let dir = tempfile::tempdir().expect("tempdir");
        for fmt in NleExportFormat::ALL {
            let out = dir.path().join(format!("markers.{}", fmt.extension()));
            let rep = export_nle_timeline(&input, *fmt, &out).expect("marker-only export");
            assert_eq!(rep.video_clips, 0);
            assert!(out.is_file());
        }
    }
}

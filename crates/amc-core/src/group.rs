use crate::camera_card::natural_cmp;
use crate::merge::{
    MergeClip, MergeCompatibility, MergeMode, MergePlan, MergeResolution, MergeTransition,
    check_stream_copy_compatibility,
};
use crate::preset::{ExportPreset, PresetOptions};
use crate::queue::{ConversionStatus, QueueItem, QueueItemId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub type EncodingGroupId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GroupSortMode {
    #[default]
    NameAsc,
    DurationDesc,
    SizeDesc,
}

impl GroupSortMode {
    pub fn next(self) -> Self {
        match self {
            Self::NameAsc => Self::DurationDesc,
            Self::DurationDesc => Self::SizeDesc,
            Self::SizeDesc => Self::NameAsc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NameAsc => "Name",
            Self::DurationDesc => "Duration",
            Self::SizeDesc => "Size",
        }
    }
}

/// A group of queue items sharing conversion settings, optional concatenation (merge),
/// sequential naming (`<GroupName>_001`), and auto-upload — mirrors Swift's `EncodingGroup`.
#[derive(Debug, Clone)]
pub struct EncodingGroup {
    pub id: EncodingGroupId,
    pub name: String,
    pub items: Vec<QueueItem>,
    pub is_expanded: bool,
    pub preset: Option<ExportPreset>,
    pub concat_enabled: bool,
    pub sequential_naming_enabled: bool,
    pub upload_enabled: bool,
    pub last_sort_mode: Option<GroupSortMode>,
    /// Status/progress/output for concatenated (merged) group execution.
    pub status: ConversionStatus,
    pub progress: f64,
    pub output_path: Option<PathBuf>,
    pub speed_label: Option<String>,
    pub eta_label: Option<String>,
    pub error_message: Option<String>,
}

impl EncodingGroup {
    pub fn new(name: impl Into<String>, items: Vec<QueueItem>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            items,
            is_expanded: false,
            preset: None,
            concat_enabled: true,
            sequential_naming_enabled: false,
            upload_enabled: false,
            last_sort_mode: None,
            status: ConversionStatus::Waiting,
            progress: 0.0,
            output_path: None,
            speed_label: None,
            eta_label: None,
            error_message: None,
        }
    }

    pub fn sanitized_name(&self) -> String {
        let trimmed = self.name.trim();
        let raw = if trimmed.is_empty() {
            "Encoding_Group"
        } else {
            trimmed
        };
        raw.chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '\0' => '_',
                other => other,
            })
            .collect()
    }

    pub fn effective_preset(&self, global_preset: ExportPreset) -> ExportPreset {
        self.preset.unwrap_or(global_preset)
    }

    pub fn effective_status(&self) -> ConversionStatus {
        if self.items.is_empty() {
            return ConversionStatus::Waiting;
        }
        if self.concat_enabled {
            return self.status;
        }
        if self.items.iter().any(|i| i.status == ConversionStatus::Converting) {
            ConversionStatus::Converting
        } else if self.items.iter().all(|i| i.status == ConversionStatus::Done) {
            ConversionStatus::Done
        } else if self.items.iter().any(|i| i.status == ConversionStatus::Failed) {
            ConversionStatus::Failed
        } else if self.items.iter().any(|i| i.status == ConversionStatus::Cancelled) {
            ConversionStatus::Cancelled
        } else {
            ConversionStatus::Waiting
        }
    }

    pub fn effective_progress(&self) -> f64 {
        if self.items.is_empty() {
            return 0.0;
        }
        if self.concat_enabled {
            return match self.status {
                ConversionStatus::Done => 1.0,
                ConversionStatus::Converting => self.progress.clamp(0.0, 1.0),
                _ => 0.0,
            };
        }
        let sum: f64 = self
            .items
            .iter()
            .map(|i| match i.status {
                ConversionStatus::Done => 1.0,
                ConversionStatus::Converting => i.progress.clamp(0.0, 1.0),
                _ => 0.0,
            })
            .sum();
        (sum / self.items.len() as f64).clamp(0.0, 1.0)
    }

    pub fn has_waiting_work(&self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        if self.concat_enabled {
            self.status == ConversionStatus::Waiting
        } else {
            self.items.iter().any(|i| i.status == ConversionStatus::Waiting)
        }
    }

    pub fn next_waiting_item_id(&self) -> Option<QueueItemId> {
        if self.concat_enabled {
            return None;
        }
        self.items
            .iter()
            .find(|i| i.status == ConversionStatus::Waiting)
            .map(|i| i.id)
    }

    pub fn total_duration(&self) -> f64 {
        self.items
            .iter()
            .filter_map(|i| {
                i.trim
                    .effective_duration(i.metadata.as_ref().and_then(|m| m.duration))
            })
            .sum()
    }

    pub fn total_size_bytes(&self) -> u64 {
        self.items
            .iter()
            .filter_map(|i| i.metadata.as_ref().and_then(|m| m.size_bytes))
            .sum()
    }

    /// Re-applies (or clears) sequential `<GroupName>_001` output filename overrides on items.
    pub fn normalize_sequential_naming(&mut self) {
        if self.sequential_naming_enabled {
            let base = self.sanitized_name();
            for (idx, item) in self.items.iter_mut().enumerate() {
                item.custom_output_stem = Some(format!("{base}_{:03}", idx + 1));
            }
        } else {
            for item in &mut self.items {
                item.custom_output_stem = None;
            }
        }
    }

    pub fn sort_items(&mut self, mode: GroupSortMode) {
        match mode {
            GroupSortMode::NameAsc => {
                self.items
                    .sort_by(|a, b| natural_cmp(&a.file_name(), &b.file_name()));
            }
            GroupSortMode::DurationDesc => {
                self.items.sort_by(|a, b| {
                    let da = a.metadata.as_ref().and_then(|m| m.duration).unwrap_or(0.0);
                    let db = b.metadata.as_ref().and_then(|m| m.duration).unwrap_or(0.0);
                    db.total_cmp(&da)
                });
            }
            GroupSortMode::SizeDesc => {
                self.items.sort_by(|a, b| {
                    let sa = a.metadata.as_ref().and_then(|m| m.size_bytes).unwrap_or(0);
                    let sb = b.metadata.as_ref().and_then(|m| m.size_bytes).unwrap_or(0);
                    sb.cmp(&sa)
                });
            }
        }
        self.last_sort_mode = Some(mode);
        if self.sequential_naming_enabled {
            self.normalize_sequential_naming();
        }
    }

    pub fn to_merge_clips(&self) -> Vec<MergeClip> {
        self.items
            .iter()
            .map(|item| {
                MergeClip::from_metadata(
                    item.id,
                    item.source_path.clone(),
                    item.trim.clone(),
                    item.metadata.as_ref(),
                )
            })
            .collect()
    }

    pub fn merge_compatibility(&self) -> MergeCompatibility {
        let clips = self.to_merge_clips();
        check_stream_copy_compatibility(&clips)
    }

    /// Resolves the output path for a concatenated group merge.
    pub fn resolved_concat_output_path(
        &self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        overwrite: bool,
    ) -> PathBuf {
        let preset = self.effective_preset(global_preset);
        let compat = self.merge_compatibility();
        let use_stream_copy = preset == ExportPreset::StreamCopy && compat.is_compatible();
        let ext = if use_stream_copy {
            self.items
                .first()
                .and_then(|i| i.source_path.extension())
                .and_then(|e| e.to_str())
                .unwrap_or("mp4")
                .to_string()
        } else {
            let effective_reencode = if preset == ExportPreset::StreamCopy {
                ExportPreset::H264
            } else {
                preset
            };
            effective_reencode.output_extension(options, None)
        };

        let stem = self.sanitized_name();
        let candidate = output_dir.join(format!("{stem}.{ext}"));
        if overwrite || !candidate.exists() {
            return candidate;
        }
        for i in 1..=999 {
            let numbered = output_dir.join(format!("{stem}_{i}.{ext}"));
            if !numbered.exists() {
                return numbered;
            }
        }
        candidate
    }

    /// Builds a `MergePlan` for executing this group in concat mode.
    pub fn build_merge_plan(
        &self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        overwrite: bool,
    ) -> MergePlan {
        let clips = self.to_merge_clips();
        let preset = self.effective_preset(global_preset);
        let compat = check_stream_copy_compatibility(&clips);
        let mode = if preset == ExportPreset::StreamCopy && compat.is_compatible() {
            MergeMode::StreamCopy
        } else {
            MergeMode::Reencode
        };
        let target_preset = if preset == ExportPreset::StreamCopy {
            ExportPreset::H264
        } else {
            preset
        };
        let fps = clips
            .iter()
            .find_map(|c| c.fps.filter(|f| f.is_finite() && *f > 0.0))
            .map(|f| f.round().clamp(12.0, 120.0) as u32)
            .unwrap_or(25);
        let output_path =
            self.resolved_concat_output_path(output_dir, global_preset, options, overwrite);

        MergePlan {
            clips,
            mode,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps,
            output_path,
            preset: target_preset,
        }
    }

    pub fn reset(&mut self) {
        self.status = ConversionStatus::Waiting;
        self.progress = 0.0;
        self.output_path = None;
        self.speed_label = None;
        self.eta_label = None;
        self.error_message = None;
        for item in &mut self.items {
            item.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{AudioStream, FrameRate, MediaMetadata, VideoStream};

    fn make_item(name: &str, dur: f64, size: u64) -> QueueItem {
        let mut item = QueueItem::new(PathBuf::from(format!("/media/{name}")));
        item.metadata_loaded = true;
        item.metadata = Some(MediaMetadata {
            duration: Some(dur),
            size_bytes: Some(size),
            video_streams: vec![VideoStream {
                codec: Some("h264".into()),
                width: Some(1920),
                height: Some(1080),
                pixel_format: Some("yuv420p".into()),
                frame_rate: FrameRate::parse("25/1"),
                ..Default::default()
            }],
            audio_streams: vec![AudioStream {
                codec: Some("aac".into()),
                sample_rate: Some(48000),
                channels: Some(2),
                ..Default::default()
            }],
            ..Default::default()
        });
        item
    }

    #[test]
    fn normalizes_sequential_naming_and_sorts_naturally() {
        let mut group = EncodingGroup::new(
            "Day 1/Shoot",
            vec![
                make_item("C0010.MP4", 12.0, 200),
                make_item("C0002.MP4", 4.0, 500),
            ],
        );
        group.sequential_naming_enabled = true;
        group.sort_items(GroupSortMode::NameAsc);
        assert_eq!(group.items[0].file_name(), "C0002.MP4");
        assert_eq!(
            group.items[0].custom_output_stem.as_deref(),
            Some("Day 1_Shoot_001")
        );
        assert_eq!(
            group.items[1].custom_output_stem.as_deref(),
            Some("Day 1_Shoot_002")
        );

        group.sort_items(GroupSortMode::DurationDesc);
        assert_eq!(group.items[0].file_name(), "C0010.MP4");
        assert_eq!(
            group.items[0].custom_output_stem.as_deref(),
            Some("Day 1_Shoot_001")
        );
    }

    #[test]
    fn builds_stream_copy_or_reencode_merge_plan_automatically() {
        let mut group = EncodingGroup::new(
            "Interview",
            vec![
                make_item("A.mp4", 10.0, 1000),
                make_item("B.mp4", 15.0, 1500),
            ],
        );
        group.preset = Some(ExportPreset::StreamCopy);
        let plan = group.build_merge_plan(
            Path::new("/tmp"),
            ExportPreset::H264,
            &PresetOptions::default(),
            true,
        );
        assert_eq!(plan.mode, MergeMode::StreamCopy);
        assert_eq!(plan.output_path, PathBuf::from("/tmp/Interview.mp4"));

        group.preset = Some(ExportPreset::ProRes);
        let plan2 = group.build_merge_plan(
            Path::new("/tmp"),
            ExportPreset::H264,
            &PresetOptions::default(),
            true,
        );
        assert_eq!(plan2.mode, MergeMode::Reencode);
        assert_eq!(plan2.preset, ExportPreset::ProRes);
        assert_eq!(plan2.output_path, PathBuf::from("/tmp/Interview.mov"));
    }
}

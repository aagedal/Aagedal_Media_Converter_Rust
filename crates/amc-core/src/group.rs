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
    NameDesc,
    DateOldest,
    DateNewest,
    DurationDesc,
    SizeDesc,
}

impl GroupSortMode {
    pub const ALL: &'static [Self] = &[
        Self::NameAsc,
        Self::NameDesc,
        Self::DateOldest,
        Self::DateNewest,
        Self::DurationDesc,
        Self::SizeDesc,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::NameAsc => Self::NameDesc,
            Self::NameDesc => Self::DateOldest,
            Self::DateOldest => Self::DateNewest,
            Self::DateNewest => Self::DurationDesc,
            Self::DurationDesc => Self::SizeDesc,
            Self::SizeDesc => Self::NameAsc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NameAsc => "Name A→Z",
            Self::NameDesc => "Name Z→A",
            Self::DateOldest => "Oldest",
            Self::DateNewest => "Newest",
            Self::DurationDesc => "Duration",
            Self::SizeDesc => "Size",
        }
    }
}

/// A group of queue items sharing conversion settings, optional concatenation (merge),
/// sequential naming (`<GroupName>_001`), and post-conversion automation — mirrors Swift's `EncodingGroup`.
#[derive(Debug, Clone)]
pub struct EncodingGroup {
    pub id: EncodingGroupId,
    pub name: String,
    /// Optional explicit output filename stem (falls back to `name` when `None` or blank).
    pub output_name: Option<String>,
    pub items: Vec<QueueItem>,
    pub is_expanded: bool,
    pub preset: Option<ExportPreset>,
    pub concat_enabled: bool,
    pub sequential_naming_enabled: bool,
    pub upload_enabled: bool,
    /// Automatically transcribe the encoded group output with Whisper.
    pub transcription_enabled: bool,
    /// Automatically run quality analytics after group conversion.
    pub analytics_enabled: bool,
    /// When enabled, incompatible clips in this group are conformed to `conformance_reference_item_id` before merging.
    pub conformance_merge_enabled: bool,
    /// Reference clip ID used for conformance ("Force") merge.
    pub conformance_reference_item_id: Option<QueueItemId>,
    /// Persisted stitching timeline markers for this group (round-tripped with `MergeView` and exported on concat).
    pub markers: Vec<crate::merge::TimelineMarker>,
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
            output_name: None,
            items,
            is_expanded: false,
            preset: None,
            concat_enabled: true,
            sequential_naming_enabled: false,
            upload_enabled: false,
            transcription_enabled: false,
            analytics_enabled: false,
            conformance_merge_enabled: false,
            conformance_reference_item_id: None,
            markers: Vec::new(),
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
        let preferred = self
            .output_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.name.trim());
        crate::filename::sanitize_output_stem(preferred)
            .unwrap_or_else(|| "Encoding_Group".to_string())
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
        } else if self.items.iter().any(|i| i.status == ConversionStatus::Downloading) {
            ConversionStatus::Downloading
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
        // Duration-weighted progress over non-failed/non-cancelled items (matching QueueState::overall_progress_with_groups).
        let mut total_weight = 0.0f64;
        let mut weighted_done = 0.0f64;
        for item in &self.items {
            if matches!(
                item.status,
                ConversionStatus::Failed | ConversionStatus::Cancelled
            ) {
                continue;
            }
            let raw_dur = item
                .trim
                .effective_duration(item.metadata.as_ref().and_then(|m| m.duration));
            let w = item
                .adjustments
                .as_ref()
                .and_then(|a| a.adjusted_duration(raw_dur))
                .or(raw_dur)
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(1.0);
            let frac = match item.status {
                ConversionStatus::Done => 1.0,
                ConversionStatus::Converting => item.progress.clamp(0.0, 1.0),
                _ => 0.0,
            };
            total_weight += w;
            weighted_done += w * frac;
        }
        if total_weight <= 0.0 {
            0.0
        } else {
            (weighted_done / total_weight).clamp(0.0, 1.0)
        }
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
                let raw = i
                    .trim
                    .effective_duration(i.metadata.as_ref().and_then(|m| m.duration));
                i.adjustments
                    .as_ref()
                    .and_then(|a| a.adjusted_duration(raw))
                    .or(raw)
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
    /// Converting and completed items keep their resolved stems untouched.
    pub fn normalize_sequential_naming(&mut self) {
        if self.sequential_naming_enabled {
            let base = self.sanitized_name();
            for (idx, item) in self.items.iter_mut().enumerate() {
                if !matches!(
                    item.status,
                    ConversionStatus::Converting | ConversionStatus::Done
                ) {
                    item.custom_output_stem = Some(format!("{base}_{:03}", idx + 1));
                }
            }
        } else {
            for item in &mut self.items {
                if !matches!(
                    item.status,
                    ConversionStatus::Converting | ConversionStatus::Done
                ) {
                    item.custom_output_stem = None;
                }
            }
        }
    }

    /// Assigns dynamic `_2`, `_3`, ... collision indices to non-concatenated group clips
    /// whose resolved output filenames would collide (Swift 4.8 `ae7ab6b`).
    /// - Indices are applied at path-resolution time so they track preset/template changes.
    /// - Obsolete indices are dropped automatically when the collision disappears.
    /// - Converting and Done clips keep their existing resolved names and reserve them.
    pub fn assign_collision_indices(
        &mut self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        filename_template: &str,
    ) {
        self.assign_collision_indices_with_processing(
            output_dir,
            global_preset,
            options,
            filename_template,
            &crate::filename::FileNameProcessingSettings::default(),
        );
    }

    pub fn assign_collision_indices_with_processing(
        &mut self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        filename_template: &str,
        processing: &crate::filename::FileNameProcessingSettings,
    ) {
        let effective_preset = self.effective_preset(global_preset);
        if self.concat_enabled {
            for item in &mut self.items {
                if !matches!(
                    item.status,
                    ConversionStatus::Converting | ConversionStatus::Done
                ) {
                    item.output_name_index = None;
                }
            }
            return;
        }

        let mut claimed = std::collections::HashSet::<String>::new();

        // First pass: lock in converting and completed items' resolved paths.
        for item in &self.items {
            if matches!(
                item.status,
                ConversionStatus::Converting | ConversionStatus::Done
            ) {
                let p = item.output_path.clone().unwrap_or_else(|| {
                    item.expected_output_path_with_processing(
                        output_dir,
                        effective_preset,
                        options,
                        filename_template,
                        processing,
                        None,
                        true,
                    )
                });
                claimed.insert(p.to_string_lossy().to_ascii_lowercase());
            }
        }

        // Second pass: assign minimal collision-free index for waiting/failed/cancelled items.
        for item in &mut self.items {
            if matches!(
                item.status,
                ConversionStatus::Converting | ConversionStatus::Done
            ) {
                continue;
            }
            item.output_name_index = None;
            let base = item.expected_output_path_with_processing(
                output_dir,
                effective_preset,
                options,
                filename_template,
                processing,
                None,
                true,
            );
            let base_key = base.to_string_lossy().to_ascii_lowercase();
            if claimed.insert(base_key) {
                continue;
            }
            for idx in 2..10_000usize {
                item.output_name_index = Some(idx);
                let cand = item.expected_output_path_with_processing(
                    output_dir,
                    effective_preset,
                    options,
                    filename_template,
                    processing,
                    None,
                    true,
                );
                let cand_key = cand.to_string_lossy().to_ascii_lowercase();
                if claimed.insert(cand_key) {
                    break;
                }
            }
        }
    }

    pub fn sort_items(&mut self, mode: GroupSortMode) {
        let item_date_key = |item: &QueueItem| -> i64 {
            if let Some(meta) = &item.metadata
                && let Some((_, ts)) = crate::camera_card::extract_recording_timestamp(meta)
            {
                return ts;
            }
            std::fs::metadata(&item.source_path)
                .ok()
                .and_then(|m| m.created().or_else(|_| m.modified()).ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        };
        match mode {
            GroupSortMode::NameAsc => {
                self.items
                    .sort_by(|a, b| natural_cmp(&a.file_name(), &b.file_name()));
            }
            GroupSortMode::NameDesc => {
                self.items
                    .sort_by(|a, b| natural_cmp(&b.file_name(), &a.file_name()));
            }
            GroupSortMode::DateOldest => {
                self.items.sort_by(|a, b| {
                    item_date_key(a)
                        .cmp(&item_date_key(b))
                        .then_with(|| natural_cmp(&a.file_name(), &b.file_name()))
                });
            }
            GroupSortMode::DateNewest => {
                self.items.sort_by(|a, b| {
                    item_date_key(b)
                        .cmp(&item_date_key(a))
                        .then_with(|| natural_cmp(&a.file_name(), &b.file_name()))
                });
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
        let collides_with_input = |p: &Path| -> bool {
            let p_canon = std::fs::canonicalize(p).ok();
            self.items.iter().any(|item| {
                item.source_path == p
                    || p_canon.as_ref().is_some_and(|pc| {
                        std::fs::canonicalize(&item.source_path)
                            .ok()
                            .as_ref()
                            == Some(pc)
                    })
            })
        };
        let candidate = output_dir.join(format!("{stem}.{ext}"));
        if !collides_with_input(&candidate) && (overwrite || !candidate.exists()) {
            return candidate;
        }
        for i in 1..=999 {
            let numbered = output_dir.join(format!("{stem}_{i}.{ext}"));
            if !collides_with_input(&numbered) && !numbered.exists() {
                return numbered;
            }
        }
        output_dir.join(format!("{stem}_merged.{ext}"))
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

    #[test]
    fn assigns_and_clears_dynamic_collision_indices_preserving_done_items() {
        let mut a = make_item("/card1/C0001.MP4", 5.0, 100);
        a.status = ConversionStatus::Done;
        let b = make_item("/card2/C0001.MP4", 5.0, 100);
        let c = make_item("/card3/C0001.MP4", 5.0, 100);

        let mut group = EncodingGroup::new("CamA", vec![a, b, c]);
        group.concat_enabled = false;
        let opts = PresetOptions::default();

        group.assign_collision_indices(
            Path::new("/out"),
            ExportPreset::H264,
            &opts,
            crate::DEFAULT_FILENAME_TEMPLATE,
        );
        assert_eq!(group.items[0].output_name_index, None);
        assert_eq!(group.items[1].output_name_index, Some(2));
        assert_eq!(group.items[2].output_name_index, Some(3));

        // Changing preset keeps `_2` / `_3` aligned with the new suffix & extension automatically!
        let p2 = group.items[1].expected_output_path_with_template(
            Path::new("/out"),
            ExportPreset::ProRes,
            &opts,
            crate::DEFAULT_FILENAME_TEMPLATE,
            true,
        );
        assert_eq!(p2, PathBuf::from("/out/C0001_prores_2.mov"));

        // Removing the Done item frees the bare name, so item 0 drops `_2` cleanly.
        group.items.remove(0);
        group.assign_collision_indices(
            Path::new("/out"),
            ExportPreset::H264,
            &opts,
            crate::DEFAULT_FILENAME_TEMPLATE,
        );
        assert_eq!(group.items[0].output_name_index, None);
        assert_eq!(group.items[1].output_name_index, Some(2));
    }
}

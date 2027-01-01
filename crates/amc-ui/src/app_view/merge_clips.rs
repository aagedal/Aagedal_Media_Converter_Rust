//! The toolbar "Merge Clips" toggle (Swift `ConversionToolbarView` /
//! `ContentView.evaluateMergeClipsState`). When it is on, Start merges the
//! queue's ungrouped waiting clips into one export.
//!
//! The merge itself runs through the concat Encoding Group path: at Start the
//! clips are moved into a concat group named like Swift's merge output, and the
//! normal group merge step in `start_conversion_for` encodes it.

use super::*;
use amc_core::check_stream_copy_compatibility;

/// Swift's toolbar help text for the toggle.
pub(super) const MERGE_CLIPS_HELP: &str = "Merge all files into one file. Only works if input files have the same settings (e.g. resolution, codec).\nNote that trimming becomes less accurate when merging clips.";

/// Whether the queue's waiting clips can be merged right now.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum MergeClipsState {
    /// `count` waiting clips can be merged into one export.
    Available { count: usize },
    /// A clip's metadata is still being read. The toggle keeps its state until
    /// the check can finish, like Swift's async evaluation.
    Pending(String),
    /// Merging is not possible; the string says why (Swift
    /// `MergeCompatibilityResult.tooltip`).
    Unavailable(String),
}

impl MergeClipsState {
    pub(super) fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }

    /// The line the toolbar tooltip shows for this state.
    pub(super) fn status_line(&self, enabled: bool) -> String {
        match self {
            Self::Available { .. } if enabled => {
                "Clips will be merged into a single export.".to_string()
            }
            Self::Available { count } => {
                format!("Enable to merge {count} compatible clips into one export.")
            }
            Self::Pending(reason) | Self::Unavailable(reason) => reason.clone(),
        }
    }
}

/// Swift `MergeCompatibilityPolicy.eligibleItems`: waiting clips that are not
/// pending downloads or image sequences. Downloads in Rust have the
/// `Downloading` status, so the status check covers them.
pub(super) fn is_merge_eligible(item: &QueueItem) -> bool {
    item.status == ConversionStatus::Waiting && item.image_sequence.is_none()
}

/// Swift `evaluateMergeClipsState` for the ungrouped queue `items`.
pub(super) fn evaluate_merge_clips(items: &[QueueItem], is_converting: bool) -> MergeClipsState {
    if is_converting {
        return MergeClipsState::Unavailable(
            "Cannot toggle merging while conversion is running.".to_string(),
        );
    }
    let eligible: Vec<&QueueItem> = items.iter().filter(|i| is_merge_eligible(i)).collect();
    if eligible.len() < 2 {
        return MergeClipsState::Unavailable(if eligible.is_empty() {
            "Add clips to enable merging.".to_string()
        } else {
            "Need at least two queued clips to merge.".to_string()
        });
    }
    if let Some(item) = eligible
        .iter()
        .find(|i| i.metadata_loaded && i.metadata.is_none())
    {
        return MergeClipsState::Unavailable(format!(
            "Metadata is unavailable for {}.",
            item.file_name()
        ));
    }
    if let Some(item) = eligible.iter().find(|i| i.metadata.is_none()) {
        return MergeClipsState::Pending(format!("Reading metadata for {}…", item.file_name()));
    }
    if eligible
        .iter()
        .any(|i| i.metadata.as_ref().is_some_and(|m| !m.has_video()))
    {
        return MergeClipsState::Unavailable(
            "All clips must contain a video track for merging.".to_string(),
        );
    }
    let clips: Vec<MergeClip> = eligible
        .iter()
        .map(|i| {
            MergeClip::from_metadata(
                i.id,
                i.source_path.clone(),
                i.trim.clone(),
                i.metadata.as_ref(),
            )
        })
        .collect();
    match check_stream_copy_compatibility(&clips) {
        MergeCompatibility::Compatible => MergeClipsState::Available {
            count: eligible.len(),
        },
        MergeCompatibility::Unknown => MergeClipsState::Unavailable(
            "Clip metadata is incomplete, so the clips can't be checked for merging.".to_string(),
        ),
        MergeCompatibility::Incompatible { reasons } => {
            MergeClipsState::Unavailable(incompatibility_tooltip(&reasons, &clips))
        }
    }
}

/// The Merge Clips flag after a toggle from `enabled`, or why it can't turn on.
/// Turning merging off always works, even while a clip's metadata is still loading.
pub(super) fn toggled_merge_clips(enabled: bool, state: &MergeClipsState) -> Result<bool, String> {
    if enabled {
        return Ok(false);
    }
    match state {
        MergeClipsState::Available { .. } => Ok(true),
        MergeClipsState::Pending(reason) | MergeClipsState::Unavailable(reason) => {
            Err(reason.clone())
        }
    }
}

/// Turns `check_stream_copy_compatibility` reasons into Swift's tooltip for the
/// first failing check, in Swift's check order.
fn incompatibility_tooltip(reasons: &[String], clips: &[MergeClip]) -> String {
    let has = |needle: &str| reasons.iter().any(|r| r.to_ascii_lowercase().contains(needle));
    if has("video presence") {
        return "All clips must contain a video track for merging.".to_string();
    }
    if has("video codec") {
        return "Video codec mismatch between clips.".to_string();
    }
    if has("resolution") {
        let expected = clips.first().and_then(|c| c.dimensions);
        let odd_one = clips
            .iter()
            .skip(1)
            .find(|c| c.dimensions.is_some() && c.dimensions != expected);
        if let (Some((w, h)), Some(clip)) = (expected, odd_one) {
            return format!(
                "Resolution mismatch involving {}. Expected {w}x{h}.",
                clip.file_name()
            );
        }
        return "Resolution mismatch between clips.".to_string();
    }
    if has("aspect") {
        return "Pixel aspect ratio mismatch between clips.".to_string();
    }
    if has("frame rate") {
        return "Frame rate mismatch between clips.".to_string();
    }
    if has("pixel format") {
        return "Pixel format mismatch between clips.".to_string();
    }
    if has("audio presence") {
        return "Some clips have audio while others do not.".to_string();
    }
    if has("channel") {
        return "Audio channel count mismatch between clips.".to_string();
    }
    if has("sample rate") {
        return "Audio sample rate mismatch between clips.".to_string();
    }
    if has("audio codec") {
        return "Audio codec mismatch between clips.".to_string();
    }
    match reasons.first() {
        Some(reason) => {
            let mut chars = reason.chars();
            let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
            format!("{}{}.", first.unwrap_or_default(), chars.as_str())
        }
        None => "These clips can't be merged.".to_string(),
    }
}

/// Swift `ConversionManager.rejectUnmergeableClips`: why `item` can't be part
/// of a merge, if it can't.
pub(super) fn merge_rejection_reason(item: &QueueItem) -> Option<&'static str> {
    if item.recursive_generations.is_some() {
        Some(
            "Recursive encoding cannot merge clips. Disable merging or recursive encoding, then reset this clip.",
        )
    } else if item.adjustments.as_ref().is_some_and(|a| a.is_active())
        || item.loudness_override.is_some()
    {
        Some(
            "Adjustments and loudness normalization are not available for merged clips, image sequences and AV2 sources.",
        )
    } else {
        None
    }
}

/// Swift's merge output name: the first clip's custom output name, or its
/// processed name (with the preset suffix when the naming settings add one)
/// plus `_merge`. `first_expected_stem` is the stem of the first clip's normal
/// output name under the queue preset.
pub(super) fn merged_output_stem(first: &QueueItem, first_expected_stem: &str) -> String {
    let has_custom_name = first
        .custom_output_stem
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if has_custom_name {
        first_expected_stem.to_string()
    } else {
        format!("{first_expected_stem}_merge")
    }
}

impl ConverterAppView {
    /// The Merge Clips state for the current ungrouped queue.
    pub(super) fn merge_clips_state(&self) -> MergeClipsState {
        evaluate_merge_clips(&self.items, self.is_converting)
    }

    /// Whether Start will merge the ungrouped waiting clips (Swift
    /// `isMergingUngroupedItems`).
    pub(super) fn is_merging_ungrouped_items(&self) -> bool {
        self.merge_clips_enabled && self.merge_clips_state().is_available()
    }

    /// Toolbar button and ⌥M (Swift `onToggleMerge`): toggles merging when the
    /// clips can be merged; otherwise explains why not.
    pub(super) fn toggle_merge_clips(&mut self, cx: &mut Context<Self>) {
        match toggled_merge_clips(self.merge_clips_enabled, &self.merge_clips_state()) {
            Ok(enabled) => self.merge_clips_enabled = enabled,
            Err(reason) => self.status_notice = Some(reason),
        }
        cx.notify();
    }

    /// At Start with Merge Clips on: checks the clips like Swift's
    /// `rejectUnmergeableClips` and returns the ids to merge, in queue order.
    /// `Err(())` means the start must stop (clips were failed, or metadata is
    /// still loading). `Ok(None)` means there is nothing to merge.
    pub(super) fn prepare_merge_clips_for_start(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<Option<Vec<QueueItemId>>, ()> {
        if !self.merge_clips_enabled {
            return Ok(None);
        }
        match self.merge_clips_state() {
            MergeClipsState::Available { .. } => {}
            MergeClipsState::Pending(_) => {
                self.status_notice = Some(
                    "Still reading clip metadata for merging. Try again in a moment.".to_string(),
                );
                cx.notify();
                return Err(());
            }
            MergeClipsState::Unavailable(_) => {
                self.merge_clips_enabled = false;
                return Ok(None);
            }
        }
        let mut rejected = 0usize;
        for item in self.items.iter_mut().filter(|i| is_merge_eligible(i)) {
            if let Some(reason) = merge_rejection_reason(item) {
                item.status = ConversionStatus::Failed;
                item.error_message = Some(reason.to_string());
                rejected += 1;
            }
        }
        if rejected > 0 {
            self.status_notice = Some(if rejected == 1 {
                "1 clip can't be merged. See the failed row.".to_string()
            } else {
                format!("{rejected} clips can't be merged. See the failed rows.")
            });
            self.persist_last_session();
            cx.notify();
            return Err(());
        }
        Ok(Some(
            self.items
                .iter()
                .filter(|i| is_merge_eligible(i))
                .map(|i| i.id)
                .collect(),
        ))
    }

    /// Moves the clips to merge into a concat Encoding Group named like Swift's
    /// merge output, so the group merge step encodes them into one file.
    pub(super) fn bundle_merge_clips(&mut self, ids: &[QueueItemId], cx: &mut Context<Self>) {
        // The merge group takes the place of the first merged clip in the queue order.
        let order_before = self.queue_entries();
        let mut moved = Vec::new();
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.items) {
            if ids.contains(&item.id) {
                moved.push(item);
            } else {
                remaining.push(item);
            }
        }
        self.items = remaining;
        self.merge_clips_enabled = false;
        let Some(first) = moved.first() else {
            return;
        };
        let first_id = first.id;
        // Merged clips all use the queue preset (Swift `effectivePreset`).
        let mut probe = first.clone();
        probe.preset_override = None;
        probe.output_name_index = None;
        let out_dir = self
            .settings
            .resolved_output_dir_for(&first.source_path, self.selected_preset);
        let processing = self.settings.effective_filename_processing();
        let expected = probe.expected_output_path_with_processing(
            &out_dir,
            self.selected_preset,
            &self.settings.preset_options,
            self.settings.effective_filename_template(),
            &processing,
            None,
            true,
        );
        let expected_stem = expected
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Merged")
            .to_string();
        let name = merged_output_stem(first, &expected_stem);
        let mut grp = EncodingGroup::new(name.clone(), moved);
        grp.output_name = Some(name);
        grp.is_expanded = true;
        // Swift uploads / analyses the merged output once if any clip asked for it.
        grp.upload_enabled = grp.items.iter().any(|i| i.auto_upload);
        grp.transcription_enabled = grp.items.iter().any(|i| i.auto_transcribe);
        grp.analytics_enabled = grp.items.iter().any(|i| i.auto_analytics);
        let group_entry = amc_core::queue_order::QueueEntry::Group(grp.id);
        self.groups.push(grp);
        let order = order_before
            .into_iter()
            .map(|entry| {
                if entry == amc_core::queue_order::QueueEntry::Item(first_id) {
                    group_entry
                } else {
                    entry
                }
            })
            .collect();
        self.apply_queue_order(order);
        self.selected_item_ids.clear();
        self.persist_last_session();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use amc_core::{AudioStream, FrameRate, MediaMetadata, VideoStream};

    fn meta(codec: &str, w: u32, h: u32, fps: i64, audio: bool) -> MediaMetadata {
        MediaMetadata {
            video_streams: vec![VideoStream {
                codec: Some(codec.to_string()),
                width: Some(w),
                height: Some(h),
                frame_rate: Some(FrameRate {
                    numerator: fps,
                    denominator: 1,
                }),
                ..Default::default()
            }],
            audio_streams: if audio {
                vec![AudioStream {
                    codec: Some("aac".to_string()),
                    sample_rate: Some(48_000),
                    channels: Some(2),
                    ..Default::default()
                }]
            } else {
                Vec::new()
            },
            ..Default::default()
        }
    }

    fn clip(name: &str, m: Option<MediaMetadata>) -> QueueItem {
        let mut item = QueueItem::new(PathBuf::from(format!("/clips/{name}")));
        item.metadata_loaded = true;
        item.metadata = m;
        item
    }

    #[::core::prelude::v1::test]
    fn needs_two_waiting_clips() {
        assert_eq!(
            evaluate_merge_clips(&[], false),
            MergeClipsState::Unavailable("Add clips to enable merging.".into())
        );
        let one = [clip("a.mov", Some(meta("h264", 1920, 1080, 25, true)))];
        assert_eq!(
            evaluate_merge_clips(&one, false),
            MergeClipsState::Unavailable("Need at least two queued clips to merge.".into())
        );
        let mut done = clip("b.mov", Some(meta("h264", 1920, 1080, 25, true)));
        done.status = ConversionStatus::Done;
        let items = [one[0].clone(), done];
        assert!(!evaluate_merge_clips(&items, false).is_available());
    }

    #[::core::prelude::v1::test]
    fn matching_clips_can_merge_unless_converting() {
        let items = [
            clip("a.mov", Some(meta("h264", 1920, 1080, 25, true))),
            clip("b.mov", Some(meta("h264", 1920, 1080, 25, true))),
        ];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Available { count: 2 }
        );
        assert_eq!(
            evaluate_merge_clips(&items, true),
            MergeClipsState::Unavailable(
                "Cannot toggle merging while conversion is running.".into()
            )
        );
        assert_eq!(
            MergeClipsState::Available { count: 2 }.status_line(false),
            "Enable to merge 2 compatible clips into one export."
        );
        assert_eq!(
            MergeClipsState::Available { count: 2 }.status_line(true),
            "Clips will be merged into a single export."
        );
    }

    #[::core::prelude::v1::test]
    fn explains_why_clips_cannot_merge() {
        let items = [
            clip("a.mov", Some(meta("h264", 1920, 1080, 25, true))),
            clip("b.mov", Some(meta("h264", 1280, 720, 25, true))),
        ];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Unavailable(
                "Resolution mismatch involving b.mov. Expected 1920x1080.".into()
            )
        );
        let items = [
            clip("a.mov", Some(meta("h264", 1920, 1080, 25, true))),
            clip("b.mov", Some(meta("hevc", 1920, 1080, 25, true))),
        ];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Unavailable("Video codec mismatch between clips.".into())
        );
        let items = [
            clip("a.mov", Some(meta("h264", 1920, 1080, 25, true))),
            clip("b.mov", Some(meta("h264", 1920, 1080, 25, false))),
        ];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Unavailable("Some clips have audio while others do not.".into())
        );
        let mut no_video = meta("h264", 1920, 1080, 25, true);
        no_video.video_streams.clear();
        let items = [
            clip("a.mov", Some(meta("h264", 1920, 1080, 25, true))),
            clip("b.wav", Some(no_video)),
        ];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Unavailable(
                "All clips must contain a video track for merging.".into()
            )
        );
    }

    #[::core::prelude::v1::test]
    fn missing_metadata_is_pending_until_the_probe_finishes() {
        let mut probing = clip("b.mov", None);
        probing.metadata_loaded = false;
        let items = [
            clip("a.mov", Some(meta("h264", 1920, 1080, 25, true))),
            probing.clone(),
        ];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Pending("Reading metadata for b.mov…".into())
        );
        probing.metadata_loaded = true;
        let items = [items[0].clone(), probing];
        assert_eq!(
            evaluate_merge_clips(&items, false),
            MergeClipsState::Unavailable("Metadata is unavailable for b.mov.".into())
        );
    }

    #[::core::prelude::v1::test]
    fn merging_can_always_be_turned_off() {
        let pending = MergeClipsState::Pending("Reading metadata for b.mov…".into());
        let unavailable = MergeClipsState::Unavailable("Need at least two queued clips to merge.".into());
        let available = MergeClipsState::Available { count: 2 };
        // On → off works whatever the clips' state, including while a probe runs.
        assert_eq!(toggled_merge_clips(true, &pending), Ok(false));
        assert_eq!(toggled_merge_clips(true, &unavailable), Ok(false));
        assert_eq!(toggled_merge_clips(true, &available), Ok(false));
        // Off → on needs mergeable clips; otherwise it explains why.
        assert_eq!(toggled_merge_clips(false, &available), Ok(true));
        assert_eq!(
            toggled_merge_clips(false, &pending),
            Err("Reading metadata for b.mov…".to_string())
        );
        assert_eq!(
            toggled_merge_clips(false, &unavailable),
            Err("Need at least two queued clips to merge.".to_string())
        );
    }

    #[::core::prelude::v1::test]
    fn recursive_and_adjusted_clips_are_rejected() {
        let mut item = clip("a.mov", None);
        assert_eq!(merge_rejection_reason(&item), None);
        item.recursive_generations = Some(5);
        assert!(merge_rejection_reason(&item).unwrap().starts_with("Recursive encoding"));
        item.recursive_generations = None;
        item.adjustments = Some(MediaAdjustments {
            flip_horizontal: true,
            ..Default::default()
        });
        assert!(merge_rejection_reason(&item).unwrap().starts_with("Adjustments"));
        item.adjustments = Some(MediaAdjustments::default());
        assert_eq!(merge_rejection_reason(&item), None);
    }

    #[::core::prelude::v1::test]
    fn merged_name_follows_swift() {
        let mut first = clip("Interview A.mov", None);
        assert_eq!(merged_output_stem(&first, "Interview_A_h264"), "Interview_A_h264_merge");
        first.custom_output_stem = Some("Final cut".into());
        assert_eq!(merged_output_stem(&first, "Final_cut"), "Final_cut");
    }
}

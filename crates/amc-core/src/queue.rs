use crate::adjustments::MediaAdjustments;
use crate::audio_routing::AudioRoutingConfig;
use crate::cinema::ImageSequenceImport;
use crate::command::{TrimPlan, resolve_output_path, resolve_output_path_with_comment};
use crate::crop::CropRect;
use crate::loudness::LoudnessConfig;
use crate::metadata::MediaMetadata;
use crate::metadata_edit::MetadataEdits;
use crate::preset::{ExportPreset, PresetOptions};
use crate::subtitles::SubtitleAttachment;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub type QueueItemId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversionStatus {
    Waiting,
    Converting,
    Done,
    Failed,
    Cancelled,
}

impl ConversionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting",
            Self::Converting => "Encoding",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub id: QueueItemId,
    pub source_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub custom_output_stem: Option<String>,
    pub preset_override: Option<ExportPreset>,
    pub trim: TrimPlan,
    pub crop: Option<CropRect>,
    pub adjustments: Option<MediaAdjustments>,
    pub audio_routing: Option<AudioRoutingConfig>,
    pub loudness_override: Option<LoudnessConfig>,
    pub metadata_edits: Option<MetadataEdits>,
    pub comment: Option<String>,
    pub include_date_tag: bool,
    pub subtitle: Option<SubtitleAttachment>,
    pub image_sequence: Option<ImageSequenceImport>,
    pub metadata: Option<MediaMetadata>,
    pub output_metadata: Option<MediaMetadata>,
    pub metadata_loaded: bool,
    pub status: ConversionStatus,
    pub progress: f64,
    pub speed_label: Option<String>,
    pub eta_label: Option<String>,
    pub error_message: Option<String>,
}

impl QueueItem {
    pub fn new(source_path: PathBuf) -> Self {
        Self {
            id: Uuid::new_v4(),
            source_path,
            output_path: None,
            custom_output_stem: None,
            preset_override: None,
            trim: TrimPlan::default(),
            crop: None,
            adjustments: None,
            audio_routing: None,
            loudness_override: None,
            metadata_edits: None,
            comment: None,
            include_date_tag: false,
            subtitle: None,
            image_sequence: None,
            metadata: None,
            output_metadata: None,
            metadata_loaded: false,
            status: ConversionStatus::Waiting,
            progress: 0.0,
            speed_label: None,
            eta_label: None,
            error_message: None,
        }
    }

    pub fn file_name(&self) -> String {
        self.source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    pub fn effective_preset(&self, global_preset: ExportPreset) -> ExportPreset {
        self.preset_override.unwrap_or(global_preset)
    }

    pub fn effective_loudness<'a>(&'a self, global: &'a LoudnessConfig) -> &'a LoudnessConfig {
        self.loudness_override.as_ref().unwrap_or(global)
    }

    pub fn expected_output_path(
        &self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        overwrite: bool,
    ) -> PathBuf {
        resolve_output_path(
            &self.source_path,
            output_dir,
            self.effective_preset(global_preset),
            options,
            self.custom_output_stem.as_deref(),
            overwrite,
        )
    }

    pub fn expected_output_path_with_template(
        &self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        filename_template: &str,
        overwrite: bool,
    ) -> PathBuf {
        resolve_output_path_with_comment(
            &self.source_path,
            output_dir,
            self.effective_preset(global_preset),
            options,
            filename_template,
            self.custom_output_stem.as_deref(),
            self.comment.as_deref(),
            overwrite,
        )
    }

    pub fn trimmed_duration(&self) -> f64 {
        let source_dur = self.metadata.as_ref().and_then(|m| m.duration);
        let base = self.trim.effective_duration(source_dur);
        let adjusted = self
            .adjustments
            .as_ref()
            .and_then(|a| a.adjusted_duration(base))
            .or(base);
        adjusted.unwrap_or(1.0).max(0.01)
    }

    pub fn reset(&mut self) {
        self.status = ConversionStatus::Waiting;
        self.progress = 0.0;
        self.speed_label = None;
        self.eta_label = None;
        self.error_message = None;
        self.output_path = None;
        self.output_metadata = None;
    }
}

/// Pure queue state decisions (ported from Swift `ConversionQueueState.swift`).
pub struct QueueState;

impl QueueState {
    pub fn next_waiting_id(items: &[QueueItem]) -> Option<QueueItemId> {
        items
            .iter()
            .find(|item| item.status == ConversionStatus::Waiting)
            .map(|item| item.id)
    }

    pub fn overall_progress(items: &[QueueItem]) -> f64 {
        let active: Vec<&QueueItem> = items
            .iter()
            .filter(|item| {
                !matches!(
                    item.status,
                    ConversionStatus::Cancelled | ConversionStatus::Failed
                )
            })
            .collect();

        let total_duration: f64 = active.iter().map(|i| i.trimmed_duration()).sum();
        if total_duration <= 0.0 {
            return 0.0;
        }

        let completed: f64 = active
            .iter()
            .map(|item| match item.status {
                ConversionStatus::Done => item.trimmed_duration(),
                ConversionStatus::Converting => {
                    item.trimmed_duration() * item.progress.clamp(0.0, 1.0)
                }
                _ => 0.0,
            })
            .sum();

        (completed / total_duration).clamp(0.0, 1.0)
    }

    pub fn has_waiting(items: &[QueueItem]) -> bool {
        items
            .iter()
            .any(|item| item.status == ConversionStatus::Waiting)
    }

    pub fn has_resettable(items: &[QueueItem]) -> bool {
        items
            .iter()
            .any(|item| item.status != ConversionStatus::Waiting)
    }

    pub fn cancel_active_and_waiting(items: &mut [QueueItem]) {
        for item in items.iter_mut() {
            if matches!(
                item.status,
                ConversionStatus::Converting | ConversionStatus::Waiting
            ) {
                item.status = ConversionStatus::Cancelled;
                item.progress = 0.0;
                item.speed_label = None;
                item.eta_label = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_overall_progress_matches_duration() {
        let mut a = QueueItem::new(PathBuf::from("a.mp4"));
        a.metadata = Some(MediaMetadata {
            duration: Some(10.0),
            ..Default::default()
        });
        a.status = ConversionStatus::Done;

        let mut b = QueueItem::new(PathBuf::from("b.mp4"));
        b.metadata = Some(MediaMetadata {
            duration: Some(30.0),
            ..Default::default()
        });
        b.status = ConversionStatus::Converting;
        b.progress = 0.5;

        // (10 + 15) / 40 = 0.625
        let p = QueueState::overall_progress(&[a, b]);
        assert!((p - 0.625).abs() < 1e-6);
    }
}

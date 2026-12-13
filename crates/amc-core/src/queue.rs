use crate::adjustments::MediaAdjustments;
use crate::audio_routing::AudioRoutingConfig;
use crate::cinema::{DcpItemMetadata, ImageSequenceImport, ImfItemMetadata};
use crate::command::{
    TrimPlan, resolve_output_path, resolve_output_path_with_comment,
    resolve_output_path_with_processing,
};
use crate::crop::CropRect;
use crate::filename::FileNameProcessingSettings;
use crate::group::EncodingGroup;
use crate::loudness::LoudnessConfig;
use crate::metadata::MediaMetadata;
use crate::metadata_edit::MetadataEdits;
use crate::preset::{ExportPreset, PresetOptions};
use crate::subtitles::{SubtitleAttachment, SubtitleConversionMethod};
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

/// Lifecycle state for an automatic post-conversion follow-up task (quality analytics,
/// Whisper subtitle generation + embedding, or rclone cloud upload).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowUpStatus {
    #[default]
    Idle,
    Pending,
    Running(String),
    Done(String),
    Failed(String),
}

impl FollowUpStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Pending | Self::Running(_))
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }
}

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub id: QueueItemId,
    pub source_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub custom_output_stem: Option<String>,
    /// Dynamic collision index (`_2`, `_3`, ...) assigned when multiple items in an
    /// unmerged group would resolve to the same output path (Swift 4.8 `outputNameIndex`).
    pub output_name_index: Option<usize>,
    /// Reserved sequential `{counter}` value captured when added to the queue
    /// (Swift `ConversionPreparationSettings.customCounterValue`) so previews match exports.
    pub custom_counter_value: Option<u64>,
    /// Optional multi-generation recursive re-encoding count (`2..=100`, Swift `recursiveGenerations`).
    pub recursive_generations: Option<u32>,
    /// 1-based generation currently being encoded when `recursive_generations` is active.
    pub recursive_current_generation: Option<u32>,
    pub preset_override: Option<ExportPreset>,
    pub trim: TrimPlan,
    pub crop: Option<CropRect>,
    pub adjustments: Option<MediaAdjustments>,
    pub audio_routing: Option<AudioRoutingConfig>,
    pub loudness_override: Option<LoudnessConfig>,
    pub metadata_edits: Option<MetadataEdits>,
    /// Per-item SMPTE DCP metadata overrides (title, kind, rating, language, annotation).
    pub dcp_metadata: Option<DcpItemMetadata>,
    /// Per-item SMPTE IMF metadata overrides (title, kind, language, annotation).
    pub imf_metadata: Option<ImfItemMetadata>,
    pub comment: Option<String>,
    pub include_date_tag: bool,
    pub subtitle: Option<SubtitleAttachment>,
    pub image_sequence: Option<ImageSequenceImport>,
    /// Optional source URL retained when a clip was downloaded via `yt-dlp` / `yt-dlp-rs`.
    pub source_url: Option<String>,
    pub metadata: Option<MediaMetadata>,
    pub output_metadata: Option<MediaMetadata>,
    pub metadata_loaded: bool,
    pub status: ConversionStatus,
    pub progress: f64,
    pub speed_label: Option<String>,
    pub eta_label: Option<String>,
    pub error_message: Option<String>,
    /// Automatically run quality analytics comparing source and encoded output after conversion.
    pub auto_analytics: bool,
    /// Automatically transcribe encoded output with Whisper (or OCR) after conversion.
    pub auto_transcribe: bool,
    /// Post-conversion subtitle generation method (`Whisper` or `BitmapOcr`).
    pub subtitle_method: SubtitleConversionMethod,
    /// Embed generated SRT subtitles into the encoded output container (`mov_text`/`subrip`).
    pub embed_subtitles: bool,
    /// Automatically upload encoded output via rclone after conversion (overrides global toggle when true).
    pub auto_upload: bool,
    /// When enabled, uploads the original source file instead of the encoded output (Swift `uploadSourceFile`).
    pub upload_source_file: bool,
    /// Optional preferred audio stream index for transcription (selected via TrackPickerSheet).
    pub selected_audio_stream_index: Option<usize>,
    /// Optional preferred bitmap subtitle stream index for OCR (selected via TrackPickerSheet).
    pub selected_bitmap_subtitle_stream_index: Option<usize>,
    /// Per-item waveform video toggle for audio-only files (Swift `waveformVideoEnabled`).
    pub waveform_video_enabled: bool,
    /// Per-item custom background image for audio-only waveform video rendering.
    pub waveform_background_image: Option<PathBuf>,
    pub analytics_status: FollowUpStatus,
    pub subtitle_status: FollowUpStatus,
    pub upload_status: FollowUpStatus,
}

impl QueueItem {
    pub fn new(source_path: PathBuf) -> Self {
        Self {
            id: Uuid::new_v4(),
            source_path,
            output_path: None,
            custom_output_stem: None,
            output_name_index: None,
            custom_counter_value: None,
            recursive_generations: None,
            recursive_current_generation: None,
            preset_override: None,
            trim: TrimPlan::default(),
            crop: None,
            adjustments: None,
            audio_routing: None,
            loudness_override: None,
            metadata_edits: None,
            dcp_metadata: None,
            imf_metadata: None,
            comment: None,
            include_date_tag: false,
            subtitle: None,
            image_sequence: None,
            source_url: None,
            metadata: None,
            output_metadata: None,
            metadata_loaded: false,
            status: ConversionStatus::Waiting,
            progress: 0.0,
            speed_label: None,
            eta_label: None,
            error_message: None,
            auto_analytics: false,
            auto_transcribe: false,
            subtitle_method: SubtitleConversionMethod::Whisper,
            embed_subtitles: false,
            auto_upload: false,
            upload_source_file: false,
            selected_audio_stream_index: None,
            selected_bitmap_subtitle_stream_index: None,
            waveform_video_enabled: false,
            waveform_background_image: None,
            analytics_status: FollowUpStatus::Idle,
            subtitle_status: FollowUpStatus::Idle,
            upload_status: FollowUpStatus::Idle,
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
        let preset = self.effective_preset(global_preset);
        let base = resolve_output_path(
            &self.source_path,
            output_dir,
            preset,
            options,
            self.custom_output_stem.as_deref(),
            overwrite || self.output_name_index.is_some_and(|n| n >= 2),
        );
        apply_output_name_index(base, &self.source_path, preset, self.output_name_index, overwrite)
    }

    pub fn expected_output_path_with_template(
        &self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        filename_template: &str,
        overwrite: bool,
    ) -> PathBuf {
        let preset = self.effective_preset(global_preset);
        let base = resolve_output_path_with_comment(
            &self.source_path,
            output_dir,
            preset,
            options,
            filename_template,
            self.custom_output_stem.as_deref(),
            self.comment.as_deref(),
            overwrite || self.output_name_index.is_some_and(|n| n >= 2),
        );
        apply_output_name_index(base, &self.source_path, preset, self.output_name_index, overwrite)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn expected_output_path_with_processing(
        &self,
        output_dir: &Path,
        global_preset: ExportPreset,
        options: &PresetOptions,
        filename_template: &str,
        processing: &FileNameProcessingSettings,
        counter: Option<u64>,
        overwrite: bool,
    ) -> PathBuf {
        let preset = self.effective_preset(global_preset);
        let framerate = self
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|fr| {
                let fps = fr.as_f64();
                if (fps - fps.round()).abs() < 0.005 {
                    format!("{}p", fps.round() as i64)
                } else {
                    format!("{fps:.2}p")
                }
            });
        let effective_counter = counter.or(self.custom_counter_value);
        let base = resolve_output_path_with_processing(
            &self.source_path,
            output_dir,
            preset,
            options,
            filename_template,
            self.custom_output_stem.as_deref(),
            self.comment.as_deref(),
            framerate.as_deref(),
            effective_counter,
            processing,
            overwrite || self.output_name_index.is_some_and(|n| n >= 2),
        );
        apply_output_name_index(base, &self.source_path, preset, self.output_name_index, overwrite)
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
        self.recursive_current_generation = None;
        self.analytics_status = FollowUpStatus::Idle;
        self.subtitle_status = FollowUpStatus::Idle;
        self.upload_status = FollowUpStatus::Idle;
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

    /// Duration-weighted overall batch progress across standalone items and encoding groups.
    /// Failed and cancelled items contribute neither work nor duration (Swift 4.8 `ConversionQueueState.overallProgress`).
    pub fn overall_progress_with_groups(items: &[QueueItem], groups: &[EncodingGroup]) -> f64 {
        let mut total_weight = 0.0f64;
        let mut completed_weight = 0.0f64;

        for item in items {
            if matches!(
                item.status,
                ConversionStatus::Cancelled | ConversionStatus::Failed
            ) {
                continue;
            }
            let w = item.trimmed_duration();
            total_weight += w;
            completed_weight += match item.status {
                ConversionStatus::Done => w,
                ConversionStatus::Converting => w * item.progress.clamp(0.0, 1.0),
                _ => 0.0,
            };
        }

        for group in groups {
            if group.items.is_empty() {
                continue;
            }
            if group.concat_enabled {
                if matches!(
                    group.status,
                    ConversionStatus::Cancelled | ConversionStatus::Failed
                ) {
                    continue;
                }
                let w = group.total_duration().max(group.items.len() as f64);
                total_weight += w;
                completed_weight += match group.status {
                    ConversionStatus::Done => w,
                    ConversionStatus::Converting => w * group.progress.clamp(0.0, 1.0),
                    _ => 0.0,
                };
            } else {
                for item in &group.items {
                    if matches!(
                        item.status,
                        ConversionStatus::Cancelled | ConversionStatus::Failed
                    ) {
                        continue;
                    }
                    let w = item.trimmed_duration();
                    total_weight += w;
                    completed_weight += match item.status {
                        ConversionStatus::Done => w,
                        ConversionStatus::Converting => w * item.progress.clamp(0.0, 1.0),
                        _ => 0.0,
                    };
                }
            }
        }

        if total_weight <= 0.0 {
            return 0.0;
        }
        (completed_weight / total_weight).clamp(0.0, 1.0)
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

fn apply_output_name_index(
    path: PathBuf,
    source: &Path,
    preset: ExportPreset,
    index: Option<usize>,
    overwrite: bool,
) -> PathBuf {
    let Some(idx) = index.filter(|&n| n >= 2) else {
        return path;
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .map(str::to_string);
    let is_dir_preset = matches!(
        preset,
        ExportPreset::Dcp | ExportPreset::Imf | ExportPreset::ImageSequence
    );
    let make_candidate = |n: usize| -> PathBuf {
        match &ext {
            Some(e) => path.with_file_name(format!("{stem}_{n}.{e}")),
            None => path.with_file_name(format!("{stem}_{n}")),
        }
    };
    let collision_target = |p: &Path| -> PathBuf {
        if is_dir_preset {
            p.with_extension("")
        } else {
            p.to_path_buf()
        }
    };

    let primary = make_candidate(idx);
    let primary_target = collision_target(&primary);
    if primary != source && primary_target != source && (overwrite || !primary_target.exists()) {
        return primary;
    }
    for n in (idx + 1)..(idx + 10_000) {
        let candidate = make_candidate(n);
        let target = collision_target(&candidate);
        if candidate != source && target != source && !target.exists() {
            return candidate;
        }
    }
    primary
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

    #[test]
    fn output_name_index_avoids_disk_collision_when_overwrite_false() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("clip.mov");
        std::fs::write(&src, b"src").unwrap();
        // Pre-existing outputs for base and _2
        std::fs::write(dir.path().join("clip_h264.mp4"), b"existing").unwrap();
        std::fs::write(dir.path().join("clip_h264_2.mp4"), b"existing2").unwrap();

        let mut item = QueueItem::new(src);
        item.output_name_index = Some(2);
        let out = item.expected_output_path(
            dir.path(),
            ExportPreset::H264,
            &PresetOptions::default(),
            false,
        );
        assert_eq!(out, dir.path().join("clip_h264_3.mp4"));
    }
}

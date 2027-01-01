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
use crate::subtitle_routing::SubtitleRoutingConfig;
use crate::subtitles::{SubtitleAttachment, SubtitleConversionMethod};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Classification of the primary shareable file on a queue card (Show / Copy Path / Drag File).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueQuickFileKind {
    /// Completed encoded output file (`ConversionStatus::Done`).
    Encoded,
    /// Completed downloaded source file.
    Downloaded,
    /// Incomplete partial file left on disk after a failed or cancelled download.
    PartialDownload,
}

pub type QueueItemId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversionStatus {
    Downloading,
    Waiting,
    Converting,
    Done,
    Failed,
    Cancelled,
}

impl ConversionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloading => "Downloading",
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

/// Tracks an active, scheduled, or completed web download backed by a main-queue placeholder card.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueDownloadState {
    pub job_id: Uuid,
    pub url: String,
    pub display_title: String,
    #[serde(default)]
    pub engine_label: Option<String>,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub speed: Option<String>,
    #[serde(default)]
    pub eta: Option<String>,
    #[serde(default)]
    pub scheduled_at_utc: Option<u64>,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub requested_section: Option<crate::downloads::DownloadSection>,
    #[serde(default)]
    pub section_padding_secs: f64,
    #[serde(default)]
    pub audio_only: bool,
    #[serde(default)]
    pub is_completed: bool,
    /// yt-dlp-rs failed and yt-dlp took over: why (Swift `downloadEngineFallbackReason`).
    #[serde(default)]
    pub engine_fallback_reason: Option<String>,
    /// Stop was pressed: the downloader is finishing the file; a second press forces it.
    #[serde(default)]
    pub is_stopping: bool,
    /// Recording a live stream (LIVE pill).
    #[serde(default)]
    pub is_live: bool,
    /// Recorded duration of a live recording so far.
    #[serde(default)]
    pub live_recorded_secs: Option<f64>,
    /// Bytes a live recording has written so far.
    #[serde(default)]
    pub live_recorded_bytes: Option<u64>,
    /// yt-dlp-rs `--growing-file` recording: row actions point at it while it is written.
    #[serde(default)]
    pub growing_file: Option<PathBuf>,
    /// Waiting for a scheduled stream or premiere to start (UPCOMING pill).
    #[serde(default)]
    pub waiting_for_stream: bool,
    /// Announced start of the awaited stream (UTC epoch seconds).
    #[serde(default)]
    pub stream_starts_at_utc: Option<u64>,
    /// `--no-overwrites` found this file already downloaded; the row offers Redownload.
    #[serde(default)]
    pub file_already_exists_path: Option<PathBuf>,
    /// Encode automatically once downloaded (per-row toggle, Swift `autoEncodeAfterDownload`).
    #[serde(default)]
    pub auto_encode: bool,
    /// Playlist entry waiting for its turn to download (Swift `isQueuedForDownload`).
    #[serde(default)]
    pub queued_for_download: bool,
    /// Playlist batch this row was queued with (Swift `playlistDownloadBatchID`).
    #[serde(default)]
    pub playlist_batch_id: Option<Uuid>,
}

impl QueueDownloadState {
    /// Which downloader is fetching (or fetched) this row, for tooltips (Swift
    /// `downloadEngineDescription`). `None` while the engine is not known yet.
    pub fn engine_description(&self, downloading: bool) -> Option<String> {
        let engine = self.engine_label.as_deref()?;
        let verb = if downloading { "Downloading" } else { "Downloaded" };
        Some(match self.engine_fallback_reason.as_deref() {
            Some(reason) if engine == "yt-dlp" => {
                format!("{verb} with yt-dlp (yt-dlp-rs failed: {reason})")
            }
            _ => format!("{verb} with {engine}"),
        })
    }

    /// "Recording 1:02:03 · 1.2 GB" for a live recording; parts not known yet are left out
    /// (Swift `liveRecordingText`).
    pub fn live_recording_text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(secs) = self.live_recorded_secs.filter(|s| s.is_finite() && *s >= 0.0) {
            let total = secs as u64;
            parts.push(if total >= 3600 {
                format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
            } else {
                format!("{}:{:02}", total / 60, total % 60)
            });
        }
        if let Some(bytes) = self.live_recorded_bytes.filter(|b| *b > 0) {
            parts.push(crate::format_bytes(bytes));
        }
        if parts.is_empty() {
            return "Recording…".to_string();
        }
        let details = parts.join(" · ");
        if self.growing_file.is_some() {
            format!("Recording growing file {details}")
        } else {
            format!("Recording {details}")
        }
    }

    /// Clears per-attempt live and stop state (Swift `clearLiveState`).
    pub fn clear_live_state(&mut self) {
        self.is_stopping = false;
        self.is_live = false;
        self.live_recorded_secs = None;
        self.live_recorded_bytes = None;
        self.growing_file = None;
        self.waiting_for_stream = false;
        self.stream_starts_at_utc = None;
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
    pub subtitle_routing: Option<SubtitleRoutingConfig>,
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
    /// Live or completed web download metadata when this queue card represents a yt-dlp download.
    pub download: Option<QueueDownloadState>,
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
    /// Per-item preview loop: the trim range, or the whole file when untrimmed. Off by default
    /// (Swift `VideoItem.loopPlayback`).
    pub loop_playback: bool,
    /// Metrics from the last post-conversion auto-analytics run and the encoded file they
    /// measured (Swift `VideoItem.analyticsResults`). In memory only.
    pub analytics_quality: Option<(PathBuf, crate::loudness::VideoQualityMetrics)>,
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
            subtitle_routing: None,
            loudness_override: None,
            metadata_edits: None,
            dcp_metadata: None,
            imf_metadata: None,
            comment: None,
            include_date_tag: false,
            subtitle: None,
            image_sequence: None,
            source_url: None,
            download: None,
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
            loop_playback: false,
            analytics_quality: None,
        }
    }

    /// Creates a main-queue placeholder card representing an active or scheduled web download.
    pub fn new_download_placeholder(download: QueueDownloadState, download_dir: &Path) -> Self {
        let placeholder_name: String = download
            .display_title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
            .trim()
            .to_string();
        let file_stub = if placeholder_name.is_empty() {
            format!("download_{}", download.job_id.simple())
        } else {
            placeholder_name
        };
        let mut item = Self::new(download_dir.join(file_stub));
        item.status = ConversionStatus::Downloading;
        item.progress = download.progress;
        item.source_url = Some(download.url.clone());
        item.download = Some(download);
        item
    }

    pub fn is_downloading(&self) -> bool {
        self.status == ConversionStatus::Downloading
    }

    pub fn is_scheduled_download(&self) -> bool {
        self.status == ConversionStatus::Downloading
            && self
                .download
                .as_ref()
                .is_some_and(|d| d.scheduled_at_utc.is_some())
    }

    pub fn is_downloaded_source(&self) -> bool {
        if self.is_downloading() || !self.source_path.exists() {
            return false;
        }
        match &self.download {
            Some(dl) => dl.is_completed,
            None => self.source_url.is_some(),
        }
    }

    pub fn is_partial_download(&self) -> bool {
        matches!(
            self.status,
            ConversionStatus::Failed | ConversionStatus::Cancelled
        ) && self.download.as_ref().is_some_and(|d| !d.is_completed)
            && self.source_path.exists()
    }

    pub fn has_any_error(&self) -> bool {
        self.error_message.is_some()
            || matches!(self.subtitle_status, FollowUpStatus::Failed(_))
            || matches!(self.upload_status, FollowUpStatus::Failed(_))
            || matches!(self.analytics_status, FollowUpStatus::Failed(_))
    }

    /// Returns `(path, kind)` for the primary shareable file on this queue card:
    /// the encoded output once `Done`, the downloaded source once a download completes,
    /// or the partial file left on disk if a download failed/cancelled mid-way.
    pub fn quick_action_file_path(&self) -> Option<(PathBuf, QueueQuickFileKind)> {
        if self.status == ConversionStatus::Done
            && let Some(out) = &self.output_path
        {
            return Some((out.clone(), QueueQuickFileKind::Encoded));
        }
        if self.is_downloaded_source() {
            return Some((self.source_path.clone(), QueueQuickFileKind::Downloaded));
        }
        if self.is_partial_download() {
            return Some((
                self.source_path.clone(),
                QueueQuickFileKind::PartialDownload,
            ));
        }
        None
    }

    pub fn file_name(&self) -> String {
        if self.status == ConversionStatus::Downloading
            && let Some(dl) = &self.download
            && !dl.display_title.trim().is_empty()
        {
            return dl.display_title.clone();
        }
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
        let is_audio_only = self
            .metadata
            .as_ref()
            .is_some_and(|m| m.video_streams.is_empty() && !m.audio_streams.is_empty());
        let effective = self.effective_preset(global_preset);
        let preset = if is_audio_only && self.waveform_video_enabled && effective != ExportPreset::Av2
        {
            ExportPreset::WaveformVideo
        } else {
            effective
        };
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
        self.analytics_quality = None;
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
                    ConversionStatus::Downloading
                        | ConversionStatus::Cancelled
                        | ConversionStatus::Failed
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
                ConversionStatus::Downloading
                    | ConversionStatus::Cancelled
                    | ConversionStatus::Failed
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
        items.iter().any(|item| item.status.is_terminal())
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

    #[test]
    fn download_engine_description_and_live_recording_text() {
        let mut dl = QueueDownloadState {
            engine_label: Some("yt-dlp-rs".into()),
            ..Default::default()
        };
        assert_eq!(dl.engine_description(true).as_deref(), Some("Downloading with yt-dlp-rs"));
        dl.engine_label = Some("yt-dlp".into());
        dl.engine_fallback_reason = Some("HTTP Error 403".into());
        assert_eq!(
            dl.engine_description(false).as_deref(),
            Some("Downloaded with yt-dlp (yt-dlp-rs failed: HTTP Error 403)")
        );
        dl.engine_label = None;
        assert_eq!(dl.engine_description(true), None);

        assert_eq!(dl.live_recording_text(), "Recording…");
        dl.live_recorded_secs = Some(3723.4);
        assert_eq!(dl.live_recording_text(), "Recording 1:02:03");
        dl.live_recorded_secs = Some(65.0);
        dl.live_recorded_bytes = Some(2048);
        dl.growing_file = Some(PathBuf::from("/dl/live.mov"));
        assert_eq!(dl.live_recording_text(), format!("Recording growing file 1:05 · {}", crate::format_bytes(2048)));
        dl.is_stopping = true;
        dl.waiting_for_stream = true;
        dl.clear_live_state();
        assert!(!dl.is_stopping && !dl.waiting_for_stream && dl.growing_file.is_none());
        assert_eq!(dl.live_recorded_secs, None);
    }

    #[test]
    fn download_placeholder_and_quick_action_file_paths() {
        let dir = tempfile::tempdir().unwrap();
        let dl_state = QueueDownloadState {
            job_id: Uuid::new_v4(),
            url: "https://example.com/watch?v=1".into(),
            display_title: "Vikinger vs. nazister".into(),
            engine_label: Some("yt-dlp".into()),
            stage: "Downloading 1%".into(),
            progress: 0.01,
            speed: Some("472.17KiB/s".into()),
            eta: None,
            scheduled_at_utc: None,
            thumbnail_url: None,
            requested_section: None,
            section_padding_secs: 0.0,
            audio_only: false,
            is_completed: false,
            ..Default::default()
        };
        let mut item = QueueItem::new_download_placeholder(dl_state, dir.path());
        assert!(item.is_downloading());
        assert_eq!(item.file_name(), "Vikinger vs. nazister");
        assert!(item.quick_action_file_path().is_none());
        // Downloading placeholder is not picked up by conversion queue runner or resettable check.
        assert_eq!(QueueState::next_waiting_id(&[item.clone()]), None);
        assert!(!QueueState::has_resettable(&[item.clone()]));

        // Simulate failed download leaving a partial file on disk -> classified as PartialDownload.
        let downloaded = dir.path().join("Vikinger.mp4");
        std::fs::write(&downloaded, b"partial-video").unwrap();
        item.source_path = downloaded.clone();
        item.status = ConversionStatus::Failed;
        item.error_message = Some("Postprocessing failed".into());
        assert!(!item.is_downloaded_source());
        assert!(item.is_partial_download());
        assert!(item.has_any_error());
        assert_eq!(
            item.quick_action_file_path(),
            Some((downloaded.clone(), QueueQuickFileKind::PartialDownload))
        );

        // Simulate clean download completion on disk -> quick_action_file_path points to downloaded source.
        item.status = ConversionStatus::Waiting;
        item.error_message = None;
        if let Some(dl) = item.download.as_mut() {
            dl.is_completed = true;
        }
        assert!(item.is_downloaded_source());
        assert!(!item.is_partial_download());
        assert_eq!(
            item.quick_action_file_path(),
            Some((downloaded, QueueQuickFileKind::Downloaded))
        );

        // Simulate encoding completion -> quick_action_file_path switches to encoded output.
        let encoded = dir.path().join("Vikinger_loop.mp4");
        std::fs::write(&encoded, b"encoded").unwrap();
        item.output_path = Some(encoded.clone());
        item.status = ConversionStatus::Done;
        assert_eq!(
            item.quick_action_file_path(),
            Some((encoded, QueueQuickFileKind::Encoded))
        );
    }
}

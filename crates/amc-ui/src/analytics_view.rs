use crate::design;
use crate::mpv_preview::png_bytes_to_render_image;
use amc_core::{
    AudioPeakReport, AudioPhaseReport, BitrateAnalysisReport, CombinedAnalyticsReport,
    LoudnessConfig, LoudnessMeasurement, LoudnessTarget, QualitySourceRange, QueueItemId,
    SilenceInterval, VideoEventKind, VideoEventReport, VideoQualityMetrics, VmafModel,
    format_bitrate, format_duration, format_timecode, suggest_non_silent_trim,
};
use amc_core::{automatic_bitrate_window, bitrate_window_choices, format_bytes};
use amc_core::{
    AnalysisPresentation, audio_peak_report_json, audio_phase_report_json, loudness_report_json,
    silence_report_json,
};
use amc_media::{
    AnalyticsError, CancelFlag, LoudnessAudioSelector, MediaBinaries, QualityMetricsSelection,
    analyze_audio_peaks_with_options, analyze_audio_phase_with_selector, analyze_bitrate_stream,
    analyze_loudness_with_selector, detect_silence_with_selector, detect_video_events_with_thumbnails,
    extract_frame_png_at, ffmpeg_supports_filter, measure_video_quality_with_selection,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone)]
pub struct AnalyticsItemOption {
    pub id: QueueItemId,
    pub label: String,
    pub source_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub duration: Option<f64>,
    pub fps: Option<f64>,
    /// The encode's trim, applied to the source in quality comparisons.
    pub source_range: Option<QualitySourceRange>,
    /// The source's audio streams, in FFmpeg `0:a:N` order, for the Analyze pickers.
    pub audio_streams: Vec<amc_core::AudioStream>,
    /// Post-conversion auto-analytics metrics and the encoded file they measured
    /// (Swift `VideoItem.analyticsResults`).
    pub auto_quality: Option<(PathBuf, VideoQualityMetrics)>,
}

/// One clip's analysis results, cached while another clip is shown so switching back restores
/// them, and so a job that finishes after a switch still lands on its clip.
#[derive(Debug, Clone, Default)]
struct AnalyticsResultSet {
    loudness_result: Option<LoudnessMeasurement>,
    loudness_reports: Vec<(String, LoudnessMeasurement)>,
    loudness_active: usize,
    silence_results: Option<Vec<SilenceInterval>>,
    quality_result: Option<VideoQualityMetrics>,
    quality_result_pair: Option<(PathBuf, PathBuf)>,
    bitrate_result: Option<BitrateAnalysisReport>,
    bitrate_encoded_result: Option<BitrateAnalysisReport>,
    bitrate_result_is_audio: bool,
    audio_peak_result: Option<AudioPeakReport>,
    audio_phase_result: Option<AudioPhaseReport>,
    video_events_result: Option<VideoEventReport>,
    scene_cut_thumbnails: Vec<Option<Arc<RenderImage>>>,
    report_contexts: ReportContexts,
}

/// What a finished audio analysis measured, for its versioned JSON export (Swift
/// `AnalyticsExporter`): the file, when, and which programs.
#[derive(Debug, Clone)]
struct ReportContext {
    file_name: String,
    file_stem: String,
    timestamp_secs: u64,
    /// One per measured program (one per loudness card; one for silence and peaks).
    presentations: Vec<AnalysisPresentation>,
    /// Silence threshold (dBFS) and minimum duration (s) used for the scan.
    silence_settings: Option<(f64, f64)>,
}

impl ReportContext {
    fn new(path: &Path, presentations: Vec<AnalysisPresentation>) -> Self {
        let name = |p: Option<&std::ffi::OsStr>| p.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Self {
            file_name: name(path.file_name()),
            file_stem: name(path.file_stem()),
            timestamp_secs: amc_core::now_utc_secs(),
            presentations,
            silence_settings: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ReportContexts {
    loudness: Option<ReportContext>,
    silence: Option<ReportContext>,
    peaks: Option<ReportContext>,
    phase: Option<ReportContext>,
}

/// Which per-analysis JSON report to export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnalysisReportKind {
    Loudness,
    Silence,
    Peaks,
    Phase,
}

/// The program a selector reads. The default stream is reported as track 0 (the first audio
/// stream), which is what `[0:a]` and single-stream files use.
fn selector_presentation(selector: &LoudnessAudioSelector) -> AnalysisPresentation {
    match selector {
        LoudnessAudioSelector::Default => AnalysisPresentation::Track(0),
        LoudnessAudioSelector::StreamIndex(i) => AnalysisPresentation::Track(*i),
        LoudnessAudioSelector::MonoPair(l, r) => AnalysisPresentation::Stereo([*l, *r]),
        LoudnessAudioSelector::Surround51(six) => AnalysisPresentation::Surround51(*six),
    }
}

impl AnalyticsResultSet {
    fn is_empty(&self) -> bool {
        self.loudness_result.is_none()
            && self.silence_results.is_none()
            && self.quality_result.is_none()
            && self.bitrate_result.is_none()
            && self.audio_peak_result.is_none()
            && self.audio_phase_result.is_none()
            && self.video_events_result.is_none()
    }
}

/// What an audio analysis reads (Swift `AudioAnalysisConfiguration.Kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioTargetKind {
    Track,
    MonoPair,
    Surround51,
}

impl AudioTargetKind {
    fn label(self) -> &'static str {
        match self {
            Self::Track => "Audio track",
            Self::MonoPair => "Mono pair",
            Self::Surround51 => "5.1 multi-mono",
        }
    }

    fn roles(self) -> &'static [&'static str] {
        match self {
            Self::Track => &["Track"],
            Self::MonoPair => &["Left", "Right"],
            Self::Surround51 => &["Left", "Right", "Center", "LFE", "Left surround", "Right surround"],
        }
    }
}

/// Analyze picker state for one audio analysis: a whole track, or mono tracks per channel role.
#[derive(Debug, Clone, PartialEq)]
struct AudioTargetPicker {
    kind: AudioTargetKind,
    /// Audio-relative stream index for `Track`.
    track: usize,
    /// Audio-relative mono stream index per channel role (pair uses the first two).
    mono: [usize; 6],
}

impl AudioTargetPicker {
    /// Swift defaults: the first track (the first stereo track for phase, or a mono pair when
    /// there is none) and the mono tracks in stream order.
    fn defaults(channels: &[Option<u32>], stereo_only: bool) -> Self {
        let mono: Vec<usize> = (0..channels.len()).filter(|&i| channels[i] == Some(1)).collect();
        let mut roles = [mono.first().copied().unwrap_or(0); 6];
        for (slot, idx) in mono.iter().take(6).enumerate() {
            roles[slot] = *idx;
        }
        let first_stereo = (0..channels.len()).find(|&i| channels[i] == Some(2));
        let kind = if stereo_only && first_stereo.is_none() && mono.len() >= 2 {
            AudioTargetKind::MonoPair
        } else {
            AudioTargetKind::Track
        };
        let track = if stereo_only { first_stereo.unwrap_or(0) } else { 0 };
        Self { kind, track, mono: roles }
    }

    /// This picker switched to `selector` (the roles it doesn't set keep their tracks).
    fn with_selector(&self, selector: &LoudnessAudioSelector) -> Self {
        let mut p = self.clone();
        match selector {
            LoudnessAudioSelector::Default => {}
            LoudnessAudioSelector::StreamIndex(i) => {
                p.kind = AudioTargetKind::Track;
                p.track = *i;
            }
            LoudnessAudioSelector::MonoPair(a, b) => {
                p.kind = AudioTargetKind::MonoPair;
                p.mono[0] = *a;
                p.mono[1] = *b;
            }
            LoudnessAudioSelector::Surround51(ids) => {
                p.kind = AudioTargetKind::Surround51;
                p.mono = *ids;
            }
        }
        p
    }

    fn selector(&self) -> LoudnessAudioSelector {
        match self.kind {
            AudioTargetKind::Track => LoudnessAudioSelector::StreamIndex(self.track),
            AudioTargetKind::MonoPair => LoudnessAudioSelector::MonoPair(self.mono[0], self.mono[1]),
            AudioTargetKind::Surround51 => LoudnessAudioSelector::Surround51(self.mono),
        }
    }
}

/// Which audio analysis an Analyze picker belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioSlot {
    Silence,
    Peaks,
    Phase,
    /// One of the loudness "Audio analyses" cards.
    Loudness(usize),
}

impl AudioSlot {
    fn id(self) -> String {
        match self {
            Self::Silence => "silence".into(),
            Self::Peaks => "peaks".into(),
            Self::Phase => "phase".into(),
            Self::Loudness(i) => format!("loud{i}"),
        }
    }

    /// Phase needs two channels: a stereo track or a mono pair.
    fn stereo_only(self) -> bool {
        self == Self::Phase
    }
}

#[derive(Debug, Clone)]
pub enum AnalyticsEvent {
    ApplyTrim {
        item_id: QueueItemId,
        start: Option<f64>,
        end: Option<f64>,
    },
    ApplyLoudnessTarget {
        item_id: QueueItemId,
        config: LoudnessConfig,
    },
    SeekPreview {
        item_id: QueueItemId,
        time_secs: f64,
    },
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualityChartMetric {
    Auto,
    Vmaf,
    Psnr,
    Ssim,
    Ssimulacra2,
}

impl QualityChartMetric {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Vmaf => "VMAF",
            Self::Psnr => "PSNR",
            Self::Ssim => "SSIM",
            Self::Ssimulacra2 => "SSIMULACRA2",
        }
    }
}

/// Quality metrics that can be run individually (Swift "Additional Metrics").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualityMetricKind {
    Vmaf,
    Psnr,
    Xpsnr,
    Ssim,
    Ssimulacra2,
}

impl QualityMetricKind {
    const ALL: [Self; 5] = [Self::Vmaf, Self::Psnr, Self::Xpsnr, Self::Ssim, Self::Ssimulacra2];

    fn label(self) -> &'static str {
        match self {
            Self::Vmaf => "VMAF",
            Self::Psnr => "PSNR",
            Self::Xpsnr => "XPSNR",
            Self::Ssim => "SSIM",
            Self::Ssimulacra2 => "SSIMULACRA2",
        }
    }

    /// Swift `QualityMetric.description` (SSIM is Rust-only).
    fn description(self) -> &'static str {
        match self {
            Self::Vmaf => "Video Multi-Method Assessment Fusion. Perceptual quality metric developed by Netflix. Scale: 0-100.",
            Self::Psnr => "Peak Signal-to-Noise Ratio. Traditional mathematical quality metric measured in dB.",
            Self::Xpsnr => "Extended PSNR by Fraunhofer HHI. Perceptually weighted PSNR metric measured in dB.",
            Self::Ssim => "Structural Similarity Index. Compares luminance, contrast and structure; 1.0 is identical.",
            Self::Ssimulacra2 => "Perceptual image quality metric by Cloudinary. A perfect match scores 100; severe distortion can produce negative scores.",
        }
    }

    fn is_measured(self, q: &VideoQualityMetrics) -> bool {
        match self {
            Self::Vmaf => q.vmaf.is_some(),
            Self::Psnr => q.psnr_avg.is_some(),
            Self::Xpsnr => q.xpsnr.is_some(),
            Self::Ssim => q.ssim_all.is_some(),
            Self::Ssimulacra2 => q.ssimulacra2.is_some(),
        }
    }
}

pub struct AnalyticsView {
    binaries: MediaBinaries,
    vmaf_available: bool,
    items: Vec<AnalyticsItemOption>,
    selected_item_id: Option<QueueItemId>,
    custom_file_path: Option<PathBuf>,

    // Loudness state
    target_preset: LoudnessTarget,
    loudness_use_encoded: bool,
    /// The report shown in the meter (the active one of `loudness_reports`).
    loudness_result: Option<LoudnessMeasurement>,
    /// One report per "Audio analyses" card, labelled (Swift `LoudnessResults`).
    loudness_reports: Vec<(String, LoudnessMeasurement)>,
    loudness_active: usize,
    /// "Audio analyses" cards: each measures a track, mono pair or 5.1 group as one program.
    loudness_audio: Vec<AudioTargetPicker>,

    // Silence detection state
    silence_noise_db: f64,
    silence_min_duration: f64,
    silence_results: Option<Vec<SilenceInterval>>,

    // Quality comparison state
    quality_ref_override: Option<PathBuf>,
    quality_dist_override: Option<PathBuf>,
    include_psnr: bool,
    include_xpsnr: bool,
    include_ssim: bool,
    include_vmaf: bool,
    include_ssimulacra2: bool,
    compare_at_source_res: bool,
    vmaf_model: VmafModel,
    ssimulacra2_max_frames: usize,
    quality_result: Option<VideoQualityMetrics>,
    /// Reference/encoded pair `quality_result` was measured on (extra metrics merge only
    /// into results for the same pair).
    quality_result_pair: Option<(PathBuf, PathBuf)>,
    quality_chart_metric: QualityChartMetric,
    // Inline paused-frame preview (works for both queue items & custom files)
    preview_frame: Option<(f64, Arc<RenderImage>)>,
    preview_frame_loading: bool,

    // Extended pro analytics (Swift parity: Bitrate, Audio Peak, Stereo Phase, Video Events)
    bitrate_audio_stream: bool,
    /// Averaging window in seconds; zero picks the automatic window.
    bitrate_bucket_secs: f64,
    bitrate_result: Option<BitrateAnalysisReport>,
    bitrate_encoded_result: Option<BitrateAnalysisReport>,
    bitrate_show_keyframes: bool,
    /// Selected chart bar (not bucket) index.
    bitrate_selected_bucket: Option<usize>,
    /// Whether the loaded bitrate reports are for the audio stream.
    bitrate_result_is_audio: bool,
    audio_peak_threshold_dbfs: f64,
    /// Peak markers from the 4× oversampled estimate instead of sample peaks (Swift
    /// "Estimated true peak").
    audio_peak_true_peak: bool,
    audio_peak_tp_threshold: f64,
    /// Channel RMS difference that counts as imbalanced (Swift default 6 dB).
    audio_peak_imbalance_threshold: f64,
    audio_peak_result: Option<AudioPeakReport>,
    /// Export context of the visible Loudness, Silence and Peaks results.
    report_contexts: ReportContexts,
    audio_phase_result: Option<AudioPhaseReport>,
    /// Analyze pickers for Silence, Peaks and Phase.
    silence_audio: AudioTargetPicker,
    peak_audio: AudioTargetPicker,
    phase_audio: AudioTargetPicker,
    /// Selected item and its audio stream count the pickers were last reset for.
    audio_targets_key: Option<(QueueItemId, usize)>,
    /// Results of clips that aren't shown right now.
    result_cache: std::collections::HashMap<QueueItemId, AnalyticsResultSet>,
    /// Clip the running job analyzes (it keeps running if the view switches clips).
    running_item: Option<QueueItemId>,
    video_events_result: Option<VideoEventReport>,
    /// Decoded scene-cut thumbnails, in scene-cut order (Swift `SceneCutAnalysisOutput`).
    scene_cut_thumbnails: Vec<Option<Arc<RenderImage>>>,
    video_event_filter: Option<VideoEventKind>,
    video_event_black_min_dur: f64,
    video_event_black_pic_th: f64,
    video_event_black_pix_th: f64,
    video_event_freeze_min_dur: f64,
    video_event_scene_threshold: f64,
    show_all_silence: bool,
    show_all_video_events: bool,

    // Selective report export modal (Swift `AnalysisReportExportView` parity)
    show_export_modal: bool,
    export_include_loudness: bool,
    export_include_silence: bool,
    export_include_quality: bool,
    export_include_bitrate: bool,
    export_include_audio_peak: bool,
    export_include_audio_phase: bool,
    export_include_video_events: bool,

    // Execution state
    is_running: bool,
    running_label: String,
    cancel_flag: Option<CancelFlag>,
    generation: u64,
    notice: Option<String>,
}

impl Drop for AnalyticsView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<AnalyticsEvent> for AnalyticsView {}

impl AnalyticsView {
    pub fn new(binaries: MediaBinaries, cx: &mut Context<Self>) -> Self {
        let ff_probe = binaries.ffmpeg.clone();
        cx.spawn(async move |this, cx| {
            let vmaf = cx
                .background_executor()
                .spawn(async move {
                    ff_probe
                        .as_deref()
                        .is_some_and(|ff| ffmpeg_supports_filter(ff, "libvmaf"))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.vmaf_available = vmaf;
                cx.notify();
            });
        })
        .detach();
        Self {
            binaries,
            vmaf_available: false,
            items: Vec::new(),
            selected_item_id: None,
            custom_file_path: None,
            target_preset: LoudnessTarget::EbuR128,
            loudness_use_encoded: false,
            loudness_result: None,
            loudness_reports: Vec::new(),
            loudness_active: 0,
            loudness_audio: vec![AudioTargetPicker::defaults(&[], false)],
            silence_noise_db: -40.0,
            silence_min_duration: 0.5,
            silence_results: None,
            quality_ref_override: None,
            quality_dist_override: None,
            include_psnr: true,
            include_xpsnr: true,
            include_ssim: true,
            include_vmaf: false,
            include_ssimulacra2: false,
            compare_at_source_res: true,
            vmaf_model: VmafModel::default(),
            ssimulacra2_max_frames: 30,
            quality_result: None,
            quality_result_pair: None,
            quality_chart_metric: QualityChartMetric::Auto,
            preview_frame: None,
            preview_frame_loading: false,
            bitrate_audio_stream: false,
            bitrate_bucket_secs: 0.0,
            bitrate_result: None,
            bitrate_encoded_result: None,
            bitrate_show_keyframes: true,
            bitrate_selected_bucket: None,
            bitrate_result_is_audio: false,
            audio_peak_threshold_dbfs: -0.5,
            audio_peak_true_peak: false,
            audio_peak_tp_threshold: -1.0,
            audio_peak_imbalance_threshold: 6.0,
            audio_peak_result: None,
            report_contexts: ReportContexts::default(),
            audio_phase_result: None,
            silence_audio: AudioTargetPicker::defaults(&[], false),
            peak_audio: AudioTargetPicker::defaults(&[], false),
            phase_audio: AudioTargetPicker::defaults(&[], true),
            audio_targets_key: None,
            result_cache: std::collections::HashMap::new(),
            running_item: None,
            video_events_result: None,
            scene_cut_thumbnails: Vec::new(),
            video_event_filter: None,
            video_event_black_min_dur: 0.5,
            video_event_black_pic_th: 0.98,
            video_event_black_pix_th: 0.10,
            video_event_freeze_min_dur: 1.0,
            video_event_scene_threshold: 12.0,
            show_all_silence: false,
            show_all_video_events: false,
            show_export_modal: false,
            export_include_loudness: true,
            export_include_silence: true,
            export_include_quality: true,
            export_include_bitrate: true,
            export_include_audio_peak: true,
            export_include_audio_phase: true,
            export_include_video_events: true,
            is_running: false,
            running_label: String::new(),
            cancel_flag: None,
            generation: 0,
            notice: None,
        }
    }

    fn inspect_frame_at(&mut self, secs: f64, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found for frame preview.".into());
            cx.notify();
            return;
        };
        let Some(path) = self.active_file_path() else {
            return;
        };
        let ts = secs.max(0.0);
        let run_gen = self.generation;
        self.preview_frame_loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let img = cx
                .background_executor()
                .spawn(async move {
                    extract_frame_png_at(&ffmpeg, &path, ts, 480, 270)
                        .ok()
                        .and_then(|png| png_bytes_to_render_image(&png))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.generation != run_gen {
                    return;
                }
                view.preview_frame_loading = false;
                if let Some(frame) = img {
                    view.preview_frame = Some((ts, frame));
                } else {
                    view.notice = Some(format!(
                        "Could not extract preview frame at {ts:.2}s."
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn format_iso8601_utc(unix_secs: u64) -> String {
        let base = amc_core::format_utc_timestamp(unix_secs);
        let sec = unix_secs % 60;
        let parts: Vec<&str> = base.split_whitespace().collect();
        if parts.len() >= 2 {
            format!("{}T{}:{sec:02}Z", parts[0], parts[1])
        } else {
            format!("{base}Z")
        }
    }

    pub fn sync_analytics_settings(
        &mut self,
        use_source_res: bool,
        vmaf_model: String,
        ssimulacra2_max_frames: usize,
        cx: &mut Context<Self>,
    ) {
        self.compare_at_source_res = use_source_res;
        self.vmaf_model = VmafModel::from_key(&vmaf_model);
        self.ssimulacra2_max_frames = ssimulacra2_max_frames.clamp(1, 240);
        cx.notify();
    }

    pub fn load_quality_pair(
        &mut self,
        reference: PathBuf,
        distorted: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.stash_results();
        self.custom_file_path = Some(reference.clone());
        self.quality_ref_override = Some(reference);
        self.quality_dist_override = Some(distorted);
        self.generation = self.generation.wrapping_add(1);
        self.clear_results();
        cx.notify();
    }

    pub fn sync_from_app(
        &mut self,
        binaries: MediaBinaries,
        items: Vec<AnalyticsItemOption>,
        focus_item_id: Option<QueueItemId>,
        cx: &mut Context<Self>,
    ) {
        let ff_changed = self.binaries.ffmpeg != binaries.ffmpeg;
        self.binaries = binaries;
        if ff_changed {
            let ff_probe = self.binaries.ffmpeg.clone();
            cx.spawn(async move |this, cx| {
                let vmaf = cx
                    .background_executor()
                    .spawn(async move {
                        ff_probe
                            .as_deref()
                            .is_some_and(|ff| ffmpeg_supports_filter(ff, "libvmaf"))
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.vmaf_available = vmaf;
                    cx.notify();
                });
            })
            .detach();
        }
        self.items = items;
        let items = &self.items;
        self.result_cache.retain(|id, _| items.iter().any(|i| i.id == *id));

        if let Some(target_id) = focus_item_id
            && self.items.iter().any(|i| i.id == target_id)
        {
            if self.selected_item_id != Some(target_id) || self.custom_file_path.is_some() {
                self.stash_results();
                self.selected_item_id = Some(target_id);
                self.custom_file_path = None;
                self.quality_ref_override = None;
                self.quality_dist_override = None;
                self.generation = self.generation.wrapping_add(1);
                self.clear_results();
                self.restore_results();
            }
        } else if self.custom_file_path.is_none()
            && self
                .selected_item_id
                .is_none_or(|id| !self.items.iter().any(|i| i.id == id))
        {
            let next_id = self.items.first().map(|i| i.id);
            if self.selected_item_id != next_id {
                self.stash_results();
                self.selected_item_id = next_id;
                self.quality_ref_override = None;
                self.quality_dist_override = None;
                self.generation = self.generation.wrapping_add(1);
                self.clear_results();
                self.restore_results();
            }
        }
        self.refresh_audio_targets();
        self.seed_auto_quality();
        cx.notify();
    }

    fn clear_results(&mut self) {
        self.loudness_result = None;
        self.loudness_reports.clear();
        self.loudness_active = 0;
        self.silence_results = None;
        self.quality_result = None;
        self.quality_result_pair = None;
        self.bitrate_result = None;
        self.bitrate_encoded_result = None;
        self.bitrate_selected_bucket = None;
        self.audio_peak_result = None;
        self.report_contexts = ReportContexts::default();
        self.audio_phase_result = None;
        self.video_events_result = None;
        self.scene_cut_thumbnails.clear();
        self.preview_frame = None;
        self.preview_frame_loading = false;
        self.notice = None;
        self.refresh_audio_targets();
    }

    /// The clip the visible results belong to; `None` for a picked file.
    fn results_owner(&self) -> Option<QueueItemId> {
        self.selected_item_id.filter(|_| self.custom_file_path.is_none())
    }

    fn take_results(&mut self) -> AnalyticsResultSet {
        AnalyticsResultSet {
            loudness_result: self.loudness_result.take(),
            loudness_reports: std::mem::take(&mut self.loudness_reports),
            loudness_active: self.loudness_active,
            silence_results: self.silence_results.take(),
            quality_result: self.quality_result.take(),
            quality_result_pair: self.quality_result_pair.take(),
            bitrate_result: self.bitrate_result.take(),
            bitrate_encoded_result: self.bitrate_encoded_result.take(),
            bitrate_result_is_audio: self.bitrate_result_is_audio,
            audio_peak_result: self.audio_peak_result.take(),
            audio_phase_result: self.audio_phase_result.take(),
            video_events_result: self.video_events_result.take(),
            scene_cut_thumbnails: std::mem::take(&mut self.scene_cut_thumbnails),
            report_contexts: std::mem::take(&mut self.report_contexts),
        }
    }

    fn put_results(&mut self, set: AnalyticsResultSet) {
        self.loudness_result = set.loudness_result;
        self.loudness_reports = set.loudness_reports;
        self.loudness_active = set.loudness_active;
        self.silence_results = set.silence_results;
        self.quality_result = set.quality_result;
        self.quality_result_pair = set.quality_result_pair;
        self.bitrate_result = set.bitrate_result;
        self.bitrate_encoded_result = set.bitrate_encoded_result;
        self.bitrate_result_is_audio = set.bitrate_result_is_audio;
        self.audio_peak_result = set.audio_peak_result;
        self.audio_phase_result = set.audio_phase_result;
        self.video_events_result = set.video_events_result;
        self.scene_cut_thumbnails = set.scene_cut_thumbnails;
        self.report_contexts = set.report_contexts;
    }

    /// Moves the visible results into the cache of the clip they belong to. Call before the
    /// selection changes.
    fn stash_results(&mut self) {
        let Some(id) = self.results_owner() else {
            return;
        };
        let set = self.take_results();
        if set.is_empty() {
            self.result_cache.remove(&id);
        } else {
            self.result_cache.insert(id, set);
        }
    }

    /// Shows the newly selected clip's cached results, or its auto-analytics quality metrics
    /// when they measured the clip's current output. Call after the selection changed.
    fn restore_results(&mut self) {
        let Some(id) = self.results_owner() else {
            return;
        };
        if let Some(set) = self.result_cache.remove(&id) {
            self.put_results(set);
        }
        self.seed_auto_quality();
        self.apply_bitrate_window();
    }

    /// Shows the clip's auto-analytics metrics when it has no quality result of its own and
    /// they measured its current output.
    fn seed_auto_quality(&mut self) {
        if self.quality_result.is_some() || self.results_owner().is_none() {
            return;
        }
        let seeded = self.selected_item().and_then(|item| {
            let out = item.output_path.as_ref()?;
            let (measured, metrics) = item.auto_quality.as_ref()?;
            (out == measured).then(|| ((item.source_path.clone(), out.clone()), metrics.clone()))
        });
        if let Some((pair, metrics)) = seeded {
            self.quality_result_pair = Some(pair);
            self.quality_result = Some(metrics);
        }
    }

    /// Finishes the running job and gives its result set to `apply`: the visible one when the
    /// job's clip is still shown, otherwise that clip's cached set. Returns whether the result
    /// is visible, so callers only post notices for the clip on screen.
    fn finish_job(
        &mut self,
        run_gen: u64,
        run_item: Option<QueueItemId>,
        apply: impl FnOnce(&mut AnalyticsResultSet),
    ) -> bool {
        self.is_running = false;
        self.cancel_flag = None;
        self.running_item = None;
        // The generation changes on every selection change, so also match by clip: leaving
        // the clip and coming back while the job runs must still show its result.
        let shown = self.generation == run_gen
            || run_item.is_some_and(|id| self.results_owner() == Some(id));
        if shown {
            let mut set = self.take_results();
            apply(&mut set);
            self.put_results(set);
            true
        } else {
            if let Some(id) = run_item {
                apply(self.result_cache.entry(id).or_default());
            }
            false
        }
    }

    /// Stores auto-analytics metrics that finished after the view was synced (with the item's
    /// current output, which the view may not know yet), and shows them when that clip is on
    /// screen without a quality result of its own.
    pub fn receive_auto_quality(
        &mut self,
        item_id: QueueItemId,
        item_output: Option<PathBuf>,
        encoded: PathBuf,
        metrics: VideoQualityMetrics,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.items.iter_mut().find(|i| i.id == item_id) else {
            return;
        };
        item.output_path = item_output;
        item.auto_quality = Some((encoded, metrics));
        self.seed_auto_quality();
        cx.notify();
    }

    /// The running job's label, naming its clip when another clip is shown.
    fn running_label_with_clip(&self) -> String {
        match self.running_item {
            Some(id) if self.results_owner() != Some(id) => {
                let clip = self
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.label.as_str())
                    .unwrap_or("another clip");
                format!("{} ({clip})", self.running_label)
            }
            _ => self.running_label.clone(),
        }
    }

    /// Audio streams of the analyzed file, in `0:a:N` order; empty for a picked file.
    fn audio_streams(&self) -> Vec<amc_core::AudioStream> {
        if self.custom_file_path.is_some() {
            return Vec::new();
        }
        self.selected_item().map(|i| i.audio_streams.clone()).unwrap_or_default()
    }

    /// Audio channel counts of the analyzed file, in `0:a:N` order. Empty for a picked file,
    /// which has no probed streams; its analyses use FFmpeg's default audio stream.
    fn audio_channels(&self) -> Vec<Option<u32>> {
        if self.custom_file_path.is_some() {
            return Vec::new();
        }
        self.selected_item()
            .map(|i| i.audio_streams.iter().map(|a| a.channels).collect())
            .unwrap_or_default()
    }

    /// Resets the Analyze pickers when the selected item or its stream list changes
    /// (metadata can arrive after the item is first listed).
    fn refresh_audio_targets(&mut self) {
        let channels = self.audio_channels();
        let key = self
            .selected_item_id
            .filter(|_| self.custom_file_path.is_none())
            .map(|id| (id, channels.len()));
        if key == self.audio_targets_key {
            return;
        }
        self.audio_targets_key = key;
        self.silence_audio = AudioTargetPicker::defaults(&channels, false);
        self.peak_audio = AudioTargetPicker::defaults(&channels, false);
        self.phase_audio = AudioTargetPicker::defaults(&channels, true);
        self.loudness_audio = vec![AudioTargetPicker::defaults(&channels, false)];
    }

    /// Swift "Add Analysis": the next suggested track, pair or 5.1 group not already chosen.
    fn add_loudness_analysis(&mut self) {
        let channels = self.audio_channels();
        let chosen: Vec<LoudnessAudioSelector> =
            self.loudness_audio.iter().map(AudioTargetPicker::selector).collect();
        let base = AudioTargetPicker::defaults(&channels, false);
        let next = LoudnessAudioSelector::presets(&channels)
            .into_iter()
            .find(|p| !chosen.contains(p))
            .map_or_else(|| base.clone(), |p| base.with_selector(&p));
        self.loudness_audio.push(next);
        self.clear_loudness_reports();
    }

    fn remove_loudness_analysis(&mut self, index: usize) {
        if self.loudness_audio.len() > 1 && index < self.loudness_audio.len() {
            self.loudness_audio.remove(index);
            self.clear_loudness_reports();
        }
    }

    /// The chosen programs changed, so the reports no longer match (Swift clears them too).
    fn clear_loudness_reports(&mut self) {
        self.loudness_reports.clear();
        self.loudness_active = 0;
        self.loudness_result = None;
    }

    fn audio_picker(&self, slot: AudioSlot) -> &AudioTargetPicker {
        match slot {
            AudioSlot::Silence => &self.silence_audio,
            AudioSlot::Peaks => &self.peak_audio,
            AudioSlot::Phase => &self.phase_audio,
            AudioSlot::Loudness(i) => self
                .loudness_audio
                .get(i)
                .or(self.loudness_audio.first())
                .unwrap_or(&self.silence_audio),
        }
    }

    /// Changes an Analyze picker and drops that analysis's result, which no longer matches.
    fn update_audio_picker(&mut self, slot: AudioSlot, f: impl FnOnce(&mut AudioTargetPicker)) {
        let picker = match slot {
            AudioSlot::Silence => &mut self.silence_audio,
            AudioSlot::Peaks => &mut self.peak_audio,
            AudioSlot::Phase => &mut self.phase_audio,
            AudioSlot::Loudness(i) => match self.loudness_audio.get_mut(i) {
                Some(p) => p,
                None => return,
            },
        };
        let before = picker.clone();
        f(picker);
        if *picker == before {
            return;
        }
        match slot {
            AudioSlot::Silence => self.silence_results = None,
            AudioSlot::Peaks => self.audio_peak_result = None,
            AudioSlot::Phase => self.audio_phase_result = None,
            AudioSlot::Loudness(_) => self.clear_loudness_reports(),
        }
    }

    /// The selector an analysis should use, or `Err` with a reason when the picker is invalid.
    /// Files without probed streams use the default audio stream.
    fn audio_selector(&self, slot: AudioSlot) -> Result<LoudnessAudioSelector, &'static str> {
        let channels = self.audio_channels();
        if channels.len() < 2 && !(slot.stereo_only() && channels.first() == Some(&Some(1))) {
            return Ok(LoudnessAudioSelector::Default);
        }
        let picker = self.audio_picker(slot);
        let selector = picker.selector();
        if slot.stereo_only()
            && picker.kind == AudioTargetKind::Track
            && channels.get(picker.track).copied().flatten() != Some(2)
        {
            return Err("Choose a stereo track or two distinct mono tracks.");
        }
        if slot.stereo_only() && picker.kind == AudioTargetKind::Surround51 {
            return Err("Choose a stereo track or two distinct mono tracks.");
        }
        if !selector.is_valid_for(&channels) {
            return Err("Choose a different mono track for each channel.");
        }
        if let AudioSlot::Loudness(i) = slot
            && self.loudness_audio[..i.min(self.loudness_audio.len())]
                .iter()
                .any(|p| p.selector() == selector)
        {
            return Err("These tracks are already included in another analysis.");
        }
        Ok(selector)
    }

    fn selected_item(&self) -> Option<&AnalyticsItemOption> {
        let id = self.selected_item_id?;
        self.items.iter().find(|i| i.id == id)
    }

    fn active_file_path(&self) -> Option<PathBuf> {
        if let Some(p) = &self.custom_file_path {
            return Some(p.clone());
        }
        self.selected_item().map(|i| i.source_path.clone())
    }

    fn effective_quality_pair(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let ref_path = self
            .quality_ref_override
            .clone()
            .or_else(|| self.selected_item().map(|i| i.source_path.clone()));
        let dist_path = self
            .quality_dist_override
            .clone()
            .or_else(|| self.selected_item().and_then(|i| i.output_path.clone()));
        (ref_path, dist_path)
    }

    fn cancel_active(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        self.running_label = "Cancelling…".to_string();
        cx.notify();
    }

    fn run_loudness_analysis(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found. Configure it in Settings → Binaries.".into());
            cx.notify();
            return;
        };
        let path = if self.loudness_use_encoded {
            self.selected_item()
                .and_then(|i| i.output_path.clone())
                .or_else(|| self.active_file_path())
        } else {
            self.active_file_path()
        };
        let Some(path) = path else {
            self.notice = Some("Select a queued clip or choose a file to analyze.".into());
            cx.notify();
            return;
        };

        // One program per "Audio analyses" card; the encoded output and single-stream files use
        // the default audio stream (the cards describe the source's streams).
        let streams = self.audio_streams();
        let programs: Vec<(String, LoudnessAudioSelector)> = if self.loudness_use_encoded || streams.len() < 2 {
            vec![(String::new(), LoudnessAudioSelector::Default)]
        } else {
            let mut programs = Vec::new();
            for i in 0..self.loudness_audio.len() {
                match self.audio_selector(AudioSlot::Loudness(i)) {
                    Ok(sel) => {
                        let label = match &sel {
                            LoudnessAudioSelector::StreamIndex(t) if *t < streams.len() => {
                                audio_track_label(*t, &streams[*t])
                            }
                            other => other.short_label(),
                        };
                        programs.push((label, sel));
                    }
                    Err(reason) => {
                        self.notice = Some(format!("Analysis {}: {reason}", i + 1));
                        cx.notify();
                        return;
                    }
                }
            }
            programs
        };
        let cfg = LoudnessConfig::for_target(self.target_preset);
        let report_path = path.clone();
        let presentations: Vec<AnalysisPresentation> =
            programs.iter().map(|(_, sel)| selector_presentation(sel)).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = if programs.len() > 1 {
            format!("Measuring EBU R128 loudness & True Peak for {} programs…", programs.len())
        } else {
            "Measuring EBU R128 loudness & True Peak…".to_string()
        };
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut reports = Vec::with_capacity(programs.len());
                    for (label, selector) in programs {
                        let m = analyze_loudness_with_selector(
                            &ffmpeg,
                            &path,
                            &cfg,
                            None,
                            &selector,
                            cancel.clone(),
                        )?;
                        reports.push((label, m));
                    }
                    Ok::<_, AnalyticsError>(reports)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(reports) => (Some(reports), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Loudness measurement cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some(reports) = value {
                        r.loudness_result = reports.first().map(|(_, m)| m.clone());
                        r.loudness_reports = reports;
                        r.loudness_active = 0;
                        r.report_contexts.loudness = Some(ReportContext::new(&report_path, presentations));
                    }
                }) {
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_silence_scan(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(path) = self.active_file_path() else {
            self.notice = Some("Select a queued clip or choose a file to scan.".into());
            cx.notify();
            return;
        };

        let selector = match self.audio_selector(AudioSlot::Silence) {
            Ok(sel) => sel,
            Err(reason) => {
                self.notice = Some(reason.into());
                cx.notify();
                return;
            }
        };
        let noise_db = self.silence_noise_db;
        let min_dur = self.silence_min_duration;
        let mut context = ReportContext::new(&path, vec![selector_presentation(&selector)]);
        context.silence_settings = Some((noise_db, min_dur));
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = format!("Scanning silence below {noise_db:.0} dB{}…", audio_target_suffix(&selector));
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    detect_silence_with_selector(&ffmpeg, &path, noise_db, min_dur, &selector, cancel)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(intervals) => (Some(intervals), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Silence scan cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some(intervals) = value {
                        r.silence_results = Some(intervals);
                        context.timestamp_secs = amc_core::now_utc_secs();
                        r.report_contexts.silence = Some(context);
                    }
                }) {
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The encode's trim, when the comparison uses the selected clip's own source and output.
    fn quality_source_range(&self) -> Option<QualitySourceRange> {
        if self.quality_ref_override.is_some() || self.quality_dist_override.is_some() {
            return None;
        }
        self.selected_item().and_then(|i| i.source_range)
    }

    fn metric_available(&self, kind: QualityMetricKind) -> bool {
        match kind {
            QualityMetricKind::Vmaf => self.vmaf_available,
            QualityMetricKind::Ssimulacra2 => self.binaries.ssimulacra2.is_some(),
            _ => true,
        }
    }

    fn run_quality_check(&mut self, cx: &mut Context<Self>) {
        let mut kinds = Vec::new();
        if self.include_psnr {
            kinds.push(QualityMetricKind::Psnr);
        }
        if self.include_xpsnr {
            kinds.push(QualityMetricKind::Xpsnr);
        }
        if self.include_ssim {
            kinds.push(QualityMetricKind::Ssim);
        }
        if self.include_vmaf {
            kinds.push(QualityMetricKind::Vmaf);
        }
        if self.include_ssimulacra2 {
            kinds.push(QualityMetricKind::Ssimulacra2);
        }
        self.start_quality_run(kinds, false, cx);
    }

    /// Runs `kinds`; with `merge`, adds them to the existing results for the same pair
    /// (Swift "Additional Metrics" Run / Run All) instead of replacing them.
    fn start_quality_run(&mut self, kinds: Vec<QualityMetricKind>, merge: bool, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let (Some(ref_path), Some(dist_path)) = self.effective_quality_pair() else {
            self.notice = Some(
                "Convert the clip first or pick both a Reference and an Encoded file to compare."
                    .into(),
            );
            cx.notify();
            return;
        };

        let has = |k: QualityMetricKind| kinds.contains(&k);
        let include_vmaf = has(QualityMetricKind::Vmaf) && self.vmaf_available;
        let ssim2_bin = self.binaries.ssimulacra2.clone();
        let include_ssim2 = has(QualityMetricKind::Ssimulacra2) && ssim2_bin.is_some();
        let selection = QualityMetricsSelection {
            psnr: has(QualityMetricKind::Psnr),
            xpsnr: has(QualityMetricKind::Xpsnr),
            ssim: has(QualityMetricKind::Ssim),
            vmaf: include_vmaf,
            ssimulacra2: include_ssim2,
            ssimulacra2_max_frames: self.ssimulacra2_max_frames.clamp(1, 240),
            compare_at_source_res: self.compare_at_source_res,
            vmaf_model: self.vmaf_model,
            source_range: self.quality_source_range(),
        };
        if !(selection.psnr || selection.xpsnr || selection.ssim || selection.vmaf || selection.ssimulacra2) {
            self.notice = Some("Turn on at least one quality metric.".into());
            cx.notify();
            return;
        }
        let names: Vec<&str> = QualityMetricKind::ALL
            .into_iter()
            .filter(|k| match k {
                QualityMetricKind::Vmaf => selection.vmaf,
                QualityMetricKind::Psnr => selection.psnr,
                QualityMetricKind::Xpsnr => selection.xpsnr,
                QualityMetricKind::Ssim => selection.ssim,
                QualityMetricKind::Ssimulacra2 => selection.ssimulacra2,
            })
            .map(QualityMetricKind::label)
            .collect();
        let pair = (ref_path.clone(), dist_path.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = format!("Computing {}…", names.join(", "));
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    measure_video_quality_with_selection(
                        &ffmpeg,
                        ssim2_bin.as_deref(),
                        &ref_path,
                        &dist_path,
                        selection,
                        cancel,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(metrics) => (Some(metrics), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Video quality check cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some(metrics) = value {
                        let same_pair = r.quality_result_pair.as_ref() == Some(&pair);
                        match r.quality_result.as_mut() {
                            Some(existing) if merge && same_pair => existing.merge_from(metrics),
                            _ => r.quality_result = Some(metrics),
                        }
                        r.quality_result_pair = Some(pair);
                    }
                }) {
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_custom_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_file() })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.stash_results();
                    view.custom_file_path = Some(path);
                    view.selected_item_id = None;
                    view.generation = view.generation.wrapping_add(1);
                    view.clear_results();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_quality_file(&mut self, is_reference: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_file() })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if is_reference {
                        view.quality_ref_override = Some(path);
                    } else {
                        view.quality_dist_override = Some(path);
                    }
                    view.quality_result = None;
                    view.quality_result_pair = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run_bitrate_analysis(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            self.notice = Some("ffprobe binary not found.".into());
            cx.notify();
            return;
        };
        let Some(path) = self.active_file_path() else {
            self.notice = Some("Select a clip or choose a file to analyze.".into());
            cx.notify();
            return;
        };

        // `V` skips attached pictures such as cover art.
        let stream_sel = if self.bitrate_audio_stream { "a:0" } else { "V:0" };
        // The window is applied once both reports are in, so they share one.
        let bucket_secs = 0.0;
        let audio_stream = self.bitrate_audio_stream;
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = if self.bitrate_audio_stream {
            "Analyzing audio packet bitrate…".into()
        } else {
            "Analyzing video packet bitrate & GOP structure…".into()
        };
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    analyze_bitrate_stream(&ffprobe, &path, stream_sel, bucket_secs, cancel)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(report) => (Some(report), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Bitrate analysis cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some(report) = value {
                        r.bitrate_result = Some(report);
                        r.bitrate_encoded_result = None;
                        r.bitrate_result_is_audio = audio_stream;
                    }
                }) {
                    view.apply_bitrate_window();
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Longest duration among the loaded bitrate reports; the chart's shared seconds axis.
    fn bitrate_axis_secs(&self) -> f64 {
        self.bitrate_result
            .iter()
            .chain(self.bitrate_encoded_result.iter())
            .map(|r| r.duration_secs)
            .fold(0.0, f64::max)
    }

    /// The chosen averaging window if it's offered for the loaded duration, else the automatic
    /// one (Swift `BitrateAnalysisView.windowSize`).
    fn effective_bitrate_window(&self) -> f64 {
        let duration = self.bitrate_axis_secs();
        let choice = self.bitrate_bucket_secs;
        if choice > 0.0
            && bitrate_window_choices(duration)
                .iter()
                .any(|w| (w - choice).abs() < 1e-9)
        {
            choice
        } else {
            automatic_bitrate_window(duration)
        }
    }

    /// Re-buckets the loaded reports for the current window without rescanning.
    fn apply_bitrate_window(&mut self) {
        let window = self.effective_bitrate_window();
        for report in self
            .bitrate_result
            .iter_mut()
            .chain(self.bitrate_encoded_result.iter_mut())
        {
            report.set_window(window);
        }
        self.bitrate_selected_bucket = None;
    }

    fn run_bitrate_compare_analysis(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            self.notice = Some("ffprobe binary not found.".into());
            cx.notify();
            return;
        };
        let Some(src_path) = self.active_file_path() else {
            self.notice = Some("Select a clip to analyze.".into());
            cx.notify();
            return;
        };
        let Some(enc_path) = self
            .selected_item()
            .and_then(|it| it.output_path.clone())
            .filter(|p| p.is_file())
        else {
            self.notice = Some("Encode the selected clip first to compare Source vs. Encoded bitrate.".into());
            cx.notify();
            return;
        };

        // `V` skips attached pictures such as cover art.
        let stream_sel = if self.bitrate_audio_stream { "a:0" } else { "V:0" };
        // The window is applied once both reports are in, so they share one.
        let bucket_secs = 0.0;
        let audio_stream = self.bitrate_audio_stream;
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = "Comparing Source vs. Encoded packet bitrate…".into();
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let src_rep = analyze_bitrate_stream(&ffprobe, &src_path, stream_sel, bucket_secs, cancel.clone())?;
                    let enc_rep = analyze_bitrate_stream(&ffprobe, &enc_path, stream_sel, bucket_secs, cancel)?;
                    Ok::<_, AnalyticsError>((src_rep, enc_rep))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(reports) => (Some(reports), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Bitrate comparison cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some((src_rep, enc_rep)) = value {
                        r.bitrate_result = Some(src_rep);
                        r.bitrate_encoded_result = Some(enc_rep);
                        r.bitrate_result_is_audio = audio_stream;
                    }
                }) {
                    view.apply_bitrate_window();
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_audio_peak_analysis(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(path) = self.active_file_path() else {
            self.notice = Some("Select a clip or choose a file to analyze.".into());
            cx.notify();
            return;
        };

        let selector = match self.audio_selector(AudioSlot::Peaks) {
            Ok(sel) => sel,
            Err(reason) => {
                self.notice = Some(reason.into());
                cx.notify();
                return;
            }
        };
        let peak_th = self.audio_peak_threshold_dbfs;
        let true_peak_th = self.audio_peak_true_peak.then_some(self.audio_peak_tp_threshold);
        let context = ReportContext::new(&path, vec![selector_presentation(&selector)]);
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = format!(
            "Scanning audio peaks (threshold {peak_th:.1} dBFS){}…",
            audio_target_suffix(&selector)
        );
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    analyze_audio_peaks_with_options(&ffmpeg, &path, peak_th, &selector, true_peak_th, cancel)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(report) => (Some(report), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Audio peak scan cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some(report) = value {
                        r.audio_peak_result = Some(report);
                        r.report_contexts.peaks = Some(ReportContext { timestamp_secs: amc_core::now_utc_secs(), ..context });
                    }
                }) {
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_audio_phase_analysis(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(path) = self.active_file_path() else {
            self.notice = Some("Select a clip or choose a file to analyze.".into());
            cx.notify();
            return;
        };

        let selector = match self.audio_selector(AudioSlot::Phase) {
            Ok(sel) => sel,
            Err(reason) => {
                self.notice = Some(reason.into());
                cx.notify();
                return;
            }
        };
        let context = ReportContext::new(&path, vec![selector_presentation(&selector)]);
        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = format!("Measuring stereo phase correlation{}…", audio_target_suffix(&selector));
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    analyze_audio_phase_with_selector(&ffmpeg, &path, 0.0, &selector, cancel)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(report) => (Some(report), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Phase analysis cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some(report) = value {
                        r.audio_phase_result = Some(report);
                        r.report_contexts.phase = Some(ReportContext { timestamp_secs: amc_core::now_utc_secs(), ..context });
                    }
                }) {
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_video_events_scan(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(path) = self.active_file_path() else {
            self.notice = Some("Select a clip or choose a file to scan.".into());
            cx.notify();
            return;
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = self.generation;
        let run_item = self.results_owner();
        self.is_running = true;
        self.running_item = run_item;
        self.running_label = "Detecting black frames, freezes & scene cuts…".into();
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        let black_min = self.video_event_black_min_dur;
        let black_pic = self.video_event_black_pic_th;
        let black_pix = self.video_event_black_pix_th;
        let freeze_min = self.video_event_freeze_min_dur;
        let scene_th = self.video_event_scene_threshold;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut report = detect_video_events_with_thumbnails(
                        &ffmpeg,
                        &path,
                        black_min,
                        black_pic,
                        black_pix,
                        freeze_min,
                        scene_th,
                        true,
                        cancel,
                    )?;
                    let thumbs: Vec<Option<Arc<RenderImage>>> =
                        std::mem::take(&mut report.scene_cut_thumbnails)
                            .iter()
                            .map(|jpg| png_bytes_to_render_image(jpg))
                            .collect();
                    Ok::<_, AnalyticsError>((report, thumbs))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (value, notice) = match result {
                    Ok(found) => (Some(found), None),
                    Err(AnalyticsError::Cancelled) => (None, Some("Video event scan cancelled.".to_string())),
                    Err(err) => (None, Some(err.to_string())),
                };
                if view.finish_job(run_gen, run_item, |r| {
                    if let Some((report, thumbs)) = value {
                        r.video_events_result = Some(report);
                        r.scene_cut_thumbnails = thumbs;
                    }
                }) {
                    view.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_combined_report(&self) -> CombinedAnalyticsReport {
        self.build_selective_report(true, true, true, true, true, true, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_selective_report(
        &self,
        inc_loudness: bool,
        inc_silence: bool,
        inc_quality: bool,
        inc_bitrate: bool,
        inc_audio_peak: bool,
        inc_audio_phase: bool,
        inc_video_events: bool,
    ) -> CombinedAnalyticsReport {
        let file_name = self
            .active_file_path()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "Untitled".into());
        CombinedAnalyticsReport {
            file_name,
            loudness: if inc_loudness { self.loudness_result.clone() } else { None },
            silence: if inc_silence { self.silence_results.clone() } else { None },
            quality: if inc_quality { self.quality_result.clone() } else { None },
            bitrate: if inc_bitrate { self.bitrate_result.clone() } else { None },
            audio_peak: if inc_audio_peak { self.audio_peak_result.clone() } else { None },
            audio_phase: if inc_audio_phase { self.audio_phase_result.clone() } else { None },
            video_events: if inc_video_events { self.video_events_result.clone() } else { None },
        }
    }

    /// Whether the card has a finished result with its export context.
    fn can_export_report(&self, kind: AnalysisReportKind) -> bool {
        match kind {
            AnalysisReportKind::Loudness => {
                self.report_contexts.loudness.as_ref().is_some_and(|c| c.presentations.len() == self.loudness_reports.len())
                    && !self.loudness_reports.is_empty()
            }
            AnalysisReportKind::Silence => self.report_contexts.silence.is_some() && self.silence_results.is_some(),
            AnalysisReportKind::Peaks => self.report_contexts.peaks.is_some() && self.audio_peak_result.is_some(),
            AnalysisReportKind::Phase => {
                self.report_contexts.phase.is_some()
                    && self.audio_phase_result.as_ref().is_some_and(|r| r.windows.is_some())
            }
        }
    }

    /// Saves one analysis as Swift's versioned JSON report (`<file>_loudness.json`,
    /// `<file>_audio_silence.json`, `<file>_audio_peaks.json`, `<file>_audio_phase.json`).
    fn export_analysis_report(&mut self, kind: AnalysisReportKind, cx: &mut Context<Self>) {
        let contexts = &self.report_contexts;
        let built = match kind {
            AnalysisReportKind::Loudness => contexts.loudness.as_ref().map(|c| {
                let results: Vec<(AnalysisPresentation, &LoudnessMeasurement)> =
                    c.presentations.iter().copied().zip(self.loudness_reports.iter().map(|(_, m)| m)).collect();
                (format!("{}_loudness.json", c.file_stem), loudness_report_json(&results, &c.file_name, c.timestamp_secs))
            }),
            AnalysisReportKind::Silence => contexts.silence.as_ref().zip(self.silence_results.as_ref()).map(|(c, intervals)| {
                let (threshold, min_dur) = c.silence_settings.unwrap_or((self.silence_noise_db, self.silence_min_duration));
                let presentation = c.presentations.first().copied().unwrap_or(AnalysisPresentation::Track(0));
                (
                    format!("{}_audio_silence.json", c.file_stem),
                    silence_report_json(presentation, threshold, min_dur, intervals, &c.file_name, c.timestamp_secs),
                )
            }),
            AnalysisReportKind::Peaks => contexts.peaks.as_ref().zip(self.audio_peak_result.as_ref()).map(|(c, report)| {
                let presentation = c.presentations.first().copied().unwrap_or(AnalysisPresentation::Track(0));
                (
                    format!("{}_audio_peaks.json", c.file_stem),
                    audio_peak_report_json(report, presentation, self.audio_peak_imbalance_threshold, &c.file_name, c.timestamp_secs),
                )
            }),
            AnalysisReportKind::Phase => contexts.phase.as_ref().zip(self.audio_phase_result.as_ref()).map(|(c, report)| {
                let presentation = c.presentations.first().copied().unwrap_or(AnalysisPresentation::Track(0));
                (
                    format!("{}_audio_phase.json", c.file_stem),
                    audio_phase_report_json(report, presentation, &c.file_name, c.timestamp_secs),
                )
            }),
        };
        match built {
            Some((name, Ok(json))) => self.save_text_export(name, json, cx),
            Some((_, Err(reason))) => {
                self.notice = Some(format!("Export failed: {reason}"));
                cx.notify();
            }
            None => {}
        }
    }

    fn report_export_button(&self, kind: AnalysisReportKind, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = match kind {
            AnalysisReportKind::Loudness => "an-report-loudness",
            AnalysisReportKind::Silence => "an-report-silence",
            AnalysisReportKind::Peaks => "an-report-peaks",
            AnalysisReportKind::Phase => "an-report-phase",
        };
        self.can_export_report(kind).then(|| {
            Button::new(id)
                .ghost()
                .small()
                .label("Export JSON")
                .tooltip("Save this analysis as a versioned JSON report")
                .on_click(cx.listener(move |this, _, _, cx| this.export_analysis_report(kind, cx)))
                .into_any_element()
        })
    }

    fn save_text_export(&mut self, default_name: String, contents: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_file_name(&default_name)
                        .save_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path_bg, contents) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.notice = Some(match res {
                        Ok(()) => format!("Exported analytics to {}", path.display()),
                        Err(e) => format!("Export failed: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn metric_tile(
        &self,
        label: &'static str,
        value: String,
        sub: String,
        accent: Option<Rgba>,
        cx: &App,
    ) -> AnyElement {
        let fg = accent.map(Hsla::from).unwrap_or(cx.theme().foreground);
        let muted = cx.theme().muted_foreground;
        div()
            .flex_1()
            .min_w(px(130.0))
            .p_3()
            .rounded(design::radius::MD)
            .bg(design::surface::SUBSURFACE)
            .border(design::HAIRLINE)
            .border_color(design::ring::SUBTLE)
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(label))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(value),
            )
            .child(div().text_xs().text_color(muted).child(sub))
            .into_any_element()
    }

    /// Comparison summary, timing warnings and the "Additional Metrics" list shown under the
    /// quality results (Swift `AnalyticsResultsView` comparison + `missingMetricsSection`).
    /// Swift's "Analyze" picker: a whole track, a mono pair, or six mono tracks as 5.1. Hidden
    /// when the file has fewer than two audio streams (nothing to choose).
    fn render_audio_target_picker(&self, slot: AudioSlot, cx: &mut Context<Self>) -> Option<AnyElement> {
        let streams = self.audio_streams();
        if streams.len() < 2 {
            return None;
        }
        let theme_muted = cx.theme().muted_foreground;
        let picker = self.audio_picker(slot).clone();
        let mono: Vec<usize> = (0..streams.len()).filter(|&i| streams[i].channels == Some(1)).collect();
        let tracks: Vec<usize> = (0..streams.len())
            .filter(|&i| !slot.stereo_only() || streams[i].channels == Some(2))
            .collect();
        let mut kinds = Vec::new();
        if !tracks.is_empty() {
            kinds.push(AudioTargetKind::Track);
        }
        if mono.len() >= 2 {
            kinds.push(AudioTargetKind::MonoPair);
        }
        if mono.len() >= 6 && !slot.stereo_only() {
            kinds.push(AudioTargetKind::Surround51);
        }
        let error = self.audio_selector(slot).err();
        let sid = slot.id();

        let kind_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(div().text_xs().text_color(theme_muted).child("Analyze:"))
            .children(kinds.into_iter().enumerate().map(|(k, kind)| {
                let b = Button::new(SharedString::from(format!("an-{sid}-kind-{k}")))
                    .xsmall()
                    .label(kind.label());
                let b = if picker.kind == kind { b.primary() } else { b.ghost() };
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.update_audio_picker(slot, |p| p.kind = kind);
                    cx.notify();
                }))
            }));

        let detail = if picker.kind == AudioTargetKind::Track {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(tracks.into_iter().map(|idx| {
                    let b = Button::new(SharedString::from(format!("an-{sid}-track-{idx}")))
                        .xsmall()
                        .label(audio_track_label(idx, &streams[idx]));
                    let b = if picker.track == idx { b.primary() } else { b.ghost() };
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.update_audio_picker(slot, |p| p.track = idx);
                        cx.notify();
                    }))
                }))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(picker.kind.roles().iter().enumerate().map(|(role_idx, role)| {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme_muted)
                                .child(*role),
                        )
                        .children(mono.iter().copied().map(|idx| {
                            let b = Button::new(SharedString::from(format!(
                                "an-{sid}-role-{role_idx}-{idx}"
                            )))
                            .xsmall()
                            .label(format!("A{}", idx + 1))
                            .tooltip(audio_track_label(idx, &streams[idx]));
                            let b = if picker.mono[role_idx] == idx { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.update_audio_picker(slot, |p| p.mono[role_idx] = idx);
                                cx.notify();
                            }))
                        }))
                }))
                .into_any_element()
        };

        Some(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(kind_row)
                .child(detail)
                .when_some(error, |el, reason| {
                    el.child(div().text_xs().text_color(rgb(0xfbbf24)).child(reason))
                })
                .into_any_element(),
        )
    }

    /// Swift's "Audio analyses" cards: each measures one track, mono pair or 5.1 group as a
    /// program. Hidden for the encoded output and for files with fewer than two audio streams.
    fn render_loudness_analyses(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.loudness_use_encoded || self.audio_streams().len() < 2 {
            return None;
        }
        let theme_muted = cx.theme().muted_foreground;
        let removable = self.loudness_audio.len() > 1;
        let cards: Vec<AnyElement> = (0..self.loudness_audio.len())
            .map(|i| {
                let slot = AudioSlot::Loudness(i);
                let valid = self.audio_selector(slot).is_ok();
                let caption = if self.loudness_audio[i].kind == AudioTargetKind::Track {
                    "Measures every channel in this track."
                } else {
                    "Measures these mono tracks together as one program."
                };
                div()
                    .flex_1()
                    .min_w(px(300.0))
                    .p_3()
                    .rounded(design::radius::MD)
                    .bg(design::surface::SUBSURFACE)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Analysis {}", i + 1)),
                            )
                            .when(removable, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("an-loud-remove-{i}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Remove")
                                        .tooltip("Remove this analysis")
                                        .disabled(self.is_running)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove_loudness_analysis(i);
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .children(self.render_audio_target_picker(slot, cx))
                    .when(valid, |el| {
                        el.child(div().text_xs().text_color(theme_muted).child(caption))
                    })
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child("Audio analyses"))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("Add an analysis for each track or channel group you want to measure."),
                                ),
                        )
                        .child(
                            Button::new("an-loud-add")
                                .outline()
                                .xsmall()
                                .label("Add Analysis")
                                .disabled(self.is_running)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_loudness_analysis();
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().flex().flex_wrap().gap_2().children(cards))
                .into_any_element(),
        )
    }

    /// Report picker and Presentation / Integrated / True peak table when several programs
    /// were measured (Swift `LoudnessAnalysisView` results section).
    fn render_loudness_reports(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.loudness_reports.len() < 2 {
            return None;
        }
        let theme_muted = cx.theme().muted_foreground;
        let cell = |w: f32, text: String, bold: bool| {
            div()
                .w(px(w))
                .flex_shrink_0()
                .text_xs()
                .truncate()
                .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(theme_muted))
                .child(text)
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(theme_muted).child("Report:"))
                        .children(self.loudness_reports.iter().enumerate().map(|(i, (label, _))| {
                            let b = Button::new(SharedString::from(format!("an-loud-report-{i}")))
                                .xsmall()
                                .label(label.clone());
                            let b = if self.loudness_active == i { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                if let Some((_, m)) = this.loudness_reports.get(i) {
                                    this.loudness_result = Some(m.clone());
                                    this.loudness_active = i;
                                }
                                cx.notify();
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(cell(240.0, "Presentation".into(), true))
                                .child(cell(110.0, "Integrated".into(), true))
                                .child(cell(110.0, "True peak".into(), true)),
                        )
                        .children(self.loudness_reports.iter().map(|(label, m)| {
                            let integrated = if m.input_i <= -70.0 {
                                "Below gate".to_string()
                            } else {
                                format!("{:.1} LUFS", m.input_i)
                            };
                            div()
                                .flex()
                                .gap_2()
                                .child(cell(240.0, label.clone(), false))
                                .child(cell(110.0, integrated, false))
                                .child(cell(110.0, format!("{:.1} dBTP", m.input_tp), false))
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme_muted)
                        .child("Integrated loudness is gated over each complete selected program; it is not an average of the graph."),
                )
                .into_any_element(),
        )
    }

    /// "Audio levels over time": sample peak bars with an RMS tick per window, on a -90..0
    /// dBFS scale (Swift `LoudnessTimelineView` second chart). Click a bar to seek.
    fn render_audio_levels_chart(&self, levels: &[amc_core::AudioLevelSample], cx: &mut Context<Self>) -> AnyElement {
        const FLOOR_DB: f64 = -90.0;
        const MAX_BARS: usize = 120;
        let theme_muted = cx.theme().muted_foreground;
        let frac = |db: Option<f64>| {
            db.map_or(0.0, |db| ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0) as f32)
        };
        let bars = amc_core::downsample_audio_levels(levels, MAX_BARS);
        let last_time = levels.last().map_or(0.0, |s| s.time_secs + 0.1);
        let max_peak = levels.iter().filter_map(|s| s.peak_dbfs).reduce(f64::max);
        let seek_item_id = self.selected_item_id;
        let swatch = |color: u32, text: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(8.0)).h(px(8.0)).rounded(px(2.0)).bg(rgb(color)))
                .child(text)
        };
        div()
            .mt_1()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(theme_muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Audio levels over time"))
                            .child(swatch(0xa855f7, "Sample peak"))
                            .child(swatch(0x2dd4bf, "RMS")),
                    )
                    .child(format!(
                        "Max {} · 0:00 – {}",
                        max_peak.map_or("−∞ dBFS".into(), |db| format!("{db:.1} dBFS")),
                        format_duration(last_time)
                    )),
            )
            .child(
                div()
                    .w_full()
                    .h(px(74.0))
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .flex()
                    .items_end()
                    .gap(px(1.5))
                    .children(bars.into_iter().enumerate().map(|(i, s)| {
                        let t = s.time_secs;
                        let peak_h = frac(s.peak_dbfs);
                        let rms_h = s.rms_dbfs.map(|db| frac(Some(db)));
                        div()
                            .id(SharedString::from(format!("an-level-bar-{i}")))
                            .flex_1()
                            .h_full()
                            .relative()
                            .flex()
                            .items_end()
                            .cursor_pointer()
                            .when_some(seek_item_id, |el, id| {
                                el.on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(AnalyticsEvent::SeekPreview { item_id: id, time_secs: t });
                                }))
                            })
                            .child(div().w_full().h(relative(peak_h)).rounded(px(1.5)).bg(rgba(0xa855f7bb)))
                            .when_some(rms_h, |col, h| {
                                col.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .bottom(relative(h))
                                        .h(px(2.5))
                                        .rounded(px(1.0))
                                        .bg(rgb(0x2dd4bf)),
                                )
                            })
                    })),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(theme_muted)
                    .child("-90 dBFS")
                    .child("0 dBFS"),
            )
            .child(div().text_xs().text_color(theme_muted).child(
                "Peak and RMS use 100 ms windows across the selected channels. Values below -90 dBFS are shown at the chart floor.",
            ))
            .into_any_element()
    }

    /// Whole-source phase scope: one dot per non-empty mid/side bin, brighter with more samples
    /// (log scale), mid up and side across (Swift `AudioPhaseAnalysisView.phaseScope`).
    fn render_phase_scope(&self, scope: &amc_core::AudioPhaseScope, cx: &mut Context<Self>) -> AnyElement {
        const SIZE: f32 = 120.0;
        const DOT: f32 = 4.0;
        let theme_muted = cx.theme().muted_foreground;
        let dim = scope.dimension.max(2);
        let max = scope.bins.iter().copied().max().unwrap_or(0).max(1) as f64;
        let step = SIZE / (dim - 1) as f32;
        let dots = scope.bins.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, n)| {
            let (row, col) = (i / dim, i % dim);
            let strength = ((*n as f64).ln_1p() / max.ln_1p()) as f32;
            div()
                .absolute()
                .left(px(col as f32 * step - DOT / 2.0))
                .top(px((dim - 1 - row) as f32 * step - DOT / 2.0))
                .w(px(DOT))
                .h(px(DOT))
                .rounded_full()
                .bg(hsla(217.0 / 360.0, 0.91, 0.6, 0.2 + 0.8 * strength))
        });
        let caption = |text: &'static str| div().text_xs().text_color(theme_muted).child(text);
        div()
            .mt_1()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.0))
                    .child(caption("Mid"))
                    .child(
                        div()
                            .relative()
                            .w(px(SIZE))
                            .h(px(SIZE))
                            .flex_shrink_0()
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .child(div().absolute().left_0().right_0().top(px(SIZE / 2.0)).h(px(1.0)).bg(rgba(0x9ca3af66)))
                            .child(div().absolute().top_0().bottom_0().left(px(SIZE / 2.0)).w(px(1.0)).bg(rgba(0x9ca3af66)))
                            .children(dots),
                    )
                    .child(caption("Side")),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child("Whole-source phase scope"))
                    .child(caption(
                        "Each dot shows source-sample density: matching channels form a vertical line; opposite polarity forms a horizontal line. Fixed ±1 full-scale axes; samples outside the display are clamped to its edges.",
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme_muted)
                            .child(format!("Clamped samples: {}", scope.clipped_samples)),
                    ),
            )
            .into_any_element()
    }

    /// Peak marker mode, its threshold, and the channel difference threshold (Swift
    /// `AudioPeakAnalysisView.settings`).
    fn render_peak_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme_muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(theme_muted).child(text);
        let true_peak = self.audio_peak_true_peak;
        let mode_btn = |id: &'static str, text: &'static str, on: bool| {
            let b = Button::new(id).xsmall().label(text);
            if on { b.primary() } else { b.ghost() }
        };
        let thresholds: Vec<AnyElement> = if true_peak {
            [3.0f64, 0.0, -1.0, -3.0, -6.0, -12.0, -20.0]
                .into_iter()
                .map(|db| {
                    let active = (self.audio_peak_tp_threshold - db).abs() < 0.05;
                    let b = Button::new(SharedString::from(format!("an-pktp-{db}")))
                        .xsmall()
                        .label(format!("{db:.0} dBTP"));
                    let b = if active { b.primary() } else { b.ghost() };
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.audio_peak_tp_threshold = db;
                        cx.notify();
                    }))
                    .into_any_element()
                })
                .collect()
        } else {
            [0.0f64, -0.5, -1.0, -3.0, -6.0, -12.0, -20.0]
                .into_iter()
                .map(|db| {
                    let active = (self.audio_peak_threshold_dbfs - db).abs() < 0.05;
                    let b = Button::new(SharedString::from(format!("an-pkth-{db}")))
                        .xsmall()
                        .label(format!("{db:.1} dBFS"));
                    let b = if active { b.primary() } else { b.ghost() };
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.audio_peak_threshold_dbfs = db;
                        cx.notify();
                    }))
                    .into_any_element()
                })
                .collect()
        };
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(label("Peak markers:"))
                    .child(mode_btn("an-pk-sample", "Sample peak", !true_peak).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.audio_peak_true_peak = false;
                            cx.notify();
                        },
                    )))
                    .child(
                        mode_btn("an-pk-true", "Estimated true peak", true_peak)
                            .tooltip("4× oversampled estimate; runs a second pass")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.audio_peak_true_peak = true;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(label(if true_peak { "True-peak threshold:" } else { "Clip Threshold:" }))
                    .children(thresholds),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(label("Channel difference threshold:"))
                    .children([1.0f64, 3.0, 6.0, 10.0, 20.0].into_iter().map(|db| {
                        let active = (self.audio_peak_imbalance_threshold - db).abs() < 0.05;
                        let b = Button::new(SharedString::from(format!("an-pkimb-{db}")))
                            .xsmall()
                            .label(format!("{db:.0} dB"));
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.audio_peak_imbalance_threshold = db;
                            cx.notify();
                        }))
                    })),
            )
            .into_any_element()
    }

    /// Channel levels table, channel difference verdict, and the peak intervals (Swift
    /// `AudioPeakAnalysisView.intervalList`).
    fn render_peak_details(&self, p: &AudioPeakReport, cx: &mut Context<Self>) -> AnyElement {
        const MAX_ROWS: usize = 25;
        let theme_muted = cx.theme().muted_foreground;
        let count = p.channels.len();
        let tp = p.true_peak.as_ref();
        let cell = |w: f32, text: String, header: bool| {
            div()
                .w(px(w))
                .flex_shrink_0()
                .text_xs()
                .when(header, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(theme_muted))
                .child(text)
        };
        let level = |db: f64, unit: &str| {
            if db <= -119.9 { format!("−∞ {unit}") } else { format!("{db:.1} {unit}") }
        };
        let (intervals, unit) = match tp {
            Some(t) => (&t.channel_intervals, "dBTP"),
            None => (&p.channel_intervals, "dBFS"),
        };
        let seek_item = self.selected_item_id;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(count > 0, |el| {
                el.child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child("Channel levels"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(cell(120.0, "Channel".into(), true))
                            .child(cell(
                                130.0,
                                if tp.is_some() { "Estimated true peak" } else { "Sample peak" }.into(),
                                true,
                            ))
                            .child(cell(130.0, "Whole-track RMS".into(), true)),
                    )
                    .children(p.channels.iter().enumerate().map(|(i, ch)| {
                        let peak = match tp.and_then(|t| t.channel_peaks_dbtp.get(i)) {
                            Some(db) => level(*db, "dBTP"),
                            None => level(ch.peak_dbfs, "dBFS"),
                        };
                        div()
                            .flex()
                            .gap_2()
                            .child(cell(120.0, peak_channel_name(ch.channel, count), false))
                            .child(cell(130.0, peak, false))
                            .child(cell(130.0, level(ch.rms_dbfs, "dBFS"), false))
                    }))
            })
            .child(match p.imbalance_db {
                Some(diff) => {
                    let over = diff >= self.audio_peak_imbalance_threshold;
                    div()
                        .text_xs()
                        .text_color(if over { Hsla::from(rgb(0xfbbf24)) } else { theme_muted })
                        .child(format!(
                            "{} ({:.1} dB)",
                            if over {
                                "Channel difference exceeds threshold"
                            } else {
                                "Channel difference is within threshold"
                            },
                            diff
                        ))
                }
                None => div().text_xs().text_color(theme_muted).child("Channel comparison unavailable"),
            })
            .child(div().text_xs().text_color(theme_muted).child(
                "Channel balance compares unweighted whole-track RMS across all decoded channels. Surround and LFE differences may be intentional.",
            ))
            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(match tp {
                Some(t) => format!(
                    "Estimated true-peak intervals (4× oversampled, ≥ {:.0} dBTP): {}",
                    t.threshold_dbtp,
                    intervals.len()
                ),
                None => format!("Peak intervals (≥ {:.1} dBFS): {}", p.clip_threshold_dbfs, intervals.len()),
            }))
            .when(intervals.is_empty(), |el| {
                el.child(div().text_xs().text_color(theme_muted).child(if tp.is_some() {
                    "No estimated true peaks meet this threshold."
                } else {
                    "No sample peaks meet this threshold."
                }))
            })
            .children(intervals.iter().take(MAX_ROWS).enumerate().map(|(i, iv)| {
                let start = iv.start_secs;
                div()
                    .id(SharedString::from(format!("an-pk-iv-{i}")))
                    .flex()
                    .gap_2()
                    .text_xs()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(item_id) = seek_item {
                            cx.emit(AnalyticsEvent::SeekPreview { item_id, time_secs: start });
                        }
                    }))
                    .child(cell(160.0, format!("{} – {}", format_duration(iv.start_secs), format_duration(iv.end_secs)), false))
                    .child(cell(120.0, peak_channel_name(iv.channel, count), false))
                    .child(cell(100.0, level(iv.peak_dbfs, unit), false))
            }))
            .when(intervals.len() > MAX_ROWS, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme_muted)
                        .child(format!("…and {} more", intervals.len() - MAX_ROWS)),
                )
            })
            .into_any_element()
    }

    /// "Averaging window" picker: Automatic plus the windows offered for the loaded duration.
    fn render_bitrate_window_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme_muted = cx.theme().muted_foreground;
        let loaded = self.bitrate_result.is_some();
        let duration = self.bitrate_axis_secs();
        let effective = self.effective_bitrate_window();
        let auto_active = self.bitrate_bucket_secs <= 0.0
            || (loaded && (effective - self.bitrate_bucket_secs).abs() > 1e-9);
        let auto_label = if loaded {
            format!("Automatic ({})", bitrate_window_label(automatic_bitrate_window(duration)))
        } else {
            "Automatic".to_string()
        };
        let auto_btn = Button::new("an-br-win-auto")
            .xsmall()
            .label(auto_label)
            .tooltip("Keeps the chart at or below 1,000 windows");
        let auto_btn = if auto_active { auto_btn.primary() } else { auto_btn.ghost() };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(div().text_xs().text_color(theme_muted).child("Averaging window:"))
            .child(auto_btn.on_click(cx.listener(|this, _, _, cx| {
                this.bitrate_bucket_secs = 0.0;
                this.apply_bitrate_window();
                cx.notify();
            })))
            .children(bitrate_window_choices(duration).into_iter().enumerate().map(|(widx, secs)| {
                let active = !auto_active && (self.bitrate_bucket_secs - secs).abs() < 1e-9;
                let b = Button::new(("an-br-win", widx))
                    .xsmall()
                    .label(bitrate_window_label(secs))
                    .tooltip("Bitrate averaging window");
                let b = if active { b.primary() } else { b.ghost() };
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.bitrate_bucket_secs = secs;
                    this.apply_bitrate_window();
                    cx.notify();
                }))
            }))
            .into_any_element()
    }

    /// Bitrate chart on one seconds axis (each file from its own first frame) plus the
    /// per-file summary table (Swift `BitrateChart` + `BitrateAnalysisView.summary`).
    fn render_bitrate_results(&self, cx: &mut Context<Self>) -> AnyElement {
        const MAX_BARS: usize = 120;
        struct Bar {
            start_secs: f64,
            src: Option<(u64, u32)>,
            enc: Option<(u64, u32)>,
        }
        let Some(br) = self.bitrate_result.as_ref() else {
            return div().into_any_element();
        };
        let theme_muted = cx.theme().muted_foreground;
        let enc_opt = self.bitrate_encoded_result.as_ref();
        let is_video = !self.bitrate_result_is_audio;
        let axis = self.bitrate_axis_secs().max(0.001);
        let window = if br.window_secs > 0.0 { br.window_secs } else { axis };
        let total_windows = br
            .buckets
            .len()
            .max(enc_opt.map_or(0, |e| e.buckets.len()))
            .max(1);
        // Both reports share the window, so bucket i covers the same seconds in each.
        let per_bar = total_windows.div_ceil(MAX_BARS).max(1);
        let bar_count = total_windows.div_ceil(per_bar);
        let slot_secs = per_bar as f64 * window;
        let peak_ref = (br.max_bps.max(enc_opt.map_or(0, |e| e.max_bps)).max(1) as f64 * 1.08) as f32;
        let slot = |r: &BitrateAnalysisReport, i: usize| -> Option<(u64, u32)> {
            let range = r.buckets.get(i * per_bar..((i + 1) * per_bar).min(r.buckets.len()))?;
            (!range.is_empty()).then(|| {
                (
                    range.iter().map(|b| b.bitrate_bps).max().unwrap_or(0),
                    range.iter().map(|b| b.keyframe_count).sum(),
                )
            })
        };
        let bars: Vec<Bar> = (0..bar_count)
            .map(|i| Bar {
                start_secs: i as f64 * slot_secs,
                src: slot(br, i),
                enc: enc_opt.and_then(|e| slot(e, i)),
            })
            .collect();
        let height = |bps: u64| -> f32 {
            let h = (bps as f32 / peak_ref).clamp(0.0, 1.0);
            if bps > 0 { h.max(0.02) } else { 0.0 }
        };
        let show_kf = self.bitrate_show_keyframes && is_video;
        let seek_item_id = self.selected_item_id;
        let sel_idx = self.bitrate_selected_bucket.filter(|&i| i < bars.len());

        let readout = sel_idx.map(|i| {
            let bar = &bars[i];
            let when = if per_bar == 1 {
                format!("{:.2} s", bar.start_secs)
            } else {
                format!(
                    "Peak window in {:.1}–{:.1} s",
                    bar.start_secs,
                    (bar.start_secs + slot_secs).min(axis)
                )
            };
            let value = |v: Option<(u64, u32)>| v.map_or("—".to_string(), |(bps, _)| format_bitrate(bps));
            let mut parts = vec![when, format!("Source: {}", value(bar.src))];
            if enc_opt.is_some() {
                parts.push(format!("Encoded: {}", value(bar.enc)));
            }
            if is_video {
                parts.push(format!("{} KF", bar.src.map_or(0, |(_, k)| k)));
            }
            parts.join(" · ")
        });
        let legend = if enc_opt.is_some() {
            "Blue = Source · Green = Encoded · Lines = averages · Amber = Keyframes · Click a bar to seek"
        } else {
            "Yellow line = Average bitrate · Amber = Keyframes · Click a bar to seek"
        };
        let mut range_label = format!(
            "0:00 – {} · {} window",
            format_duration(axis),
            bitrate_window_label(window)
        );
        if per_bar > 1 {
            range_label.push_str(&format!(" · {per_bar} windows per bar"));
        }

        let mut series: Vec<(&'static str, Rgba, &BitrateAnalysisReport)> =
            vec![("Source", rgb(0x3b82f6), br)];
        if let Some(enc) = enc_opt {
            series.push(("Encoded", rgb(0x22c55e), enc));
        }
        let header = |w: f32, label: &'static str| {
            div()
                .w(px(w))
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme_muted)
                .child(label)
        };
        let cell = |w: f32, value: String| div().w(px(w)).flex_shrink_0().text_sm().child(value);
        let table = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(header(96.0, "File"))
                    .child(header(104.0, "Average"))
                    .child(header(104.0, "Peak"))
                    .child(header(104.0, "Lowest"))
                    .when(is_video, |el| {
                        el.child(header(118.0, "Keyframe interval"))
                            .child(header(80.0, "Keyframes"))
                    })
                    .child(header(90.0, "Size")),
            )
            .children(series.iter().map(|(name, color, r)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().size(px(8.0)).rounded_full().bg(*color))
                            .child(div().text_sm().child(*name)),
                    )
                    .child(cell(104.0, format_bitrate(r.average_bps)))
                    .child(cell(104.0, format_bitrate(r.max_bps)))
                    .child(cell(104.0, format_bitrate(r.min_bps)))
                    .when(is_video, |el| {
                        el.child(cell(118.0, r.keyframe_interval_label()))
                            .child(cell(80.0, r.total_keyframes.to_string()))
                    })
                    .child(cell(90.0, format_bytes(r.total_bytes)))
            }));
        let ratio_note = enc_opt.filter(|_| br.average_bps > 0).map(|enc| {
            format!(
                "Encoded average is {:.1}% of the source average.",
                enc.average_bps as f64 / br.average_bps as f64 * 100.0
            )
        });

        let avg_line = |r: &BitrateAnalysisReport, color: u32| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative((r.average_bps as f32 / peak_ref).clamp(0.0, 0.98)))
                .h(px(1.5))
                .bg(rgba(color))
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .text_color(theme_muted)
                    .child(readout.unwrap_or_else(|| legend.to_string()))
                    .child(range_label),
            )
            .child(
                div()
                    .w_full()
                    .h(px(82.0))
                    .px_2()
                    .py_2()
                    .rounded(px(6.0))
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .relative()
                    .flex()
                    .items_end()
                    .gap(px(if bar_count > 96 { 1.0 } else { 2.0 }))
                    .children(bars.into_iter().enumerate().map(|(i, bar)| {
                        let is_sel = sel_idx == Some(i);
                        let t = bar.start_secs;
                        div()
                            .id(SharedString::from(format!("an-br-bar-{i}")))
                            .flex_1()
                            .h_full()
                            .relative()
                            .flex()
                            .items_end()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.bitrate_selected_bucket = Some(i);
                                if let Some(id) = seek_item_id {
                                    cx.emit(AnalyticsEvent::SeekPreview {
                                        item_id: id,
                                        time_secs: t,
                                    });
                                }
                                cx.notify();
                            }))
                            .when_some(bar.src, |el, (bps, _)| {
                                el.child(
                                    div()
                                        .w_full()
                                        .h(relative(height(bps)))
                                        .rounded(px(2.0))
                                        .bg(if is_sel { rgb(0x60a5fa) } else { rgb(0x3b82f6) }),
                                )
                            })
                            .when_some(bar.enc, |el, (bps, _)| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .h(relative(height(bps)))
                                        .rounded(px(2.0))
                                        .bg(rgba(0x22c55ecc)),
                                )
                            })
                            .when(show_kf && bar.src.is_some_and(|(_, k)| k > 0), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .h(px(3.0))
                                        .rounded(px(1.0))
                                        .bg(rgba(0xfbbf24cc)),
                                )
                            })
                            .when(show_kf && bar.enc.is_some_and(|(_, k)| k > 0), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(4.0))
                                        .left_0()
                                        .right_0()
                                        .h(px(2.0))
                                        .rounded(px(1.0))
                                        .bg(rgba(0x86efacaa)),
                                )
                            })
                    }))
                    .child(avg_line(br, 0xfacc15aa))
                    .when_some(enc_opt, |el, enc| el.child(avg_line(enc, 0x86efacaa))),
            )
            .child(table)
            .when_some(ratio_note, |el, note| {
                el.child(div().text_xs().text_color(theme_muted).child(note))
            })
            .when(enc_opt.is_some(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme_muted)
                        .child("Each file is plotted from its own first frame, so a trimmed output starts at its trim-in point."),
                )
            })
            .into_any_element()
    }

    fn render_quality_comparison(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(q) = self.quality_result.as_ref() else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        let mut out = Vec::new();
        if let Some(c) = &q.comparison {
            out.push(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("Comparison: {}", c.summary()))
                    .into_any_element(),
            );
            for w in &c.warnings {
                out.push(
                    div()
                        .text_xs()
                        .text_color(rgb(0xfbbf24))
                        .child(format!("⚠ {w}"))
                        .into_any_element(),
                );
            }
        }

        let missing: Vec<QualityMetricKind> = QualityMetricKind::ALL
            .into_iter()
            .filter(|k| !k.is_measured(q))
            .collect();
        if missing.is_empty() {
            return out;
        }
        let runnable: Vec<QualityMetricKind> = missing
            .iter()
            .copied()
            .filter(|k| self.metric_available(*k))
            .collect();
        let busy = self.is_running;
        let mut section = div()
            .mt_1()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child("Additional Metrics"),
            );
        for kind in missing {
            let available = self.metric_available(kind);
            section = section.child(
                div()
                    .p_2()
                    .rounded(design::radius::MD)
                    .bg(design::surface::SUBSURFACE)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(kind.label()))
                            .child(div().text_xs().text_color(muted).child(kind.description())),
                    )
                    .child(if available {
                        Button::new(SharedString::from(format!("an-q-add-{}", kind.label())))
                            .outline()
                            .xsmall()
                            .label("Run")
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_quality_run(vec![kind], true, cx);
                            }))
                            .into_any_element()
                    } else {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Tool unavailable")
                            .into_any_element()
                    }),
            );
        }
        if runnable.len() > 1 {
            section = section.child(
                div().child(
                    Button::new("an-q-add-all")
                        .outline()
                        .xsmall()
                        .label("Run All")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_quality_run(runnable.clone(), true, cx);
                        })),
                ),
            );
        }
        out.push(section.into_any_element());
        out
    }
}

impl Render for AnalyticsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;

        let active_path = self.active_file_path();
        let active_name = active_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("No file selected")
            .to_string();

        let target_cfg = LoudnessConfig::for_target(self.target_preset);
        let (target_i, target_lra, target_tp) = target_cfg.effective_targets();
        let (ref_path, dist_path) = self.effective_quality_pair();

        let suggested_trim = if self.custom_file_path.is_none() {
            self.selected_item().and_then(|item| {
                let dur = item.duration?;
                let intervals = self.silence_results.as_deref()?;
                suggest_non_silent_trim(dur, intervals).map(|(s, e)| (item.id, s, e))
            })
        } else {
            None
        };

        let selected_id = if self.custom_file_path.is_none() {
            self.selected_item_id
        } else {
            None
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            // Top bar
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Audio & Video Analytics"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(format!(
                                        "Active clip: {active_name}  ·  LUFS, Silence, Bitrate, Audio Peak/Phase, Video Events, PSNR / XPSNR / SSIM / VMAF / SSIMULACRA2"
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(
                                self.loudness_result.is_some()
                                    || self.silence_results.is_some()
                                    || self.quality_result.is_some()
                                    || self.bitrate_result.is_some()
                                    || self.audio_peak_result.is_some()
                                    || self.audio_phase_result.is_some()
                                    || self.video_events_result.is_some(),
                                |el| {
                                el.child(
                                    Button::new("an-export-json")
                                        .ghost()
                                        .xsmall()
                                        .label("Export JSON")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let r = this.build_combined_report();
                                            this.save_text_export(
                                                "analytics_report.json".into(),
                                                r.to_json(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("an-export-md")
                                        .ghost()
                                        .xsmall()
                                        .label("Export Markdown")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let r = this.build_combined_report();
                                            this.save_text_export(
                                                "analytics_report.md".into(),
                                                r.to_markdown(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("an-export-html")
                                        .outline()
                                        .xsmall()
                                        .label("Export HTML")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let r = this.build_combined_report();
                                            this.save_text_export(
                                                "analytics_report.html".into(),
                                                r.to_html(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("an-export-selective")
                                        .primary()
                                        .xsmall()
                                        .label("Export Report…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_export_modal = true;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(self.is_running, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0x93c5fd))
                                        .child(self.running_label_with_clip()),
                                )
                                .child(
                                    Button::new("analytics-cancel")
                                        .danger()
                                        .small()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_active(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("analytics-pick-file")
                                    .outline()
                                    .small()
                                    .disabled(self.is_running)
                                    .label("Inspect Other File…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_custom_file(cx);
                                    })),
                            )
                            .child(
                                Button::new("analytics-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(AnalyticsEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Clip selector strip
            .when(!self.items.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::surface::PANEL)
                        .border_b(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme_muted)
                                .mr_2()
                                .child("Queue Clip:"),
                        )
                        .children(self.items.iter().map(|item| {
                            let id = item.id;
                            let active =
                                self.custom_file_path.is_none() && selected_id == Some(id);
                            let btn = Button::new(SharedString::from(format!("an-clip-{id}")))
                                .xsmall()
                                .label(item.label.clone());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                if active {
                                    return;
                                }
                                this.stash_results();
                                this.selected_item_id = Some(id);
                                this.custom_file_path = None;
                                this.quality_ref_override = None;
                                this.quality_dist_override = None;
                                this.generation = this.generation.wrapping_add(1);
                                this.clear_results();
                                this.restore_results();
                                cx.notify();
                            }))
                        })),
                )
            })
            // Notice banner
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .text_xs()
                        .text_color(design::banner::WARNING.fg)
                        .child(msg),
                )
            })
            // Inline Paused-Frame Preview bar (Swift Analytics paused-frame inspection parity)
            .when(self.preview_frame.is_some() || self.preview_frame_loading, |el| {
                let sel_id = self.selected_item_id;
                let preview_fps = sel_id
                    .and_then(|id| self.items.iter().find(|i| i.id == id))
                    .and_then(|i| i.fps)
                    .filter(|f| f.is_finite() && *f > 0.0)
                    .unwrap_or(25.0);
                let frame_ts = self.preview_frame.as_ref().map(|(t, _)| *t).unwrap_or(0.0);
                let frame_img = self.preview_frame.as_ref().map(|(_, i)| i.clone());
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_3()
                        .bg(design::surface::SUBSURFACE)
                        .border_b(design::HAIRLINE)
                        .border_color(design::ring::SELECTED)
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .w(px(224.0))
                                .h(px(126.0))
                                .rounded(design::radius::MD)
                                .overflow_hidden()
                                .bg(rgb(0x09090b))
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when_some(frame_img, |box_el, img_handle| {
                                    box_el.child(
                                        img(img_handle)
                                            .size_full()
                                            .object_fit(ObjectFit::Contain),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme_fg)
                                        .child(if self.preview_frame_loading {
                                            "Extracting paused frame…".to_string()
                                        } else {
                                            format!(
                                                "Paused Frame Preview · {} ({:.3}s)",
                                                format_timecode(frame_ts, preview_fps),
                                                frame_ts
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .child(
                                            Button::new("an-prev-back1")
                                                .outline()
                                                .xsmall()
                                                .label("−1s")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.inspect_frame_at((frame_ts - 1.0).max(0.0), cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("an-prev-backf")
                                                .outline()
                                                .xsmall()
                                                .label("−1f")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.inspect_frame_at(
                                                        (frame_ts - 1.0 / preview_fps).max(0.0),
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("an-prev-fwdf")
                                                .outline()
                                                .xsmall()
                                                .label("+1f")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.inspect_frame_at(
                                                        frame_ts + 1.0 / preview_fps,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("an-prev-fwd1")
                                                .outline()
                                                .xsmall()
                                                .label("+1s")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.inspect_frame_at(frame_ts + 1.0, cx);
                                                })),
                                        )
                                        .when_some(sel_id, |row, item_id| {
                                            row.child(
                                                Button::new("an-prev-open-player")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Open in Player →")
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        cx.emit(AnalyticsEvent::SeekPreview {
                                                            item_id,
                                                            time_secs: frame_ts,
                                                        });
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new("an-prev-close")
                                                .ghost()
                                                .xsmall()
                                                .label("Close")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.preview_frame = None;
                                                    this.preview_frame_loading = false;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                )
            })
            // Scrollable main content
            .child(
                div()
                    .id("analytics-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // ── CARD 1: EBU R128 LOUDNESS & TRUE PEAK ────────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("1. EBU R128 Loudness & True Peak"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child(self.target_preset.description()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .when_some(selected_id, |el, id| {
                                                let cfg = target_cfg.clone();
                                                el.child(
                                                    Button::new("an-apply-loudness")
                                                        .outline()
                                                        .small()
                                                        .label(format!(
                                                            "Apply {} to Clip",
                                                            cfg.target.short_label()
                                                        ))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            cx.emit(
                                                                AnalyticsEvent::ApplyLoudnessTarget {
                                                                    item_id: id,
                                                                    config: cfg.clone(),
                                                                },
                                                            );
                                                            this.notice = Some(format!(
                                                                "Set per-clip 2-pass loudness target to {}.",
                                                                cfg.target.label()
                                                            ));
                                                            cx.notify();
                                                        })),
                                                )
                                            })
                                            .when(
                                                self.selected_item()
                                                    .and_then(|i| i.output_path.as_ref())
                                                    .is_some(),
                                                |el| {
                                                    let use_enc = self.loudness_use_encoded;
                                                    el.child({
                                                        let b = Button::new("an-loud-src")
                                                            .xsmall()
                                                            .label("Source");
                                                        let b = if !use_enc { b.primary() } else { b.ghost() };
                                                        b.on_click(cx.listener(|this, _, _, cx| {
                                                            this.loudness_use_encoded = false;
                                                            cx.notify();
                                                        }))
                                                    })
                                                    .child({
                                                        let b = Button::new("an-loud-enc")
                                                            .xsmall()
                                                            .label("Encoded");
                                                        let b = if use_enc { b.primary() } else { b.ghost() };
                                                        b.on_click(cx.listener(|this, _, _, cx| {
                                                            this.loudness_use_encoded = true;
                                                            cx.notify();
                                                        }))
                                                    })
                                                },
                                            )
                                            .children(self.report_export_button(AnalysisReportKind::Loudness, cx))
                                            .child(
                                                Button::new("an-run-loudness")
                                                    .primary()
                                                    .small()
                                                    .disabled(
                                                        self.is_running || active_path.is_none(),
                                                    )
                                                    .label("Measure Loudness")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_loudness_analysis(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .children(self.render_loudness_analyses(cx))
                            // Target standard pills
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .mr_2()
                                            .child("Target Standard:"),
                                    )
                                    .children(LoudnessTarget::PRESETS.iter().copied().map(|t| {
                                        let active = self.target_preset == t;
                                        let btn = Button::new(SharedString::from(format!(
                                            "an-lt-{t:?}"
                                        )))
                                        .xsmall()
                                        .label(t.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.target_preset = t;
                                            cx.notify();
                                        }))
                                    })),
                            )
                            .children(self.render_loudness_reports(cx))
                            // Visual LUFS meter + metrics when available
                            .when_some(self.loudness_result.clone(), |el, m| {
                                let meets = m.meets_target(&target_cfg, 1.0);
                                let peak_clip = m.input_tp > target_tp + 0.1;
                                // Normalize [-48, 0] LUFS to [0.0, 1.0]
                                let bar_frac =
                                    ((m.input_i + 48.0) / 48.0).clamp(0.0, 1.0) as f32;
                                let target_frac =
                                    ((target_i + 48.0) / 48.0).clamp(0.0, 1.0) as f32;

                                let i_accent = if meets {
                                    Some(rgb(0x4ade80))
                                } else {
                                    Some(rgb(0xfbbf24))
                                };
                                let tp_accent = if peak_clip {
                                    Some(rgb(0xf87171))
                                } else {
                                    Some(rgb(0x4ade80))
                                };

                                el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        // Gauge bar
                                        .child(
                                            div()
                                                .w_full()
                                                .h(px(20.0))
                                                .rounded(px(6.0))
                                                .bg(design::surface::WELL)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::SUBTLE)
                                                .relative()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(relative(bar_frac))
                                                        .bg(if peak_clip {
                                                            rgba(0xef444499)
                                                        } else if meets {
                                                            rgba(0x22c55e99)
                                                        } else {
                                                            rgba(0x3b82f699)
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .top_0()
                                                        .bottom_0()
                                                        .left(relative(target_frac))
                                                        .w(px(2.0))
                                                        .bg(rgb(0xfacc15)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .justify_between()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("-48 LUFS")
                                                .child(format!(
                                                    "Target Marker: {target_i:.1} LUFS  ·  Status: {}",
                                                    if meets {
                                                        "Compliant ✓"
                                                    } else if peak_clip {
                                                        "True Peak Exceeds Ceiling"
                                                    } else {
                                                        "Outside ±1.0 LU Target"
                                                    }
                                                ))
                                                .child("0 dBFS"),
                                        )
                                        // Metric tiles
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap_2()
                                                .child(self.metric_tile(
                                                    "Integrated Loudness",
                                                    format!("{:.2} LUFS", m.input_i),
                                                    format!("Target: {target_i:.1} LUFS"),
                                                    i_accent,
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "True Peak",
                                                    format!("{:.2} dBTP", m.input_tp),
                                                    format!("Ceiling: {target_tp:.1} dBTP"),
                                                    tp_accent,
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "Loudness Range (LRA)",
                                                    format!("{:.2} LU", m.input_lra),
                                                    format!("Target LRA: {target_lra:.1} LU"),
                                                    None,
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "Gain to Target",
                                                    if m.input_i.is_finite() {
                                                        format!("{:+.2} dB", target_i - m.input_i)
                                                    } else {
                                                        "N/A".to_string()
                                                    },
                                                    format!("Thresh: {:.1} LUFS", m.input_thresh),
                                                    None,
                                                    cx,
                                                )),
                                        )
                                        // Interactive EBU R128 Momentary/Short-Term Timeline (Swift LoudnessTimelineView parity)
                                        .when(!m.timeline.is_empty(), |el| {
                                            let samples = &m.timeline;
                                            let bar_count = samples.len().min(120);
                                            let step = (samples.len() as f32 / bar_count.max(1) as f32).max(1.0);
                                            let target_line_bottom = ((target_i + 48.0) / 48.0).clamp(0.0, 1.0) as f32;
                                            let last_time = samples.last().map(|s| s.time_secs).unwrap_or(0.0);
                                            let seek_item_id = self.selected_item_id;
                                            let bars: Vec<(usize, f64, f64, f32, Option<f32>)> = (0..bar_count)
                                                .map(|i| {
                                                    let idx = ((i as f32 * step).floor() as usize)
                                                        .min(samples.len() - 1);
                                                    let s = &samples[idx];
                                                    let h = ((s.momentary_lufs + 48.0) / 48.0)
                                                        .clamp(0.04, 1.0) as f32;
                                                    let st_h = s.short_term_lufs.map(|st| {
                                                        ((st + 48.0) / 48.0).clamp(0.04, 1.0) as f32
                                                    });
                                                    (i, s.time_secs, s.momentary_lufs, h, st_h)
                                                })
                                                .collect();
                                            let has_short_term = bars.iter().any(|b| b.4.is_some());
                                            el.child(
                                                div()
                                                    .mt_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child(if has_short_term {
                                                                "Momentary (bars) + Short-Term 3s (cyan dots) Loudness Over Time (click to seek)"
                                                            } else {
                                                                "Momentary Loudness Over Time (EBU R128 · click to seek preview)"
                                                            })
                                                            .child(format!("{} samples · 0:00 – {}", samples.len(), format_duration(last_time))),
                                                    )
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .h(px(74.0))
                                                            .px_2()
                                                            .py_1()
                                                            .rounded(px(6.0))
                                                            .bg(design::surface::WELL)
                                                            .border(design::HAIRLINE)
                                                            .border_color(design::ring::SUBTLE)
                                                            .relative()
                                                            .flex()
                                                            .items_end()
                                                            .gap(px(1.5))
                                                            .children(bars.into_iter().map(|(i, t, lufs, h, st_h)| {
                                                                let color = if lufs > target_i + 3.0 {
                                                                    rgb(0xf87171)
                                                                } else if lufs > target_i + 1.0 {
                                                                    rgb(0xfbbf24)
                                                                } else {
                                                                    rgb(0x4ade80)
                                                                };
                                                                div()
                                                                    .id(SharedString::from(format!("an-lufs-bar-{i}")))
                                                                    .flex_1()
                                                                    .h_full()
                                                                    .relative()
                                                                    .flex()
                                                                    .items_end()
                                                                    .cursor_pointer()
                                                                    .when_some(seek_item_id, |el, id| {
                                                                        el.on_click(cx.listener(move |_, _, _, cx| {
                                                                            cx.emit(AnalyticsEvent::SeekPreview {
                                                                                item_id: id,
                                                                                time_secs: t,
                                                                            });
                                                                        }))
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .w_full()
                                                                            .h(relative(h))
                                                                            .rounded(px(1.5))
                                                                            .bg(color),
                                                                    )
                                                                    .when_some(st_h, |col, sth| {
                                                                        col.child(
                                                                            div()
                                                                                .absolute()
                                                                                .left_0()
                                                                                .right_0()
                                                                                .bottom(relative(sth))
                                                                                .h(px(2.5))
                                                                                .rounded(px(1.0))
                                                                                .bg(rgb(0x38bdf8)),
                                                                        )
                                                                    })
                                                            }))
                                                            // Horizontal Target LUFS reference line
                                                            .child(
                                                                div()
                                                                    .absolute()
                                                                    .left_0()
                                                                    .right_0()
                                                                    .bottom(relative(target_line_bottom))
                                                                    .h(px(1.5))
                                                                    .bg(rgba(0xfacc15cc)),
                                                            ),
                                                    )
                                                    .when(last_time < 60.0, |el| {
                                                        el.child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(rgb(0xfbbf24))
                                                                .child("Loudness range (LRA) is not considered stable for programs shorter than one minute."),
                                                        )
                                                    }),
                                            )
                                        })
                                        .when(!m.levels.is_empty(), |el| {
                                            el.child(self.render_audio_levels_chart(&m.levels, cx))
                                        }),
                                )
                            }),
                    )
                    // ── CARD 2: SILENCE DETECTION ────────────────────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("2. Silence Detection"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Locate silent gaps or leading/trailing dead air using FFmpeg silencedetect."),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .when_some(suggested_trim, |el, (item_id, start, end)| {
                                                el.child(
                                                    Button::new("an-trim-silence")
                                                        .outline()
                                                        .small()
                                                        .label("Trim Leading/Trailing Silence")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.emit(AnalyticsEvent::ApplyTrim {
                                                                    item_id,
                                                                    start,
                                                                    end,
                                                                });
                                                                this.notice = Some(
                                                                    "Applied non-silent trim range to queue clip.".into(),
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                            })
                                            .children(self.report_export_button(AnalysisReportKind::Silence, cx))
                                            .child(
                                                Button::new("an-run-silence")
                                                    .primary()
                                                    .small()
                                                    .disabled(
                                                        self.is_running
                                                            || active_path.is_none()
                                                            || self.audio_selector(AudioSlot::Silence).is_err(),
                                                    )
                                                    .label("Scan Silence")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_silence_scan(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .children(self.render_audio_target_picker(AudioSlot::Silence, cx))
                            // Threshold + min duration pills
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_4()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .mr_1()
                                                    .child("Threshold:"),
                                            )
                                            .children([-30.0_f64, -40.0, -50.0, -60.0].into_iter().map(|db| {
                                                let active = (self.silence_noise_db - db).abs() < 0.5;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "sil-db-{}",
                                                    db as i32
                                                )))
                                                .xsmall()
                                                .label(format!("{db:.0} dB"));
                                                let btn = if active { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.silence_noise_db = db;
                                                    cx.notify();
                                                }))
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .mr_1()
                                                    .child("Min Duration:"),
                                            )
                                            .children([0.3_f64, 0.5, 1.0, 2.0].into_iter().map(|dur| {
                                                let active = (self.silence_min_duration - dur).abs() < 0.05;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "sil-dur-{}",
                                                    (dur * 10.0) as i32
                                                )))
                                                .xsmall()
                                                .label(format!("{dur:.1}s"));
                                                let btn = if active { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.silence_min_duration = dur;
                                                    cx.notify();
                                                }))
                                            })),
                                    ),
                            )
                            .when_some(self.silence_results.clone(), |el, intervals| {
                                if intervals.is_empty() {
                                    el.child(
                                        div()
                                            .p_3()
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .text_xs()
                                            .text_color(rgb(0x86efac))
                                            .child("No silence intervals detected above the configured minimum duration."),
                                    )
                                } else {
                                    let active_dur = self
                                        .selected_item_id
                                        .and_then(|id| self.items.iter().find(|i| i.id == id))
                                        .and_then(|i| i.duration)
                                        .filter(|&d| d > 0.1)
                                        .or_else(|| {
                                            intervals
                                                .iter()
                                                .filter_map(|s| s.end.or(Some(s.start + 1.0)))
                                                .fold(None, |acc: Option<f64>, v| {
                                                    Some(acc.map_or(v, |a| a.max(v)))
                                                })
                                        })
                                        .unwrap_or(1.0);
                                    let sel_for_sil = self.selected_item_id;
                                    el.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            // Visual silence timeline bar (green = audio, amber = silence)
                                            .child(
                                                div()
                                                    .relative()
                                                    .w_full()
                                                    .h(px(18.0))
                                                    .rounded(design::radius::SM)
                                                    .overflow_hidden()
                                                    .bg(rgba(0x22c55e33))
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::ring::SUBTLE)
                                                    .children(intervals.iter().map(|seg| {
                                                        let start_frac = (seg.start / active_dur)
                                                            .clamp(0.0, 0.992)
                                                            as f32;
                                                        let end_s = seg.end.unwrap_or(active_dur);
                                                        let rem = (1.0 - start_frac as f64).max(0.0);
                                                        let width_frac = ((end_s - seg.start)
                                                            .max(0.0)
                                                            / active_dur)
                                                            .clamp(0.008_f64.min(rem), rem)
                                                            as f32;
                                                        div()
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .left(relative(start_frac))
                                                            .w(relative(width_frac))
                                                            .bg(rgba(0xf59e0bcc))
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child(if intervals.len() > 16 {
                                                        format!(
                                                            "Found {} silent intervals (showing first 16 · click to jump in Preview):",
                                                            intervals.len()
                                                        )
                                                    } else {
                                                        format!(
                                                            "Found {} silent interval(s) (click to jump in Preview):",
                                                            intervals.len()
                                                        )
                                                    }),
                                            )
                                            .children(
                                                intervals
                                                    .iter()
                                                    .enumerate()
                                                    .take(if self.show_all_silence {
                                                        intervals.len()
                                                    } else {
                                                        16
                                                    })
                                                    .map(
                                                |(idx, seg)| {
                                                    let start_t = seg.start;
                                                    let end_lbl = seg
                                                        .end
                                                        .map(format_duration)
                                                        .unwrap_or_else(|| "EOF".to_string());
                                                    let dur_lbl = seg
                                                        .effective_duration()
                                                        .map(|d| format!("{d:.2}s"))
                                                        .unwrap_or_else(|| "to end".to_string());
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "an-sil-row-{idx}"
                                                        )))
                                                        .px_3()
                                                        .py(px(5.0))
                                                        .rounded(design::radius::SM)
                                                        .bg(design::surface::SUBSURFACE)
                                                        .border(design::HAIRLINE)
                                                        .border_color(design::ring::SUBTLE)
                                                        .when(sel_for_sil.is_some(), |d| {
                                                            d.hover(|s| {
                                                                s.bg(design::surface::CAPSULE_HOVER)
                                                            })
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(
                                                                move |_, _, _, cx| {
                                                                    if let Some(item_id) =
                                                                        sel_for_sil
                                                                    {
                                                                        cx.emit(
                                                                            AnalyticsEvent::SeekPreview {
                                                                                item_id,
                                                                                time_secs: start_t,
                                                                            },
                                                                        );
                                                                    }
                                                                },
                                                            ))
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .text_xs()
                                                        .child(format!(
                                                            "#{}  {} → {}",
                                                            idx + 1,
                                                            format_duration(seg.start),
                                                            end_lbl
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_color(rgb(0xfbbf24))
                                                                .child(format!("Duration: {dur_lbl}")),
                                                        )
                                                },
                                            ))
                                            .when(intervals.len() > 16, |list| {
                                                let total = intervals.len();
                                                let showing_all = self.show_all_silence;
                                                list.child(
                                                    Button::new("an-sil-toggle-all")
                                                        .ghost()
                                                        .xsmall()
                                                        .label(if showing_all {
                                                            "Show First 16".to_string()
                                                        } else {
                                                            format!("Show All {total} Intervals")
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.show_all_silence = !this.show_all_silence;
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                                }
                            }),
                    )
                    // ── CARD 3: VIDEO QUALITY METRICS (PSNR / SSIM / VMAF) ───────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("3. Video Quality Comparison (PSNR / XPSNR / SSIM / VMAF / SSIMULACRA2)"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Compare encoded output against original source (auto-scales mismatched resolutions via scale2ref)."),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .child({
                                                let btn = Button::new("an-psnr-toggle")
                                                    .xsmall()
                                                    .label(if self.include_psnr { "PSNR: On" } else { "PSNR: Off" });
                                                let btn = if self.include_psnr { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.include_psnr = !this.include_psnr;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let btn = Button::new("an-xpsnr-toggle")
                                                    .xsmall()
                                                    .label(if self.include_xpsnr { "XPSNR: On" } else { "XPSNR: Off" });
                                                let btn = if self.include_xpsnr { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.include_xpsnr = !this.include_xpsnr;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let btn = Button::new("an-ssim-toggle")
                                                    .xsmall()
                                                    .label(if self.include_ssim { "SSIM: On" } else { "SSIM: Off" });
                                                let btn = if self.include_ssim { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.include_ssim = !this.include_ssim;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let btn = Button::new("an-srcres-toggle")
                                                    .xsmall()
                                                    .label(if self.compare_at_source_res { "Source Res" } else { "Encoded Res" });
                                                let btn = if self.compare_at_source_res { btn.outline() } else { btn.ghost() };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.compare_at_source_res = !this.compare_at_source_res;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let lbl = if !self.vmaf_available {
                                                    "VMAF (unavailable)"
                                                } else if self.include_vmaf {
                                                    "VMAF: On"
                                                } else {
                                                    "VMAF: Off"
                                                };
                                                let btn = Button::new("an-vmaf-toggle")
                                                    .xsmall()
                                                    .disabled(!self.vmaf_available)
                                                    .label(lbl);
                                                let btn = if self.include_vmaf && self.vmaf_available
                                                {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.include_vmaf = !this.include_vmaf;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let s2_avail = self.binaries.ssimulacra2.is_some();
                                                let lbl = if !s2_avail {
                                                    "SSIMULACRA2 (install ssimulacra2_rs)"
                                                } else if self.include_ssimulacra2 {
                                                    "SSIMULACRA2: On"
                                                } else {
                                                    "SSIMULACRA2: Off"
                                                };
                                                let btn = Button::new("an-ssim2-toggle")
                                                    .xsmall()
                                                    .disabled(!s2_avail)
                                                    .label(lbl);
                                                let btn = if self.include_ssimulacra2 && s2_avail {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.include_ssimulacra2 =
                                                        !this.include_ssimulacra2;
                                                    cx.notify();
                                                }))
                                            })
                                            .child(
                                                Button::new("an-run-quality")
                                                    .primary()
                                                    .small()
                                                    .disabled(
                                                        self.is_running
                                                            || ref_path.is_none()
                                                            || dist_path.is_none(),
                                                    )
                                                    .label("Measure Quality")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_quality_check(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            // Reference & Distorted selectors
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(240.0))
                                            .p_3()
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Reference (Original)"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .truncate()
                                                            .child(
                                                                ref_path
                                                                    .as_ref()
                                                                    .and_then(|p| p.file_name())
                                                                    .and_then(|n| n.to_str())
                                                                    .unwrap_or("Not selected")
                                                                    .to_string(),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                Button::new("an-pick-ref")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Choose…")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.pick_quality_file(true, cx);
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(240.0))
                                            .p_3()
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Encoded / Distorted"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .truncate()
                                                            .child(
                                                                dist_path
                                                                    .as_ref()
                                                                    .and_then(|p| p.file_name())
                                                                    .and_then(|n| n.to_str())
                                                                    .unwrap_or("Convert clip or choose file")
                                                                    .to_string(),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                Button::new("an-pick-dist")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Choose…")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.pick_quality_file(false, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .when_some(self.quality_source_range(), |el, r| {
                                let end = r
                                    .end
                                    .map(format_duration)
                                    .unwrap_or_else(|| "end".to_string());
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child(format!(
                                            "Source range from the encode's trim: {} – {end}",
                                            format_duration(r.start)
                                        )),
                                )
                            })
                            // Results tiles
                            .when_some(self.quality_result.clone(), |el, q| {
                                let psnr_str = match q.psnr_avg {
                                    Some(v) if v.is_infinite() => "∞ dB".to_string(),
                                    Some(v) => format!("{v:.2} dB"),
                                    None => "—".to_string(),
                                };
                                let xpsnr_str = match q.xpsnr {
                                    Some(v) if v.is_infinite() => "∞ dB".to_string(),
                                    Some(v) => format!("{v:.2} dB"),
                                    None => "—".to_string(),
                                };
                                let ssim_str = match q.ssim_all {
                                    Some(v) => format!("{v:.4} ({:.1}%)", v * 100.0),
                                    None => "—".to_string(),
                                };
                                let vmaf_str = match q.vmaf {
                                    Some(v) => format!("{v:.2} / 100"),
                                    None => {
                                        if self.include_vmaf {
                                            "—".to_string()
                                        } else {
                                            "Skipped".to_string()
                                        }
                                    }
                                };
                                let ssim2_str = match q.ssimulacra2 {
                                    Some(v) => format!("{v:.2} / 100"),
                                    None => {
                                        if self.include_ssimulacra2 {
                                            "—".to_string()
                                        } else {
                                            "Skipped".to_string()
                                        }
                                    }
                                };
                                let ssim2_sub = match (
                                    q.ssimulacra2_min,
                                    q.ssimulacra2_p5,
                                    q.ssimulacra2_frames,
                                ) {
                                    (Some(mn), Some(p5), Some(n)) => {
                                        format!("min {mn:.1} · p5 {p5:.1} ({n} frames)")
                                    }
                                    _ => "> 80 is visually transparent".into(),
                                };
                                let psnr_sub = match (q.psnr_y, q.psnr_u, q.psnr_v) {
                                    (Some(y), Some(u), Some(v)) => {
                                        let fmt_p = |x: f64| {
                                            if x.is_infinite() {
                                                "∞".to_string()
                                            } else {
                                                format!("{x:.1}")
                                            }
                                        };
                                        let range = match (q.psnr_min, q.psnr_max) {
                                            (Some(mn), Some(mx)) => {
                                                format!(" · {}-{}", fmt_p(mn), fmt_p(mx))
                                            }
                                            _ => String::new(),
                                        };
                                        format!("Y {} U {} V {}{range}", fmt_p(y), fmt_p(u), fmt_p(v))
                                    }
                                    _ => "> 40 dB is very high".into(),
                                };
                                el.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(self.metric_tile(
                                            "PSNR (Average)",
                                            psnr_str,
                                            psnr_sub,
                                            Some(rgb(0x93c5fd)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "XPSNR (Perceptual)",
                                            xpsnr_str,
                                            "> 42 dB is high quality".into(),
                                            q.xpsnr.map(|_| rgb(0x38bdf8)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "SSIM (All Planes)",
                                            ssim_str,
                                            "> 0.98 is near-transparent".into(),
                                            Some(rgb(0x86efac)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "VMAF (Perceptual)",
                                            vmaf_str,
                                            "> 93 is visually transparent".into(),
                                            q.vmaf.map(|_| rgb(0xc084fc)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "SSIMULACRA2",
                                            ssim2_str,
                                            ssim2_sub,
                                            q.ssimulacra2.map(|_| rgb(0xf472b6)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "Overall Verdict",
                                            q.quality_verdict().to_string(),
                                            "Based on measured metrics".into(),
                                            Some(rgb(0xfde047)),
                                            cx,
                                        )),
                                )
                                // Per-frame Quality Timeline Inspection (Swift QualityInspectionView parity)
                                .when(!q.frame_samples.is_empty(), |el| {
                                    // Chart times are encode-relative; the preview plays the source.
                                    let seek_offset = q
                                        .comparison
                                        .as_ref()
                                        .map(|c| c.source_range.start)
                                        .unwrap_or(0.0);
                                    let has_vmaf = q.frame_samples.iter().any(|s| s.vmaf.is_some());
                                    let has_psnr = q.frame_samples.iter().any(|s| s.psnr.is_some());
                                    let has_ssim = q.frame_samples.iter().any(|s| s.ssim.is_some());
                                    let has_s2 = q.frame_samples.iter().any(|s| s.ssimulacra2.is_some());
                                    let active_metric = match self.quality_chart_metric {
                                        QualityChartMetric::Vmaf if has_vmaf => QualityChartMetric::Vmaf,
                                        QualityChartMetric::Psnr if has_psnr => QualityChartMetric::Psnr,
                                        QualityChartMetric::Ssim if has_ssim => QualityChartMetric::Ssim,
                                        QualityChartMetric::Ssimulacra2 if has_s2 => QualityChartMetric::Ssimulacra2,
                                        _ => {
                                            if has_vmaf {
                                                QualityChartMetric::Vmaf
                                            } else if has_s2 {
                                                QualityChartMetric::Ssimulacra2
                                            } else if has_ssim {
                                                QualityChartMetric::Ssim
                                            } else {
                                                QualityChartMetric::Psnr
                                            }
                                        }
                                    };
                                    let extract = |s: &amc_core::QualityFrameSample| -> Option<f64> {
                                        match active_metric {
                                            QualityChartMetric::Vmaf => s.vmaf,
                                            QualityChartMetric::Psnr => s.psnr,
                                            QualityChartMetric::Ssim => s.ssim,
                                            QualityChartMetric::Ssimulacra2 => s.ssimulacra2,
                                            QualityChartMetric::Auto => s.vmaf.or(s.ssim).or(s.psnr),
                                        }
                                    };
                                    let pts: Vec<(usize, Option<f64>, f64)> = q
                                        .frame_samples
                                        .iter()
                                        .filter_map(|s| extract(s).map(|v| (s.frame_index, s.time_secs, v)))
                                        .collect();
                                    let (min_pt, avg_val) = if pts.is_empty() {
                                        (None, 0.0)
                                    } else {
                                        let worst = pts
                                            .iter()
                                            .min_by(|a, b| a.2.total_cmp(&b.2))
                                            .cloned();
                                        let avg = pts.iter().map(|p| p.2).sum::<f64>() / pts.len() as f64;
                                        (worst, avg)
                                    };
                                    let bar_count = pts.len().min(120);
                                    let step = (pts.len() as f32 / bar_count.max(1) as f32).max(1.0);
                                    let seek_item_id = self.selected_item_id;
                                    let item_fps = self.selected_item().and_then(|it| it.fps).unwrap_or(25.0);
                                    let format_val = |v: f64| -> String {
                                        match active_metric {
                                            QualityChartMetric::Psnr => format!("{v:.1} dB"),
                                            QualityChartMetric::Ssim => format!("{v:.4}"),
                                            _ => format!("{v:.1}"),
                                        }
                                    };
                                    let norm_height = |v: f64| -> (f32, Rgba) {
                                        match active_metric {
                                            QualityChartMetric::Vmaf => {
                                                let h = ((v - 40.0) / 60.0).clamp(0.06, 1.0) as f32;
                                                let col = if v >= 90.0 {
                                                    rgb(0x4ade80)
                                                } else if v >= 75.0 {
                                                    rgb(0xfbbf24)
                                                } else {
                                                    rgb(0xf87171)
                                                };
                                                (h, col)
                                            }
                                            QualityChartMetric::Ssimulacra2 => {
                                                let h = ((v - 20.0) / 80.0).clamp(0.06, 1.0) as f32;
                                                let col = if v >= 80.0 {
                                                    rgb(0x4ade80)
                                                } else if v >= 60.0 {
                                                    rgb(0xfbbf24)
                                                } else {
                                                    rgb(0xf87171)
                                                };
                                                (h, col)
                                            }
                                            QualityChartMetric::Ssim => {
                                                let h = ((v - 0.85) / 0.15).clamp(0.06, 1.0) as f32;
                                                let col = if v >= 0.98 {
                                                    rgb(0x4ade80)
                                                } else if v >= 0.94 {
                                                    rgb(0xfbbf24)
                                                } else {
                                                    rgb(0xf87171)
                                                };
                                                (h, col)
                                            }
                                            _ => {
                                                let h = ((v - 20.0) / 40.0).clamp(0.06, 1.0) as f32;
                                                let col = if v >= 40.0 {
                                                    rgb(0x4ade80)
                                                } else if v >= 32.0 {
                                                    rgb(0xfbbf24)
                                                } else {
                                                    rgb(0xf87171)
                                                };
                                                (h, col)
                                            }
                                        }
                                    };
                                    let bars: Vec<(usize, f64, f32, Rgba)> = (0..bar_count)
                                        .map(|i| {
                                            let idx = ((i as f32 * step).floor() as usize)
                                                .min(pts.len().saturating_sub(1));
                                            let (fidx, t_opt, val) = pts[idx];
                                            let t = t_opt.unwrap_or_else(|| fidx as f64 / item_fps.max(1.0));
                                            let (h, col) = norm_height(val);
                                            (i, t, h, col)
                                        })
                                        .collect();

                                    // Compute 5th-percentile (P5) & lowest distinct sections (Swift QualityInspectionView parity)
                                    let mut sorted_vals: Vec<f64> =
                                        pts.iter().map(|&(_, _, v)| v).collect();
                                    sorted_vals.sort_by(|a, b| a.total_cmp(b));
                                    let p5_val = sorted_vals
                                        .get((sorted_vals.len() as f64 * 0.05).floor() as usize)
                                        .copied();
                                    let mut lowest_sections: Vec<(f64, f64)> = Vec::new();
                                    let mut by_score: Vec<(f64, f64)> = pts
                                        .iter()
                                        .map(|&(fidx, t_opt, val)| {
                                            let t = t_opt
                                                .unwrap_or_else(|| fidx as f64 / item_fps.max(1.0));
                                            (t, val)
                                        })
                                        .collect();
                                    by_score.sort_by(|a, b| a.1.total_cmp(&b.1));
                                    for (t, val) in by_score {
                                        if lowest_sections.iter().all(|(et, _)| (et - t).abs() >= 2.0) {
                                            lowest_sections.push((t, val));
                                            if lowest_sections.len() >= 4 {
                                                break;
                                            }
                                        }
                                    }

                                    el.child(
                                        div()
                                            .mt_2()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .child("Quality Score Timeline"),
                                                            )
                                                            .children(
                                                                [
                                                                    (QualityChartMetric::Vmaf, has_vmaf),
                                                                    (QualityChartMetric::Ssimulacra2, has_s2),
                                                                    (QualityChartMetric::Ssim, has_ssim),
                                                                    (QualityChartMetric::Psnr, has_psnr),
                                                                ]
                                                                .into_iter()
                                                                .filter(|(_, avail)| *avail)
                                                                .map(|(m, _)| {
                                                                    let b = Button::new(SharedString::from(format!("an-qm-{m:?}")))
                                                                        .xsmall()
                                                                        .label(m.label());
                                                                    let b = if active_metric == m {
                                                                        b.primary()
                                                                    } else {
                                                                        b.ghost()
                                                                    };
                                                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                                                        this.quality_chart_metric = m;
                                                                        cx.notify();
                                                                    }))
                                                                }),
                                                            ),
                                                    )
                                                    .when_some(min_pt, |el, (wf_idx, wf_time, wf_val)| {
                                                        let seek_t = wf_time.unwrap_or_else(|| wf_idx as f64 / item_fps.max(1.0));
                                                        let p5_str = p5_val
                                                            .map(|v| format!(" · P5 {}", format_val(v)))
                                                            .unwrap_or_default();
                                                        el.child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme_muted)
                                                                        .child(format!(
                                                                            "Min {}{p5_str} · Avg {} ({} pts)",
                                                                            format_val(wf_val),
                                                                            format_val(avg_val),
                                                                            pts.len()
                                                                        )),
                                                                )
                                                                .when_some(seek_item_id, |el, id| {
                                                                    el.child(
                                                                        Button::new("an-q-jump-worst")
                                                                            .outline()
                                                                            .xsmall()
                                                                            .label(format!("Inspect Worst ({})", format_duration(seek_t)))
                                                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                                                cx.emit(AnalyticsEvent::SeekPreview {
                                                                                    item_id: id,
                                                                                    time_secs: seek_t + seek_offset,
                                                                                });
                                                                            })),
                                                                    )
                                                                }),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(68.0))
                                                    .px_2()
                                                    .py_1()
                                                    .rounded(px(6.0))
                                                    .bg(design::surface::WELL)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::ring::SUBTLE)
                                                    .flex()
                                                    .items_end()
                                                    .gap(px(1.5))
                                                    .children(bars.into_iter().map(|(i, t, h, col)| {
                                                        div()
                                                            .id(SharedString::from(format!("an-q-bar-{i}")))
                                                            .flex_1()
                                                            .h(relative(h))
                                                            .rounded(px(1.5))
                                                            .bg(col)
                                                            .cursor_pointer()
                                                            .when_some(seek_item_id, |el, id| {
                                                                el.on_click(cx.listener(move |_, _, _, cx| {
                                                                    cx.emit(AnalyticsEvent::SeekPreview {
                                                                        item_id: id,
                                                                        time_secs: t + seek_offset,
                                                                    });
                                                                }))
                                                            })
                                                    })),
                                            )
                                            .when(!lowest_sections.is_empty(), |col| {
                                                col.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .flex_wrap()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme_muted)
                                                                .child("Lowest sections:"),
                                                        )
                                                        .children(lowest_sections.into_iter().enumerate().map(
                                                            |(idx, (t, val))| {
                                                                let lbl = format!(
                                                                    "{} ({})",
                                                                    format_timecode(t, item_fps),
                                                                    format_val(val)
                                                                );
                                                                let b = Button::new(SharedString::from(format!(
                                                                    "an-q-low-{idx}"
                                                                )))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(lbl);
                                                                if let Some(id) = seek_item_id {
                                                                    b.on_click(cx.listener(move |_, _, _, cx| {
                                                                        cx.emit(AnalyticsEvent::SeekPreview {
                                                                            item_id: id,
                                                                            time_secs: t + seek_offset,
                                                                        });
                                                                    }))
                                                                } else {
                                                                    b
                                                                }
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                                })
                            })
                            .children(self.render_quality_comparison(cx)),
                    )
                    // 4. Bitrate Profile & GOP Analysis
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(px(10.0))
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("Bitrate Profile & GOP Structure"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Packet sizes are read from the container without decoding. Each bar is the average bitrate over one window."),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child({
                                                let is_vid = !self.bitrate_audio_stream;
                                                let b = Button::new("an-br-vid")
                                                    .xsmall()
                                                    .label("Video (v:0)");
                                                let b = if is_vid { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.bitrate_audio_stream = false;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let is_aud = self.bitrate_audio_stream;
                                                let b = Button::new("an-br-aud")
                                                    .xsmall()
                                                    .label("Audio (a:0)");
                                                let b = if is_aud { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.bitrate_audio_stream = true;
                                                    cx.notify();
                                                }))
                                            })
                                            .child({
                                                let show_kf = self.bitrate_show_keyframes;
                                                let b = Button::new("an-br-kf")
                                                    .xsmall()
                                                    .label(if show_kf { "Keyframes: On" } else { "Keyframes: Off" });
                                                let b = if show_kf { b.outline() } else { b.ghost() };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.bitrate_show_keyframes = !this.bitrate_show_keyframes;
                                                    cx.notify();
                                                }))
                                            })
                                            .when(
                                                self.selected_item()
                                                    .and_then(|it| it.output_path.as_ref())
                                                    .is_some_and(|p| crate::cached_path_exists(p)),
                                                |el| {
                                                    el.child(
                                                        Button::new("an-run-bitrate-cmp")
                                                            .outline()
                                                            .small()
                                                            .disabled(self.is_running)
                                                            .label("Compare Source vs Encoded")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.run_bitrate_compare_analysis(cx);
                                                            })),
                                                    )
                                                },
                                            )
                                            .child(
                                                Button::new("an-run-bitrate")
                                                    .primary()
                                                    .small()
                                                    .disabled(self.is_running || active_path.is_none())
                                                    .label("Analyze Bitrate")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_bitrate_analysis(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(self.render_bitrate_window_picker(cx))
                            .when(self.bitrate_result.is_some(), |el| {
                                el.child(self.render_bitrate_results(cx))
                            }),
                    )
                    // 5. Audio Peak/Clipping & Stereo Phase Correlation
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(300.0))
                                    .p_4()
                                    .rounded(design::radius::LG)
                                    .bg(design::surface::CARD)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("Audio Peak & Clipping"),
                                            )
                                            .child(
                                                div().flex().items_center().gap_1().children(
                                                    self.report_export_button(AnalysisReportKind::Peaks, cx),
                                                ).child(
                                                Button::new("an-run-peak")
                                                    .primary()
                                                    .small()
                                                    .disabled(
                                                        self.is_running
                                                            || active_path.is_none()
                                                            || self.audio_selector(AudioSlot::Peaks).is_err(),
                                                    )
                                                    .label("Scan Peaks")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_audio_peak_analysis(cx);
                                                    })),
                                            )),
                                    )
                                    .children(self.render_audio_target_picker(AudioSlot::Peaks, cx))
                                    .child(self.render_peak_controls(cx))
                                    .when_some(self.audio_peak_result.clone(), |el, p| {
                                        let peak_bars = downsample_audio_peak_bars_timed(&p, 64);
                                        let sel_for_peak = self.selected_item_id;
                                        let headroom_db = (-p.max_peak_dbfs).max(0.0);
                                        let crest_db = (p.max_peak_dbfs - p.mean_rms_dbfs).max(0.0);
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap_2()
                                                .child(self.metric_tile(
                                                    "Max Peak",
                                                    format!("{:.2} dBFS", p.max_peak_dbfs),
                                                    format!("Mean RMS {:.2} dBFS", p.mean_rms_dbfs),
                                                    Some(if p.clipped_windows > 0 {
                                                        rgb(0xf87171)
                                                    } else {
                                                        rgb(0x4ade80)
                                                    }),
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "Clipped Windows",
                                                    format!("{}", p.clipped_windows),
                                                    format!(
                                                        "Threshold >= {:.1} dBFS ({} samples)",
                                                        p.clip_threshold_dbfs,
                                                        p.samples.len()
                                                    ),
                                                    Some(if p.clipped_windows > 0 {
                                                        rgb(0xf87171)
                                                    } else {
                                                        rgb(0x86efac)
                                                    }),
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "Headroom / Crest",
                                                    format!("{headroom_db:.1} dB"),
                                                    format!("Crest factor {crest_db:.1} dB"),
                                                    Some(if headroom_db < 1.0 {
                                                        rgb(0xfbbf24)
                                                    } else {
                                                        rgb(0x93c5fd)
                                                    }),
                                                    cx,
                                                ))
                                                .when_some(p.true_peak.clone(), |row, tp| {
                                                    let over = !tp.channel_intervals.is_empty();
                                                    row.child(self.metric_tile(
                                                        "Est. True Peak",
                                                        format!("{:.2} dBTP", tp.max_dbtp),
                                                        format!(
                                                            "{} intervals >= {:.0} dBTP ({} kHz)",
                                                            tp.channel_intervals.len(),
                                                            tp.threshold_dbtp,
                                                            tp.measurement_sample_rate / 1000
                                                        ),
                                                        Some(if over { rgb(0xf87171) } else { rgb(0x86efac) }),
                                                        cx,
                                                    ))
                                                })
                                                .when_some(p.channel_balance_db, |row, bal| {
                                                    let sub = match (p.left_rms_dbfs, p.right_rms_dbfs) {
                                                        (Some(l), Some(r)) => {
                                                            format!("L {l:.1} / R {r:.1} dBFS")
                                                        }
                                                        _ => "Right − Left RMS".into(),
                                                    };
                                                    row.child(self.metric_tile(
                                                        "L/R Balance",
                                                        format!("{bal:+.2} dB"),
                                                        sub,
                                                        Some(if bal.abs() > 3.0 {
                                                            rgb(0xfbbf24)
                                                        } else {
                                                            rgb(0x86efac)
                                                        }),
                                                        cx,
                                                    ))
                                                }),
                                        )
                                        .when(!peak_bars.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .w_full()
                                                    .h(px(64.0))
                                                    .px_2()
                                                    .py_1p5()
                                                    .rounded(design::radius::SM)
                                                    .bg(design::surface::WELL)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::ring::SUBTLE)
                                                    .flex()
                                                    .items_end()
                                                    .gap(px(2.0))
                                                    .children(peak_bars.into_iter().enumerate().map(
                                                        |(bidx, (t_secs, frac, clipped, hot))| {
                                                            let bar_col = if clipped {
                                                                rgb(0xef4444)
                                                            } else if hot {
                                                                rgb(0xf59e0b)
                                                            } else {
                                                                rgb(0x22c55e)
                                                            };
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "an-peak-bar-{bidx}"
                                                                )))
                                                                .flex_1()
                                                                .h(relative(frac))
                                                                .rounded(px(1.5))
                                                                .bg(bar_col)
                                                                .when_some(sel_for_peak, |d, item_id| {
                                                                    d.cursor_pointer().on_click(
                                                                        cx.listener(move |_, _, _, cx| {
                                                                            cx.emit(AnalyticsEvent::SeekPreview {
                                                                                item_id,
                                                                                time_secs: t_secs,
                                                                            });
                                                                        }),
                                                                    )
                                                                })
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(self.render_peak_details(&p, cx))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(300.0))
                                    .p_4()
                                    .rounded(design::radius::LG)
                                    .bg(design::surface::CARD)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("Stereo Phase Correlation"),
                                            )
                                            .child(
                                                div().flex().items_center().gap_1().children(
                                                    self.report_export_button(AnalysisReportKind::Phase, cx),
                                                ).child(
                                                Button::new("an-run-phase")
                                                    .primary()
                                                    .small()
                                                    .disabled(
                                                        self.is_running
                                                            || active_path.is_none()
                                                            || self.audio_selector(AudioSlot::Phase).is_err(),
                                                    )
                                                    .label("Measure Phase")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_audio_phase_analysis(cx);
                                                    })),
                                                ),
                                            ),
                                    )
                                    .children(self.render_audio_target_picker(AudioSlot::Phase, cx))
                                    .when_some(self.audio_phase_result.clone(), |el, ph| {
                                        let bad = ph.out_of_phase_percent > 1.0;
                                        let phase_bars = downsample_phase_bars_timed(&ph.samples, 64);
                                        let sel_for_phase = self.selected_item_id;
                                        let mono_delta_db = ph.effective_mono_folddown_db();
                                        let mono_kind = if ph.mono_folddown_measured {
                                            "Measured"
                                        } else {
                                            "Estimated"
                                        };
                                        let mono_label = if ph.average_phase >= 0.5 {
                                            format!("Mono Safe ({mono_kind})")
                                        } else if ph.average_phase >= 0.0 {
                                            format!("Check Mono ({mono_kind})")
                                        } else {
                                            format!("Phase Risk ({mono_kind})")
                                        };
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap_2()
                                                .child(self.metric_tile(
                                                    "Average Phase",
                                                    format!("{:+.3}", ph.average_phase),
                                                    format!("Min {:+.3} · Max {:+.3}", ph.min_phase, ph.max_phase),
                                                    Some(if bad { rgb(0xfbbf24) } else { rgb(0x4ade80) }),
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "Out of Phase",
                                                    format!("{:.1}%", ph.out_of_phase_percent),
                                                    format!("{} warning interval(s)", ph.out_of_phase_intervals.len()),
                                                    Some(if bad { rgb(0xf87171) } else { rgb(0x86efac) }),
                                                    cx,
                                                ))
                                                .child(self.metric_tile(
                                                    "Mono Fold-Down",
                                                    format!("{mono_delta_db:+.1} dB"),
                                                    mono_label.to_string(),
                                                    Some(if ph.average_phase < 0.0 {
                                                        rgb(0xf87171)
                                                    } else if ph.average_phase < 0.5 {
                                                        rgb(0xfbbf24)
                                                    } else {
                                                        rgb(0x86efac)
                                                    }),
                                                    cx,
                                                )),
                                        )
                                        // Bipolar stereo phase correlation timeline (-1.0 to +1.0, click to seek)
                                        .when(!phase_bars.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .relative()
                                                    .w_full()
                                                    .h(px(64.0))
                                                    .px_2()
                                                    .py_1()
                                                    .rounded(design::radius::SM)
                                                    .bg(design::surface::WELL)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::ring::SUBTLE)
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    // Center zero-phase line
                                                    .child(
                                                        div()
                                                            .absolute()
                                                            .left_0()
                                                            .right_0()
                                                            .top(relative(0.5))
                                                            .h(px(1.0))
                                                            .bg(design::ring::DEFAULT),
                                                    )
                                                    .children(phase_bars.into_iter().enumerate().map(|(bidx, (t_secs, val))| {
                                                        let mag = (val.abs() as f32).clamp(0.08, 1.0);
                                                        let bar = if val >= 0.0 {
                                                            div()
                                                                .id(SharedString::from(format!("an-ph-bar-{bidx}")))
                                                                .flex_1()
                                                                .h_full()
                                                                .flex()
                                                                .flex_col()
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .flex()
                                                                        .items_end()
                                                                        .child(
                                                                            div()
                                                                                .w_full()
                                                                                .h(relative(mag))
                                                                                .rounded(px(1.0))
                                                                                .bg(rgb(0x22c55e)),
                                                                        ),
                                                                )
                                                                .child(div().flex_1())
                                                        } else {
                                                            div()
                                                                .id(SharedString::from(format!("an-ph-bar-{bidx}")))
                                                                .flex_1()
                                                                .h_full()
                                                                .flex()
                                                                .flex_col()
                                                                .child(div().flex_1())
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .flex()
                                                                        .items_start()
                                                                        .child(
                                                                            div()
                                                                                .w_full()
                                                                                .h(relative(mag))
                                                                                .rounded(px(1.0))
                                                                                .bg(rgb(0xef4444)),
                                                                        ),
                                                                )
                                                        };
                                                        bar.when_some(sel_for_phase, |d, item_id| {
                                                            d.cursor_pointer().on_click(
                                                                cx.listener(move |_, _, _, cx| {
                                                                    cx.emit(AnalyticsEvent::SeekPreview {
                                                                        item_id,
                                                                        time_secs: t_secs,
                                                                    });
                                                                }),
                                                            )
                                                        })
                                                    })),
                                            )
                                        })
                                        .when(!ph.out_of_phase_intervals.is_empty(), |col| {
                                            let shown: Vec<(f64, String)> = ph
                                                .out_of_phase_intervals
                                                .iter()
                                                .take(12)
                                                .map(|iv| {
                                                    (
                                                        iv.start_secs,
                                                        format!(
                                                            "{} – {} (min {:+.2})",
                                                            format_duration(iv.start_secs),
                                                            format_duration(iv.end_secs),
                                                            iv.min_phase
                                                        ),
                                                    )
                                                })
                                                .collect();
                                            col.child(
                                                div()
                                                    .mt_1()
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap_1()
                                                    .children(shown.into_iter().enumerate().map(
                                                        |(idx, (start_t, s))| {
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "an-phase-iv-{idx}"
                                                                )))
                                                                .px_2()
                                                                .py(px(2.0))
                                                                .rounded(px(4.0))
                                                                .bg(rgba(0xdc262622))
                                                                .when(sel_for_phase.is_some(), |d| {
                                                                    d.hover(|st| {
                                                                        st.bg(rgba(0xdc262644))
                                                                    })
                                                                    .cursor_pointer()
                                                                    .on_click(cx.listener(
                                                                        move |_, _, _, cx| {
                                                                            if let Some(item_id) =
                                                                                sel_for_phase
                                                                            {
                                                                                cx.emit(
                                                                                    AnalyticsEvent::SeekPreview {
                                                                                        item_id,
                                                                                        time_secs: start_t,
                                                                                    },
                                                                                );
                                                                            }
                                                                        },
                                                                    ))
                                                                })
                                                                .text_xs()
                                                                .text_color(rgb(0xfca5a5))
                                                                .child(s)
                                                        },
                                                    )),
                                            )
                                        })
                                        .when_some(ph.scope.clone(), |col, scope| {
                                            col.child(self.render_phase_scope(&scope, cx))
                                        })
                                    }),
                            ),
                    )
                    // 6. Video Event Detection (Black / Freeze / Scene Cuts)
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(px(10.0))
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("Video Event Detection (Black, Freeze & Scene Cuts)"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Detects black frames, frozen video, and shot changes with EDL/CSV marker export."),
                                            )
                                            .child(
                                                div()
                                                    .mt_1()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Black ≥"),
                                                    )
                                                    .children([0.1f64, 0.25, 0.5, 1.0].into_iter().map(|d| {
                                                        let active = (self.video_event_black_min_dur - d).abs() < 0.01;
                                                        let b = Button::new(SharedString::from(format!("an-ev-b-{d}")))
                                                            .xsmall()
                                                            .label(format!("{d:.2}s"));
                                                        let b = if active { b.primary() } else { b.ghost() };
                                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                                            this.video_event_black_min_dur = d;
                                                            cx.notify();
                                                        }))
                                                    }))
                                                    .child(
                                                        div()
                                                            .ml_1()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Freeze ≥"),
                                                    )
                                                    .children([0.5f64, 1.0, 2.0, 5.0].into_iter().map(|d| {
                                                        let active = (self.video_event_freeze_min_dur - d).abs() < 0.01;
                                                        let b = Button::new(SharedString::from(format!("an-ev-f-{d}")))
                                                            .xsmall()
                                                            .label(format!("{d:.1}s"));
                                                        let b = if active { b.primary() } else { b.ghost() };
                                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                                            this.video_event_freeze_min_dur = d;
                                                            cx.notify();
                                                        }))
                                                    }))
                                                    .child(
                                                        div()
                                                            .ml_1()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child("Scene:"),
                                                    )
                                                    .children(
                                                        [(8.0f64, "Sensitive"), (12.0, "Default"), (20.0, "Strict")]
                                                            .into_iter()
                                                            .map(|(th, lbl)| {
                                                                let active = (self.video_event_scene_threshold - th).abs() < 0.1;
                                                                let b = Button::new(SharedString::from(format!("an-ev-s-{lbl}")))
                                                                    .xsmall()
                                                                    .label(lbl);
                                                                let b = if active { b.primary() } else { b.ghost() };
                                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.video_event_scene_threshold = th;
                                                                    cx.notify();
                                                                }))
                                                            }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .when_some(self.video_events_result.clone(), |el, ev| {
                                                let ev_edl = ev.clone();
                                                let ev_csv = ev.clone();
                                                let ev_black = ev.clone();
                                                let ev_cuts = ev;
                                                let src_name = active_path
                                                    .as_ref()
                                                    .and_then(|p| p.file_name())
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("source")
                                                    .to_string();
                                                let src_name_cuts = src_name.clone();
                                                let export_fps = ev_edl.effective_fps(
                                                    self.selected_item_id
                                                        .and_then(|id| self.items.iter().find(|i| i.id == id))
                                                        .and_then(|i| i.fps)
                                                        .filter(|f| f.is_finite() && *f > 0.0)
                                                        .unwrap_or(25.0),
                                                );
                                                let src_stem = active_path
                                                    .as_ref()
                                                    .and_then(|p| p.file_stem())
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("video")
                                                    .to_string();
                                                let stem_black_json = src_stem.clone();
                                                let stem_cuts_json = src_stem.clone();
                                                let stem_black_edl = src_stem.clone();
                                                let stem_cuts_edl = src_stem.clone();
                                                let ev_black_edl = ev_edl.clone();
                                                let ev_cuts_edl = ev_edl.clone();
                                                el.child(
                                                    Button::new("an-ev-edl")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("All EDL")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            match ev_edl.export_edl_filtered("VIDEO_EVENTS", export_fps, None) {
                                                                Ok(txt) => this.save_text_export(
                                                                    format!("{src_stem}_events.edl"),
                                                                    txt,
                                                                    cx,
                                                                ),
                                                                Err(err) => {
                                                                    this.notice = Some(err);
                                                                    cx.notify();
                                                                }
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    Button::new("an-ev-black-edl")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Black EDL")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            match ev_black_edl.export_edl_filtered("VIDEO_BLACK", export_fps, Some(VideoEventKind::BlackFrame)) {
                                                                Ok(txt) => this.save_text_export(
                                                                    format!("{stem_black_edl}_video_black.edl"),
                                                                    txt,
                                                                    cx,
                                                                ),
                                                                Err(err) => {
                                                                    this.notice = Some(err);
                                                                    cx.notify();
                                                                }
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    Button::new("an-ev-cuts-edl")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Scene EDL")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            match ev_cuts_edl.export_edl_filtered("SCENE_CUTS", export_fps, Some(VideoEventKind::SceneCut)) {
                                                                Ok(txt) => this.save_text_export(
                                                                    format!("{stem_cuts_edl}_scene_cuts.edl"),
                                                                    txt,
                                                                    cx,
                                                                ),
                                                                Err(err) => {
                                                                    this.notice = Some(err);
                                                                    cx.notify();
                                                                }
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    Button::new("an-ev-csv")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("CSV")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            let txt = ev_csv.export_csv(export_fps);
                                                            this.save_text_export(
                                                                "video_events.csv".into(),
                                                                txt,
                                                                cx,
                                                            );
                                                        })),
                                                )
                                                .child(
                                                    Button::new("an-ev-black-json")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Black JSON")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            let ts = Self::format_iso8601_utc(
                                                                amc_core::now_utc_secs(),
                                                            );
                                                            let txt = ev_black
                                                                .export_black_semantic_json(
                                                                    &src_name, &ts,
                                                                );
                                                            this.save_text_export(
                                                                format!("{stem_black_json}_video_black.json"),
                                                                txt,
                                                                cx,
                                                            );
                                                        })),
                                                )
                                                .child(
                                                    Button::new("an-ev-cuts-json")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Cuts JSON")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            let ts = Self::format_iso8601_utc(
                                                                amc_core::now_utc_secs(),
                                                            );
                                                            let txt = ev_cuts
                                                                .export_scene_cut_semantic_json(
                                                                    &src_name_cuts, &ts,
                                                                );
                                                            this.save_text_export(
                                                                format!("{stem_cuts_json}_scene_cuts.json"),
                                                                txt,
                                                                cx,
                                                            );
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("an-run-events")
                                                    .primary()
                                                    .small()
                                                    .disabled(self.is_running || active_path.is_none())
                                                    .label("Scan Video Events")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.run_video_events_scan(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(div().text_xs().text_color(theme_muted).child("Black Area (pic_th):"))
                                            .children([0.90f64, 0.95, 0.98, 1.00].into_iter().map(|v| {
                                                let active = (self.video_event_black_pic_th - v).abs() < 0.005;
                                                let pct = (v * 100.0).round() as u32;
                                                let b = Button::new(SharedString::from(format!("an-ev-pic-{pct}")))
                                                    .xsmall()
                                                    .label(format!("{pct}%"));
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.video_event_black_pic_th = v;
                                                    cx.notify();
                                                }))
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(div().text_xs().text_color(theme_muted).child("Black Luma (pix_th):"))
                                            .children([0.05f64, 0.10, 0.15, 0.20].into_iter().map(|v| {
                                                let active = (self.video_event_black_pix_th - v).abs() < 0.005;
                                                let b = Button::new(SharedString::from(format!("an-ev-pix-{v:.2}")))
                                                    .xsmall()
                                                    .label(format!("{v:.2}"));
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.video_event_black_pix_th = v;
                                                    cx.notify();
                                                }))
                                            })),
                                    ),
                            )
                            .when_some(self.video_events_result.clone(), |el, ev| {
                                let sel_for_ev = self.selected_item_id;
                                let ev_dur = self
                                    .selected_item_id
                                    .and_then(|id| self.items.iter().find(|i| i.id == id))
                                    .and_then(|i| i.duration)
                                    .filter(|&d| d > 0.1)
                                    .or_else(|| {
                                        ev.events
                                            .iter()
                                            .map(|e| e.end_secs.unwrap_or(e.start_secs + 0.5))
                                            .fold(None, |acc: Option<f64>, v| {
                                                Some(acc.map_or(v, |a| a.max(v)))
                                            })
                                    })
                                    .unwrap_or(1.0);
                                let filtered_events: Vec<_> = ev
                                    .events
                                    .iter()
                                    .filter(|e| {
                                        self.video_event_filter.is_none_or(|f| e.kind == f)
                                    })
                                    .cloned()
                                    .collect();
                                let ev_report = &ev;
                                // Scene cut start time → its thumbnail (thumbnails follow cut order).
                                let cut_thumbs: std::collections::HashMap<u64, Arc<RenderImage>> = ev
                                    .events
                                    .iter()
                                    .filter(|e| e.kind == VideoEventKind::SceneCut)
                                    .zip(self.scene_cut_thumbnails.iter())
                                    .filter_map(|(e, t)| t.clone().map(|t| (e.start_secs.to_bits(), t)))
                                    .collect();
                                el.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(self.metric_tile(
                                            "Black Frames",
                                            format!("{}", ev.count_kind(VideoEventKind::BlackFrame)),
                                            format!("blackdetect >= {:.2}s", self.video_event_black_min_dur),
                                            Some(rgb(0xf87171)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "Freeze Frames",
                                            format!("{}", ev.count_kind(VideoEventKind::FreezeFrame)),
                                            format!("freezedetect >= {:.1}s", self.video_event_freeze_min_dur),
                                            Some(rgb(0xfbbf24)),
                                            cx,
                                        ))
                                        .child(self.metric_tile(
                                            "Scene Cuts",
                                            format!("{}", ev.count_kind(VideoEventKind::SceneCut)),
                                            format!("scdet threshold {:.1}", self.video_event_scene_threshold),
                                            Some(rgb(0x60a5fa)),
                                            cx,
                                        )),
                                )
                                // Filter tabs for event kinds
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .children(
                                            [
                                                (None, format!("All ({})", ev.events.len())),
                                                (
                                                    Some(VideoEventKind::BlackFrame),
                                                    format!(
                                                        "Black ({})",
                                                        ev.count_kind(VideoEventKind::BlackFrame)
                                                    ),
                                                ),
                                                (
                                                    Some(VideoEventKind::FreezeFrame),
                                                    format!(
                                                        "Freeze ({})",
                                                        ev.count_kind(VideoEventKind::FreezeFrame)
                                                    ),
                                                ),
                                                (
                                                    Some(VideoEventKind::SceneCut),
                                                    format!(
                                                        "Scene Cuts ({})",
                                                        ev.count_kind(VideoEventKind::SceneCut)
                                                    ),
                                                ),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (flt, lbl))| {
                                                let active = self.video_event_filter == flt;
                                                let btn = Button::new(("an-ev-flt", i))
                                                    .xsmall()
                                                    .label(lbl);
                                                let btn = if active {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.video_event_filter = flt;
                                                    cx.notify();
                                                }))
                                            }),
                                        ),
                                )
                                // Color-coded video event timeline bar
                                .when(!filtered_events.is_empty(), |el2| {
                                    el2.child(
                                        div()
                                            .relative()
                                            .w_full()
                                            .h(px(18.0))
                                            .rounded(design::radius::SM)
                                            .overflow_hidden()
                                            .bg(design::surface::WELL)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .children(filtered_events.iter().take(200).map(|e| {
                                                let left_f =
                                                    (e.start_secs / ev_dur).clamp(0.0, 0.994) as f32;
                                                let rem = (1.0 - left_f as f64).max(0.0);
                                                let w_f = e
                                                    .end_secs
                                                    .map(|end| {
                                                        ((end - e.start_secs).max(0.0) / ev_dur)
                                                            .clamp(0.006_f64.min(rem), rem)
                                                            as f32
                                                    })
                                                    .unwrap_or(0.006_f32.min(rem as f32));
                                                let col = match e.kind {
                                                    VideoEventKind::BlackFrame => rgb(0xef4444),
                                                    VideoEventKind::FreezeFrame => rgb(0xf59e0b),
                                                    VideoEventKind::SceneCut => rgb(0x60a5fa),
                                                };
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .bottom_0()
                                                    .left(relative(left_f))
                                                    .w(relative(w_f))
                                                    .bg(col)
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .children(
                                                filtered_events
                                                    .iter()
                                                    .enumerate()
                                                    .take(if self.show_all_video_events {
                                                        filtered_events.len()
                                                    } else {
                                                        25
                                                    })
                                                    .map(
                                                |(idx, e)| {
                                                    let start_t = e.start_secs;
                                                    let end_t = e.end_secs;
                                                    let ev_fps = self
                                                        .selected_item()
                                                        .and_then(|i| i.fps)
                                                        .unwrap_or(25.0);
                                                    let tc = |secs: f64| {
                                                        ev_report.display_timecode(secs, ev_fps)
                                                    };
                                                    let span = e
                                                        .end_secs
                                                        .map(|end| {
                                                            format!(
                                                                "{} ({}) → {} ({}) · {:.2}s",
                                                                tc(e.start_secs),
                                                                format_duration(e.start_secs),
                                                                tc(end),
                                                                format_duration(end),
                                                                e.duration_secs()
                                                            )
                                                        })
                                                        .unwrap_or_else(|| {
                                                            format!(
                                                                "{} ({})",
                                                                tc(e.start_secs),
                                                                format_duration(e.start_secs)
                                                            )
                                                        });
                                                    let tag_col = match e.kind {
                                                        VideoEventKind::BlackFrame => rgb(0xf87171),
                                                        VideoEventKind::FreezeFrame => rgb(0xfbbf24),
                                                        VideoEventKind::SceneCut => rgb(0x60a5fa),
                                                    };
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "an-ev-row-{idx}"
                                                        )))
                                                        .px_2p5()
                                                        .py(px(4.0))
                                                        .rounded(design::radius::SM)
                                                        .bg(design::surface::SUBSURFACE)
                                                        .border(design::HAIRLINE)
                                                        .border_color(design::ring::SUBTLE)
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .text_xs()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .when_some(
                                                                    (e.kind == VideoEventKind::SceneCut)
                                                                        .then(|| cut_thumbs.get(&e.start_secs.to_bits()).cloned())
                                                                        .flatten(),
                                                                    |row, thumb| {
                                                                        row.child(
                                                                            div()
                                                                                .id(SharedString::from(format!("an-ev-thumb-{idx}")))
                                                                                .w(px(80.0))
                                                                                .h(px(45.0))
                                                                                .flex_shrink_0()
                                                                                .rounded(px(3.0))
                                                                                .overflow_hidden()
                                                                                .bg(rgb(0x000000))
                                                                                .cursor_pointer()
                                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                                    this.inspect_frame_at(start_t, cx);
                                                                                }))
                                                                                .child(
                                                                                    img(thumb)
                                                                                        .w_full()
                                                                                        .h_full()
                                                                                        .object_fit(ObjectFit::Contain),
                                                                                ),
                                                                        )
                                                                    },
                                                                )
                                                                .child(
                                                                    div()
                                                                        .font_weight(FontWeight::MEDIUM)
                                                                        .text_color(tag_col)
                                                                        .child(format!(
                                                                            "[{}]",
                                                                            e.kind.label()
                                                                        )),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_color(theme_muted)
                                                                        .child(span),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1()
                                                                .child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "an-ev-start-{idx}"
                                                                    )))
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label(if end_t.is_some() {
                                                                        "Inspect Start"
                                                                    } else {
                                                                        "Inspect Frame"
                                                                    })
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        this.inspect_frame_at(start_t, cx);
                                                                    })),
                                                                )
                                                                .when_some(end_t, |r, et| {
                                                                    r.child(
                                                                        Button::new(SharedString::from(format!(
                                                                            "an-ev-end-{idx}"
                                                                        )))
                                                                        .ghost()
                                                                        .xsmall()
                                                                        .label("Inspect End")
                                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                                            this.inspect_frame_at(et, cx);
                                                                        })),
                                                                    )
                                                                })
                                                                .when_some(sel_for_ev, |r, item_id| {
                                                                    r.child(
                                                                        Button::new(SharedString::from(format!(
                                                                            "an-ev-open-{idx}"
                                                                        )))
                                                                        .ghost()
                                                                        .xsmall()
                                                                        .label("Player →")
                                                                        .on_click(cx.listener(move |_, _, _, cx| {
                                                                            cx.emit(AnalyticsEvent::SeekPreview {
                                                                                item_id,
                                                                                time_secs: start_t,
                                                                            });
                                                                        })),
                                                                    )
                                                                }),
                                                        )
                                                },
                                            ))
                                            .when(filtered_events.len() > 25, |list| {
                                                let total = filtered_events.len();
                                                let showing_all = self.show_all_video_events;
                                                list.child(
                                                    Button::new("an-ev-toggle-all")
                                                        .ghost()
                                                        .xsmall()
                                                        .label(if showing_all {
                                                            "Show First 25".to_string()
                                                        } else {
                                                            format!("Show All {total} Events")
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.show_all_video_events =
                                                                !this.show_all_video_events;
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                                })
                            }),
                    ),
            )
            .when(self.show_export_modal, |el| {
                let sections: Vec<(&'static str, &'static str, bool, bool)> = vec![
                    ("loudness", "EBU R128 Loudness & True Peak", self.loudness_result.is_some(), self.export_include_loudness),
                    ("silence", "Audio Silence Intervals", self.silence_results.is_some(), self.export_include_silence),
                    ("quality", "Video Quality (PSNR / SSIM / XPSNR / VMAF / SSIMULACRA2)", self.quality_result.is_some(), self.export_include_quality),
                    ("bitrate", "Bitrate Profile & GOP Structure", self.bitrate_result.is_some(), self.export_include_bitrate),
                    ("peak", "Audio Peak & Clipping", self.audio_peak_result.is_some(), self.export_include_audio_peak),
                    ("phase", "Stereo Phase Correlation", self.audio_phase_result.is_some(), self.export_include_audio_phase),
                    ("events", "Video Events (Black / Freeze / Scene Cuts)", self.video_events_result.is_some(), self.export_include_video_events),
                ];
                let selected_count = sections.iter().filter(|(_, _, avail, inc)| *avail && *inc).count();
                el.child(
                    div()
                        .id("an-export-modal-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(rgba(0x00000099))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.show_export_modal = false;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .id("an-export-modal-card")
                                .w(px(520.0))
                                .p_4()
                                .rounded(design::radius::LG)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .flex_col()
                                .gap_3()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme_fg)
                                                .child("Export Analytics Report"),
                                        )
                                        .child(
                                            Button::new("an-exp-close")
                                                .ghost()
                                                .xsmall()
                                                .label("Close")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_export_modal = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("Choose which completed analysis sections to include in the exported report:"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .children(sections.into_iter().map(|(key, lbl, avail, inc)| {
                                            let b = Button::new(SharedString::from(format!("an-exp-sec-{key}")))
                                                .xsmall()
                                                .disabled(!avail)
                                                .label(if !avail {
                                                    format!("○  {lbl} (not run)")
                                                } else if inc {
                                                    format!("☑  {lbl}")
                                                } else {
                                                    format!("☐  {lbl}")
                                                });
                                            let b = if avail && inc { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                match key {
                                                    "loudness" => this.export_include_loudness = !this.export_include_loudness,
                                                    "silence" => this.export_include_silence = !this.export_include_silence,
                                                    "quality" => this.export_include_quality = !this.export_include_quality,
                                                    "bitrate" => this.export_include_bitrate = !this.export_include_bitrate,
                                                    "peak" => this.export_include_audio_peak = !this.export_include_audio_peak,
                                                    "phase" => this.export_include_audio_phase = !this.export_include_audio_phase,
                                                    "events" => this.export_include_video_events = !this.export_include_video_events,
                                                    _ => {}
                                                }
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .pt_2()
                                        .child(
                                            Button::new("an-exp-do-json")
                                                .outline()
                                                .small()
                                                .disabled(selected_count == 0)
                                                .label("Save JSON…")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let r = this.build_selective_report(
                                                        this.export_include_loudness,
                                                        this.export_include_silence,
                                                        this.export_include_quality,
                                                        this.export_include_bitrate,
                                                        this.export_include_audio_peak,
                                                        this.export_include_audio_phase,
                                                        this.export_include_video_events,
                                                    );
                                                    this.show_export_modal = false;
                                                    this.save_text_export(
                                                        "analytics_report.json".into(),
                                                        r.to_json(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("an-exp-do-md")
                                                .outline()
                                                .small()
                                                .disabled(selected_count == 0)
                                                .label("Save Markdown…")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let r = this.build_selective_report(
                                                        this.export_include_loudness,
                                                        this.export_include_silence,
                                                        this.export_include_quality,
                                                        this.export_include_bitrate,
                                                        this.export_include_audio_peak,
                                                        this.export_include_audio_phase,
                                                        this.export_include_video_events,
                                                    );
                                                    this.show_export_modal = false;
                                                    this.save_text_export(
                                                        "analytics_report.md".into(),
                                                        r.to_markdown(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("an-exp-do-html")
                                                .primary()
                                                .small()
                                                .disabled(selected_count == 0)
                                                .label("Save HTML…")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let r = this.build_selective_report(
                                                        this.export_include_loudness,
                                                        this.export_include_silence,
                                                        this.export_include_quality,
                                                        this.export_include_bitrate,
                                                        this.export_include_audio_peak,
                                                        this.export_include_audio_phase,
                                                        this.export_include_video_events,
                                                    );
                                                    this.show_export_modal = false;
                                                    this.save_text_export(
                                                        "analytics_report.html".into(),
                                                        r.to_html(),
                                                        cx,
                                                    );
                                                })),
                                        ),
                                ),
                        ),
                )
            })
    }
}

/// Downsamples windowed audio peak samples into `(height_fraction_0_to_1, is_clipped, is_hot)` bars
/// on a `-60 dBFS .. 0 dBFS` meter scale, preserving the loudest peak per bucket.
#[cfg(test)]
fn downsample_audio_peak_bars(report: &AudioPeakReport, max_bars: usize) -> Vec<(f32, bool, bool)> {
    downsample_audio_peak_bars_timed(report, max_bars)
        .into_iter()
        .map(|(_, frac, clipped, hot)| (frac, clipped, hot))
        .collect()
}

/// Downsamples stereo phase samples into `<= max_bars` values in `-1.0..=1.0`, preserving local minima
/// so out-of-phase dips remain clearly visible.
#[cfg(test)]
fn downsample_phase_bars(samples: &[(f64, f64)], max_bars: usize) -> Vec<f64> {
    downsample_phase_bars_timed(samples, max_bars)
        .into_iter()
        .map(|(_, p)| p)
        .collect()
}

fn downsample_audio_peak_bars_timed(
    report: &AudioPeakReport,
    max_bars: usize,
) -> Vec<(f64, f32, bool, bool)> {
    if report.samples.is_empty() || max_bars == 0 {
        return Vec::new();
    }
    let count = report.samples.len().min(max_bars);
    let step = report.samples.len() as f64 / count as f64;
    (0..count)
        .map(|i| {
            let start = (i as f64 * step).floor() as usize;
            let end = (((i + 1) as f64 * step).ceil() as usize)
                .max(start + 1)
                .min(report.samples.len());
            let mut max_peak = -96.0_f64;
            let mut peak_t = report.samples[start].time_secs;
            for s in &report.samples[start..end] {
                if s.peak_dbfs >= max_peak {
                    max_peak = s.peak_dbfs;
                    peak_t = s.time_secs;
                }
            }
            let frac = (((max_peak + 60.0) / 60.0).clamp(0.05, 1.0)) as f32;
            let clipped = max_peak >= report.clip_threshold_dbfs;
            let hot = !clipped && max_peak >= -6.0;
            (peak_t, frac, clipped, hot)
        })
        .collect()
}

fn downsample_phase_bars_timed(samples: &[(f64, f64)], max_bars: usize) -> Vec<(f64, f64)> {
    if samples.is_empty() || max_bars == 0 {
        return Vec::new();
    }
    let count = samples.len().min(max_bars);
    let step = samples.len() as f64 / count as f64;
    (0..count)
        .map(|i| {
            let start = (i as f64 * step).floor() as usize;
            let end = (((i + 1) as f64 * step).ceil() as usize)
                .max(start + 1)
                .min(samples.len());
            let mut min_p = 1.0_f64;
            let mut min_t = samples[start].0;
            for &(t, p) in &samples[start..end] {
                if p <= min_p {
                    min_p = p;
                    min_t = t;
                }
            }
            (min_t, min_p.clamp(-1.0, 1.0))
        })
        .collect()
}

/// Channel name in a peak report: Left/Right for two channels, 5.1 roles for six, otherwise
/// "Channel N" (1-based).
fn peak_channel_name(channel: usize, count: usize) -> String {
    const STEREO: [&str; 2] = ["Left", "Right"];
    const SURROUND: [&str; 6] = ["Left", "Right", "Center", "LFE", "Left surround", "Right surround"];
    let named = match count {
        2 => STEREO.get(channel.wrapping_sub(1)).copied(),
        6 => SURROUND.get(channel.wrapping_sub(1)).copied(),
        _ => None,
    };
    named.map_or_else(|| format!("Channel {channel}"), str::to_string)
}

/// " (A1 + A2)" for running labels, or nothing for the default audio stream.
fn audio_target_suffix(selector: &LoudnessAudioSelector) -> String {
    if matches!(selector, LoudnessAudioSelector::Default) {
        String::new()
    } else {
        format!(" ({})", selector.short_label())
    }
}

/// Picker label for an audio stream, e.g. "A2 · 2 ch · NOR · AAC".
fn audio_track_label(index: usize, stream: &amc_core::AudioStream) -> String {
    let mut parts = vec![format!("A{}", index + 1)];
    if let Some(ch) = stream.channels {
        parts.push(format!("{ch} ch"));
    }
    if let Some(lang) = stream.language.as_deref().filter(|l| !l.is_empty() && *l != "und") {
        parts.push(lang.to_uppercase());
    }
    if let Some(title) = stream.title.as_deref().filter(|t| !t.trim().is_empty()) {
        parts.push(title.trim().to_string());
    } else if let Some(codec) = stream.codec.as_deref() {
        parts.push(codec.to_uppercase());
    }
    parts.join(" · ")
}

/// Window length label, e.g. "0.5 s" or "10 s" (Swift `BitrateAnalysisView.windowLabel`).
fn bitrate_window_label(secs: f64) -> String {
    if (secs - secs.round()).abs() < 1e-9 {
        format!("{secs:.0} s")
    } else {
        format!("{secs:.1} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn audio_target_defaults_follow_swift() {
        // Phase picks the first stereo track.
        let p = AudioTargetPicker::defaults(&[Some(1), Some(1), Some(2)], true);
        assert_eq!(p.kind, AudioTargetKind::Track);
        assert_eq!(p.selector(), LoudnessAudioSelector::StreamIndex(2));
        // No stereo track: phase falls back to the first mono pair.
        let p = AudioTargetPicker::defaults(&[Some(6), Some(1), Some(1)], true);
        assert_eq!(p.selector(), LoudnessAudioSelector::MonoPair(1, 2));
        // Silence and Peaks start on the first track; roles take mono tracks in order.
        let channels = [Some(2), Some(1), Some(1), Some(1), Some(1), Some(1), Some(1)];
        let mut p = AudioTargetPicker::defaults(&channels, false);
        assert_eq!(p.selector(), LoudnessAudioSelector::StreamIndex(0));
        p.kind = AudioTargetKind::Surround51;
        assert_eq!(p.selector(), LoudnessAudioSelector::Surround51([1, 2, 3, 4, 5, 6]));
        assert!(p.selector().is_valid_for(&channels));
        // With fewer mono tracks than roles, the rest repeat the first (invalid until changed).
        let p = AudioTargetPicker::defaults(&[Some(1), Some(1)], false);
        assert_eq!(p.mono, [0, 1, 0, 0, 0, 0]);
    }

    #[::core::prelude::v1::test]
    fn peak_channel_names_follow_layout() {
        assert_eq!(peak_channel_name(1, 2), "Left");
        assert_eq!(peak_channel_name(2, 2), "Right");
        assert_eq!(peak_channel_name(4, 6), "LFE");
        assert_eq!(peak_channel_name(6, 6), "Right surround");
        assert_eq!(peak_channel_name(1, 1), "Channel 1");
        assert_eq!(peak_channel_name(3, 8), "Channel 3");
        assert_eq!(peak_channel_name(0, 2), "Channel 0");
    }

    #[::core::prelude::v1::test]
    fn loudness_cards_take_suggested_programs() {
        let channels = [Some(2), Some(1), Some(1)];
        let base = AudioTargetPicker::defaults(&channels, false);
        // "Add Analysis" picks the first suggestion not yet chosen: A2 after A1.
        let chosen = [base.selector()];
        let next = LoudnessAudioSelector::presets(&channels)
            .into_iter()
            .find(|p| !chosen.contains(p))
            .unwrap();
        assert_eq!(base.with_selector(&next).selector(), LoudnessAudioSelector::StreamIndex(1));
        let pair = base.with_selector(&LoudnessAudioSelector::MonoPair(1, 2));
        assert_eq!(pair.kind, AudioTargetKind::MonoPair);
        assert_eq!(pair.selector(), LoudnessAudioSelector::MonoPair(1, 2));
        assert_eq!(base.with_selector(&LoudnessAudioSelector::Default), base);
    }

    #[::core::prelude::v1::test]
    fn audio_track_labels_are_compact() {
        let stream = amc_core::AudioStream {
            channels: Some(2),
            language: Some("nor".into()),
            codec: Some("aac".into()),
            ..Default::default()
        };
        assert_eq!(audio_track_label(1, &stream), "A2 · 2 ch · NOR · AAC");
        let titled = amc_core::AudioStream {
            channels: Some(1),
            language: Some("und".into()),
            title: Some("Boom".into()),
            ..Default::default()
        };
        assert_eq!(audio_track_label(0, &titled), "A1 · 1 ch · Boom");
        assert_eq!(audio_target_suffix(&LoudnessAudioSelector::Default), "");
        assert_eq!(audio_target_suffix(&LoudnessAudioSelector::StreamIndex(0)), " (A1)");
    }
    use amc_core::AudioPeakSample;

    #[::core::prelude::v1::test]
    fn downsamples_peak_and_phase_bars_preserving_extremes() {
        let report = AudioPeakReport {
            max_peak_dbfs: -0.1,
            mean_rms_dbfs: -18.0,
            clipped_windows: 1,
            clip_threshold_dbfs: -0.5,
            samples: vec![
                AudioPeakSample {
                    time_secs: 0.0,
                    peak_dbfs: -40.0,
                    rms_dbfs: -45.0,
                },
                AudioPeakSample {
                    time_secs: 1.0,
                    peak_dbfs: -0.1,
                    rms_dbfs: -10.0,
                },
                AudioPeakSample {
                    time_secs: 2.0,
                    peak_dbfs: -3.0,
                    rms_dbfs: -12.0,
                },
                AudioPeakSample {
                    time_secs: 3.0,
                    peak_dbfs: -24.0,
                    rms_dbfs: -30.0,
                },
            ],
            ..Default::default()
        };
        let bars = downsample_audio_peak_bars(&report, 2);
        assert_eq!(bars.len(), 2);
        assert!(bars[0].1, "first bucket must preserve clipped peak");
        assert!(bars[1].2, "second bucket must preserve hot -3 dBFS peak");

        let phase = downsample_phase_bars(&[(0.0, 0.9), (0.5, -0.75), (1.0, 0.8), (1.5, 0.6)], 2);
        assert_eq!(phase.len(), 2);
        assert!((phase[0] - (-0.75)).abs() < 1e-6);
        assert!((phase[1] - 0.6).abs() < 1e-6);
    }
}

//! Dedicated **Scene Optimizer** workspace (`ActivePage::SceneOptimize`) for
//! per-scene quality-targeted batch encoding (Netflix Dynamic Optimizer / Av1an style).
//!
//! Kept strictly separate from the standard Queue view so normal users see a simple
//! workflow, while power users get a full movie-library batch queue, live shot map,
//! and quantitative per-shot / whole-movie optimization statistics.

use crate::design;
use crate::icons::AmcIcon;
use amc_core::{
    QualityAggregation, QualityMetricTarget, SceneAudioPolicy, SceneBatchItem, SceneBatchStatus,
    SceneClassification, SceneCodec, SceneContainer, SceneEncodeConfig, SceneEncodePreset,
    SceneOptimizationStats, SceneResult, VmafModelMode, compute_scene_optimization_stats,
    format_bitrate, format_bytes, format_duration, format_scene_stats_csv,
    format_scene_stats_markdown, format_timecode,
};
use amc_media::{
    CancelFlag, MediaBinaries, SceneEncodeError, SceneEncodeEvent, SceneRecoveryStore,
    ffmpeg_supports_encoder, ffmpeg_supports_filter, is_supported_media_file, run_scene_encode,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum SceneEncodeViewEvent {
    RequestImportFromQueue,
    OpenInAnalytics {
        source_path: PathBuf,
        output_path: PathBuf,
    },
    RevealPath(PathBuf),
    CompletedMovie {
        source_path: PathBuf,
        output_path: PathBuf,
        codec_label: String,
        media_duration_secs: Option<f64>,
        encode_duration_secs: f64,
    },
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShotTableFilter {
    All,
    Easy,
    Complex,
    Rescued,
}

impl ShotTableFilter {
    const ALL: &'static [Self] = &[Self::All, Self::Easy, Self::Complex, Self::Rescued];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All Shots",
            Self::Easy => "Saved Bits",
            Self::Complex => "Boosted",
            Self::Rescued => "Rescued Dips",
        }
    }
}

pub struct SceneEncodeView {
    binaries: MediaBinaries,
    vmaf_available: bool,
    scdet_available: bool,
    svtav1_available: bool,
    x265_available: bool,
    x264_available: bool,

    config: SceneEncodeConfig,
    active_preset: Option<SceneEncodePreset>,
    show_advanced: bool,
    output_dir: Option<PathBuf>,

    items: Vec<SceneBatchItem>,
    selected_item_id: Option<Uuid>,
    selected_scene_index: Option<usize>,
    shot_filter: ShotTableFilter,

    is_running: bool,
    pause_requested: bool,
    active_item_id: Option<Uuid>,
    active_cancel: Option<CancelFlag>,
    active_workers: usize,
    active_scene_indices: HashSet<usize>,
    live_probe_note: Option<String>,
    run_started_at: Option<Instant>,

    recovery_cache_bytes: u64,
    notice: Option<(bool, String)>,
}

impl Drop for SceneEncodeView {
    fn drop(&mut self) {
        if let Some(flag) = &self.active_cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<SceneEncodeViewEvent> for SceneEncodeView {}

impl SceneEncodeView {
    pub fn new(binaries: MediaBinaries, output_dir: Option<PathBuf>) -> Self {
        let mut view = Self {
            vmaf_available: false,
            scdet_available: false,
            svtav1_available: false,
            x265_available: false,
            x264_available: false,
            binaries,
            config: SceneEncodeConfig::default(),
            active_preset: Some(SceneEncodePreset::BalancedLibrary),
            show_advanced: false,
            output_dir,
            items: Vec::new(),
            selected_item_id: None,
            selected_scene_index: None,
            shot_filter: ShotTableFilter::All,
            is_running: false,
            pause_requested: false,
            active_item_id: None,
            active_cancel: None,
            active_workers: 0,
            active_scene_indices: HashSet::new(),
            live_probe_note: None,
            run_started_at: None,
            recovery_cache_bytes: 0,
            notice: None,
        };
        view.refresh_capabilities();
        view
    }

    pub fn sync_config(
        &mut self,
        binaries: MediaBinaries,
        default_output_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.binaries = binaries;
        if self.output_dir.is_none() {
            self.output_dir = default_output_dir;
        }
        self.refresh_capabilities();
        cx.notify();
    }

    pub fn is_running(&self) -> bool {
        self.is_running
    }

    pub fn cancel_active(&mut self, cx: &mut Context<Self>) {
        self.request_cancel(cx);
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let existing: HashSet<PathBuf> = self.items.iter().map(|i| i.source_path.clone()).collect();
        let mut added = 0usize;
        for path in paths {
            if !path.is_file() || existing.contains(&path) {
                continue;
            }
            let item = SceneBatchItem::new(path);
            if self.selected_item_id.is_none() {
                self.selected_item_id = Some(item.id);
            }
            self.items.push(item);
            added += 1;
        }
        if added > 0 {
            self.notice = Some((
                false,
                format!("Added {added} movie{} to Scene Optimizer batch.", if added == 1 { "" } else { "s" }),
            ));
            cx.notify();
        }
    }

    fn refresh_capabilities(&mut self) {
        if let Some(ffmpeg) = self.binaries.ffmpeg.as_deref() {
            self.vmaf_available = ffmpeg_supports_filter(ffmpeg, "libvmaf");
            self.scdet_available = ffmpeg_supports_filter(ffmpeg, "scdet");
            self.svtav1_available = ffmpeg_supports_encoder(ffmpeg, "libsvtav1");
            self.x265_available = ffmpeg_supports_encoder(ffmpeg, "libx265");
            self.x264_available = ffmpeg_supports_encoder(ffmpeg, "libx264");
        } else {
            self.vmaf_available = false;
            self.scdet_available = false;
            self.svtav1_available = false;
            self.x265_available = false;
            self.x264_available = false;
        }
        self.recovery_cache_bytes =
            SceneRecoveryStore::cache_size_bytes(&SceneRecoveryStore::default_root());

        // Auto-select an available codec if SVT-AV1 isn't compiled into the user's ffmpeg.
        if !self.codec_available(self.config.codec) {
            if self.svtav1_available {
                self.set_codec(SceneCodec::SvtAv1);
            } else if self.x265_available {
                self.set_codec(SceneCodec::X265);
            } else if self.x264_available {
                self.set_codec(SceneCodec::X264);
            }
        }
    }

    fn codec_available(&self, codec: SceneCodec) -> bool {
        match codec {
            SceneCodec::SvtAv1 => self.svtav1_available,
            SceneCodec::X265 => self.x265_available,
            SceneCodec::X264 => self.x264_available,
        }
    }

    fn set_codec(&mut self, codec: SceneCodec) {
        if self.config.codec == codec {
            return;
        }
        self.config.codec = codec;
        let (lo, hi) = codec.crf_bounds();
        self.config.reference_crf = codec.default_reference_crf();
        self.config.crf_min = match codec {
            SceneCodec::SvtAv1 => 18,
            SceneCodec::X265 => 16,
            SceneCodec::X264 => 15,
        }
        .clamp(lo, hi);
        self.config.crf_max = match codec {
            SceneCodec::SvtAv1 => 44,
            SceneCodec::X265 => 30,
            SceneCodec::X264 => 28,
        }
        .clamp(self.config.crf_min, hi);
        self.config.probe_preset = codec.default_probe_preset().into();
        self.config.final_preset = codec.default_final_preset().into();
        self.active_preset = None;
    }

    fn apply_preset(&mut self, preset: SceneEncodePreset, cx: &mut Context<Self>) {
        let mut cfg = SceneEncodeConfig::from_preset(preset);
        // Preserve user's metric choice if they explicitly chose SSIMULACRA2 or Dual and have the binary.
        if matches!(
            self.config.metric,
            QualityMetricTarget::Ssimulacra2 { .. } | QualityMetricTarget::Dual { .. }
        ) && self.binaries.ssimulacra2.is_some()
        {
            cfg.metric = self.config.metric;
        }
        self.config = cfg;
        self.active_preset = Some(preset);
        cx.notify();
    }

    fn pick_movies(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Movies to Scene Optimizer")
                        .add_filter(
                            "Video files",
                            &["mkv", "mp4", "mov", "m4v", "webm", "avi", "mxf", "ts", "m2ts"],
                        )
                        .pick_files()
                })
                .await;
            if let Some(paths) = files {
                let _ = this.update(cx, |view, cx| {
                    view.add_paths(paths, cx);
                });
            }
        })
        .detach();
    }

    fn pick_movie_folder(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let folder = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Movie Library Folder")
                        .pick_folder()
                })
                .await;
            if let Some(root) = folder {
                let discovered = cx
                    .background_executor()
                    .spawn(async move { collect_videos_recursive(&root, 4) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if discovered.is_empty() {
                        view.notice = Some((true, "No video files found in that folder.".into()));
                        cx.notify();
                    } else {
                        view.add_paths(discovered, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn pick_output_dir(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let folder = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Output Folder for Optimized Movies")
                        .pick_folder()
                })
                .await;
            if let Some(dir) = folder {
                let _ = this.update(cx, |view, cx| {
                    view.output_dir = Some(dir);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_batch(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let has_work = self.items.iter().any(|i| {
            matches!(
                i.status,
                SceneBatchStatus::Waiting | SceneBatchStatus::Paused
            )
        });
        if !has_work {
            self.notice = Some((
                true,
                "Add movies or reset a completed/failed item before starting.".into(),
            ));
            cx.notify();
            return;
        }
        if self.config.metric.uses_ssimulacra2() && self.binaries.ssimulacra2.is_none() {
            self.notice = Some((
                true,
                "ssimulacra2_rs binary was not found. Switch metric to VMAF or configure ssimulacra2_rs in Settings → Tools.".into(),
            ));
            cx.notify();
            return;
        }
        self.is_running = true;
        self.pause_requested = false;
        self.notice = None;
        cx.notify();
        self.dispatch_next_item(cx);
    }

    fn request_pause(&mut self, cx: &mut Context<Self>) {
        if !self.is_running {
            return;
        }
        self.pause_requested = true;
        if let Some(flag) = &self.active_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        self.notice = Some((
            false,
            "Pausing… completed scenes are saved to recovery checkpoints for instant resume.".into(),
        ));
        cx.notify();
    }

    fn request_cancel(&mut self, cx: &mut Context<Self>) {
        if !self.is_running {
            return;
        }
        self.pause_requested = false;
        if let Some(flag) = &self.active_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn dispatch_next_item(&mut self, cx: &mut Context<Self>) {
        let Some(next_idx) = self.items.iter().position(|i| {
            matches!(
                i.status,
                SceneBatchStatus::Waiting | SceneBatchStatus::Paused
            )
        }) else {
            self.is_running = false;
            self.active_item_id = None;
            self.active_cancel = None;
            self.active_scene_indices.clear();
            self.live_probe_note = None;
            self.recovery_cache_bytes =
                SceneRecoveryStore::cache_size_bytes(&SceneRecoveryStore::default_root());
            cx.notify();
            return;
        };

        let item_id = self.items[next_idx].id;
        let source_path = self.items[next_idx].source_path.clone();
        let config = self.config.sanitized();
        let output_path = config.resolve_output_path(&source_path, self.output_dir.as_deref());
        let binaries = self.binaries.clone();

        {
            let item = &mut self.items[next_idx];
            item.status = SceneBatchStatus::DetectingScenes;
            item.output_path = Some(output_path.clone());
            item.phase_message = "Probing source & detecting scene cuts…".into();
            item.progress = 0.0;
            item.error_message = None;
            item.completed_scenes.clear();
            item.stats = None;
        }

        self.selected_item_id = Some(item_id);
        self.selected_scene_index = None;
        self.active_item_id = Some(item_id);
        self.active_scene_indices.clear();
        self.live_probe_note = None;
        self.run_started_at = Some(Instant::now());
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_cancel = Some(cancel.clone());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel::<SceneEncodeEvent>();
            let rx = Arc::new(std::sync::Mutex::new(rx));
            let worker_cancel = cancel.clone();
            let worker_cfg = config.clone();
            let worker_src = source_path.clone();
            let worker_out = output_path.clone();

            let worker = cx.background_executor().spawn(async move {
                run_scene_encode(
                    &binaries,
                    &worker_src,
                    &worker_out,
                    &worker_cfg,
                    worker_cancel,
                    move |ev| {
                        let _ = tx.send(ev);
                    },
                )
            });

            let poll_this = this.clone();
            let poll_cfg = config.clone();
            let poll_rx = Arc::clone(&rx);
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut batch = Vec::new();
                    if let Ok(guard) = poll_rx.lock() {
                        while let Ok(ev) = guard.try_recv() {
                            batch.push(ev);
                        }
                    }
                    if !batch.is_empty() {
                        let ok = poll_this.update(cx, |view, cx| {
                            for ev in batch {
                                view.apply_engine_event(item_id, &poll_cfg, ev);
                            }
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            // Drain any final queued events before settling state
            let mut trailing = Vec::new();
            if let Ok(guard) = rx.lock() {
                while let Ok(ev) = guard.try_recv() {
                    trailing.push(ev);
                }
            }

            let _ = this.update(cx, |view, cx| {
                for ev in trailing {
                    view.apply_engine_event(item_id, &config, ev);
                }
                view.active_scene_indices.clear();
                view.live_probe_note = None;
                view.active_cancel = None;
                view.recovery_cache_bytes =
                    SceneRecoveryStore::cache_size_bytes(&SceneRecoveryStore::default_root());

                let should_continue = match result {
                    Ok(outcome) => {
                        if let Some(item) = view.items.iter_mut().find(|i| i.id == item_id) {
                            item.status = SceneBatchStatus::Done;
                            item.progress = 1.0;
                            item.phase_message = format!(
                                "Done · {} scenes · {:+.1}% vs CRF {}",
                                outcome.stats.completed_scenes,
                                -outcome.stats.saved_pct_vs_constant_crf,
                                outcome.stats.reference_crf
                            );
                            item.completed_scenes = outcome.scenes;
                            item.stats = Some(outcome.stats.clone());
                            item.output_path = Some(outcome.output_path.clone());
                        }
                        cx.emit(SceneEncodeViewEvent::CompletedMovie {
                            source_path: source_path.clone(),
                            output_path: outcome.output_path,
                            codec_label: format!(
                                "Scene Opt ({})",
                                config.codec.short_label()
                            ),
                            media_duration_secs: Some(outcome.source_info.duration_secs),
                            encode_duration_secs: outcome.stats.wall_clock_secs,
                        });
                        !view.pause_requested
                    }
                    Err(SceneEncodeError::Cancelled) => {
                        if let Some(item) = view.items.iter_mut().find(|i| i.id == item_id) {
                            if view.pause_requested && config.enable_resume {
                                item.status = SceneBatchStatus::Paused;
                                item.phase_message = format!(
                                    "Paused ({}/{} scenes checkpointed)",
                                    item.completed_scenes.len(),
                                    item.planned_scenes.len()
                                );
                            } else {
                                item.status = SceneBatchStatus::Cancelled;
                                item.phase_message = "Cancelled".into();
                            }
                        }
                        false
                    }
                    Err(err) => {
                        if let Some(item) = view.items.iter_mut().find(|i| i.id == item_id) {
                            item.status = SceneBatchStatus::Failed;
                            item.phase_message = "Failed".into();
                            item.error_message = Some(err.to_string());
                        }
                        // Continue batch to next movie on per-file error
                        !view.pause_requested
                    }
                };

                if should_continue {
                    view.dispatch_next_item(cx);
                } else {
                    view.is_running = false;
                    view.active_item_id = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply_engine_event(
        &mut self,
        item_id: Uuid,
        config: &SceneEncodeConfig,
        event: SceneEncodeEvent,
    ) {
        let wall = self
            .run_started_at
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let Some(item) = self.items.iter_mut().find(|i| i.id == item_id) else {
            return;
        };
        match event {
            SceneEncodeEvent::Probed { info } => {
                item.source_info = Some(info);
                item.phase_message = "Detecting scene cuts…".into();
            }
            SceneEncodeEvent::DetectingScenesProgress {
                progress,
                cuts_found,
            } => {
                item.status = SceneBatchStatus::DetectingScenes;
                item.progress = (progress * 0.10).clamp(0.0, 0.10);
                item.phase_message = format!(
                    "Detecting scenes… {:.0}% ({cuts_found} cuts found)",
                    progress * 100.0
                );
            }
            SceneEncodeEvent::ScenesPlanned {
                scenes,
                resumed_count,
                workers,
            } => {
                self.active_workers = workers;
                let total = scenes.len();
                item.planned_scenes = scenes;
                item.status = SceneBatchStatus::Encoding;
                item.progress = 0.10;
                item.phase_message = if resumed_count > 0 {
                    format!(
                        "Resumed {resumed_count}/{total} scenes from checkpoint ({workers} workers)"
                    )
                } else {
                    format!("Optimizing {total} scenes across {workers} workers…")
                };
            }
            SceneEncodeEvent::SceneStarted { index, .. } => {
                self.active_scene_indices.insert(index);
            }
            SceneEncodeEvent::SceneProbed {
                index,
                probe_num,
                crf,
                vmaf,
                ssim2,
            } => {
                let mut score_parts = Vec::new();
                if let Some(v) = vmaf {
                    score_parts.push(format!("VMAF {v:.1}"));
                }
                if let Some(s) = ssim2 {
                    score_parts.push(format!("SSIM2 {s:.1}"));
                }
                self.live_probe_note = Some(format!(
                    "Scene #{} · Probe {probe_num}: CRF {crf} ({})",
                    index + 1,
                    score_parts.join(" · ")
                ));
            }
            SceneEncodeEvent::SceneCompleted {
                result,
                completed,
                total,
            } => {
                self.active_scene_indices.remove(&result.index);
                // Maintain sorted order by scene index
                if let Some(existing) = item
                    .completed_scenes
                    .iter_mut()
                    .find(|s| s.index == result.index)
                {
                    *existing = result;
                } else {
                    item.completed_scenes.push(result);
                    item.completed_scenes.sort_by_key(|s| s.index);
                }
                let frac = completed as f32 / total.max(1) as f32;
                item.progress = 0.10 + frac * 0.85;
                item.phase_message = format!(
                    "Optimized {completed}/{total} scenes ({} workers)",
                    self.active_workers.max(1)
                );
                let src_bytes = item
                    .source_info
                    .as_ref()
                    .map(|i| i.source_bytes)
                    .unwrap_or(0);
                let live_bytes: u64 = item
                    .completed_scenes
                    .iter()
                    .map(|s| s.encoded_bytes)
                    .sum();
                item.stats = Some(compute_scene_optimization_stats(
                    &item.completed_scenes,
                    total,
                    src_bytes,
                    live_bytes,
                    config,
                    wall,
                    self.active_workers.max(1),
                ));
            }
            SceneEncodeEvent::Muxing { progress } => {
                item.status = SceneBatchStatus::Muxing;
                item.progress = 0.95 + progress * 0.05;
                item.phase_message = "Concatenating optimized scenes & remuxing tracks…".into();
            }
            SceneEncodeEvent::Finished {
                output_path,
                stats,
                scenes,
            } => {
                item.status = SceneBatchStatus::Done;
                item.progress = 1.0;
                item.output_path = Some(output_path);
                item.completed_scenes = scenes;
                item.stats = Some(stats);
            }
        }
    }

    fn export_selected_report(&mut self, is_csv: bool, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item() else {
            return;
        };
        let Some(stats) = item.stats.clone() else {
            return;
        };
        let title = item.display_name();
        let scenes = item.completed_scenes.clone();
        let cfg = self.config.clone();
        let default_name = if is_csv {
            format!("{title}_scene_stats.csv")
        } else {
            format!("{title}_scene_report.md")
        };
        let payload = if is_csv {
            format_scene_stats_csv(&scenes)
        } else {
            format_scene_stats_markdown(&title, &cfg, &stats, &scenes)
        };

        cx.spawn(async move |this, cx| {
            let dest = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Export Scene Optimization Report")
                        .set_file_name(&default_name)
                        .save_file()
                })
                .await;
            if let Some(path) = dest {
                let res = std::fs::write(&path, payload);
                let _ = this.update(cx, |view, cx| {
                    view.notice = match res {
                        Ok(()) => Some((false, format!("Exported report to {}", path.display()))),
                        Err(e) => Some((true, format!("Failed to write report: {e}"))),
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn selected_item(&self) -> Option<&SceneBatchItem> {
        self.selected_item_id
            .and_then(|id| self.items.iter().find(|i| i.id == id))
            .or_else(|| self.items.first())
    }

    fn aggregate_batch_summary(&self) -> Option<(usize, usize, u64, u64, i64, usize)> {
        let done: Vec<&SceneBatchItem> = self
            .items
            .iter()
            .filter(|i| i.status == SceneBatchStatus::Done && i.stats.is_some())
            .collect();
        if done.is_empty() {
            return None;
        }
        let mut src_total = 0u64;
        let mut out_total = 0u64;
        let mut saved_vs_const = 0i64;
        let mut rescued_total = 0usize;
        for item in &done {
            if let Some(st) = &item.stats {
                src_total = src_total.saturating_add(st.source_bytes);
                out_total = out_total.saturating_add(st.output_bytes);
                saved_vs_const = saved_vs_const.saturating_add(st.saved_bytes_vs_constant_crf);
                rescued_total += st.scenes_rescued_from_dip;
            }
        }
        Some((
            done.len(),
            self.items.len(),
            src_total,
            out_total,
            saved_vs_const,
            rescued_total,
        ))
    }
}

fn collect_videos_recursive(dir: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            if path.is_dir() {
                if depth > 0 {
                    walk(&path, depth - 1, out);
                }
            } else if path.is_file() && is_supported_media_file(&path) {
                out.push(path);
            }
        }
    }
    walk(dir, max_depth, &mut out);
    out
}

fn chip_pill(label: impl Into<SharedString>, tint: design::TintStyle) -> Div {
    div()
        .px_2()
        .py(px(2.0))
        .rounded(design::radius::PILL)
        .bg(tint.bg)
        .border(design::HAIRLINE)
        .border_color(tint.border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint.fg)
        .child(label.into())
}

fn status_tint(status: SceneBatchStatus) -> design::TintStyle {
    match status {
        SceneBatchStatus::Waiting => design::chip::NEUTRAL,
        SceneBatchStatus::DetectingScenes
        | SceneBatchStatus::Encoding
        | SceneBatchStatus::Muxing => design::chip::BLUE,
        SceneBatchStatus::Done => design::chip::GREEN,
        SceneBatchStatus::Paused => design::chip::AMBER,
        SceneBatchStatus::Failed => design::chip::RED,
        SceneBatchStatus::Cancelled => design::chip::AMBER,
    }
}

fn shot_bar_color(res: &SceneResult) -> Rgba {
    if res.rescued_from_quality_dip {
        // Vibrant coral/amber for shots rescued from a constant-CRF quality dip
        design::c_rgb(0xf97316)
    } else {
        match res.classification {
            SceneClassification::Easy => design::c_rgb(0x10b981), // Emerald: saved bits
            SceneClassification::Typical => design::c_rgb(0x3b82f6), // Calm blue: balanced
            SceneClassification::Complex => design::c_rgb(0xf59e0b), // Amber: boosted quality
        }
    }
}

fn kpi_card(
    title: &str,
    value: String,
    subtitle: String,
    accent: Rgba,
) -> Div {
    div()
        .flex_1()
        .min_w(px(170.0))
        .p_3()
        .rounded(design::radius::LG)
        .bg(design::surface::CARD)
        .border(design::HAIRLINE)
        .border_color(design::ring::DEFAULT)
        .shadow(design::shadow::card())
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(design::c_rgb(0x94949e))
                .child(title.to_string()),
        )
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::BOLD)
                .text_color(accent)
                .child(value),
        )
        .child(
            div()
                .text_xs()
                .text_color(design::c_rgb(0xa1a1aa))
                .child(subtitle),
        )
}

impl Render for SceneEncodeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let is_running = self.is_running;
        let selected_item = self.selected_item().cloned();
        let batch_summary = self.aggregate_batch_summary();

        let can_start = !is_running
            && self.items.iter().any(|i| {
                matches!(
                    i.status,
                    SceneBatchStatus::Waiting | SceneBatchStatus::Paused
                )
            });

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            // Top Page Header
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_2p5()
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
                            .items_center()
                            .gap_2p5()
                            .child(
                                svg()
                                    .path(AmcIcon::Sparkles.path())
                                    .size(px(18.0))
                                    .text_color(rgb(0x34d399)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("Scene Optimizer"),
                                            )
                                            .child(chip_pill(
                                                "Per-Shot Adaptive Quality",
                                                design::chip::EMERALD,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Auto-splits movies on scene cuts & tunes per-shot CRF to hit VMAF / SSIMULACRA2 floors"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(chip_pill(
                                if self.vmaf_available {
                                    "VMAF Ready"
                                } else {
                                    "VMAF Missing"
                                },
                                if self.vmaf_available {
                                    design::chip::GREEN
                                } else {
                                    design::chip::RED
                                },
                            ))
                            .child(chip_pill(
                                if self.binaries.ssimulacra2.is_some() {
                                    "SSIM2 Ready"
                                } else {
                                    "SSIM2 Optional"
                                },
                                if self.binaries.ssimulacra2.is_some() {
                                    design::chip::CYAN
                                } else {
                                    design::chip::NEUTRAL
                                },
                            ))
                            .child(
                                Button::new("scene-add-files")
                                    .small()
                                    .ghost()
                                    .label("Add Movies…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_movies(cx);
                                    })),
                            )
                            .child(
                                Button::new("scene-add-folder")
                                    .small()
                                    .ghost()
                                    .label("Add Folder…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_movie_folder(cx);
                                    })),
                            )
                            .child(
                                Button::new("scene-import-queue")
                                    .small()
                                    .ghost()
                                    .label("From Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SceneEncodeViewEvent::RequestImportFromQueue);
                                    })),
                            )
                            .when(!is_running, |el| {
                                el.child(
                                    Button::new("scene-start-batch")
                                        .small()
                                        .primary()
                                        .disabled(!can_start)
                                        .label("Start Batch")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_batch(cx);
                                        })),
                                )
                            })
                            .when(is_running, |el| {
                                el.child(
                                    Button::new("scene-pause-batch")
                                        .small()
                                        .ghost()
                                        .label("Pause (Save)")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.request_pause(cx);
                                        })),
                                )
                                .child(
                                    Button::new("scene-cancel-batch")
                                        .small()
                                        .danger()
                                        .label("Stop")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.request_cancel(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("scene-close-view")
                                    .small()
                                    .ghost()
                                    .label("Close")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SceneEncodeViewEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Notice banner
            .when_some(self.notice.clone(), |el, (is_err, msg)| {
                let tint = if is_err {
                    design::banner::WARNING
                } else {
                    design::banner::INFO
                };
                el.child(
                    div()
                        .mx_4()
                        .mt_2()
                        .px_3()
                        .py_1p5()
                        .rounded(design::radius::MD)
                        .bg(tint.bg)
                        .border(design::HAIRLINE)
                        .border_color(tint.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(tint.fg)
                        .child(msg)
                        .child(
                            div()
                                .id("scene-dismiss-notice")
                                .cursor_pointer()
                                .px_1p5()
                                .child("✕")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notice = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            // Batch Library Summary Ribbon (when >= 1 movie finished)
            .when_some(batch_summary, |el, (done_n, total_n, src_b, out_b, saved_const, rescued_n)| {
                let vs_src_pct = if src_b > 0 {
                    (1.0 - out_b as f64 / src_b as f64) * 100.0
                } else {
                    0.0
                };
                let saved_const_str = if saved_const >= 0 {
                    format!("{} saved vs constant CRF", format_bytes(saved_const as u64))
                } else {
                    format!(
                        "+{} invested in harder shots vs constant CRF",
                        format_bytes(saved_const.unsigned_abs())
                    )
                };
                el.child(
                    div()
                        .mx_4()
                        .mt_2()
                        .px_3()
                        .py_1p5()
                        .rounded(design::radius::MD)
                        .bg(design::banner::SUCCESS.bg)
                        .border(design::HAIRLINE)
                        .border_color(design::banner::SUCCESS.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(design::banner::SUCCESS.fg)
                        .child(format!(
                            "Library Batch ({done_n}/{total_n} movies done): {} → {} ({vs_src_pct:+.1}% vs source) · {saved_const_str} · {rescued_n} shot dips rescued",
                            format_bytes(src_b),
                            format_bytes(out_b),
                        )),
                )
            })
            // Main Split Body: Left (Config + Movie Batch Queue) | Right (Shot Map & Optimization Statistics)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_left_column(cx))
                    .child(self.render_right_dashboard(selected_item.as_ref(), cx)),
            )
    }
}

impl SceneEncodeView {
    fn render_left_column(&self, cx: &mut Context<Self>) -> Div {
        let theme_muted = cx.theme().muted_foreground;
        let is_running = self.is_running;
        let cfg = &self.config;
        let output_dir_label = self
            .output_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Same folder as source".into());

        div()
            .w(px(380.0))
            .h_full()
            .bg(design::surface::PANEL)
            .border_r(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
            .flex()
            .flex_col()
            .min_h_0()
            // Scrollable configuration panel
            .child(
                div()
                    .id("scene-left-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    // 1. Preset selector card
                    .child(
                        div()
                            .p_3()
                            .rounded(design::radius::LG)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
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
                                            .text_color(theme_muted)
                                            .child("LIBRARY PRESETS"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(design::c_rgb(0x6ee7b7))
                                            .child(cfg.metric.label()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .children(SceneEncodePreset::ALL.iter().copied().map(|p| {
                                        let active = self.active_preset == Some(p);
                                        div()
                                            .id(SharedString::from(format!("sp-{p:?}")))
                                            .px_2()
                                            .py_1()
                                            .rounded(design::radius::SM)
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .bg(if active {
                                                design::chip::EMERALD.bg
                                            } else {
                                                design::surface::SUBSURFACE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if active {
                                                design::chip::EMERALD.border
                                            } else {
                                                design::ring::SUBTLE
                                            })
                                            .text_color(if active {
                                                design::chip::EMERALD.fg
                                            } else {
                                                design::c_rgb(0xd4d4d8)
                                            })
                                            .tooltip(design::tooltip(p.description()))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.is_running {
                                                    this.apply_preset(p, cx);
                                                }
                                            }))
                                            .child(p.label())
                                    })),
                            ),
                    )
                    // 2. Metric & Codec quick controls
                    .child(self.render_metric_and_codec_card(cx))
                    // 3. Collapsible Advanced controls (guardrails, presets, HDR10, film grain, checkpoints)
                    .child(self.render_advanced_card(cx))
                    // 4. Output Folder card
                    .child(
                        div()
                            .p_2p5()
                            .rounded(design::radius::LG)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_muted)
                                            .child("OUTPUT DESTINATION"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when(self.output_dir.is_some(), |el| {
                                                el.child(
                                                    Button::new("scene-clear-outdir")
                                                        .xsmall()
                                                        .ghost()
                                                        .disabled(is_running)
                                                        .label("Source Dir")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.output_dir = None;
                                                            cx.notify();
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("scene-pick-outdir")
                                                    .xsmall()
                                                    .ghost()
                                                    .disabled(is_running)
                                                    .label("Choose…")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.pick_output_dir(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(design::c_rgb(0xd4d4d8))
                                    .truncate()
                                    .child(output_dir_label),
                            ),
                    )
                    // 5. Batch Movie Queue list
                    .child(self.render_batch_queue_section(cx)),
            )
    }

    fn render_metric_and_codec_card(&self, cx: &mut Context<Self>) -> Div {
        let theme_muted = cx.theme().muted_foreground;
        let is_running = self.is_running;
        let cfg = &self.config;
        let has_ssim2 = self.binaries.ssimulacra2.is_some();

        let metric_kind = match cfg.metric {
            QualityMetricTarget::Vmaf { .. } => 0u8,
            QualityMetricTarget::Ssimulacra2 { .. } => 1u8,
            QualityMetricTarget::Dual { .. } => 2u8,
        };
        let vmaf_val = match cfg.metric {
            QualityMetricTarget::Vmaf { target } => Some(target),
            QualityMetricTarget::Dual { vmaf_target, .. } => Some(vmaf_target),
            QualityMetricTarget::Ssimulacra2 { .. } => None,
        };
        let ssim2_val = match cfg.metric {
            QualityMetricTarget::Ssimulacra2 { target } => Some(target),
            QualityMetricTarget::Dual {
                ssimulacra2_target, ..
            } => Some(ssimulacra2_target),
            QualityMetricTarget::Vmaf { .. } => None,
        };

        div()
            .p_3()
            .rounded(design::radius::LG)
            .bg(design::surface::CARD)
            .border(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
            .flex()
            .flex_col()
            .gap_2p5()
            // Codec + Container row
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme_muted)
                            .child("ENCODER & CONTAINER"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .children(SceneCodec::ALL.iter().copied().map(|c| {
                                        let active = cfg.codec == c;
                                        let avail = self.codec_available(c);
                                        div()
                                            .id(SharedString::from(format!("sc-codec-{c:?}")))
                                            .px_2()
                                            .py_1()
                                            .rounded(design::radius::SM)
                                            .cursor_pointer()
                                            .text_xs()
                                            .bg(if active {
                                                design::chip::BLUE.bg
                                            } else {
                                                design::surface::SUBSURFACE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if active {
                                                design::chip::BLUE.border
                                            } else {
                                                design::ring::SUBTLE
                                            })
                                            .text_color(if !avail {
                                                design::c_rgb(0x63636c)
                                            } else if active {
                                                design::chip::BLUE.fg
                                            } else {
                                                design::c_rgb(0xd4d4d8)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.is_running && this.codec_available(c) {
                                                    this.set_codec(c);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(c.short_label())
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .children(SceneContainer::ALL.iter().copied().map(|ct| {
                                        let active = cfg.container == ct;
                                        div()
                                            .id(SharedString::from(format!("sc-cont-{ct:?}")))
                                            .px_2()
                                            .py_1()
                                            .rounded(design::radius::SM)
                                            .cursor_pointer()
                                            .text_xs()
                                            .bg(if active {
                                                design::chip::INDIGO.bg
                                            } else {
                                                design::surface::SUBSURFACE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if active {
                                                design::chip::INDIGO.border
                                            } else {
                                                design::ring::SUBTLE
                                            })
                                            .text_color(if active {
                                                design::chip::INDIGO.fg
                                            } else {
                                                design::c_rgb(0xd4d4d8)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.is_running {
                                                    this.config.container = ct;
                                                    this.active_preset = None;
                                                    cx.notify();
                                                }
                                            }))
                                            .child(ct.extension().to_uppercase())
                                    })),
                            ),
                    ),
            )
            .child(design::divider_h())
            // Metric selector row
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme_muted)
                            .child("PERCEPTUAL TARGET"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .children([
                                (0u8, "VMAF", true),
                                (1u8, "SSIMULACRA2", has_ssim2),
                                (2u8, "Dual (Both)", has_ssim2),
                            ].into_iter().map(|(k, label, enabled)| {
                                let active = metric_kind == k;
                                div()
                                    .id(SharedString::from(format!("sc-metric-{k}")))
                                    .flex_1()
                                    .py_1()
                                    .rounded(design::radius::SM)
                                    .cursor_pointer()
                                    .flex()
                                    .justify_center()
                                    .text_xs()
                                    .bg(if active {
                                        design::chip::EMERALD.bg
                                    } else {
                                        design::surface::SUBSURFACE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if active {
                                        design::chip::EMERALD.border
                                    } else {
                                        design::ring::SUBTLE
                                    })
                                    .text_color(if !enabled {
                                        design::c_rgb(0x63636c)
                                    } else if active {
                                        design::chip::EMERALD.fg
                                    } else {
                                        design::c_rgb(0xd4d4d8)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.is_running {
                                            return;
                                        }
                                        this.config.metric = match k {
                                            0 => QualityMetricTarget::Vmaf { target: 94.0 },
                                            1 => QualityMetricTarget::Ssimulacra2 { target: 74.0 },
                                            _ => QualityMetricTarget::Dual {
                                                vmaf_target: 94.0,
                                                ssimulacra2_target: 74.0,
                                            },
                                        };
                                        this.active_preset = None;
                                        cx.notify();
                                    }))
                                    .child(label)
                            })),
                    )
                    // VMAF stepper
                    .when_some(vmaf_val, |el, val| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::c_rgb(0xd4d4d8))
                                        .child(format!("VMAF Floor: {val:.1}")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Button::new("vmaf-minus")
                                                .xsmall()
                                                .ghost()
                                                .disabled(is_running)
                                                .label("−0.5")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    match &mut this.config.metric {
                                                        QualityMetricTarget::Vmaf { target } => {
                                                            *target = (*target - 0.5).clamp(70.0, 99.0);
                                                        }
                                                        QualityMetricTarget::Dual { vmaf_target, .. } => {
                                                            *vmaf_target = (*vmaf_target - 0.5).clamp(70.0, 99.0);
                                                        }
                                                        _ => {}
                                                    }
                                                    this.active_preset = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("vmaf-plus")
                                                .xsmall()
                                                .ghost()
                                                .disabled(is_running)
                                                .label("+0.5")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    match &mut this.config.metric {
                                                        QualityMetricTarget::Vmaf { target } => {
                                                            *target = (*target + 0.5).clamp(70.0, 99.0);
                                                        }
                                                        QualityMetricTarget::Dual { vmaf_target, .. } => {
                                                            *vmaf_target = (*vmaf_target + 0.5).clamp(70.0, 99.0);
                                                        }
                                                        _ => {}
                                                    }
                                                    this.active_preset = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    })
                    // SSIMULACRA2 stepper
                    .when_some(ssim2_val, |el, val| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::c_rgb(0xd4d4d8))
                                        .child(format!("SSIMULACRA2 Floor: {val:.1}")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Button::new("ssim2-minus")
                                                .xsmall()
                                                .ghost()
                                                .disabled(is_running)
                                                .label("−2")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    match &mut this.config.metric {
                                                        QualityMetricTarget::Ssimulacra2 { target } => {
                                                            *target = (*target - 2.0).clamp(40.0, 92.0);
                                                        }
                                                        QualityMetricTarget::Dual {
                                                            ssimulacra2_target, ..
                                                        } => {
                                                            *ssimulacra2_target =
                                                                (*ssimulacra2_target - 2.0).clamp(40.0, 92.0);
                                                        }
                                                        _ => {}
                                                    }
                                                    this.active_preset = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("ssim2-plus")
                                                .xsmall()
                                                .ghost()
                                                .disabled(is_running)
                                                .label("+2")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    match &mut this.config.metric {
                                                        QualityMetricTarget::Ssimulacra2 { target } => {
                                                            *target = (*target + 2.0).clamp(40.0, 92.0);
                                                        }
                                                        QualityMetricTarget::Dual {
                                                            ssimulacra2_target, ..
                                                        } => {
                                                            *ssimulacra2_target =
                                                                (*ssimulacra2_target + 2.0).clamp(40.0, 92.0);
                                                        }
                                                        _ => {}
                                                    }
                                                    this.active_preset = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    })
                    // Pooling mode selector
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child("Pooling"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .children(QualityAggregation::ALL.iter().copied().map(|agg| {
                                        let active = cfg.aggregation == agg;
                                        div()
                                            .id(SharedString::from(format!("sc-agg-{agg:?}")))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::SM)
                                            .cursor_pointer()
                                            .text_xs()
                                            .bg(if active {
                                                design::chip::SKY.bg
                                            } else {
                                                design::surface::SUBSURFACE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if active {
                                                design::chip::SKY.border
                                            } else {
                                                design::ring::SUBTLE
                                            })
                                            .text_color(if active {
                                                design::chip::SKY.fg
                                            } else {
                                                design::c_rgb(0xa1a1aa)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.is_running {
                                                    this.config.aggregation = agg;
                                                    cx.notify();
                                                }
                                            }))
                                            .child(agg.short_label())
                                    })),
                            ),
                    ),
            )
    }

    fn render_advanced_card(&self, cx: &mut Context<Self>) -> Div {
        let theme_muted = cx.theme().muted_foreground;
        let is_running = self.is_running;
        let cfg = &self.config;
        let expanded = self.show_advanced;
        let presets = cfg.codec.preset_choices();

        div()
            .p_3()
            .rounded(design::radius::LG)
            .bg(design::surface::CARD)
            .border(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("scene-toggle-adv")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_advanced = !this.show_advanced;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme_muted)
                            .child("ADVANCED TUNING & MASTERING"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme_muted)
                            .child(if expanded { "Hide ▴" } else { "Show ▾" }),
                    ),
            )
            .when(!expanded, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(design::c_rgb(0xa1a1aa))
                        .child(format!(
                            "CRF {}–{} (ref {}) · Probe `{}` → Final `{}` · Audio: {}",
                            cfg.crf_min,
                            cfg.crf_max,
                            cfg.reference_crf,
                            cfg.probe_preset,
                            cfg.final_preset,
                            cfg.audio_policy.label()
                        )),
                )
            })
            .when(expanded, |el| {
                let next_preset = |cur: &str, delta: isize| -> String {
                    let idx = presets
                        .iter()
                        .position(|p| *p == cur)
                        .unwrap_or(presets.len() / 2);
                    let next = (idx as isize + delta).clamp(0, (presets.len() - 1) as isize) as usize;
                    presets[next].to_string()
                };
                let probe_slower = next_preset(&cfg.probe_preset, -1);
                let probe_faster = next_preset(&cfg.probe_preset, 1);
                let final_slower = next_preset(&cfg.final_preset, -1);
                let final_faster = next_preset(&cfg.final_preset, 1);

                el.child(design::divider_h())
                    // CRF guardrails
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(format!("CRF Range: {} – {} (Ref {})", cfg.crf_min, cfg.crf_max, cfg.reference_crf))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        Button::new("crf-min-dec")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Min−")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.config.crf_min = this.config.crf_min.saturating_sub(2).max(1);
                                                this.active_preset = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("crf-min-inc")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Min+")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.config.crf_min = (this.config.crf_min + 2).min(this.config.crf_max.saturating_sub(2));
                                                this.active_preset = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("crf-max-dec")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Max−")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.config.crf_max = this.config.crf_max.saturating_sub(2).max(this.config.crf_min + 2);
                                                this.active_preset = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("crf-max-inc")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Max+")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let (_, hi) = this.config.codec.crf_bounds();
                                                this.config.crf_max = (this.config.crf_max + 2).min(hi);
                                                this.active_preset = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    // Probe vs Final presets
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(format!("Probe Preset: {}", cfg.probe_preset))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        Button::new("probe-slower")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Slower")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.config.probe_preset = probe_slower.clone();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("probe-faster")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Faster")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.config.probe_preset = probe_faster.clone();
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(format!("Final Preset: {}", cfg.final_preset))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        Button::new("final-slower")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Slower")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.config.final_preset = final_slower.clone();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("final-faster")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Faster")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.config.final_preset = final_faster.clone();
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    // Probes & Workers
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(format!(
                                "Max Probes: {} · Workers: {}",
                                cfg.max_probes,
                                if cfg.max_workers == 0 {
                                    "Auto".into()
                                } else {
                                    cfg.max_workers.to_string()
                                }
                            ))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        Button::new("probes-cycle")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Probes")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.config.max_probes = match this.config.max_probes {
                                                    2 => 3,
                                                    3 => 4,
                                                    4 => 5,
                                                    5 => 6,
                                                    _ => 2,
                                                };
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("workers-cycle")
                                            .xsmall()
                                            .ghost()
                                            .disabled(is_running)
                                            .label("Workers")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.config.max_workers = match this.config.max_workers {
                                                    0 => 1,
                                                    1 => 2,
                                                    2 => 4,
                                                    4 => 6,
                                                    6 => 8,
                                                    _ => 0,
                                                };
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    // Audio Policy
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(format!("Audio: {}", cfg.audio_policy.label()))
                            .child(
                                Button::new("audio-cycle")
                                    .xsmall()
                                    .ghost()
                                    .disabled(is_running)
                                    .label("Cycle")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let all = SceneAudioPolicy::ALL;
                                        let idx = all.iter().position(|a| *a == this.config.audio_policy).unwrap_or(0);
                                        this.config.audio_policy = all[(idx + 1) % all.len()];
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Phase 3: VMAF Model, HDR10, Film Grain
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(format!("VMAF Model: {}", cfg.vmaf_model.label()))
                            .child(
                                Button::new("vmaf-model-cycle")
                                    .xsmall()
                                    .ghost()
                                    .disabled(is_running)
                                    .label("Cycle")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let all = VmafModelMode::ALL;
                                        let idx = all.iter().position(|m| *m == this.config.vmaf_model).unwrap_or(0);
                                        this.config.vmaf_model = all[(idx + 1) % all.len()];
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(cfg.codec == SceneCodec::SvtAv1, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(format!(
                                    "SVT-AV1 Film Grain (Final-only): {}",
                                    if cfg.film_grain == 0 {
                                        "Off".into()
                                    } else {
                                        cfg.film_grain.to_string()
                                    }
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(
                                            Button::new("grain-minus")
                                                .xsmall()
                                                .ghost()
                                                .disabled(is_running)
                                                .label("−4")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.config.film_grain = this.config.film_grain.saturating_sub(4);
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("grain-plus")
                                                .xsmall()
                                                .ghost()
                                                .disabled(is_running)
                                                .label("+4")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.config.film_grain = (this.config.film_grain + 4).min(40);
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .child(
                                Button::new("toggle-hdr10")
                                    .xsmall()
                                    .ghost()
                                    .disabled(is_running)
                                    .label(if cfg.preserve_hdr10 {
                                        "✓ Preserve HDR10"
                                    } else {
                                        "Preserve HDR10"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.preserve_hdr10 = !this.config.preserve_hdr10;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("toggle-subs")
                                    .xsmall()
                                    .ghost()
                                    .disabled(is_running)
                                    .label(if cfg.copy_subtitles {
                                        "✓ Copy Subs"
                                    } else {
                                        "Copy Subs"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.copy_subtitles = !this.config.copy_subtitles;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("toggle-resume")
                                    .xsmall()
                                    .ghost()
                                    .disabled(is_running)
                                    .label(if cfg.enable_resume {
                                        "✓ Resume Checkpoints"
                                    } else {
                                        "Resume Checkpoints"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.enable_resume = !this.config.enable_resume;
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Recovery cache info + purge
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(theme_muted)
                            .child(format!(
                                "Recovery Cache: {}",
                                format_bytes(self.recovery_cache_bytes)
                            ))
                            .child(
                                Button::new("purge-scene-cache")
                                    .xsmall()
                                    .ghost()
                                    .disabled(is_running || self.recovery_cache_bytes == 0)
                                    .label("Purge Cache")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = SceneRecoveryStore::purge_cache(
                                            &SceneRecoveryStore::default_root(),
                                        );
                                        this.recovery_cache_bytes = 0;
                                        this.notice = Some((false, "Cleared Scene Optimizer recovery cache.".into()));
                                        cx.notify();
                                    })),
                            ),
                    )
            })
    }

    fn render_batch_queue_section(&self, cx: &mut Context<Self>) -> Div {
        let theme_muted = cx.theme().muted_foreground;
        let is_running = self.is_running;
        let selected_id = self.selected_item_id;

        div()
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
                            .text_color(theme_muted)
                            .child(format!("MOVIE BATCH QUEUE ({})", self.items.len())),
                    )
                    .when(!self.items.is_empty() && !is_running, |el| {
                        el.child(
                            Button::new("scene-clear-queue")
                                .xsmall()
                                .ghost()
                                .label("Clear")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.items.clear();
                                    this.selected_item_id = None;
                                    this.selected_scene_index = None;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(self.items.is_empty(), |el| {
                el.child(
                    div()
                        .p_4()
                        .rounded(design::radius::LG)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DROPZONE)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(theme_muted)
                        .child("No movies queued yet")
                        .child("Use Add Movies, Add Folder, or From Queue above"),
                )
            })
            .children(self.items.iter().map(|item| {
                let id = item.id;
                let selected = selected_id == Some(id);
                let is_active = self.active_item_id == Some(id);
                let name = item.display_name();
                let st = item.status;
                let phase = item.phase_message.clone();
                let progress = item.progress;
                let hdr_badge = item.source_info.as_ref().is_some_and(|i| i.hdr.is_hdr10());
                let res_badge = item
                    .source_info
                    .as_ref()
                    .map(|i| format!("{}×{} · {}", i.width, i.height, format_duration(i.duration_secs)));
                let err_msg = item.error_message.clone();

                div()
                    .id(SharedString::from(format!("scene-item-{id}")))
                    .p_2p5()
                    .rounded(design::radius::MD)
                    .cursor_pointer()
                    .bg(if selected {
                        design::surface::CARD_SELECTED
                    } else {
                        design::surface::CARD
                    })
                    .border(design::HAIRLINE)
                    .border_color(if selected {
                        design::ring::SELECTED
                    } else {
                        design::ring::DEFAULT
                    })
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_item_id = Some(id);
                        this.selected_scene_index = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(name),
                            )
                            .child(chip_pill(st.label(), status_tint(st))),
                    )
                    .when(res_badge.is_some() || hdr_badge, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .when_some(res_badge, |el, txt| {
                                    el.child(div().text_xs().text_color(theme_muted).child(txt))
                                })
                                .when(hdr_badge, |el| {
                                    el.child(chip_pill("HDR10", design::chip::AMBER))
                                }),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(design::c_rgb(0xa1a1aa))
                            .truncate()
                            .child(phase),
                    )
                    .when(
                        matches!(
                            st,
                            SceneBatchStatus::DetectingScenes
                                | SceneBatchStatus::Encoding
                                | SceneBatchStatus::Muxing
                        ),
                        |el| {
                            el.child(
                                Progress::new(SharedString::from(format!("scene-prog-{id}")))
                                    .value(progress * 100.0),
                            )
                        },
                    )
                    .when_some(err_msg, |el, msg| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(design::chip::RED.fg)
                                .truncate()
                                .child(msg),
                        )
                    })
                    .when(!is_active, |el| {
                        let can_retry = matches!(
                            st,
                            SceneBatchStatus::Failed
                                | SceneBatchStatus::Cancelled
                                | SceneBatchStatus::Done
                        );
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_1()
                                .when(can_retry && !is_running, |el| {
                                    el.child(
                                        Button::new(SharedString::from(format!("retry-{id}")))
                                            .xsmall()
                                            .ghost()
                                            .label("Reset")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.items.iter_mut().find(|i| i.id == id) {
                                                    it.status = SceneBatchStatus::Waiting;
                                                    it.progress = 0.0;
                                                    it.phase_message = "Ready".into();
                                                    it.error_message = None;
                                                }
                                                cx.notify();
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("rm-{id}")))
                                        .xsmall()
                                        .ghost()
                                        .disabled(is_running)
                                        .label("Remove")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.items.retain(|i| i.id != id);
                                            if this.selected_item_id == Some(id) {
                                                this.selected_item_id = this.items.first().map(|i| i.id);
                                                this.selected_scene_index = None;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
            }))
    }

    fn render_right_dashboard(
        &self,
        selected: Option<&SceneBatchItem>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme_muted = cx.theme().muted_foreground;

        let Some(item) = selected else {
            return div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .p_8()
                .child(
                    div()
                        .max_w(px(520.0))
                        .p_6()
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
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Per-Scene Quality Optimization"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme_muted)
                                .child("Unlike constant-CRF encoding, Scene Optimizer detects every shot boundary, probes each shot against VMAF and/or SSIMULACRA2, raises CRF on easy shots to save space, and lowers CRF on complex shots to prevent quality dips."),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .text_xs()
                                .text_color(design::c_rgb(0xd4d4d8))
                                .child("• Probe 1 anchors at your baseline CRF so you see exact measured savings & rescued dips vs constant CRF")
                                .child("• Parallel RAM-bounded scene workers speed up SVT-AV1 / x265 / x264 encodes")
                                .child("• Crash-safe SHA-256 checkpoints let overnight movie batches pause & resume cleanly"),
                        )
                        .child(
                            div()
                                .pt_2()
                                .flex()
                                .gap_2()
                                .child(
                                    Button::new("empty-add-movies")
                                        .small()
                                        .primary()
                                        .label("Add Movies…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_movies(cx);
                                        })),
                                )
                                .child(
                                    Button::new("empty-add-folder")
                                        .small()
                                        .ghost()
                                        .label("Add Movie Folder…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_movie_folder(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element();
        };

        let stats = item.stats.as_ref();
        let completed_map: BTreeMap<usize, &SceneResult> = item
            .completed_scenes
            .iter()
            .map(|r| (r.index, r))
            .collect();
        let selected_shot = self
            .selected_scene_index
            .and_then(|idx| completed_map.get(&idx).copied())
            .or_else(|| {
                // Default highlight: show the most dramatically optimized or rescued shot!
                item.completed_scenes
                    .iter()
                    .find(|s| s.rescued_from_quality_dip)
                    .or_else(|| {
                        item.completed_scenes
                            .iter()
                            .max_by_key(|s| s.crf_delta.unsigned_abs())
                    })
            });

        let source_path_for_analytics = item.source_path.clone();
        let output_path_opt = item.output_path.clone();
        let is_done = item.status == SceneBatchStatus::Done;

        div()
            .id("scene-right-scroll")
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            // Movie title & action strip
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
                            .min_w_0()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(item.display_name()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(
                                        self.live_probe_note
                                            .clone()
                                            .filter(|_| self.active_item_id == Some(item.id))
                                            .unwrap_or_else(|| item.phase_message.clone()),
                                    ),
                            ),
                    )
                    .when(stats.is_some(), |el| {
                        let out_reveal = output_path_opt.clone();
                        let out_analytics = output_path_opt.clone();
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("export-scene-md")
                                        .xsmall()
                                        .ghost()
                                        .label("Export .md")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_selected_report(false, cx);
                                        })),
                                )
                                .child(
                                    Button::new("export-scene-csv")
                                        .xsmall()
                                        .ghost()
                                        .label("Export .csv")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_selected_report(true, cx);
                                        })),
                                )
                                .when(is_done, |el| {
                                    el.when_some(out_analytics, |el, out_p| {
                                        let src_p = source_path_for_analytics.clone();
                                        el.child(
                                            Button::new("open-in-analytics")
                                                .xsmall()
                                                .ghost()
                                                .label("Inspect in Analytics")
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(
                                                        SceneEncodeViewEvent::OpenInAnalytics {
                                                            source_path: src_p.clone(),
                                                            output_path: out_p.clone(),
                                                        },
                                                    );
                                                })),
                                        )
                                    })
                                    .when_some(out_reveal, |el, out_p| {
                                        el.child(
                                            Button::new("reveal-scene-output")
                                                .xsmall()
                                                .ghost()
                                                .label("Reveal File")
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(SceneEncodeViewEvent::RevealPath(
                                                        out_p.clone(),
                                                    ));
                                                })),
                                        )
                                    })
                                }),
                        )
                    }),
            )
            // 1. KPI Optimization Summary Cards
            .when_some(stats, |el, st| el.child(self.render_kpi_cards(st)))
            // 2. Proportional Interactive Shot Map
            .when(!item.planned_scenes.is_empty(), |el| {
                el.child(self.render_shot_map(item, &completed_map, selected_shot, cx))
            })
            // 3. Selected Shot Inspector (Constant CRF vs Adaptive CRF + Probe Path)
            .when_some(selected_shot, |el, shot| {
                el.child(self.render_selected_shot_card(shot))
            })
            // 4. Shot Breakdown + CRF Distribution Histogram side-by-side
            .when_some(stats, |el, st| {
                el.child(self.render_breakdown_and_histogram(st))
            })
            // 5. Filterable Per-Shot Table
            .when(!item.completed_scenes.is_empty(), |el| {
                el.child(self.render_shots_table(item, selected_shot, cx))
            })
            // Waiting placeholder when selected movie hasn't started yet
            .when(item.planned_scenes.is_empty() && stats.is_none(), |el| {
                el.child(
                    div()
                        .p_5()
                        .rounded(design::radius::LG)
                        .bg(design::surface::CARD)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::DEFAULT)
                        .text_xs()
                        .text_color(theme_muted)
                        .child("Click Start Batch to detect scene boundaries and stream live per-shot optimization statistics here."),
                )
            })
            .into_any_element()
    }

    fn render_kpi_cards(&self, st: &SceneOptimizationStats) -> Div {
        let size_val = if st.source_bytes > 0 && st.output_bytes > 0 {
            format!(
                "{} ({:+.1}%)",
                format_bytes(st.output_bytes),
                -st.size_reduction_vs_source_pct
            )
        } else {
            format_bytes(st.adaptive_video_bytes)
        };
        let size_sub = if st.source_bytes > 0 {
            format!("From {} source", format_bytes(st.source_bytes))
        } else {
            "Encoded video bytes so far".into()
        };

        let vs_const_val = if st.saved_bytes_vs_constant_crf >= 0 {
            format!(
                "-{:.1}% (-{})",
                st.saved_pct_vs_constant_crf,
                format_bytes(st.saved_bytes_vs_constant_crf as u64)
            )
        } else {
            format!(
                "+{:.1}% (+{})",
                st.saved_pct_vs_constant_crf.abs(),
                format_bytes(st.saved_bytes_vs_constant_crf.unsigned_abs())
            )
        };
        let vs_const_sub = format!(
            "Measured vs flat CRF {} ({} easy / {} boosted)",
            st.reference_crf, st.scenes_saved_bits, st.scenes_boosted_quality
        );

        let (qual_val, qual_sub) = if let Some(w_vmaf) = st.weighted_vmaf {
            let worst = st.worst_shot_vmaf.unwrap_or(w_vmaf);
            let val = if let Some(base_w) = st.baseline_worst_shot_vmaf {
                format!("Worst {base_w:.1} → {worst:.1}")
            } else {
                format!("VMAF {w_vmaf:.1} (min {worst:.1})")
            };
            let sub = format!(
                "Weighted VMAF {w_vmaf:.1} · {} dip{} rescued",
                st.scenes_rescued_from_dip,
                if st.scenes_rescued_from_dip == 1 { "" } else { "s" }
            );
            (val, sub)
        } else if let Some(w_s2) = st.weighted_ssim2 {
            let worst = st.worst_shot_ssim2.unwrap_or(w_s2);
            let val = if let Some(base_w) = st.baseline_worst_shot_ssim2 {
                format!("Worst {base_w:.1} → {worst:.1}")
            } else {
                format!("SSIM2 {w_s2:.1} (min {worst:.1})")
            };
            let sub = format!(
                "Weighted SSIM2 {w_s2:.1} · {} dip{} rescued",
                st.scenes_rescued_from_dip,
                if st.scenes_rescued_from_dip == 1 { "" } else { "s" }
            );
            (val, sub)
        } else {
            ("Measuring…".into(), "Awaiting first completed shot".into())
        };

        let adapt_val = format!(
            "CRF {}–{} ({:.1}× bitrate)",
            st.crf_min_used, st.crf_max_used, st.bitrate_dynamic_ratio
        );
        let adapt_sub = format!(
            "Avg CRF {:.1} · {} – {} · {:.1} probes/shot",
            st.crf_weighted_mean,
            format_bitrate(st.bitrate_min_bps),
            format_bitrate(st.bitrate_max_bps),
            st.avg_probes_per_scene
        );

        div()
            .flex()
            .flex_wrap()
            .gap_2p5()
            .child(kpi_card(
                "Output Size",
                size_val,
                size_sub,
                design::c_rgb(0x93c5fd),
            ))
            .child(kpi_card(
                &format!("vs Constant CRF {}", st.reference_crf),
                vs_const_val,
                vs_const_sub,
                if st.saved_bytes_vs_constant_crf >= 0 {
                    design::c_rgb(0x4ade80)
                } else {
                    design::c_rgb(0xfbbf24)
                },
            ))
            .child(kpi_card(
                "Quality Floor Protection",
                qual_val,
                qual_sub,
                design::c_rgb(0x6ee7b7),
            ))
            .child(kpi_card(
                "Per-Shot Adaptation",
                adapt_val,
                adapt_sub,
                design::c_rgb(0xd8b4fe),
            ))
    }

    fn render_shot_map(
        &self,
        item: &SceneBatchItem,
        completed_map: &BTreeMap<usize, &SceneResult>,
        selected_shot: Option<&SceneResult>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme_muted = cx.theme().muted_foreground;
        let selected_idx = selected_shot.map(|s| s.index);

        div()
            .p_3()
            .rounded(design::radius::LG)
            .bg(design::surface::CARD)
            .border(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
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
                            .text_color(theme_muted)
                            .child(format!(
                                "SHOT OPTIMIZATION TIMELINE ({}/{} SCENES)",
                                item.completed_scenes.len(),
                                item.planned_scenes.len()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .text_xs()
                            .text_color(theme_muted)
                            .child(legend_dot(design::c_rgb(0x10b981), "Saved Bits"))
                            .child(legend_dot(design::c_rgb(0x3b82f6), "Balanced"))
                            .child(legend_dot(design::c_rgb(0xf59e0b), "Boosted"))
                            .child(legend_dot(design::c_rgb(0xf97316), "Rescued Dip")),
                    ),
            )
            // Proportional horizontal bar (every scene's flex_grow = duration_secs!)
            .child(
                div()
                    .w_full()
                    .h(px(34.0))
                    .p(px(2.0))
                    .rounded(design::radius::MD)
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .flex()
                    .items_stretch()
                    .gap(px(1.5))
                    .children(item.planned_scenes.iter().map(|seg| {
                        let idx = seg.index;
                        let dur = seg.duration_secs().max(0.2) as f32;
                        let res = completed_map.get(&idx).copied();
                        let is_sel = selected_idx == Some(idx);
                        let is_working = self.active_item_id == Some(item.id)
                            && self.active_scene_indices.contains(&idx);

                        let bg = if let Some(r) = res {
                            shot_bar_color(r)
                        } else if is_working {
                            design::c_rgb(0x60a5fa)
                        } else {
                            design::c_rgb(0x2d2d35)
                        };

                        let tip = if let Some(r) = res {
                            format!(
                                "Shot #{} ({:.1}s) · CRF {} ({:+}) · {} · {}",
                                idx + 1,
                                r.duration_secs(),
                                r.final_crf,
                                r.crf_delta,
                                r.classification.label(),
                                format_bitrate(r.bitrate_bps)
                            )
                        } else if is_working {
                            format!("Shot #{} ({:.1}s) · Probing / Encoding…", idx + 1, seg.duration_secs())
                        } else {
                            format!("Shot #{} ({:.1}s) · Pending", idx + 1, seg.duration_secs())
                        };

                        div()
                            .id(SharedString::from(format!("shot-seg-{idx}")))
                            .flex_grow(dur)
                            .flex_shrink(1.0)
                            .flex_basis(px(0.0))
                            .min_w(px(3.0))
                            .h_full()
                            .rounded(px(2.0))
                            .bg(bg)
                            .when(is_sel, |el| {
                                el.border(px(1.5)).border_color(rgb(0xffffff))
                            })
                            .cursor_pointer()
                            .tooltip(design::tooltip(tip))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_scene_index = Some(idx);
                                cx.notify();
                            }))
                    })),
            )
    }

    fn render_selected_shot_card(&self, shot: &SceneResult) -> Div {
        let probe_chain: String = shot
            .probes
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut scores = Vec::new();
                if let Some(v) = p.pooled_vmaf(self.config.aggregation) {
                    scores.push(format!("{v:.1}"));
                }
                if let Some(s) = p.pooled_ssim2(self.config.aggregation) {
                    scores.push(format!("S2:{s:.1}"));
                }
                let mark = if p.crf == shot.chosen_crf { "✓" } else { "" };
                format!("P{}: CRF {} ({}){mark}", i + 1, p.crf, scores.join("/"))
            })
            .collect::<Vec<_>>()
            .join("  →  ");

        let bytes_note = match shot.bytes_delta_vs_constant() {
            Some(saved) if saved > 0 => format!(
                "Saved {} vs flat CRF {}",
                format_bytes(saved as u64),
                shot.reference_crf
            ),
            Some(saved) if saved < 0 => format!(
                "Invested +{} vs flat CRF {} to protect quality",
                format_bytes(saved.unsigned_abs()),
                shot.reference_crf
            ),
            _ => format!("Matched flat CRF {}", shot.reference_crf),
        };

        let quality_note = match (shot.baseline_constant_crf_vmaf, shot.achieved_vmaf) {
            (Some(b), Some(a)) => format!("VMAF: {b:.1} (flat) → {a:.1} (adaptive)"),
            (None, Some(a)) => format!("VMAF: {a:.1}"),
            _ => match (shot.baseline_constant_crf_ssim2, shot.achieved_ssim2) {
                (Some(b), Some(a)) => format!("SSIM2: {b:.1} (flat) → {a:.1} (adaptive)"),
                (None, Some(a)) => format!("SSIM2: {a:.1}"),
                _ => "Quality measured".into(),
            },
        };

        div()
            .p_3()
            .rounded(design::radius::LG)
            .bg(design::surface::CARD)
            .border(design::HAIRLINE)
            .border_color(if shot.rescued_from_quality_dip {
                design::chip::AMBER.border
            } else {
                design::ring::ACCENT_SUBTLE
            })
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!(
                                        "Shot #{} · {} – {} ({:.1}s)",
                                        shot.index + 1,
                                        format_timecode(shot.start_secs, 24.0),
                                        format_timecode(shot.end_secs, 24.0),
                                        shot.duration_secs()
                                    )),
                            )
                            .child(chip_pill(
                                format!("CRF {} ({:+})", shot.final_crf, shot.crf_delta),
                                match shot.classification {
                                    SceneClassification::Easy => design::chip::EMERALD,
                                    SceneClassification::Typical => design::chip::BLUE,
                                    SceneClassification::Complex => design::chip::AMBER,
                                },
                            ))
                            .when(shot.rescued_from_quality_dip, |el| {
                                el.child(chip_pill("Rescued Quality Dip", design::chip::AMBER))
                            })
                            .when(shot.resumed_from_cache, |el| {
                                el.child(chip_pill("Resumed", design::chip::CYAN))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(design::c_rgb(0xa1a1aa))
                            .child(format!(
                                "{} · {}",
                                format_bytes(shot.encoded_bytes),
                                format_bitrate(shot.bitrate_bps)
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(design::c_rgb(0xd4d4d8))
                    .child(bytes_note)
                    .child(quality_note),
            )
            .when(!probe_chain.is_empty(), |el| {
                el.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(design::radius::SM)
                        .bg(design::surface::WELL)
                        .text_xs()
                        .text_color(design::c_rgb(0x94949e))
                        .child(format!("Search Path: {probe_chain}")),
                )
            })
    }

    fn render_breakdown_and_histogram(&self, st: &SceneOptimizationStats) -> Div {
        let total_dur = st.total_duration_secs.max(0.001);
        let easy_pct = (st.easy_duration_secs / total_dur) * 100.0;
        let typ_pct = (st.typical_duration_secs / total_dur) * 100.0;
        let cplx_pct = (st.complex_duration_secs / total_dur) * 100.0;
        let max_bin_secs = st
            .crf_histogram
            .iter()
            .map(|b| b.duration_secs)
            .fold(0.1f64, f64::max);

        div()
            .flex()
            .gap_3()
            // Left: Shot Classification Breakdown
            .child(
                div()
                    .flex_1()
                    .p_3()
                    .rounded(design::radius::LG)
                    .bg(design::surface::CARD)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(design::c_rgb(0x94949e))
                            .child("HOW SHOTS WERE OPTIMIZED"),
                    )
                    // Stacked proportion bar
                    .child(
                        div()
                            .w_full()
                            .h(px(12.0))
                            .rounded(design::radius::PILL)
                            .overflow_hidden()
                            .bg(design::surface::WELL)
                            .flex()
                            .when(easy_pct > 0.1, |el| {
                                el.child(
                                    div()
                                        .flex_grow(easy_pct as f32)
                                        .flex_basis(px(0.0))
                                        .h_full()
                                        .bg(design::c_rgb(0x10b981)),
                                )
                            })
                            .when(typ_pct > 0.1, |el| {
                                el.child(
                                    div()
                                        .flex_grow(typ_pct as f32)
                                        .flex_basis(px(0.0))
                                        .h_full()
                                        .bg(design::c_rgb(0x3b82f6)),
                                )
                            })
                            .when(cplx_pct > 0.1, |el| {
                                el.child(
                                    div()
                                        .flex_grow(cplx_pct as f32)
                                        .flex_basis(px(0.0))
                                        .h_full()
                                        .bg(design::c_rgb(0xf59e0b)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .child(format!(
                                "Easy (CRF +3 or higher): {} shots ({easy_pct:.0}% of runtime) — saved bitrate",
                                st.easy_scenes
                            ))
                            .child(format!(
                                "Balanced (within ±2 of CRF {}): {} shots ({typ_pct:.0}%)",
                                st.reference_crf, st.typical_scenes
                            ))
                            .child(format!(
                                "Complex (CRF −3 or lower): {} shots ({cplx_pct:.0}%) — boosted quality",
                                st.complex_scenes
                            ))
                            .child(
                                div()
                                    .pt_1()
                                    .text_color(design::c_rgb(0x94949e))
                                    .child(format!(
                                        "Target met: {}/{} shots · Rescued dips: {} · Guardrail floor/ceil: {}/{}",
                                        st.scenes_meeting_target,
                                        st.completed_scenes,
                                        st.scenes_rescued_from_dip,
                                        st.scenes_hit_floor,
                                        st.scenes_hit_ceiling
                                    )),
                            ),
                    ),
            )
            // Right: CRF Distribution Histogram
            .child(
                div()
                    .flex_1()
                    .p_3()
                    .rounded(design::radius::LG)
                    .bg(design::surface::CARD)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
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
                                    .text_color(design::c_rgb(0x94949e))
                                    .child("CRF DISTRIBUTION ACROSS SHOTS"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(design::c_rgb(0x94949e))
                                    .child(format!("Baseline = CRF {}", st.reference_crf)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(92.0))
                            .px_2()
                            .pt_2()
                            .pb_1()
                            .rounded(design::radius::MD)
                            .bg(design::surface::WELL)
                            .flex()
                            .items_end()
                            .gap_1()
                            .children(st.crf_histogram.iter().map(|bin| {
                                let h_px = ((bin.duration_secs / max_bin_secs) * 62.0).max(4.0) as f32;
                                let is_ref = bin.crf == st.reference_crf;
                                let bar_col = if bin.crf >= st.reference_crf + 3 {
                                    design::c_rgb(0x10b981)
                                } else if bin.crf + 3 <= st.reference_crf {
                                    design::c_rgb(0xf59e0b)
                                } else if is_ref {
                                    design::c_rgb(0x93c5fd)
                                } else {
                                    design::c_rgb(0x3b82f6)
                                };
                                div()
                                    .flex_1()
                                    .min_w(px(12.0))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(px(24.0))
                                            .h(px(h_px))
                                            .rounded_t(px(3.0))
                                            .bg(bar_col),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .text_color(if is_ref {
                                                rgb(0xffffff)
                                            } else {
                                                design::c_rgb(0x94949e)
                                            })
                                            .child(format!("{}", bin.crf)),
                                    )
                            })),
                    ),
            )
    }

    fn render_shots_table(
        &self,
        item: &SceneBatchItem,
        selected_shot: Option<&SceneResult>,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected_idx = selected_shot.map(|s| s.index);
        let filter = self.shot_filter;

        let filtered: Vec<&SceneResult> = item
            .completed_scenes
            .iter()
            .filter(|s| match filter {
                ShotTableFilter::All => true,
                ShotTableFilter::Easy => s.classification == SceneClassification::Easy,
                ShotTableFilter::Complex => s.classification == SceneClassification::Complex,
                ShotTableFilter::Rescued => s.rescued_from_quality_dip,
            })
            .take(150)
            .collect();

        div()
            .p_3()
            .rounded(design::radius::LG)
            .bg(design::surface::CARD)
            .border(design::HAIRLINE)
            .border_color(design::ring::DEFAULT)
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
                            .text_color(design::c_rgb(0x94949e))
                            .child(format!("PER-SHOT TELEMETRY ({} shown)", filtered.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .children(ShotTableFilter::ALL.iter().copied().map(|f| {
                                let active = filter == f;
                                div()
                                    .id(SharedString::from(format!("shot-flt-{f:?}")))
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(design::radius::SM)
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(if active {
                                        design::chip::BLUE.bg
                                    } else {
                                        design::surface::SUBSURFACE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if active {
                                        design::chip::BLUE.border
                                    } else {
                                        design::ring::SUBTLE
                                    })
                                    .text_color(if active {
                                        design::chip::BLUE.fg
                                    } else {
                                        design::c_rgb(0xa1a1aa)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.shot_filter = f;
                                        cx.notify();
                                    }))
                                    .child(f.label())
                            })),
                    ),
            )
            // Table Header
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded(design::radius::SM)
                    .bg(design::surface::SUBSURFACE)
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(design::c_rgb(0x94949e))
                    .child(div().w(px(36.0)).child("#"))
                    .child(div().w(px(76.0)).child("Start"))
                    .child(div().w(px(48.0)).child("Dur"))
                    .child(div().w(px(82.0)).child("CRF (Δ)"))
                    .child(div().w(px(90.0)).child("Bitrate"))
                    .child(div().flex_1().child("Quality (Flat → Opt)"))
                    .child(div().w(px(86.0)).child("vs Flat"))
                    .child(div().w(px(46.0)).child("Probes")),
            )
            .children(filtered.into_iter().map(|s| {
                let idx = s.index;
                let is_sel = selected_idx == Some(idx);
                let qual_txt = match (s.baseline_constant_crf_vmaf, s.achieved_vmaf) {
                    (Some(b), Some(a)) => format!("VMAF {b:.1} → {a:.1}"),
                    (None, Some(a)) => format!("VMAF {a:.1}"),
                    _ => match (s.baseline_constant_crf_ssim2, s.achieved_ssim2) {
                        (Some(b), Some(a)) => format!("SSIM2 {b:.1} → {a:.1}"),
                        (None, Some(a)) => format!("SSIM2 {a:.1}"),
                        _ => "—".into(),
                    },
                };
                let delta_bytes_txt = match s.bytes_delta_vs_constant() {
                    Some(d) if d > 0 => format!("-{}", format_bytes(d as u64)),
                    Some(d) if d < 0 => format!("+{}", format_bytes(d.unsigned_abs())),
                    _ => "0 B".into(),
                };
                let crf_col = if s.crf_delta >= 3 {
                    design::c_rgb(0x6ee7b7)
                } else if s.crf_delta <= -3 {
                    design::c_rgb(0xfcd34d)
                } else {
                    design::c_rgb(0xd4d4d8)
                };

                div()
                    .id(SharedString::from(format!("shot-row-{idx}")))
                    .px_2()
                    .py_1()
                    .rounded(design::radius::XS)
                    .cursor_pointer()
                    .bg(if is_sel {
                        design::surface::CARD_SELECTED
                    } else {
                        design::surface::CARD
                    })
                    .hover(|st| st.bg(design::surface::CARD_HOVER))
                    .flex()
                    .items_center()
                    .text_xs()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_scene_index = Some(idx);
                        cx.notify();
                    }))
                    .child(div().w(px(36.0)).text_color(design::c_rgb(0x94949e)).child(format!("#{}", idx + 1)))
                    .child(div().w(px(76.0)).child(format_duration(s.start_secs)))
                    .child(div().w(px(48.0)).child(format!("{:.1}s", s.duration_secs())))
                    .child(
                        div()
                            .w(px(82.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crf_col)
                            .child(format!("{} ({:+})", s.final_crf, s.crf_delta)),
                    )
                    .child(div().w(px(90.0)).child(format_bitrate(s.bitrate_bps)))
                    .child(
                        div()
                            .flex_1()
                            .text_color(if s.rescued_from_quality_dip {
                                design::c_rgb(0xfdba74)
                            } else {
                                design::c_rgb(0xd4d4d8)
                            })
                            .child(if s.rescued_from_quality_dip {
                                format!("{qual_txt} ★")
                            } else {
                                qual_txt
                            }),
                    )
                    .child(
                        div()
                            .w(px(86.0))
                            .text_color(if s.bytes_delta_vs_constant().unwrap_or(0) > 0 {
                                design::c_rgb(0x6ee7b7)
                            } else {
                                design::c_rgb(0xa1a1aa)
                            })
                            .child(delta_bytes_txt),
                    )
                    .child(div().w(px(46.0)).text_color(design::c_rgb(0x94949e)).child(format!("{}", s.probes.len())))
            }))
    }
}

fn legend_dot(color: Rgba, label: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().size(px(8.0)).rounded(design::radius::PILL).bg(color))
        .child(label.to_string())
}

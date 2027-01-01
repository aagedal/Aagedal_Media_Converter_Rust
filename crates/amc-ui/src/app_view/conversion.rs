use super::*;
use amc_core::queue_order::QueueEntry;

impl ConverterAppView {
    pub(super) fn build_whisper_config(&self) -> WhisperConfig {
        WhisperConfig {
            model: self.settings.whisper_model,
            model_path: self.settings.whisper_model_path.clone(),
            language: self.settings.whisper_language.clone(),
            translate_to_english: self.settings.whisper_translate_to_english,
            format: self.settings.whisper_format,
            vad_enabled: self.settings.whisper_vad_enabled,
            vad_model_path: self.settings.silero_vad_model_override.clone(),
            vad_threshold: self.settings.whisper_vad_threshold,
            vad_min_speech_ms: self.settings.whisper_vad_min_speech_ms,
            vad_min_silence_ms: self.settings.whisper_vad_min_silence_ms,
            wav2vec2_enabled: self.settings.wav2vec2_enabled,
            wav2vec2_model_dir: self.settings.wav2vec2_model_dir.clone(),
            speaker_style: self.settings.whisper_speaker_style,
            max_line_length: self.settings.whisper_max_line_length,
            audio_stream_index: None,
            vocabulary: self.settings.whisper_vocabulary.clone(),
            faster_transcription: self.settings.whisper_faster_transcription,
            trim_start: None,
            trim_end: None,
            output_stem_override: None,
            output_suffix: None,
        }
    }

    pub(super) fn cancel_single_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        if let Some(dl_job_id) = self
            .items
            .iter()
            .find(|i| i.id == item_id && i.is_downloading())
            .and_then(|i| i.download.as_ref().map(|d| d.job_id))
        {
            self.download_view.update(cx, |dv, cx| {
                dv.cancel_job_or_scheduled(dl_job_id, cx);
            });
            self.status_notice = Some("Cancelling download…".to_string());
            cx.notify();
            return;
        }
        if let Some((active_id, ref flag)) = self.active_item_cancel_flag
            && active_id == item_id
        {
            flag.store(true, Ordering::Relaxed);
            self.status_notice = Some("Cancelling current item (queue will continue)…".to_string());
            cx.notify();
        }
    }

    pub(super) fn reencode_completed_output(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(out_path) = self
            .find_item(item_id)
            .and_then(|i| i.output_path.clone())
            .filter(|p| p.exists())
        else {
            self.status_notice = Some("Output file is not available to re-encode.".to_string());
            cx.notify();
            return;
        };
        let mut next = QueueItem::new(out_path);
        self.apply_default_item_flags(&mut next);
        let new_id = next.id;
        self.items.push(next);
        self.selected_item_id = Some(new_id);
        self.spawn_probe_and_thumbnail(new_id, cx);
        self.persist_last_session();
        self.status_notice = Some("Added completed output to queue for re-encoding.".to_string());
        cx.notify();
    }

    pub(super) fn perform_auto_clear_completed(&mut self, cx: &mut Context<Self>) {
        let removed_item_ids: Vec<QueueItemId> = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Done)
            .map(|i| i.id)
            .chain(
                self.groups
                    .iter()
                    .filter(|g| g.effective_status() == ConversionStatus::Done)
                    .flat_map(|g| g.items.iter().map(|i| i.id)),
            )
            .collect();
        for id in &removed_item_ids {
            self.thumbnails.remove(id);
        }
        self.items.retain(|i| i.status != ConversionStatus::Done);
        self.groups
            .retain(|g| g.effective_status() != ConversionStatus::Done);
        let removed_set: HashSet<QueueItemId> = removed_item_ids.iter().copied().collect();
        self.selected_item_ids.retain(|id| !removed_set.contains(id));
        if self
            .selected_group_id
            .is_some_and(|gid| !self.groups.iter().any(|g| g.id == gid))
        {
            self.selected_group_id = None;
        }
        if self
            .selected_item_id
            .is_some_and(|id| self.find_item(id).is_none())
        {
            self.selected_item_id = self.items.first().map(|i| i.id);
            if self.selected_item_id.is_none() {
                self.close_active_sheet_if_open(cx);
                self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
            }
        }
        if let Some(ActiveSheet::Preview(pid)) = self.active_sheet
            && self.find_item(pid).is_none()
        {
            self.close_active_sheet_if_open(cx);
        }
        self.persist_last_session();
    }

    pub(super) fn finish_followup_task(&mut self, cancel_ref: &CancelFlag, cx: &mut Context<Self>) {
        self.active_followups = self.active_followups.saturating_sub(1);
        self.followup_cancel_flags
            .retain(|f| !Arc::ptr_eq(f, cancel_ref));
        if self.active_followups == 0 && !self.is_converting {
            if self.pending_auto_clear_done {
                self.pending_auto_clear_done = false;
                self.perform_auto_clear_completed(cx);
            }
            if self.pending_quit_after_followups {
                self.pending_quit_after_followups = false;
                cx.quit();
                return;
            }
        }
        cx.notify();
    }

    pub(super) fn sync_watch_power_guard(&mut self) {
        if self.settings.watch_folder_enabled && self.settings.watch_folder_keep_awake {
            if self.watch_power_guard.is_none() {
                self.watch_power_guard =
                    Some(PowerAssertionGuard::acquire("Watch folder monitoring active"));
            }
        } else {
            self.watch_power_guard = None;
        }
    }

    pub(super) fn start_watch_folder_loop(&mut self, cx: &mut Context<Self>) {
        let scanner = self.watch_scanner.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut last_pending_snapshot: Vec<(PathBuf, u64, bool)> = Vec::new();
            let mut poll_ticks: u64 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(2))
                    .await;
                poll_ticks = poll_ticks.wrapping_add(1);

                let watch_cfg = this
                    .update(cx, |view, _| {
                        if !view.settings.watch_folder_enabled {
                            return None;
                        }
                        let dir = view.settings.watch_folder_path.clone()?;
                        let delete_secs = view.settings.effective_watch_delete_source_secs();
                        let protected = if delete_secs > 0 && poll_ticks.is_multiple_of(15) {
                            let mut set = HashSet::new();
                            for item in &view.items {
                                set.insert(item.source_path.clone());
                            }
                            for grp in &view.groups {
                                for item in &grp.items {
                                    set.insert(item.source_path.clone());
                                }
                            }
                            Some(set)
                        } else {
                            None
                        };
                        Some((
                            dir,
                            view.settings.output_dir.clone(),
                            view.settings.watch_folder_auto_convert,
                            WatchPollOptions {
                                include_subfolders: view.settings.watch_folder_include_subfolders,
                                retention_days: view.settings.watch_folder_ledger_retention_days,
                                settling_secs: view.settings.watch_folder_settling_secs,
                                ignore_older_days: view.settings.watch_folder_ignore_older_days,
                                ignore_older_secs: view.settings.effective_watch_ignore_older_secs(),
                            },
                            delete_secs,
                            protected,
                        ))
                    })
                    .ok()
                    .flatten();

                let Some((watch_dir, output_dir, auto_convert, poll_opts, delete_secs, protected)) =
                    watch_cfg
                else {
                    if !last_pending_snapshot.is_empty() {
                        last_pending_snapshot.clear();
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }
                    continue;
                };

                let scanner_bg = scanner.clone();
                let (new_files, pending_snapshot) = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(mut guard) = scanner_bg.lock() else {
                            return (Vec::new(), Vec::new());
                        };
                        let files =
                            guard.poll_with_options(&watch_dir, Some(&output_dir), poll_opts);
                        if let Some(prot) = protected
                            && delete_secs > 0
                        {
                            let _ =
                                guard.cleanup_old_watch_sources_secs(&watch_dir, delete_secs, &prot);
                        }
                        let pend: Vec<(PathBuf, u64, bool)> = guard
                            .pending_details()
                            .into_iter()
                            .map(|p| (p.path, p.size_bytes, p.is_growing))
                            .collect();
                        (files, pend)
                    })
                    .await;

                let pending_changed = pending_snapshot != last_pending_snapshot;
                let pending_len = pending_snapshot.len();
                last_pending_snapshot = pending_snapshot;

                if !new_files.is_empty() {
                    let count = new_files.len();
                    let _ = this.update(cx, |view, cx| {
                        view.watch_ingested_count += count;
                        view.watch_pending_count = pending_len;
                        // P2 card files are added once rewrapped; encode what was added then.
                        view.enqueue_paths_then(
                            new_files,
                            move |view, added, cx| {
                                // Re-check at add time: a P2 rewrap can take minutes, and a
                                // cancelled one adds nothing, which must not start the queue.
                                if auto_convert
                                    && !added.is_empty()
                                    && view.settings.watch_folder_enabled
                                    && view.settings.watch_folder_auto_convert
                                {
                                    view.schedule_auto_encode_after_probe(added, None, cx);
                                }
                            },
                            cx,
                        );
                        cx.notify();
                    });
                } else if pending_changed {
                    let _ = this.update(cx, |view, cx| {
                        view.watch_pending_count = pending_len;
                        cx.notify();
                    });
                }
            }
        });
        self._watch_task = Some(task);
    }

    pub(super) fn open_watch_folder_dialog(&mut self, cx: &mut Context<Self>) {
        self.pick_watch_folder(false, cx);
    }

    /// Swift Watch Mode toggle (toolbar eye, ⌥W): turns watch mode on or off in one step.
    /// With no usable watch folder it asks for one first, then starts watching.
    pub(super) fn toggle_watch_mode_or_pick_folder(&mut self, cx: &mut Context<Self>) {
        let has_folder = self
            .settings
            .watch_folder_path
            .as_ref()
            .is_some_and(|dir| dir.is_dir());
        if self.settings.watch_folder_enabled || has_folder {
            let was_enabled = self.settings.watch_folder_enabled;
            self.toggle_watch_folder(cx);
            if self.settings.watch_folder_enabled != was_enabled {
                self.status_notice = Some(match &self.settings.watch_folder_path {
                    Some(dir) if self.settings.watch_folder_enabled => {
                        format!("Watching {}", dir.display())
                    }
                    _ => "Watch Mode off".to_string(),
                });
                cx.notify();
            }
        } else {
            self.pick_watch_folder(true, cx);
        }
    }

    fn pick_watch_folder(&mut self, enable_after: bool, cx: &mut Context<Self>) {
        let current = self.settings.watch_folder_path.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new().set_title("Select Watch Folder");
                    if let Some(dir) = current
                        && dir.is_dir()
                    {
                        dialog = dialog.set_directory(&dir);
                    }
                    dialog.pick_folder()
                })
                .await;

            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    if enable_after {
                        // `toggle_watch_folder` seeds the scanner, saves and starts watching.
                        view.settings.watch_folder_path = Some(dir);
                        view.settings.watch_folder_enabled = false;
                        view.toggle_watch_folder(cx);
                        return;
                    }
                    if let Ok(mut guard) = view.watch_scanner.lock() {
                        let opts = WatchPollOptions {
                            include_subfolders: view.settings.watch_folder_include_subfolders,
                            retention_days: view.settings.watch_folder_ledger_retention_days,
                            settling_secs: view.settings.watch_folder_settling_secs,
                            ignore_older_days: view.settings.watch_folder_ignore_older_days,
                            ignore_older_secs: view.settings.effective_watch_ignore_older_secs(),
                        };
                        guard.seed_existing_with_options(
                            &dir,
                            Some(&view.settings.output_dir),
                            opts,
                        );
                    }
                    view.settings.watch_folder_path = Some(dir);
                    view.save_settings_safely();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn toggle_watch_folder(&mut self, cx: &mut Context<Self>) {
        if !self.settings.watch_folder_enabled {
            let Some(dir) = self.settings.watch_folder_path.clone() else {
                self.show_watch_drawer = true;
                self.status_notice =
                    Some("Choose a watch folder first before enabling watch mode.".to_string());
                cx.notify();
                return;
            };
            if dir == self.settings.output_dir {
                self.status_notice = Some(
                    "Watch folder cannot be the same as the output folder (would loop)."
                        .to_string(),
                );
                cx.notify();
                return;
            }
            if let Ok(mut guard) = self.watch_scanner.lock() {
                let opts = WatchPollOptions {
                    include_subfolders: self.settings.watch_folder_include_subfolders,
                    retention_days: self.settings.watch_folder_ledger_retention_days,
                    settling_secs: self.settings.watch_folder_settling_secs,
                    ignore_older_days: self.settings.watch_folder_ignore_older_days,
                    ignore_older_secs: self.settings.effective_watch_ignore_older_secs(),
                };
                guard.seed_existing_with_options(&dir, Some(&self.settings.output_dir), opts);
            }
            self.settings.watch_folder_enabled = true;
            self.status_notice = None;
        } else {
            self.settings.watch_folder_enabled = false;
        }
        self.sync_watch_power_guard();
        self.save_settings_safely();
        cx.notify();
    }

    /// Moves expired app-created outputs to Trash. A request while a pass is already
    /// running (timer, "Clean Old Outputs Now", Retry) is dropped, like Swift's
    /// `performCleanupIfNeeded`; the running pass reports to Settings when it ends.
    pub(super) fn run_output_folder_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.output_cleanup_running {
            return;
        }
        self.output_cleanup_running = true;
        self.settings_view
            .update(cx, |sv, cx| sv.begin_output_cleanup(cx));
        let output_dir = self.settings.output_dir.clone();
        let days = self.settings.output_cleanup_days;
        let mut protected = std::collections::HashSet::new();
        for item in self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
        {
            protected.insert(item.source_path.clone());
            if let Some(out) = &item.output_path {
                protected.insert(out.clone());
            }
        }
        for grp in &self.groups {
            if let Some(out) = &grp.output_path {
                protected.insert(out.clone());
            }
        }
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move {
                    amc_media::cleanup_old_outputs(&output_dir, days, &protected)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.output_cleanup_running = false;
                let cleanup_error = report.errors.first().map(|first| {
                    format!("Cleanup finished with {} error(s): {first}", report.errors.len())
                });
                view.settings_view
                    .update(cx, |sv, cx| sv.finish_output_cleanup(cleanup_error, cx));
                if !report.errors.is_empty() {
                    view.status_notice = Some(format!(
                        "Output cleanup finished with {} error(s): {}",
                        report.errors.len(),
                        report.errors[0]
                    ));
                    cx.notify();
                } else if report.removed_files > 0 {
                    view.status_notice = Some(format!(
                        "Moved {} old output file(s) to Trash ({} reclaimed; {} queued protected).",
                        report.removed_files,
                        format_bytes(report.reclaimed_bytes),
                        report.skipped_protected
                    ));
                    cx.notify();
                } else {
                    view.status_notice = Some(format!(
                        "Output cleanup complete: no files older than {days} day(s) removed."
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Per-row "Cancel analytics" (Swift `cancelAnalyticsButton`): stops the running
    /// post-conversion analytics for `item_id`.
    pub(super) fn cancel_item_analytics(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        if let Some(flag) = self.item_analytics_cancel_flags.remove(&item_id) {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(item) = self.find_item_mut(item_id)
            && matches!(item.analytics_status, FollowUpStatus::Running(_))
        {
            item.analytics_status = FollowUpStatus::Running("Cancelling...".into());
            cx.notify();
        }
    }

    /// Runs configured post-conversion quality analytics (`PSNR`/`XPSNR`/`SSIM`/`VMAF`/`SSIMULACRA2`)
    /// comparing `source_path` against `output_path` and optionally writes an HTML sidecar report.
    /// `source_range` is the encode's trim, so the source is compared from the matching frame.
    pub(super) fn spawn_post_conversion_analytics(
        &mut self,
        item_id: QueueItemId,
        source_path: PathBuf,
        output_path: PathBuf,
        source_range: Option<amc_core::QualitySourceRange>,
        cx: &mut Context<Self>,
    ) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            if let Some(item) = self.find_item_mut(item_id) {
                item.analytics_status = FollowUpStatus::Failed("FFmpeg unavailable".into());
            }
            return;
        };
        let ssim2_bin = self.binaries.ssimulacra2.clone();
        let post = self.settings.post_conversion.clone();
        let mut selection = QualityMetricsSelection::from_metric_keys(
            &post.auto_analytics_metrics,
            self.settings.analytics_ssimulacra2_max_frames.clamp(1, 240),
        );
        selection.compare_at_source_res = self.settings.analytics_comparison_use_source_res;
        selection.vmaf_model = amc_core::VmafModel::from_key(&self.settings.analytics_vmaf_model);
        selection.source_range = source_range;
        let export_report = post.auto_analytics_export_report;
        let export_format = post.auto_analytics_export_format;

        if let Some(item) = self.find_item_mut(item_id) {
            item.analytics_status = FollowUpStatus::Running("Analyzing quality...".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_followups += 1;
        self.followup_cancel_flags.push(cancel.clone());
        self.item_analytics_cancel_flags.insert(item_id, cancel.clone());
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        let worker_cancel = cancel.clone();
        let measured_output = output_path.clone();
        std::thread::spawn(move || {
            let res = measure_video_quality_with_selection(
                &ffmpeg,
                ssim2_bin.as_deref(),
                &source_path,
                &output_path,
                selection,
                worker_cancel,
            );
            let outcome = match res {
                Ok(metrics) => {
                    if export_report {
                        let file_name = output_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("output")
                            .to_string();
                        let report = CombinedAnalyticsReport {
                            file_name,
                            quality: Some(metrics.clone()),
                            ..Default::default()
                        };
                        let stem = output_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("output");
                        let ext = export_format.extension();
                        let report_path =
                            output_path.with_file_name(format!("{stem}_analytics.{ext}"));
                        let content = match export_format {
                            amc_core::AnalyticsAutoExportFormat::Html => report.to_html(),
                            amc_core::AnalyticsAutoExportFormat::Json => report.to_json(),
                            amc_core::AnalyticsAutoExportFormat::Markdown => report.to_markdown(),
                        };
                        let _ = amc_core::atomic_write_string(&report_path, &content);
                    }
                    let mut parts = Vec::new();
                    if let Some(v) = metrics.vmaf {
                        parts.push(format!("VMAF {v:.1}"));
                    }
                    if let Some(s) = metrics.ssim_all {
                        parts.push(format!("SSIM {s:.3}"));
                    }
                    if let Some(p) = metrics.psnr_avg {
                        parts.push(format!("PSNR {p:.1}dB"));
                    }
                    if let Some(x) = metrics.xpsnr {
                        parts.push(format!("XPSNR {x:.1}dB"));
                    }
                    if let Some(s2) = metrics.ssimulacra2 {
                        parts.push(format!("SSIM2 {s2:.1}"));
                    }
                    let summary = if parts.is_empty() {
                        "Analytics done".to_string()
                    } else {
                        parts.join(" · ")
                    };
                    Ok((summary, metrics))
                }
                Err(err) => Err(err.to_string()),
            };
            let _ = tx.send(outcome);
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                match rx.try_recv() {
                    Ok(outcome) => {
                        let _ = this.update(cx, |view, cx| {
                            let mut keep = None;
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.analytics_status = match outcome {
                                    Ok((summary, metrics)) => {
                                        // Keep the metrics on the item for the Analytics page.
                                        item.analytics_quality =
                                            Some((measured_output.clone(), metrics.clone()));
                                        keep = Some((item.output_path.clone(), metrics));
                                        FollowUpStatus::Done(summary)
                                    }
                                    Err(err) => FollowUpStatus::Failed(err),
                                };
                            }
                            if let Some((item_output, metrics)) = keep {
                                let measured = measured_output.clone();
                                view.analytics_view.update(cx, |av, cx| {
                                    av.receive_auto_quality(item_id, item_output, measured, metrics, cx);
                                });
                            }
                            view.finish_followup_task(&cancel, cx);
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |view, cx| {
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.analytics_status =
                                    FollowUpStatus::Failed("Analytics worker ended unexpectedly".into());
                            }
                            view.finish_followup_task(&cancel, cx);
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        })
        .detach();
    }

    /// Runs automatic post-conversion Whisper transcription on `output_path` and optionally
    /// embeds the generated SRT into `output_path` atomically (`mov_text`/`subrip`).
    /// When `defer_upload` is true, queues `upload_target_path` for rclone upload only AFTER
    /// subtitle generation/embedding finishes, eliminating file-overwrite and missing-sidecar races.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_post_conversion_transcription(
        &mut self,
        item_id: QueueItemId,
        output_path: PathBuf,
        embed_subtitles: bool,
        defer_upload: bool,
        upload_target_path: PathBuf,
        is_merged_output: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            if let Some(item) = self.find_item_mut(item_id) {
                item.subtitle_status = FollowUpStatus::Failed("FFmpeg unavailable".into());
            }
            if defer_upload {
                let up_path = upload_target_path.clone();
                self.upload_view.update(cx, |uv, cx| {
                    uv.enqueue_upload(up_path, cx);
                });
                if let Some(item) = self.find_item_mut(item_id) {
                    item.upload_status = FollowUpStatus::Done("Upload queued".into());
                }
            }
            return;
        };
        let whisper_bin = self.binaries.whisper.clone();
        let ffprobe_bin = self.binaries.ffprobe.clone();
        let tesseract_bin = self.binaries.tesseract.clone();
        let ocr_lang = self.settings.ocr_language.clone();
        let mut whisper_cfg = self.build_whisper_config();
        let (sub_method, source_for_sub, bitmap_track_idx, trim_for_sub, routed_gen_tracks) = self
            .find_item(item_id)
            .map(|i| {
                if let Some(track_idx) = i.selected_audio_stream_index {
                    whisper_cfg.audio_stream_index = Some(track_idx);
                }
                let gen_tracks: Vec<SubtitleTrackRoute> = i
                    .subtitle_routing
                    .as_ref()
                    .map(|r| r.generated_tracks().into_iter().cloned().collect())
                    .unwrap_or_default();
                (
                    i.subtitle_method,
                    if is_merged_output {
                        output_path.clone()
                    } else {
                        i.source_path.clone()
                    },
                    if is_merged_output {
                        None
                    } else {
                        i.selected_bitmap_subtitle_stream_index
                    },
                    if is_merged_output {
                        TrimPlan::default()
                    } else {
                        i.trim.clone()
                    },
                    gen_tracks,
                )
            })
            .unwrap_or((
                SubtitleConversionMethod::Whisper,
                output_path.clone(),
                None,
                TrimPlan::default(),
                Vec::new(),
            ));

        if let Some(item) = self.find_item_mut(item_id) {
            item.subtitle_status = FollowUpStatus::Running(if !routed_gen_tracks.is_empty() {
                format!("Generating {} sub track(s)...", routed_gen_tracks.len())
            } else if sub_method == SubtitleConversionMethod::BitmapOcr {
                "Running OCR...".into()
            } else {
                "Transcribing...".into()
            });
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_followups += 1;
        self.followup_cancel_flags.push(cancel.clone());
        self.item_subtitle_cancel_flags.insert(item_id, cancel.clone());
        cx.notify();

        enum SubtitleFollowupMsg {
            Progress(String),
            Finished(Result<String, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<SubtitleFollowupMsg>();
        let worker_cancel = cancel.clone();
        let out_for_upload = upload_target_path;
        std::thread::spawn(move || {
            let out_dir = output_path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let out_stem = output_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("subtitles")
                .to_string();

            // Multi-track Subtitle Routing path: generate every scheduled Whisper/OCR track
            // with per-track language metadata, then atomically embed all embed-enabled tracks in one pass.
            if !routed_gen_tracks.is_empty() {
                let total = routed_gen_tracks.len();
                let mut embed_tracks: Vec<SubtitleEmbedTrack> = Vec::new();
                let mut cleanup_paths: Vec<PathBuf> = Vec::new();
                let mut completed_tags: Vec<String> = Vec::new();
                let mut used_suffixes: Vec<String> = Vec::new();

                for (idx, track) in routed_gen_tracks.into_iter().enumerate() {
                    if worker_cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(SubtitleFollowupMsg::Finished(Err("Cancelled".into())));
                        return;
                    }
                    let iso = track.normalized_language();
                    let tag_label = if iso != "und" {
                        iso.to_uppercase()
                    } else {
                        format!("T{}", idx + 1)
                    };
                    let prefix = if total > 1 {
                        format!("[{}/{total} {tag_label}] ", idx + 1)
                    } else {
                        String::new()
                    };

                    // Pick collision-free language/track suffix for sidecar SRT naming
                    let suffix = if total > 1 || iso != "und" {
                        let base_suf = if iso != "und" {
                            iso.clone()
                        } else {
                            format!("t{}", idx + 1)
                        };
                        let unique = if used_suffixes.contains(&base_suf) {
                            format!("t{}.{base_suf}", idx + 1)
                        } else {
                            base_suf
                        };
                        used_suffixes.push(unique.clone());
                        Some(unique)
                    } else {
                        None
                    };

                    match &track.source {
                        SubtitleTrackSource::TranscribeAudio {
                            audio_stream_index,
                            whisper_language,
                            translate_to_english,
                        } => {
                            let mut cfg = whisper_cfg.clone();
                            cfg.audio_stream_index = Some(*audio_stream_index);
                            cfg.language = whisper_language.clone();
                            cfg.translate_to_english = *translate_to_english;
                            cfg.trim_start = trim_for_sub.start;
                            cfg.trim_end = trim_for_sub.end;
                            cfg.output_stem_override = Some(out_stem.clone());
                            cfg.output_suffix = suffix.clone();

                            let tx_prog = tx.clone();
                            let pref = prefix.clone();
                            match run_transcription(
                                &ffmpeg,
                                whisper_bin.as_deref(),
                                &source_for_sub,
                                &out_dir,
                                &cfg,
                                worker_cancel.clone(),
                                move |p| {
                                    let pct = (p.fraction * 100.0).clamp(0.0, 100.0);
                                    let label = if pct > 1.0 && pct < 99.5 {
                                        format!("{pref}SRT {:.0}%", pct)
                                    } else {
                                        format!("{pref}{}", p.stage)
                                    };
                                    let _ = tx_prog.send(SubtitleFollowupMsg::Progress(label));
                                },
                            ) {
                                Ok(tr) => {
                                    let effective_lang = if *translate_to_english {
                                        Some("eng".to_string())
                                    } else if iso != "und" {
                                        Some(iso.clone())
                                    } else {
                                        None
                                    };
                                    if track.embed_in_output {
                                        embed_tracks.push(SubtitleEmbedTrack {
                                            srt_path: tr.srt_path.clone(),
                                            language: effective_lang,
                                            title: track.title.clone(),
                                            is_default: track.is_default,
                                            is_forced: track.is_forced,
                                        });
                                        if !track.keep_sidecar {
                                            cleanup_paths.push(tr.srt_path);
                                        }
                                    }
                                    completed_tags.push(tag_label);
                                }
                                Err(err) => {
                                    let _ = tx.send(SubtitleFollowupMsg::Finished(Err(format!(
                                        "{prefix}{err}"
                                    ))));
                                    return;
                                }
                            }
                        }
                        SubtitleTrackSource::BitmapOcr {
                            subtitle_stream_index,
                            ocr_language,
                        } => {
                            let Some(tess) = tesseract_bin.as_deref() else {
                                let _ = tx.send(SubtitleFollowupMsg::Finished(Err(
                                    "Tesseract binary not found for bitmap OCR".into(),
                                )));
                                return;
                            };
                            let ocr_cfg = SubtitleOcrConfig {
                                language: ocr_language.clone(),
                                trim_start: trim_for_sub.start,
                                trim_end: trim_for_sub.end,
                            };
                            let target_srt = match &suffix {
                                Some(suf) => out_dir.join(format!("{out_stem}.{suf}.srt")),
                                None => out_dir.join(format!("{out_stem}.srt")),
                            };
                            let tx_prog = tx.clone();
                            let pref = prefix.clone();
                            match run_bitmap_subtitle_ocr(
                                Some(&ffmpeg),
                                ffprobe_bin.as_deref(),
                                tess,
                                &source_for_sub,
                                Some(*subtitle_stream_index),
                                &ocr_cfg,
                                &target_srt,
                                worker_cancel.clone(),
                                move |p| {
                                    let label = if p.total_frames > 0 {
                                        format!(
                                            "{pref}OCR {}/{} ({:.0}%)",
                                            p.completed_frames,
                                            p.total_frames,
                                            (p.fraction * 100.0).clamp(0.0, 100.0)
                                        )
                                    } else {
                                        format!("{pref}{}", p.stage)
                                    };
                                    let _ = tx_prog.send(SubtitleFollowupMsg::Progress(label));
                                },
                            ) {
                                Ok(res) => {
                                    if track.embed_in_output {
                                        embed_tracks.push(SubtitleEmbedTrack {
                                            srt_path: res.srt_path.clone(),
                                            language: (iso != "und").then(|| iso.clone()),
                                            title: track.title.clone(),
                                            is_default: track.is_default,
                                            is_forced: track.is_forced,
                                        });
                                        if !track.keep_sidecar {
                                            cleanup_paths.push(res.srt_path);
                                        }
                                    }
                                    completed_tags.push(tag_label);
                                }
                                Err(err) => {
                                    let _ = tx.send(SubtitleFollowupMsg::Finished(Err(format!(
                                        "{prefix}{err}"
                                    ))));
                                    return;
                                }
                            }
                        }
                        SubtitleTrackSource::Embedded { .. }
                        | SubtitleTrackSource::ExternalFile { .. } => {}
                    }
                }

                let tags_summary = completed_tags.join(", ");
                let outcome = if !embed_tracks.is_empty() && output_path != source_for_sub {
                    let _ = tx.send(SubtitleFollowupMsg::Progress(format!(
                        "Embedding {} subtitle track(s)...",
                        embed_tracks.len()
                    )));
                    match embed_subtitles_into_video(
                        &ffmpeg,
                        &output_path,
                        &embed_tracks,
                        worker_cancel,
                    ) {
                        Ok(codec) => {
                            for p in cleanup_paths {
                                let _ = std::fs::remove_file(p);
                            }
                            Ok(format!(
                                "{} track{} ({tags_summary}) + {codec}",
                                completed_tags.len(),
                                if completed_tags.len() == 1 { "" } else { "s" }
                            ))
                        }
                        Err(err) => Err(format!("SRTs saved ({tags_summary}); embed failed: {err}")),
                    }
                } else {
                    Ok(format!(
                        "{} SRT{} ({tags_summary})",
                        completed_tags.len(),
                        if completed_tags.len() == 1 { "" } else { "s" }
                    ))
                };
                let _ = tx.send(SubtitleFollowupMsg::Finished(outcome));
                return;
            }

            let source_for_ocr = source_for_sub;
            let trim_for_ocr = trim_for_sub;
            let outcome = match sub_method {
                SubtitleConversionMethod::BitmapOcr => {
                    let Some(tess) = tesseract_bin.as_deref() else {
                        let _ = tx.send(SubtitleFollowupMsg::Finished(Err(
                            "Tesseract binary not found for bitmap OCR".into(),
                        )));
                        return;
                    };
                    let ocr_cfg = SubtitleOcrConfig {
                        language: ocr_lang.clone(),
                        trim_start: trim_for_ocr.start,
                        trim_end: trim_for_ocr.end,
                    };
                    let out_stem = output_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("subtitles");
                    let target_srt = out_dir.join(format!("{out_stem}.srt"));
                    let tx_prog = tx.clone();
                    match run_bitmap_subtitle_ocr(
                        Some(&ffmpeg),
                        ffprobe_bin.as_deref(),
                        tess,
                        &source_for_ocr,
                        bitmap_track_idx,
                        &ocr_cfg,
                        &target_srt,
                        worker_cancel.clone(),
                        move |p| {
                            let label = if p.total_frames > 0 {
                                format!(
                                    "OCR {}/{} ({:.0}%)",
                                    p.completed_frames,
                                    p.total_frames,
                                    (p.fraction * 100.0).clamp(0.0, 100.0)
                                )
                            } else {
                                p.stage
                            };
                            let _ = tx_prog.send(SubtitleFollowupMsg::Progress(label));
                        },
                    ) {
                        Ok(res) => {
                            if embed_subtitles {
                                let _ = tx.send(SubtitleFollowupMsg::Progress(
                                    "Embedding OCR SRT...".into(),
                                ));
                                match embed_subtitle_into_video(
                                    &ffmpeg,
                                    &output_path,
                                    &res.srt_path,
                                    Some(ocr_lang.as_str()),
                                    worker_cancel,
                                ) {
                                    Ok(codec) => Ok(format!("OCR SRT + {codec}")),
                                    Err(err) => Err(format!("OCR SRT saved; embed failed: {err}")),
                                }
                            } else {
                                Ok(format!("OCR SRT ({} cues)", res.segments.len()))
                            }
                        }
                        Err(err) => Err(err.to_string()),
                    }
                }
                SubtitleConversionMethod::Whisper => {
                    let tx_prog = tx.clone();
                    let res = run_transcription(
                        &ffmpeg,
                        whisper_bin.as_deref(),
                        &output_path,
                        &out_dir,
                        &whisper_cfg,
                        worker_cancel.clone(),
                        move |p| {
                            let pct = (p.fraction * 100.0).clamp(0.0, 100.0);
                            let label = if pct > 1.0 && pct < 99.5 {
                                format!("SRT {:.0}%", pct)
                            } else {
                                p.stage
                            };
                            let _ = tx_prog.send(SubtitleFollowupMsg::Progress(label));
                        },
                    );
                    match res {
                        Ok(tr) => {
                            if embed_subtitles {
                                let _ = tx.send(SubtitleFollowupMsg::Progress(
                                    "Embedding SRT...".into(),
                                ));
                                let lang_code = if whisper_cfg.translate_to_english {
                                    Some("eng")
                                } else if !whisper_cfg.language.eq_ignore_ascii_case("auto") {
                                    Some(amc_core::whisper_to_iso639_2(&whisper_cfg.language))
                                } else {
                                    None
                                };
                                match embed_subtitle_into_video(
                                    &ffmpeg,
                                    &output_path,
                                    &tr.srt_path,
                                    lang_code,
                                    worker_cancel,
                                ) {
                                    Ok(codec) => Ok(format!("SRT + {codec}")),
                                    Err(err) => Err(format!("SRT saved; embed failed: {err}")),
                                }
                            } else {
                                Ok(format!("SRT ({} cues)", tr.segments.len()))
                            }
                        }
                        Err(err) => Err(err.to_string()),
                    }
                }
            };
            let _ = tx.send(SubtitleFollowupMsg::Finished(outcome));
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                let mut latest_progress: Option<String> = None;
                let mut finished: Option<Result<String, String>> = None;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(SubtitleFollowupMsg::Progress(stage)) => {
                            latest_progress = Some(stage);
                        }
                        Ok(SubtitleFollowupMsg::Finished(outcome)) => {
                            finished = Some(outcome);
                            break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if let Some(outcome) = finished {
                    let _ = this.update(cx, |view, cx| {
                        view.item_subtitle_cancel_flags.remove(&item_id);
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.subtitle_status = match outcome {
                                Ok(summary) => FollowUpStatus::Done(summary),
                                Err(err) if cancel.load(Ordering::Relaxed) => {
                                    FollowUpStatus::Failed(format!("Cancelled ({err})"))
                                }
                                Err(err) => FollowUpStatus::Failed(err),
                            };
                        }
                        if defer_upload && !cancel.load(Ordering::Relaxed) {
                            let up_path = out_for_upload.clone();
                            view.upload_view.update(cx, |uv, cx| {
                                uv.enqueue_upload(up_path, cx);
                            });
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.upload_status = FollowUpStatus::Done("Upload queued".into());
                            }
                        }
                        view.finish_followup_task(&cancel, cx);
                    });
                    break;
                }
                if let Some(stage) = latest_progress {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.subtitle_status = FollowUpStatus::Running(stage);
                            cx.notify();
                        }
                    });
                }
                if disconnected {
                    let _ = this.update(cx, |view, cx| {
                        view.item_subtitle_cancel_flags.remove(&item_id);
                        if let Some(item) = view.find_item_mut(item_id) {
                            item.subtitle_status = FollowUpStatus::Failed(
                                "Transcription worker ended unexpectedly".into(),
                            );
                        }
                        view.finish_followup_task(&cancel, cx);
                    });
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn start_conversion(&mut self, cx: &mut Context<Self>) {
        self.start_conversion_for(ConversionTarget::All, cx);
    }

    pub(super) fn start_single_item_conversion(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        self.start_conversion_for(ConversionTarget::SingleItem(item_id), cx);
    }

    /// Group encode button / context menu (user-initiated, so output folders are checked).
    pub(super) fn start_single_group_conversion(&mut self, group_id: EncodingGroupId, cx: &mut Context<Self>) {
        self.start_conversion_interactive(ConversionTarget::SingleGroup(group_id), cx);
    }

    fn target_has_waiting_work(&self, target: ConversionTarget) -> bool {
        match target {
            ConversionTarget::All => {
                QueueState::has_waiting(&self.items)
                    || self.groups.iter().any(|g| g.has_waiting_work())
            }
            ConversionTarget::SingleItem(id) => self
                .find_item(id)
                .is_some_and(|i| i.status == ConversionStatus::Waiting),
            ConversionTarget::SingleGroup(gid) => self
                .groups
                .iter()
                .find(|g| g.id == gid)
                .is_some_and(|g| g.has_waiting_work()),
        }
    }

    /// User-initiated start (toolbar, Ctrl/Cmd+Enter, row and group encode buttons), like
    /// Swift `startConversionWithValidation`: checks that every output folder can be written
    /// first, and asks for another folder when the global output folder can't be. Automatic
    /// starts (watch folder, downloads) call `start_conversion_for` directly, as in Swift.
    pub(super) fn start_conversion_interactive(
        &mut self,
        target: ConversionTarget,
        cx: &mut Context<Self>,
    ) {
        if self.is_converting || !self.target_has_waiting_work(target) {
            return;
        }
        if let Some(bad_dir) = self
            .output_dirs_for_target(target)
            .into_iter()
            .find(|dir| !output_dir_is_writable(dir))
        {
            if !self.settings.output_destination.save_next_to_original
                && bad_dir == self.settings.output_dir
            {
                self.status_notice = Some(format!(
                    "Can't write to the output folder {}. Choose another folder.",
                    bad_dir.display()
                ));
                self.pick_output_folder_and_start_target(target, cx);
            } else {
                self.status_notice =
                    Some(format!("Can't write to the output folder {}.", bad_dir.display()));
            }
            cx.notify();
            return;
        }
        self.start_conversion_for(target, cx);
    }

    pub(super) fn start_conversion_for(&mut self, target: ConversionTarget, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        let Some(ffmpeg_path) = self.binaries.ffmpeg.clone() else {
            self.status_notice =
                Some("ffmpeg not found on PATH (or set AMC_FFMPEG_PATH).".to_string());
            cx.notify();
            return;
        };
        let bmxtranswrap_path = self.binaries.bmxtranswrap.clone();
        let avmenc_path = self.binaries.avmenc.clone();
        if !self.target_has_waiting_work(target) {
            return;
        }
        // Merge Clips toggle: Swift merges the ungrouped waiting clips on a
        // whole-queue start only; single-item encodes never merge.
        let merge_clip_ids = if target == ConversionTarget::All {
            match self.prepare_merge_clips_for_start(cx) {
                Ok(ids) => ids,
                Err(()) => return,
            }
        } else {
            None
        };

        // Preflight dependency & adjustment compatibility check for targeted waiting items & groups
        for item in self.items.iter().filter(|i| {
            i.status == ConversionStatus::Waiting
                && matches!(
                    target,
                    ConversionTarget::All | ConversionTarget::SingleItem(_)
                )
                && match target {
                    ConversionTarget::SingleItem(id) => i.id == id,
                    _ => true,
                }
        }) {
            let preset = item.effective_preset(self.selected_preset);
            if let Err(reason) =
                check_conversion_preflight(preset, &self.settings.preset_options, &self.binaries)
            {
                self.status_notice = Some(format!("Preflight check failed: {reason}"));
                cx.notify();
                return;
            }
            if let Some(adj) = &item.adjustments
                && let Err(reason) = adj.validate_for_preset(preset)
            {
                self.status_notice = Some(format!("{}: {reason}", item.file_name()));
                cx.notify();
                return;
            }
        }
        for grp in self.groups.iter().filter(|g| {
            g.has_waiting_work()
                && match target {
                    ConversionTarget::All => true,
                    ConversionTarget::SingleGroup(gid) => g.id == gid,
                    ConversionTarget::SingleItem(id) => {
                        !g.concat_enabled && g.items.iter().any(|i| i.id == id)
                    }
                }
        }) {
            let grp_preset = grp.preset.unwrap_or(self.selected_preset);
            if let Err(reason) =
                check_conversion_preflight(grp_preset, &self.settings.preset_options, &self.binaries)
            {
                self.status_notice = Some(format!("Preflight check failed: {reason}"));
                cx.notify();
                return;
            }
            if !grp.concat_enabled {
                for item in grp.items.iter().filter(|i| {
                    i.status == ConversionStatus::Waiting
                        && match target {
                            ConversionTarget::SingleItem(id) => i.id == id,
                            _ => true,
                        }
                }) {
                    let preset = item.effective_preset(grp_preset);
                    if let Err(reason) = check_conversion_preflight(
                        preset,
                        &self.settings.preset_options,
                        &self.binaries,
                    ) {
                        self.status_notice = Some(format!("Preflight check failed: {reason}"));
                        cx.notify();
                        return;
                    }
                    if let Some(adj) = &item.adjustments
                        && let Err(reason) = adj.validate_for_preset(preset)
                    {
                        self.status_notice = Some(format!("{}: {reason}", item.file_name()));
                        cx.notify();
                        return;
                    }
                }
            }
        }
        if let Some(ids) = merge_clip_ids {
            // Merged clips use the queue preset, whatever their own override.
            if let Err(reason) = check_conversion_preflight(
                self.selected_preset,
                &self.settings.preset_options,
                &self.binaries,
            ) {
                self.status_notice = Some(format!("Preflight check failed: {reason}"));
                cx.notify();
                return;
            }
            self.bundle_merge_clips(&ids, cx);
        }
        // Swift turns the toggle off whenever a conversion runs.
        self.merge_clips_enabled = false;

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel_flag.clone());
        self.active_item_cancel_flag = None;
        self.pending_auto_clear_done = false;
        self.pending_quit_after_followups = false;
        self.is_converting = true;
        // The preset is locked while encoding (Swift `.disabled(isConverting)`).
        self.show_preset_drawer = false;
        self.show_preset_quick_select = false;
        self.batch_started_at = Some(std::time::Instant::now());
        self.batch_start_progress =
            QueueState::overall_progress_with_groups(&self.items, &self.groups) * 100.0;
        // Resolve dynamic `_2`, `_3` collision indices for unmerged group items before encoding starts.
        for grp in &mut self.groups {
            let grp_preset = grp.effective_preset(self.selected_preset);
            let grp_out_dir = grp
                .items
                .first()
                .map(|i| self.settings.resolved_output_dir_for(&i.source_path, grp_preset))
                .unwrap_or_else(|| self.settings.output_dir.clone());
            let eff_tpl = self.settings.effective_filename_template().to_string();
            let eff_proc = self.settings.effective_filename_processing();
            grp.assign_collision_indices_with_processing(
                &grp_out_dir,
                self.selected_preset,
                &self.settings.preset_options,
                &eff_tpl,
                &eff_proc,
            );
        }
        if self.settings.post_conversion.prevent_sleep_during_conversion {
            self.conversion_power_guard =
                Some(PowerAssertionGuard::acquire("Converting media queue"));
        }
        self.status_notice = None;
        let pkg_meta_cfg = self.settings.package_metadata.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut last_completed_output_dir: Option<PathBuf> = None;
            let mut run_done: usize = 0;
            let mut run_failed: usize = 0;
            let mut run_cancelled = false;
            loop {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }

                // 1. A merge (concat) group runs when it is the next row with waiting work
                // (Swift converts in `queueOrder`).
                let next_concat_group = this
                    .update(cx, |view, cx| {
                        let first_waiting = view.first_waiting_queue_entry();
                        let global_preset = view.selected_preset;
                        let options = view.settings.preset_options.clone();
                        let overwrite = view.settings.overwrite_existing;
                        let settings_snapshot = view.settings.clone();
                        let grp = view.groups.iter_mut().find(|g| {
                            g.concat_enabled
                                && !g.items.is_empty()
                                && g.status == ConversionStatus::Waiting
                                && match target {
                                    ConversionTarget::All => {
                                        first_waiting == Some(QueueEntry::Group(g.id))
                                    }
                                    ConversionTarget::SingleGroup(gid) => g.id == gid,
                                    ConversionTarget::SingleItem(_) => false,
                                }
                        })?;
                        let grp_preset = grp.effective_preset(global_preset);
                        let out_dir = grp
                            .items
                            .first()
                            .map(|i| settings_snapshot.resolved_output_dir_for(&i.source_path, grp_preset))
                            .unwrap_or_else(|| settings_snapshot.output_dir.clone());
                        let plan = grp.build_merge_plan(&out_dir, global_preset, &options, overwrite);
                        let gid = grp.id;
                        let upload = grp.upload_enabled;
                        let transcribe = grp.transcription_enabled;
                        let analytics = grp.analytics_enabled;
                        let conformance_ref_idx = if grp.conformance_merge_enabled {
                            let idx = grp
                                .conformance_reference_item_id
                                .and_then(|rid| grp.items.iter().position(|i| i.id == rid))
                                .unwrap_or(0);
                            Some(idx)
                        } else {
                            None
                        };
                        let grp_markers = grp.markers.clone();
                        let first_item_id = grp.items.first().map(|i| i.id);
                        let first_src: PathBuf = grp
                            .items
                            .first()
                            .map(|i| i.source_path.clone())
                            .unwrap_or_else(|| plan.output_path.clone());
                        let first_meta = grp.items.first().and_then(|i| i.metadata.clone());
                        let total_input_bytes: u64 = grp
                            .items
                            .iter()
                            .map(|i| std::fs::metadata(&i.source_path).map(|m| m.len()).unwrap_or(0))
                            .sum();
                        let total_dur = grp.total_duration();
                        let grp_comment = grp.items.first().and_then(|i| i.comment.clone());
                        let grp_source_paths: Vec<PathBuf> =
                            grp.items.iter().map(|i| i.source_path.clone()).collect();
                        grp.status = ConversionStatus::Converting;
                        grp.progress = 0.0;
                        grp.error_message = None;
                        grp.output_path = Some(plan.output_path.clone());
                        let cancel_out = plan.output_path.clone();
                        view.upload_view.update(cx, |uv, cx| {
                            uv.cancel_upload_for_path(&cancel_out, cx);
                        });
                        cx.notify();
                        Some((
                            gid,
                            plan,
                            grp_preset,
                            options,
                            upload,
                            transcribe,
                            analytics,
                            conformance_ref_idx,
                            grp_markers,
                            first_item_id,
                            first_src,
                            grp_source_paths,
                            first_meta,
                            total_input_bytes,
                            total_dur,
                            grp_comment,
                        ))
                    })
                    .ok()
                    .flatten();

                if let Some((
                    gid,
                    plan,
                    grp_preset,
                    options,
                    group_upload,
                    group_transcribe,
                    group_analytics,
                    conformance_ref_idx,
                    grp_markers,
                    first_item_id,
                    first_src,
                    grp_source_paths,
                    first_meta,
                    total_input_bytes,
                    total_dur,
                    grp_comment,
                )) = next_concat_group
                {
                    let concat_started = std::time::Instant::now();
                    let (tx, rx) = mpsc::channel();
                    let ffmpeg_for_worker = ffmpeg_path.clone();
                    let bmx_for_worker = bmxtranswrap_path.clone();
                    let cancel_for_worker = cancel_flag.clone();
                    let out_path = plan.output_path.clone();

                    let options_for_worker = options.clone();
                    let merge_run_opts = this
                        .update(cx, |view, _| MergeRunOptions {
                            native_mxf_trimmed_merge: view.settings.native_mxf_trimmed_merge,
                            export_stitch_markers: view.settings.export_stitch_markers,
                            ignore_stitch_timecode_trim_offset: view
                                .settings
                                .ignore_stitch_timecode_trim_offset,
                            markers: grp_markers.clone(),
                            replace_existing_chapters: view.settings.replace_existing_stitch_chapters,
                        })
                        .unwrap_or_default();
                    let worker = cx.background_executor().spawn(async move {
                        if let Some(ref_idx) = conformance_ref_idx {
                            run_conformance_merge_with_options(
                                &ffmpeg_for_worker,
                                bmx_for_worker.as_deref(),
                                &plan,
                                ref_idx,
                                &options_for_worker,
                                &merge_run_opts,
                                cancel_for_worker,
                                |prog| {
                                    let _ = tx.send(prog);
                                },
                            )
                            .map(|_| None)
                        } else {
                            run_merge_reporting(
                                &ffmpeg_for_worker,
                                bmx_for_worker.as_deref(),
                                &plan,
                                &options_for_worker,
                                &merge_run_opts,
                                cancel_for_worker,
                                |prog| {
                                    let _ = tx.send(prog);
                                },
                            )
                        }
                    });

                    let poll_this = this.clone();
                    let poll_task = cx.spawn(async move |cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(120))
                                .await;
                            let mut latest = None;
                            while let Ok(p) = rx.try_recv() {
                                latest = Some(p);
                            }
                            if let Some(p) = latest {
                                let done = p.finished;
                                let ok = poll_this.update(cx, |view, cx| {
                                    if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                        g.progress = p.fraction;
                                        g.speed_label = p.speed_label();
                                        g.eta_label = p.eta_label();
                                        cx.notify();
                                    }
                                });
                                if ok.is_err() || done {
                                    break;
                                }
                            }
                        }
                    });

                    let result = worker.await;
                    drop(poll_task);
                    let concat_elapsed = concat_started.elapsed().as_secs_f64();
                    match &result {
                        Ok(_) => {
                            run_done += 1;
                            if let Some(parent) = out_path.parent() {
                                last_completed_output_dir = Some(parent.to_path_buf());
                            }
                        }
                        Err(amc_media::MergeError::Conversion(ConversionError::Cancelled)) => {
                            run_cancelled = true;
                        }
                        Err(_) => {
                            run_failed += 1;
                        }
                    }

                    let _ = this.update(cx, |view, cx| {
                        let mut finished_out = None;
                        let (outcome, err_msg) = match result {
                            Ok(merge_notice) => {
                                if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                    g.status = ConversionStatus::Done;
                                    g.progress = 1.0;
                                    g.eta_label = None;
                                    g.output_path = Some(out_path.clone());
                                    // Shown on the row like Swift's merge notice (C12).
                                    g.error_message = merge_notice;
                                }
                                if out_path.is_file() {
                                    if let Ok(mut guard) = view.watch_scanner.lock() {
                                        guard.mark_processed(out_path.clone());
                                    }
                                    finished_out = Some(out_path.clone());
                                }
                                write_metadata_sidecar_if_enabled(
                                    view.settings.post_conversion.generate_metadata_sidecar,
                                    view.settings.post_conversion.sidecar_format,
                                    &first_src,
                                    &out_path,
                                    &grp_preset.resolved_display_name(&options),
                                    first_meta.as_ref(),
                                    grp_comment.as_deref(),
                                );
                                (EncodeOutcome::Succeeded, None)
                            }
                            Err(amc_media::MergeError::Conversion(ConversionError::Cancelled)) => {
                                if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                    g.status = ConversionStatus::Cancelled;
                                    g.progress = 0.0;
                                    g.eta_label = None;
                                }
                                (EncodeOutcome::Cancelled, None)
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                if let Some(g) = view.groups.iter_mut().find(|g| g.id == gid) {
                                    g.status = ConversionStatus::Failed;
                                    g.error_message = Some(msg.clone());
                                    g.eta_label = None;
                                }
                                (EncodeOutcome::Failed, Some(msg))
                            }
                        };
                        if view.settings.post_conversion.record_encode_history {
                            let (dev_id, host) = local_history_device_identity();
                            let output_size = finished_out
                                .as_ref()
                                .and_then(|p| std::fs::metadata(p).ok())
                                .map(|m| m.len())
                                .unwrap_or(0);
                            view.encode_history.record(EncodeHistoryEntry {
                                id: uuid::Uuid::new_v4(),
                                timestamp_utc: now_utc_secs(),
                                source_path: first_src.clone(),
                                output_path: finished_out.clone(),
                                preset_name: format!("{} (Group)", grp_preset.resolved_display_name(&options)),
                                outcome,
                                input_size_bytes: total_input_bytes,
                                output_size_bytes: output_size,
                                media_duration_secs: (total_dur > 0.0).then_some(total_dur),
                                encode_duration_secs: concat_elapsed,
                                error_message: err_msg,
                                device_id: Some(dev_id),
                                machine_name: Some(host),
                                source_paths: grp_source_paths.clone(),
                                is_merge: true,
                                package_metadata: None,
                                source_url: None,
                                session_id: Some(view.app_session_id),
                                source_facts: view
                                    .groups
                                    .iter()
                                    .find(|g| g.id == gid)
                                    .and_then(|g| g.items.first())
                                    .and_then(|i| i.metadata.as_ref())
                                    .map(EncodeSourceFacts::from_metadata),
                                recipe: None,
                                group_name: view.groups.iter().find(|g| g.id == gid).map(|g| g.name.clone()),
                            });
                            if view.settings.history_retention_days > 0 {
                                view.encode_history.prune_by_retention_days(
                                    view.settings.history_retention_days,
                                    now_utc_secs(),
                                );
                            }
                            let _ = view.encode_history.save();
                            view.sync_history_view(cx);
                            view.sync_encode_history_if_enabled(cx);
                        }
                        if let Some(path) = finished_out {
                            amc_media::CompletedOutputLedger::update_default(|ledger| {
                                ledger.mark_completed(&path);
                            });
                            let wants_group_upload = (group_upload
                                || view.settings.rclone.auto_upload_converted)
                                && view.settings.rclone.is_ready()
                                && view.binaries.rclone.is_some();
                            let group_embed = view.settings.post_conversion.embed_generated_subtitles;
                            let defer_group_upload = wants_group_upload
                                && group_transcribe
                                && view
                                    .settings
                                    .rclone
                                    .output_upload_waits_for_subtitles(group_transcribe, group_embed);
                            if wants_group_upload && !defer_group_upload {
                                view.upload_view.update(cx, |uv, cx| {
                                    uv.enqueue_upload(path.clone(), cx);
                                });
                            }
                            if let Some(anchor_id) = first_item_id {
                                if group_analytics {
                                    view.spawn_post_conversion_analytics(
                                        anchor_id,
                                        first_src.clone(),
                                        path.clone(),
                                        None,
                                        cx,
                                    );
                                }
                                if group_transcribe {
                                    view.spawn_post_conversion_transcription(
                                        anchor_id,
                                        path.clone(),
                                        group_embed,
                                        defer_group_upload,
                                        path.clone(),
                                        true,
                                        cx,
                                    );
                                }
                            }
                        }
                        cx.notify();
                    });
                    continue;
                }

                // 2. Otherwise the next waiting clip: from the first row with waiting work, a
                // per-clip group or a single clip
                let next_job = this
                    .update(cx, |view, cx| {
                        let opts = view.settings.preset_options.clone();
                        let tmpl = view.settings.effective_filename_template().to_string();
                        let overwrite = view.settings.overwrite_existing;
                        let keep_subtitles = view.settings.keep_subtitles;
                        let global_preset = view.selected_preset;
                        let settings_snapshot = view.settings.clone();

                        let (next_id, base_preset, force_upload, force_transcribe, force_analytics) =
                            match target {
                                ConversionTarget::SingleItem(target_id) => {
                                    if let Some((gpreset, gupload, gtrans, gqc)) =
                                        view.groups.iter().find_map(|g| {
                                            if !g.concat_enabled
                                                && g.items.iter().any(|i| {
                                                    i.id == target_id
                                                        && i.status == ConversionStatus::Waiting
                                                })
                                            {
                                                Some((
                                                    g.effective_preset(global_preset),
                                                    g.upload_enabled,
                                                    g.transcription_enabled,
                                                    g.analytics_enabled,
                                                ))
                                            } else {
                                                None
                                            }
                                        })
                                    {
                                        (target_id, gpreset, gupload, gtrans, gqc)
                                    } else if view.items.iter().any(|i| {
                                        i.id == target_id && i.status == ConversionStatus::Waiting
                                    }) {
                                        (target_id, global_preset, false, false, false)
                                    } else {
                                        return None;
                                    }
                                }
                                ConversionTarget::SingleGroup(target_gid) => {
                                    let grp = view.groups.iter().find(|g| g.id == target_gid)?;
                                    let item_id = grp.next_waiting_item_id()?;
                                    (
                                        item_id,
                                        grp.effective_preset(global_preset),
                                        grp.upload_enabled,
                                        grp.transcription_enabled,
                                        grp.analytics_enabled,
                                    )
                                }
                                ConversionTarget::All => match view.first_waiting_queue_entry()? {
                                    QueueEntry::Group(gid) => {
                                        let g = view.groups.iter().find(|g| g.id == gid)?;
                                        (
                                            g.next_waiting_item_id()?,
                                            g.effective_preset(global_preset),
                                            g.upload_enabled,
                                            g.transcription_enabled,
                                            g.analytics_enabled,
                                        )
                                    }
                                    QueueEntry::Item(id) => (id, global_preset, false, false, false),
                                },
                            };

                        let comment_settings = view.settings.comment_settings.clone();
                        let existing_counter = view
                            .find_item(next_id)
                            .and_then(|i| i.custom_counter_value);
                        let counter = if tmpl.contains("{counter}") {
                            if let Some(c) = existing_counter {
                                Some(c)
                            } else {
                                let c = view.settings.filename_processing.reserve_counter();
                                view.save_settings_safely();
                                Some(c)
                            }
                        } else {
                            None
                        };
                        let filename_processing = view.settings.effective_filename_processing();
                        let history_group_name = view
                            .groups
                            .iter()
                            .find(|g| g.items.iter().any(|i| i.id == next_id))
                            .map(|g| g.name.clone());
                        let item = view.find_item_mut(next_id)?;
                        if item.custom_counter_value.is_none() {
                            item.custom_counter_value = counter;
                        }
                        let recursive_generations = item
                            .recursive_generations
                            .filter(|&n| (2..=100).contains(&n));
                        item.recursive_current_generation = recursive_generations.map(|_| 1);
                        let is_audio_only_item = item
                            .metadata
                            .as_ref()
                            .is_some_and(|m| m.video_streams.is_empty() && !m.audio_streams.is_empty());
                        let effective_item_preset = item.effective_preset(base_preset);
                        let is_audio_waveform_av2 = is_audio_only_item
                            && item.waveform_video_enabled
                            && effective_item_preset == ExportPreset::Av2;
                        let preset = if is_audio_only_item
                            && item.waveform_video_enabled
                            && !is_audio_waveform_av2
                        {
                            ExportPreset::WaveformVideo
                        } else {
                            effective_item_preset
                        };
                        let out_dir = settings_snapshot.resolved_output_dir_for(&item.source_path, preset);
                        let output_path = item.expected_output_path_with_processing(
                            &out_dir,
                            base_preset,
                            &opts,
                            &tmpl,
                            &filename_processing,
                            counter,
                            overwrite,
                        );
                        let cancel_out = output_path.clone();
                        let source_path = item.source_path.clone();
                        let trim = item.trim.clone();
                        let crop = item.crop.clone();
                        let adjustments = item.adjustments.clone();
                        let audio_routing = item.audio_routing.clone();
                        let subtitle_routing = item.subtitle_routing.clone();
                        let loudness = item.effective_loudness(&opts.loudness).clone();
                        let mut metadata_edits = item.metadata_edits.clone();
                        let raw_comment = item.comment.clone();
                        let date_ymd = amc_core::format_utc_timestamp(now_utc_secs())
                            .chars()
                            .take(10)
                            .collect::<String>();
                        let comment = comment_settings.format_comment(
                            raw_comment.as_deref(),
                            item.include_date_tag,
                            &date_ymd,
                        );
                        if let Some(formatted_comment) = comment.clone() {
                            metadata_edits
                                .get_or_insert_with(MetadataEdits::default)
                                .comment = Some(formatted_comment);
                        }
                        let subtitle = item.subtitle.clone();
                        let image_sequence = item.image_sequence.clone();
                        let dcp_item_meta = item.dcp_metadata.clone();
                        let imf_item_meta = item.imf_metadata.clone();
                        let waveform_bg_image = item.waveform_background_image.clone();
                        let source_meta = item.metadata.clone();
                        let has_audio = item
                            .metadata
                            .as_ref()
                            .map(|m| m.has_audio())
                            .unwrap_or(false);
                        let dims = item
                            .metadata
                            .as_ref()
                            .and_then(|m| m.primary_video())
                            .and_then(|v| v.oriented_dimensions());
                        let duration = item
                            .metadata
                            .as_ref()
                            .and_then(|m| m.duration)
                            .or_else(|| image_sequence.as_ref().map(|s| s.estimated_duration()));

                        let source_url = item.source_url.clone();
                        let pending_facts = item
                            .metadata
                            .as_ref()
                            .map(EncodeSourceFacts::from_metadata);
                        let pending_recipe = Some(SavedQueueItem::from_queue_item(item));
                        let pending_in_bytes = std::fs::metadata(&source_path)
                            .map(|m| m.len())
                            .unwrap_or(0);
                        item.status = ConversionStatus::Converting;
                        item.progress = 0.0;
                        item.error_message = None;
                        item.output_path = Some(output_path.clone());
                        // Pre-register the target output path with the Watch Folder scanner before
                        // FFmpeg creates it so "Save Next to Original" outputs never trigger an
                        // infinite Watch Folder re-encode loop.
                        if let Ok(mut guard) = view.watch_scanner.lock() {
                            guard.mark_processed(output_path.clone());
                        }
                        if view.settings.post_conversion.record_encode_history {
                            let (dev_id, host) = local_history_device_identity();
                            let pending_hist_entry = EncodeHistoryEntry {
                                id: next_id,
                                timestamp_utc: now_utc_secs(),
                                source_path: source_path.clone(),
                                output_path: Some(output_path.clone()),
                                preset_name: preset.resolved_display_name(&opts),
                                outcome: EncodeOutcome::Interrupted,
                                input_size_bytes: pending_in_bytes,
                                output_size_bytes: 0,
                                media_duration_secs: duration,
                                encode_duration_secs: 0.0,
                                error_message: None,
                                device_id: Some(dev_id),
                                machine_name: Some(host),
                                source_paths: Vec::new(),
                                is_merge: false,
                                package_metadata: None,
                                source_url: source_url.clone(),
                                session_id: Some(view.app_session_id),
                                source_facts: pending_facts,
                                recipe: pending_recipe,
                                group_name: history_group_name,
                            };
                            view.encode_history.begin_encode(pending_hist_entry);
                            let _ = view.encode_history.save();
                        }
                        view.upload_view.update(cx, |uv, cx| {
                            uv.cancel_upload_for_path(&cancel_out, cx);
                        });
                        cx.notify();

                        Some((
                            next_id,
                            source_path,
                            output_path,
                            preset,
                            opts,
                            trim,
                            crop,
                            adjustments,
                            audio_routing,
                            subtitle_routing,
                            loudness,
                            metadata_edits,
                            comment,
                            subtitle,
                            image_sequence,
                            source_url,
                            source_meta,
                            has_audio,
                            dims,
                            duration,
                            force_upload,
                            force_transcribe,
                            force_analytics,
                            keep_subtitles,
                            dcp_item_meta,
                            imf_item_meta,
                            waveform_bg_image,
                            is_audio_waveform_av2,
                            recursive_generations,
                            settings_snapshot.avc_intra_mca_defaults.clone(),
                        ))
                    })
                    .ok()
                    .flatten();

                let Some((
                    item_id,
                    source_path,
                    output_path,
                    preset,
                    options,
                    trim,
                    crop,
                    adjustments,
                    audio_routing,
                    subtitle_routing,
                    loudness,
                    metadata_edits,
                    comment,
                    subtitle,
                    image_sequence,
                    source_url,
                    source_meta,
                    has_audio,
                    dims,
                    duration,
                    force_upload,
                    force_transcribe,
                    force_analytics,
                    keep_subtitles,
                    dcp_item_meta,
                    imf_item_meta,
                    waveform_bg_image,
                    is_audio_waveform_av2,
                    recursive_generations,
                    mca_defaults_for_mxf,
                )) = next_job
                else {
                    break;
                };
                let job_started = std::time::Instant::now();
                let item_cancel = Arc::new(AtomicBool::new(false));
                let _ = this.update(cx, |view, _| {
                    view.active_item_cancel_flag = Some((item_id, item_cancel.clone()));
                });

                enum WorkerUpdate {
                    Phase(ConversionPhase),
                    Progress(amc_core::FfmpegProgress),
                }

                let (tx, rx) = mpsc::channel::<WorkerUpdate>();
                let exec_tools = ConversionExecTools {
                    ffmpeg: ffmpeg_path.clone(),
                    avmenc: avmenc_path.clone(),
                    bmxtranswrap: bmxtranswrap_path.clone(),
                    mca_defaults: Some(mca_defaults_for_mxf),
                };
                let dcp_config = (preset == ExportPreset::Dcp).then(|| {
                    build_dcp_config(&options, &pkg_meta_cfg, dcp_item_meta.as_ref(), &source_path)
                });
                let imf_config = (preset == ExportPreset::Imf).then(|| {
                    build_imf_config(&options, &pkg_meta_cfg, imf_item_meta.as_ref(), &source_path)
                });
                let job = ConversionJob {
                    input_path: source_path.clone(),
                    output_path: output_path.clone(),
                    preset,
                    options: options.clone(),
                    trim,
                    crop,
                    adjustments,
                    audio_routing,
                    subtitle_routing,
                    loudness,
                    metadata_edits,
                    comment: comment.clone(),
                    subtitle,
                    image_sequence,
                    keep_subtitles,
                    source_metadata: source_meta.clone(),
                    source_url: source_url.clone(),
                    dims,
                    duration,
                    has_audio,
                    audio_waveform_av2: is_audio_waveform_av2,
                    waveform_background_image: waveform_bg_image,
                    dcp_config,
                    imf_config,
                    recursive_generations,
                };
                let cancel_for_worker = item_cancel.clone();
                let worker = cx.background_executor().spawn(async move {
                    execute_conversion_job_with_phase(
                        &job,
                        &exec_tools,
                        cancel_for_worker,
                        |phase| {
                            let _ = tx.send(WorkerUpdate::Phase(phase));
                        },
                        |prog| {
                            let _ = tx.send(WorkerUpdate::Progress(prog));
                        },
                    )
                });

                let poll_this = this.clone();
                let poll_task = cx.spawn(async move |cx| {
                    let mut current_phase: Option<ConversionPhase> = None;
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(120))
                            .await;
                        let mut latest_prog = None;
                        let mut latest_phase = None;
                        while let Ok(update) = rx.try_recv() {
                            match update {
                                WorkerUpdate::Phase(ph) => latest_phase = Some(ph),
                                WorkerUpdate::Progress(p) => latest_prog = Some(p),
                            }
                        }
                        if latest_phase.is_some() || latest_prog.is_some() {
                            if let Some(ph) = latest_phase {
                                current_phase = Some(ph);
                            }
                            let phase_now = current_phase;
                            let done = latest_prog.as_ref().is_some_and(|p| p.finished);
                            let ok = poll_this.update(cx, |view, cx| {
                                if let Some(item) = view.find_item_mut(item_id) {
                                    if let Some(ph) = latest_phase
                                        && latest_prog.is_none()
                                    {
                                        match ph {
                                            ConversionPhase::LoudnessPass1 => {
                                                item.speed_label =
                                                    Some("Pass 1: Measuring LUFS…".to_string());
                                                item.eta_label = None;
                                            }
                                            ConversionPhase::Encoding => {
                                                item.speed_label = None;
                                            }
                                            ConversionPhase::MxfPostProcess => {
                                                item.speed_label =
                                                    Some("Rewrapping MXF…".to_string());
                                                item.eta_label = None;
                                            }
                                        }
                                    }
                                    if let Some(p) = latest_prog {
                                        item.progress = p.fraction;
                                        if let Some(total) =
                                            item.recursive_generations.filter(|&n| n >= 2)
                                        {
                                            let cur = ((p.fraction.clamp(0.0, 0.9999)
                                                * total as f64)
                                                .floor()
                                                as u32)
                                                + 1;
                                            item.recursive_current_generation =
                                                Some(cur.min(total));
                                        }
                                        item.speed_label = p.speed_label().or_else(|| {
                                            (phase_now == Some(ConversionPhase::MxfPostProcess))
                                                .then(|| "Rewrapping MXF…".to_string())
                                        });
                                        item.eta_label = p.eta_label();
                                    }
                                    cx.notify();
                                }
                            });
                            if ok.is_err() || done {
                                break;
                            }
                        }
                    }
                });

                let result = worker.await;
                drop(poll_task);
                if let Ok(ref job_outcome) = result {
                    let final_path = &job_outcome.output_path;
                    let reveal_dir = if final_path.is_dir() {
                        Some(final_path.clone())
                    } else {
                        final_path.parent().map(std::path::Path::to_path_buf)
                    };
                    if reveal_dir.is_some() {
                        last_completed_output_dir = reveal_dir;
                    }
                }
                let elapsed_secs = job_started.elapsed().as_secs_f64();

                // Measure output size (potentially recursive for DCP/IMF/ImageSequence dirs) off the UI thread.
                let measured_output_size = match &result {
                    Ok(job_outcome) => {
                        let p = job_outcome.output_path.clone();
                        cx.background_executor()
                            .spawn(async move { measure_path_bytes(&p) })
                            .await
                    }
                    Err(_) => 0,
                };
                match &result {
                    Ok(_) => run_done += 1,
                    Err(ConversionJobError::Cancelled) => run_cancelled = true,
                    Err(_) => run_failed += 1,
                }
                let _ = this.update(cx, |view, cx| {
                    view.active_item_cancel_flag = None;
                    let mut probed_output = None;
                    let input_size = std::fs::metadata(&source_path)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let (outcome, final_out_opt, err_msg) = match result {
                        Ok(ConversionJobOutcome {
                            output_path: final_path,
                            warnings,
                        }) => {
                            if !warnings.is_empty() {
                                for w in &warnings {
                                    tracing::warn!(
                                        "Conversion warning for {}: {w}",
                                        source_path.display()
                                    );
                                }
                                view.status_notice = Some(warnings.join(" · "));
                            }
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.status = ConversionStatus::Done;
                                item.progress = 1.0;
                                item.eta_label = None;
                                item.output_path = Some(final_path.clone());
                            }
                            if final_path.is_file() || final_path.is_dir() {
                                if final_path.is_file() {
                                    if let Ok(mut guard) = view.watch_scanner.lock() {
                                        guard.mark_processed(final_path.clone());
                                    }
                                } else if final_path.is_dir() {
                                    // Mark all files inside directory outputs (DCP/IMF packages,
                                    // Image Sequences) off the UI thread so Watch Folder never re-ingests them.
                                    let dir_root = final_path.clone();
                                    let scanner_bg = view.watch_scanner.clone();
                                    cx.background_executor()
                                        .spawn(async move {
                                            let mut found = Vec::new();
                                            let mut stack = vec![dir_root];
                                            while let Some(dir) = stack.pop() {
                                                if let Ok(entries) = std::fs::read_dir(&dir) {
                                                    for entry in entries.flatten() {
                                                        let p = entry.path();
                                                        if p.is_dir() {
                                                            stack.push(p);
                                                        } else if p.is_file() {
                                                            found.push(p);
                                                        }
                                                    }
                                                }
                                            }
                                            if !found.is_empty()
                                                && let Ok(mut guard) = scanner_bg.lock()
                                            {
                                                for p in found {
                                                    guard.mark_processed(p);
                                                }
                                            }
                                        })
                                        .detach();
                                }
                                probed_output = Some(final_path.clone());
                            }
                            write_metadata_sidecar_if_enabled(
                                view.settings.post_conversion.generate_metadata_sidecar,
                                view.settings.post_conversion.sidecar_format,
                                &source_path,
                                &final_path,
                                &preset.resolved_display_name(&options),
                                source_meta.as_ref(),
                                comment.as_deref(),
                            );
                            (EncodeOutcome::Succeeded, Some(final_path), None)
                        }
                        Err(ConversionJobError::Cancelled) => {
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.status = ConversionStatus::Cancelled;
                                item.progress = 0.0;
                                item.eta_label = None;
                            }
                            (EncodeOutcome::Cancelled, None, None)
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.status = ConversionStatus::Failed;
                                item.error_message = Some(msg.clone());
                                item.eta_label = None;
                            }
                            (EncodeOutcome::Failed, None, Some(msg))
                        }
                    };
                    if view.settings.post_conversion.record_encode_history {
                        let (dev_id, host) = local_history_device_identity();
                        let output_size = measured_output_size;
                        let package_metadata = match preset {
                            ExportPreset::Dcp => Some(format!(
                                "DCP {} {}fps {}Mbps ({})",
                                options.dcp_resolution.label(),
                                options.dcp_fps,
                                options.dcp_max_bitrate_mbps,
                                view.settings.package_metadata.dcp_content_kind
                            )),
                            ExportPreset::Imf => Some(format!(
                                "{} ({})",
                                options.imf_profile.label(),
                                view.settings.package_metadata.imf_content_kind
                            )),
                            ExportPreset::ImageSequence => Some(format!(
                                "Image Sequence ({})",
                                options.image_sequence_format.label()
                            )),
                            _ => None,
                        };
                        view.encode_history.complete_encode(
                            item_id,
                            EncodeHistoryEntry {
                                id: uuid::Uuid::new_v4(),
                                timestamp_utc: now_utc_secs(),
                                source_path: source_path.clone(),
                                output_path: final_out_opt,
                                preset_name: preset.resolved_display_name(&options),
                                outcome,
                                input_size_bytes: input_size,
                                output_size_bytes: output_size,
                                media_duration_secs: duration,
                                encode_duration_secs: elapsed_secs,
                                error_message: err_msg,
                                device_id: Some(dev_id),
                                machine_name: Some(host),
                                source_paths: Vec::new(),
                                is_merge: false,
                                package_metadata,
                                source_url: source_url.clone(),
                                session_id: Some(view.app_session_id),
                                source_facts: view
                                    .find_item(item_id)
                                    .and_then(|i| i.metadata.as_ref())
                                    .map(EncodeSourceFacts::from_metadata),
                                recipe: view.find_item(item_id).map(SavedQueueItem::from_queue_item),
                                group_name: view
                                    .groups
                                    .iter()
                                    .find(|g| g.items.iter().any(|i| i.id == item_id))
                                    .map(|g| g.name.clone()),
                            },
                        );
                        if view.settings.history_retention_days > 0 {
                            view.encode_history.prune_by_retention_days(
                                view.settings.history_retention_days,
                                now_utc_secs(),
                            );
                        }
                        let _ = view.encode_history.save();
                        view.sync_history_view(cx);
                        view.sync_encode_history_if_enabled(cx);
                    }
                    if let Some(out_path) = probed_output {
                        amc_media::CompletedOutputLedger::update_default(|ledger| {
                            ledger.mark_completed(&out_path);
                        });
                        let (
                            item_auto_analytics,
                            item_auto_transcribe,
                            item_embed_sub,
                            item_routed_gen_subs,
                            item_routed_embed_subs,
                            item_auto_upload,
                            item_upload_source,
                        ) = view
                            .find_item(item_id)
                            .map(|i| {
                                let routed_gen = i
                                    .subtitle_routing
                                    .as_ref()
                                    .is_some_and(SubtitleRoutingConfig::has_generated_tracks);
                                let routed_embed = i
                                    .subtitle_routing
                                    .as_ref()
                                    .is_some_and(SubtitleRoutingConfig::has_embedded_generated_tracks);
                                (
                                    i.auto_analytics,
                                    i.auto_transcribe,
                                    i.embed_subtitles,
                                    routed_gen,
                                    routed_embed,
                                    i.auto_upload,
                                    i.upload_source_file,
                                )
                            })
                            .unwrap_or((false, false, false, false, false, false, false));

                        let eff_auto_analytics = item_auto_analytics || force_analytics;
                        let eff_auto_transcribe =
                            item_auto_transcribe || force_transcribe || item_routed_gen_subs;
                        let eff_embed_sub = item_embed_sub
                            || item_routed_embed_subs
                            || (force_transcribe && view.settings.post_conversion.embed_generated_subtitles);
                        let wants_upload = (item_auto_upload
                            || force_upload
                            || view.settings.rclone.auto_upload_converted)
                            && view.settings.rclone.is_ready()
                            && view.binaries.rclone.is_some();
                        let upload_target = if item_upload_source {
                            source_path.clone()
                        } else {
                            out_path.clone()
                        };
                        // Output uploads wait for transcription if subtitles will be embedded OR
                        // if subtitle sidecars will be uploaded alongside the output.
                        let defer_upload = wants_upload
                            && !item_upload_source
                            && view
                                .settings
                                .rclone
                                .output_upload_waits_for_subtitles(eff_auto_transcribe, eff_embed_sub);

                        if wants_upload && !defer_upload {
                            let up_path = upload_target.clone();
                            view.upload_view.update(cx, |uv, cx| {
                                uv.enqueue_upload(up_path, cx);
                            });
                            if let Some(item) = view.find_item_mut(item_id) {
                                item.upload_status = FollowUpStatus::Done("Upload queued".into());
                            }
                        }
                        if eff_auto_analytics {
                            let source_range = view.find_item(item_id).and_then(|i| {
                                amc_core::QualitySourceRange::from_trim(i.trim.start, i.trim.end)
                            });
                            view.spawn_post_conversion_analytics(
                                item_id,
                                source_path.clone(),
                                out_path.clone(),
                                source_range,
                                cx,
                            );
                        }
                        if eff_auto_transcribe {
                            view.spawn_post_conversion_transcription(
                                item_id,
                                out_path.clone(),
                                eff_embed_sub,
                                defer_upload,
                                upload_target,
                                false,
                                cx,
                            );
                        }
                        view.spawn_probe_output(item_id, out_path, cx);
                    }
                    cx.notify();
                });
            }

            let _ = this.update(cx, |view, cx| {
                let done_count = run_done;
                let failed_count = run_failed;
                let any_done = done_count > 0;
                let was_cancelled = cancel_flag.load(Ordering::Relaxed) || run_cancelled;
                view.is_converting = false;
                view.batch_started_at = None;
                view.cancel_flag = None;
                view.active_item_cancel_flag = None;
                view.conversion_power_guard = None;
                if any_done && !was_cancelled && view.settings.post_conversion.open_output_folder_on_complete {
                    let reveal = last_completed_output_dir
                        .as_deref()
                        .unwrap_or(&view.settings.output_dir);
                    crate::reveal_path_on_disk(reveal);
                }
                if !was_cancelled && (any_done || failed_count > 0) {
                    if view.settings.post_conversion.notify_on_complete {
                        let summary = if failed_count > 0 {
                            format!("{done_count} finished, {failed_count} failed.")
                        } else {
                            format!("{done_count} item(s) converted successfully.")
                        };
                        send_desktop_notification("Aagedal Media Converter", &summary);
                    }
                    if failed_count > 0 {
                        if view.settings.post_conversion.play_sound_on_error {
                            play_completion_sound(true);
                        }
                    } else if any_done && view.settings.post_conversion.play_sound_on_success {
                        play_completion_sound(false);
                    }
                }
                if any_done
                    && !was_cancelled
                    && view.settings.post_conversion.auto_clear_completed
                {
                    if view.active_followups > 0 {
                        view.pending_auto_clear_done = true;
                    } else {
                        view.perform_auto_clear_completed(cx);
                    }
                }
                if view.quit_on_complete && !was_cancelled {
                    if view.active_followups > 0 {
                        view.pending_quit_after_followups = true;
                    } else {
                        cx.quit();
                        return;
                    }
                }
                // Pick up any auto-encode items/batches that arrived while a single-item/group encode ran.
                if !was_cancelled {
                    if view.pending_auto_encode_all {
                        view.pending_auto_encode_all = false;
                        view.pending_auto_encode_items.clear();
                        view.start_conversion(cx);
                    } else {
                        let next_pending = view
                            .pending_auto_encode_items
                            .iter()
                            .position(|id| {
                                view.find_item(*id)
                                    .is_some_and(|i| i.status == ConversionStatus::Waiting)
                            })
                            .map(|idx| view.pending_auto_encode_items.remove(idx));
                        if let Some(next_id) = next_pending {
                            view.start_single_item_conversion(next_id, cx);
                        } else {
                            view.pending_auto_encode_items.clear();
                        }
                    }
                } else {
                    view.pending_auto_encode_all = false;
                    view.pending_auto_encode_items.clear();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Hides the launcher progress bar as the app quits (a dock may not clear it itself).
    pub(crate) fn clear_launcher_progress_before_quit(&mut self) {
        self.launcher_progress
            .clear_before_quit(std::time::Duration::from_millis(150));
    }

    /// Shows the batch progress on the launcher icon, or hides it when nothing is encoding.
    /// `LauncherProgress` skips updates that don't change the whole percent.
    pub(super) fn sync_launcher_progress(&mut self) {
        let progress = self
            .is_converting
            .then(|| QueueState::overall_progress_with_groups(&self.items, &self.groups));
        self.launcher_progress.set(progress);
    }

    pub(crate) fn cancel_conversion(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some((_, flag)) = &self.active_item_cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        for flag in &self.followup_cancel_flags {
            flag.store(true, Ordering::Relaxed);
        }
        self.pending_auto_clear_done = false;
        self.pending_quit_after_followups = false;
        QueueState::cancel_active_and_waiting(&mut self.items);
        for grp in &mut self.groups {
            if matches!(
                grp.status,
                ConversionStatus::Waiting | ConversionStatus::Converting
            ) {
                grp.status = ConversionStatus::Cancelled;
            }
            QueueState::cancel_active_and_waiting(&mut grp.items);
        }
        self.status_notice = Some("Conversion cancelled.".to_string());
        cx.notify();
    }

    pub(super) fn reset_item_with_policy(item: &mut QueueItem, clear_edits: bool) {
        item.reset();
        if clear_edits {
            item.trim = TrimPlan::default();
            item.crop = None;
            item.audio_routing = None;
        }
    }

    /// Encodes running right now (Swift `EncodeHistoryStore.runningItemCount`): converting
    /// clips, converting merged groups and an active Scene Optimizer job. At least 1 while busy.
    pub(super) fn running_encode_count(&self, cx: &App) -> usize {
        let converting = |i: &QueueItem| i.status == ConversionStatus::Converting;
        let clips = self.items.iter().filter(|i| converting(i)).count();
        let groups: usize = self
            .groups
            .iter()
            .map(|g| {
                if g.concat_enabled {
                    usize::from(g.status == ConversionStatus::Converting)
                } else {
                    g.items.iter().filter(|i| converting(i)).count()
                }
            })
            .sum();
        let scene = usize::from(self.scene_encode_view.read(cx).is_running());
        let total = clips + groups + scene;
        if total == 0 && self.is_converting { 1 } else { total }
    }

    pub(super) fn reset_all_items_with_policy(&mut self, clear_edits: bool, cx: &mut Context<Self>) {
        for item in &mut self.items {
            if item.status.is_terminal() {
                Self::reset_item_with_policy(item, clear_edits);
            }
        }
        for grp in &mut self.groups {
            if grp.effective_status() != ConversionStatus::Converting {
                grp.reset();
                if clear_edits {
                    for item in &mut grp.items {
                        Self::reset_item_with_policy(item, true);
                    }
                }
            }
        }
        if clear_edits
            && let Some(sel_id) = self.selected_item_id
            && let Some(item) = self.find_item(sel_id)
        {
            let trim = item.trim.clone();
            let crop = item.crop.clone();
            self.mpv_preview.update(cx, |pv, cx| {
                pv.sync_item_edits(sel_id, trim, crop, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn pick_output_folder_and_start_conversion(&mut self, cx: &mut Context<Self>) {
        self.pick_output_folder_and_start_target(ConversionTarget::All, cx);
    }

    /// Output folders the waiting clips of `target` will be written to: the global output
    /// folder, or each clip's own folder with "Save Next to Original".
    fn output_dirs_for_target(&self, target: ConversionTarget) -> Vec<PathBuf> {
        if !self.settings.output_destination.save_next_to_original {
            return vec![self.settings.output_dir.clone()];
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut push = |dir: PathBuf| {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        };
        for item in self.items.iter().filter(|i| {
            i.status == ConversionStatus::Waiting
                && match target {
                    ConversionTarget::All => true,
                    ConversionTarget::SingleItem(id) => i.id == id,
                    ConversionTarget::SingleGroup(_) => false,
                }
        }) {
            let preset = item.effective_preset(self.selected_preset);
            push(self.settings.resolved_output_dir_for(&item.source_path, preset));
        }
        for grp in self.groups.iter().filter(|g| {
            g.has_waiting_work()
                && match target {
                    ConversionTarget::All => true,
                    ConversionTarget::SingleGroup(gid) => g.id == gid,
                    ConversionTarget::SingleItem(id) => g.items.iter().any(|i| i.id == id),
                }
        }) {
            let grp_preset = grp.effective_preset(self.selected_preset);
            for item in &grp.items {
                let preset = item.effective_preset(grp_preset);
                push(self.settings.resolved_output_dir_for(&item.source_path, preset));
            }
        }
        dirs
    }

    fn pick_output_folder_and_start_target(
        &mut self,
        target: ConversionTarget,
        cx: &mut Context<Self>,
    ) {
        let current = self.settings.output_dir.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Output Folder and Start Conversion")
                        .set_directory(current)
                        .pick_folder()
                })
                .await;
            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    if !output_dir_is_writable(&dir) {
                        // Swift gives up quietly if the new folder isn't writable either.
                        view.status_notice =
                            Some(format!("Can't write to the output folder {}.", dir.display()));
                        cx.notify();
                        return;
                    }
                    view.settings.output_dir = dir;
                    view.persisted_output_dir_before_cli = None;
                    view.save_settings_safely();
                    view.sync_all_child_views(cx);
                    view.start_conversion_for(target, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

}

/// Swift `isOutputFolderWritable`: creates `dir` if it's missing, then checks that a file
/// can be created in it (a probe file is more reliable than permission bits on Linux).
pub(super) fn output_dir_is_writable(dir: &std::path::Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() || !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".amc-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(err) => err.kind() == std::io::ErrorKind::AlreadyExists,
    }
}

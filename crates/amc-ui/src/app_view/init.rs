use super::*;

impl ConverterAppView {
    pub fn new(initial_files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_options(
            CliLaunchOptions {
                initial_files,
                ..Default::default()
            },
            window,
            cx,
        )
    }

    pub fn new_with_options(
        launch_opts: CliLaunchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut settings = AppSettings::load();
        if settings.settings_sync_enabled
            && let Some(sync_folder) = settings.settings_sync_folder.clone()
            && let Err(err) = settings.sync_with_folder(&sync_folder)
        {
            tracing::warn!("Settings folder sync on launch failed: {err}");
        }
        let persisted_output_dir_before_cli = if let Some(dir) = launch_opts.output_dir_override {
            let orig = settings.output_dir.clone();
            settings.output_dir = dir;
            Some(orig)
        } else {
            None
        };
        let persisted_overwrite_before_cli = if launch_opts.overwrite {
            let orig = settings.overwrite_existing;
            settings.overwrite_existing = true;
            Some(orig)
        } else {
            None
        };
        let quit_on_complete = launch_opts.quit_on_complete;
        let binaries = MediaBinaries::discover_from_settings(&settings);
        let selected_preset = launch_opts
            .preset_override
            .unwrap_or(settings.default_preset);
        let mpv_preview = cx.new(|cx| {
            let mut pv = MpvPreviewView::new(window, cx);
            pv.set_preferred_timecode_mode(settings.preferred_timecode_display_mode, cx);
            pv
        });
        let libmpv_ok = mpv_preview.read(cx).is_available();
        let settings_view = cx.new(|cx| {
            SettingsView::new(settings.clone(), binaries.clone(), libmpv_ok, window, cx)
        });
        let analytics_view = cx.new(|cx| {
            let mut av = AnalyticsView::new(binaries.clone(), cx);
            av.sync_analytics_settings(
                settings.analytics_comparison_use_source_res,
                settings.analytics_vmaf_model.clone(),
                settings.analytics_ssimulacra2_max_frames,
                cx,
            );
            av
        });
        let init_card_upload_profiles: Vec<(uuid::Uuid, String)> = settings
            .rclone
            .profiles
            .iter()
            .map(|p| (p.id, p.name.clone()))
            .collect();
        let init_active_upload_profile_id = settings.rclone.active_profile_id;
        let camera_card_view = cx.new(|cx| {
            let mut cv = CameraCardImportView::new(binaries.clone(), window, cx);
            cv.sync_upload_profiles(
                init_card_upload_profiles,
                init_active_upload_profile_id,
                cx,
            );
            cv
        });
        let capture_view =
            cx.new(|cx| CaptureView::new(binaries.clone(), settings.capture.clone(), window, cx));
        let merge_view = cx.new(|cx| {
            let mut mv = MergeView::new(
                binaries.clone(),
                settings.output_dir.clone(),
                settings.preset_options.clone(),
                window,
                cx,
            );
            mv.set_merge_policy(
                settings.native_mxf_trimmed_merge,
                settings.export_stitch_markers,
                settings.ignore_stitch_timecode_trim_offset,
                cx,
            );
            mv.set_replace_existing_chapters(settings.replace_existing_stitch_chapters, cx);
            mv
        });
        let scene_encode_view = cx.new(|_| {
            SceneEncodeView::new(binaries.clone(), Some(settings.output_dir.clone()))
        });
        let whisper_cfg = WhisperConfig {
            model: settings.whisper_model,
            model_path: settings.whisper_model_path.clone(),
            language: settings.whisper_language.clone(),
            translate_to_english: settings.whisper_translate_to_english,
            format: settings.whisper_format,
            vad_enabled: settings.whisper_vad_enabled,
            vad_model_path: settings.silero_vad_model_override.clone(),
            vad_threshold: settings.whisper_vad_threshold,
            vad_min_speech_ms: settings.whisper_vad_min_speech_ms,
            vad_min_silence_ms: settings.whisper_vad_min_silence_ms,
            wav2vec2_enabled: settings.wav2vec2_enabled,
            wav2vec2_model_dir: settings.wav2vec2_model_dir.clone(),
            speaker_style: settings.whisper_speaker_style,
            max_line_length: settings.whisper_max_line_length,
            audio_stream_index: None,
            vocabulary: settings.whisper_vocabulary.clone(),
            faster_transcription: settings.whisper_faster_transcription,
            trim_start: None,
            trim_end: None,
            output_stem_override: None,
            output_suffix: None,
        };
        let transcription_view = cx.new(|cx| {
            let mut tv = TranscriptionView::new(
                binaries.clone(),
                settings.output_dir.clone(),
                whisper_cfg,
                window,
                cx,
            );
            tv.set_ocr_language(settings.ocr_language.clone(), cx);
            tv
        });
        let upload_view = cx.new(|cx| {
            UploadView::new(binaries.clone(), settings.rclone.clone(), window, cx)
        });
        let download_view = cx.new(|cx| {
            let mut dv = DownloadView::new(
                binaries.clone(),
                settings.download_dir.clone(),
                settings.ytdlp_quality,
                settings.ytdlp_cookie_source,
                settings.ytdlp_auto_enqueue,
                window,
                cx,
            );
            dv.set_prefer_ytdlp_rs(settings.prefer_ytdlp_rs, cx);
            dv.set_allow_private_network(settings.ytdlp_allow_private_network, cx);
            dv.set_extended_options(
                settings.ytdlp_filename_restriction,
                settings.ytdlp_cookie_profile.clone(),
                settings.ytdlp_auto_encode,
                settings.ytdlp_auto_upload,
                settings.ytdlp_keep_awake_while_waiting,
                cx,
            );
            dv.set_growing_file_recording(settings.ytdlp_growing_file_recording, cx);
            dv
        });
        let mut encode_history = EncodeHistoryStore::load();
        let recovered_interrupted = encode_history.recover_interrupted_on_startup();
        let _ = encode_history.save();
        let app_session_id = uuid::Uuid::new_v4();
        let last_session = LastSessionSnapshot::load();
        let history_view = cx.new(|cx| {
            let mut hv = HistoryView::new(encode_history.clone(), last_session.clone(), window, cx);
            hv.set_preset_options(settings.preset_options.clone());
            hv.set_current_session_id(app_session_id);
            hv.set_stats_period(settings.statistics_period);
            hv
        });
        settings_view.update(cx, |sv, _| sv.set_history_view(history_view.clone()));
        let output_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Default (source + preset suffix)"));
        let group_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Group master name…"));
        let meta_title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Title tag…"));
        let meta_artist_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Artist / Author…"));
        let meta_album_input = cx.new(|cx| InputState::new(window, cx).placeholder("Album / Project…"));
        let meta_copyright_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Copyright…"));
        let meta_comment_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Comment…"));
        let meta_desc_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Description…"));
        let meta_timecode_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("01:00:00:00"));
        let metadata_search_placeholder = format!(
            "Search fields & values ({})…",
            settings
                .shortcuts
                .binding_for(amc_core::ShortcutCommand::FocusSearch)
                .display_label()
        );
        let metadata_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(metadata_search_placeholder)
        });
        let queue_search_placeholder = tr(settings.app_language, UiKey::QueueSearchPlaceholder);
        let queue_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(queue_search_placeholder)
        });
        let inline_comment_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Metadata comment (Enter to finish · Tab next)…")
        });
        let inline_rename_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Output name (Enter to apply, Esc to cancel)…")
        });
        let tc_sheet_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("01:00:00:00 or 01:00:00;00")
        });
        let url_overlay_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste video or stream URL (Enter to download, ↑/↓ history)…")
        });
        let url_overlay_clip_start =
            cx.new(|cx| InputState::new(window, cx).placeholder("Start (e.g. 1:30)"));
        let url_overlay_clip_end =
            cx.new(|cx| InputState::new(window, cx).placeholder("End (e.g. 4:10)"));
        let url_overlay_schedule_time =
            cx.new(|cx| InputState::new(window, cx).placeholder("HH:MM"));
        let pkg_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Title shown on server / player"));
        let pkg_annotation_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional annotation note"));
        let pkg_rating_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. PG-13"));
        let pkg_lang_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. en, fr, nb"));
        let subtitle_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Track title (e.g. English SDH)"));
        let subtitle_title_sub =
            cx.subscribe_in(&subtitle_title_input, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_subtitle_track_title(cx);
                }
            });
        let url_overlay_sub =
            cx.subscribe_in(&url_overlay_input, window, |this, _, event, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => {
                        this.submit_url_overlay(window, cx);
                    }
                    InputEvent::Change => {
                        this.url_overlay.error = None;
                        cx.notify();
                    }
                    _ => {}
                }
            });
        let url_clip_start_sub =
            cx.subscribe_in(&url_overlay_clip_start, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.url_overlay.error = None;
                    cx.notify();
                }
            });
        let url_clip_end_sub =
            cx.subscribe_in(&url_overlay_clip_end, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.url_overlay.error = None;
                    cx.notify();
                }
            });
        let url_schedule_time_sub = cx.subscribe_in(
            &url_overlay_schedule_time,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    // A typed start time replaces the relative presets.
                    if !state.read(cx).value().trim().is_empty() {
                        this.url_overlay.schedule_delay_secs = None;
                    }
                    this.url_overlay.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit_url_overlay(window, cx),
                _ => {}
            },
        );
        let meta_search_sub =
            cx.subscribe_in(&metadata_search_input, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.metadata_view.search_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            });
        let queue_search_sub =
            cx.subscribe_in(&queue_search_input, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.queue_search_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            });
        let inline_comment_sub = cx.subscribe_in(
            &inline_comment_input,
            window,
            |this, state, event, window, cx| {
                if this.syncing_output_input {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        if let Some(id) = this.inline_comment_item_id {
                            let val = state.read(cx).value().trim().to_string();
                            let opt = if val.is_empty() { None } else { Some(val.clone()) };
                            if let Some(item) = this.find_item_mut(id) {
                                item.comment = opt.clone();
                                if let Some(edits) = item.metadata_edits.as_mut() {
                                    edits.comment = opt;
                                }
                            }
                            if this.selected_item_id == Some(id) {
                                this.syncing_output_input = true;
                                this.meta_comment_input.update(cx, |inp, cx| {
                                    inp.set_value(val, window, cx);
                                });
                                this.syncing_output_input = false;
                            }
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        this.inline_comment_item_id = None;
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        let inline_rename_sub = cx.subscribe_in(
            &inline_rename_input,
            window,
            |this, state, event, window, cx| {
                if this.syncing_output_input {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let raw = state.read(cx).value().trim().to_string();
                        this.commit_inline_rename(raw, window, cx);
                    }
                    _ => {}
                }
            },
        );
        let tc_sheet_sub = cx.subscribe_in(
            &tc_sheet_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_output_input {
                    return;
                }
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. })
                    && let Some(ActiveSheet::Timecode(item_id)) = this.active_sheet
                {
                    let raw = state.read(cx).value().trim().to_string();
                    this.apply_tc_sheet_value(item_id, raw, cx);
                }
            },
        );
        mpv_preview.update(cx, |pv, cx| {
            pv.set_shortcuts(settings.shortcuts.clone());
            pv.set_waveform_log_scale(settings.trim_waveform_log_scale, cx);
        });

        let mpv_sub = cx.subscribe(&mpv_preview, |this, _, event: &MpvPreviewEvent, cx| {
            match event {
                MpvPreviewEvent::TrimChanged { item_id, trim } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        item.trim = trim.clone();
                        cx.notify();
                    }
                }
                MpvPreviewEvent::CropChanged { item_id, crop } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        item.crop = crop.clone();
                        cx.notify();
                    }
                }
                MpvPreviewEvent::OpenFullscreen { item_id } => {
                    this.open_fullscreen_player(*item_id, cx);
                }
                MpvPreviewEvent::TakeScreenshot {
                    item_id,
                    timestamp_secs,
                } => {
                    this.take_item_screenshot(*item_id, *timestamp_secs, cx);
                }
                MpvPreviewEvent::ImageSequenceFpsChanged { item_id, fps } => {
                    if let Some(item) = this.find_item_mut(*item_id)
                        && let Some(seq) = item.image_sequence.as_mut()
                    {
                        let clamped = (*fps).clamp(1.0, 240.0);
                        seq.fps = clamped.round() as u32;
                        seq.fps_exact = Some(clamped);
                        this.persist_last_session();
                        cx.notify();
                    }
                }
                MpvPreviewEvent::WaveformLogScaleChanged(log_scale) => {
                    this.settings.trim_waveform_log_scale = *log_scale;
                    this.save_settings_safely();
                    cx.notify();
                }
                MpvPreviewEvent::WaveformDisplayGainChanged(decibels) => {
                    this.settings.trim_waveform_display_gain_db = *decibels;
                    this.save_settings_safely();
                }
                MpvPreviewEvent::LoopPlaybackChanged { item_id, loop_playback } => {
                    this.set_item_loop_playback(*item_id, *loop_playback, cx);
                }
                MpvPreviewEvent::ExportGainChanged {
                    item_id,
                    gain_db,
                    enabled,
                } => {
                    if let Some(item) = this.find_item_mut(*item_id) {
                        let adj = item.adjustments.get_or_insert_with(MediaAdjustments::default);
                        adj.audio_gain_db = if *enabled { *gain_db } else { 0.0 };
                        adj.export_volume_enabled = *enabled;
                        if !adj.should_keep() {
                            item.adjustments = None;
                        }
                        this.persist_last_session();
                        cx.notify();
                    }
                }
            }
        });

        let settings_sub = cx.subscribe(&settings_view, |this, _, event: &SettingsEvent, cx| {
            match event {
                SettingsEvent::Updated(new_settings) => {
                    let watch_dir_changed =
                        this.settings.watch_folder_path != new_settings.watch_folder_path;
                    let watch_just_enabled =
                        !this.settings.watch_folder_enabled && new_settings.watch_folder_enabled;
                    let preset_changed =
                        this.settings.default_preset != new_settings.default_preset;
                    let shortcuts_changed = this.settings.shortcuts != new_settings.shortcuts;
                    // The Statistics period is owned by the History view; the Settings view's
                    // copy may be stale, so keep the app's value.
                    let statistics_period = this.settings.statistics_period;
                    let previous_rclone = this.settings.rclone.clone();
                    this.settings = (**new_settings).clone();
                    this.settings.statistics_period = statistics_period;
                    this.sync_upload_secrets_after_edit(&previous_rclone, cx);
                    if shortcuts_changed {
                        crate::install_app_menus(&this.settings.shortcuts, cx);
                    }
                    this.save_settings_safely();
                    if preset_changed {
                        this.selected_preset = this.settings.default_preset;
                    }
                    this.binaries = MediaBinaries::discover_from_settings(&this.settings);
                    if (watch_dir_changed || watch_just_enabled)
                        && let Some(dir) = this.settings.watch_folder_path.as_deref()
                        && let Ok(mut guard) = this.watch_scanner.lock()
                    {
                        let opts = WatchPollOptions {
                            include_subfolders: this.settings.watch_folder_include_subfolders,
                            retention_days: this.settings.watch_folder_ledger_retention_days,
                            settling_secs: this.settings.watch_folder_settling_secs,
                            ignore_older_days: this.settings.watch_folder_ignore_older_days,
                            ignore_older_secs: this.settings.effective_watch_ignore_older_secs(),
                        };
                        guard.seed_existing_with_options(
                            dir,
                            Some(&this.settings.output_dir),
                            opts,
                        );
                    }
                    this.sync_watch_power_guard();
                    // The global loudness target may have changed for the clip being trimmed.
                    this.sync_trim_view_loudness(cx);
                    this.sync_all_child_views(cx);
                    this.sync_encode_history_if_enabled(cx);
                    cx.notify();
                }
                SettingsEvent::RedetectBinaries => {
                    this.binaries = MediaBinaries::discover_from_settings(&this.settings);
                    this.sync_all_child_views(cx);
                    cx.notify();
                }
                SettingsEvent::ForgetWatchLedger => {
                    if let Ok(mut guard) = this.watch_scanner.lock() {
                        guard.forget_imported();
                    }
                    this.status_notice =
                        Some("Cleared watch folder import ledger; files can now be re-imported.".into());
                    cx.notify();
                }
                SettingsEvent::CleanupOutputs => {
                    this.run_output_folder_cleanup(cx);
                }
                SettingsEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            }
        });

        let analytics_sub = cx.subscribe_in(
            &analytics_view,
            window,
            |this, _, event: &AnalyticsEvent, window, cx| {
                match event {
                    AnalyticsEvent::ApplyTrim {
                        item_id,
                        start,
                        end,
                    } => {
                        if let Some(item) = this.find_item_mut(*item_id) {
                            let next_trim = TrimPlan {
                                start: *start,
                                end: *end,
                            };
                            let crop = item.crop.clone();
                            item.trim = next_trim.clone();
                            this.mpv_preview.update(cx, |pv, cx| {
                                pv.sync_item_edits(*item_id, next_trim, crop, cx);
                            });
                            cx.notify();
                        }
                    }
                    AnalyticsEvent::ApplyLoudnessTarget { item_id, config } => {
                        let config = config.clone();
                        this.update_item_loudness(*item_id, |item| {
                            item.loudness_override = Some(config);
                        }, cx);
                    }
                    AnalyticsEvent::SeekPreview { item_id, time_secs } => {
                        let id = *item_id;
                        let target_secs = (*time_secs).max(0.0);
                        this.active_page = ActivePage::Queue;
                        this.preview_item_at(id, Some(target_secs), window, cx);
                        this.status_notice = Some(format!(
                            "Opened preview at {}.",
                            format_duration(target_secs)
                        ));
                        cx.notify();
                    }
                    AnalyticsEvent::Close => {
                        this.active_page = ActivePage::Queue;
                        cx.notify();
                    }
                }
            },
        );

        let scene_encode_sub = cx.subscribe(
            &scene_encode_view,
            |this, _, event: &SceneEncodeViewEvent, cx| match event {
                SceneEncodeViewEvent::RequestImportFromQueue => {
                    let paths: Vec<PathBuf> = this
                        .items
                        .iter()
                        .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                        .map(|i| i.source_path.clone())
                        .collect();
                    this.scene_encode_view
                        .update(cx, |sv, cx| sv.add_paths(paths, cx));
                }
                SceneEncodeViewEvent::OpenInAnalytics {
                    source_path,
                    output_path,
                } => {
                    let src = source_path.clone();
                    let out = output_path.clone();
                    this.open_analytics_for_item(None, cx);
                    this.analytics_view
                        .update(cx, |av, cx| av.load_quality_pair(src, out, cx));
                }
                SceneEncodeViewEvent::RevealPath(path) => {
                    crate::reveal_path_on_disk(path);
                }
                SceneEncodeViewEvent::CompletedMovie {
                    source_path,
                    output_path,
                    codec_label,
                    media_duration_secs,
                    encode_duration_secs,
                } => {
                    let input_size_bytes = std::fs::metadata(source_path).map(|m| m.len()).unwrap_or(0);
                    let output_size_bytes = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
                    let (dev_id, host) = local_history_device_identity();
                    this.encode_history.record(EncodeHistoryEntry {
                        id: uuid::Uuid::new_v4(),
                        timestamp_utc: now_utc_secs(),
                        source_path: source_path.clone(),
                        output_path: Some(output_path.clone()),
                        preset_name: codec_label.clone(),
                        outcome: EncodeOutcome::Succeeded,
                        input_size_bytes,
                        output_size_bytes,
                        media_duration_secs: *media_duration_secs,
                        encode_duration_secs: *encode_duration_secs,
                        error_message: None,
                        device_id: Some(dev_id),
                        machine_name: Some(host),
                        source_paths: vec![source_path.clone()],
                        is_merge: false,
                        package_metadata: None,
                        source_url: None,
                        session_id: Some(this.app_session_id),
                        source_facts: None,
                        recipe: None,
                        group_name: None,
                    });
                    let _ = this.encode_history.save();
                    this.sync_history_view(cx);
                    if output_path.is_file() {
                        amc_media::CompletedOutputLedger::update_default(|ledger| {
                            ledger.mark_completed(output_path);
                        });
                    }
                }
                SceneEncodeViewEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            },
        );

        let merge_sub = cx.subscribe_in(&merge_view, window, |this, _, event: &MergeEvent, window, cx| match event {
            MergeEvent::RequestSyncFromQueue => {
                this.sync_merge_clips_from_queue(cx);
            }
            MergeEvent::RequestOpenCameraCard => {
                this.open_camera_card_import(cx);
            }
            MergeEvent::SaveGroupEdits {
                group_id,
                clips,
                markers,
                master_name,
                loaded_trims,
            } => {
                // A save from the unsaved-edits prompt that goes on to another timeline
                // keeps the editor open.
                let continues = this.merge_view.update(cx, |mv, _| mv.take_save_continues());
                // Ids used outside this group: a save must never bring a clip the queue has
                // moved elsewhere back into the group under the same id.
                let taken_ids: HashSet<QueueItemId> = this
                    .items
                    .iter()
                    .chain(this.groups.iter().filter(|g| g.id != *group_id).flat_map(|g| g.items.iter()))
                    .map(|i| i.id)
                    .collect();
                let mut saved_timeline = None;
                if let Some(group) = this.groups.iter_mut().find(|g| g.id == *group_id) {
                    if amc_core::merge::group_timeline_locked(group) {
                        // Swift disables the editor while the group encodes; never rewrite
                        // clips under a running job.
                        let name = group.name.clone();
                        this.merge_view.update(cx, |mv, cx| {
                            mv.notify_group_save_blocked(&name, cx);
                        });
                        cx.notify();
                        return;
                    }
                    // The editor's copy may predate queue changes (files added to the group,
                    // clips dragged out of it) made while it was left open.
                    let loaded: HashMap<QueueItemId, amc_core::merge::LoadedClipTrims> =
                        loaded_trims.iter().cloned().collect();
                    let (clips, markers) = amc_core::merge::reconcile_timeline_save_with_group(
                        group, clips, markers, &loaded, &taken_ids,
                    );
                    amc_core::merge::apply_timeline_edits_to_group(
                        group,
                        &clips,
                        &markers,
                        master_name,
                    );
                    saved_timeline = Some((clips, markers));
                    let new_ids: Vec<QueueItemId> = group
                        .items
                        .iter()
                        .filter(|i| !i.metadata_loaded || !this.thumbnails.contains_key(&i.id))
                        .map(|i| i.id)
                        .collect();
                    this.status_notice = Some(format!(
                        "Updated group \"{}\" ({} clips, {} markers).",
                        group.name,
                        group.items.len(),
                        group.markers.len(),
                    ));
                    for id in new_ids {
                        this.spawn_probe_and_thumbnail(id, cx);
                    }
                    this.persist_last_session();
                }
                // The editor now matches the group (or the group is gone); stop guarding.
                this.merge_view.update(cx, |mv, cx| {
                    if mv.editing_group_id() == Some(*group_id) {
                        match saved_timeline {
                            Some((clips, markers)) => {
                                mv.adopt_saved_group_timeline(clips, markers, cx);
                            }
                            None => mv.mark_group_saved(cx),
                        }
                    }
                });
                if !continues {
                    this.active_page = ActivePage::Queue;
                }
                cx.notify();
            }
            MergeEvent::Completed {
                output_path,
                source_paths,
                preset_name,
                media_duration_secs,
                encode_duration_secs,
            } => {
                if this.settings.post_conversion.record_encode_history {
                    let out_bg = output_path.clone();
                    let srcs_bg = source_paths.clone();
                    let out_for_rec = output_path.clone();
                    let srcs_for_rec = source_paths.clone();
                    let preset_name_bg = preset_name.clone();
                    let media_dur = *media_duration_secs;
                    let encode_dur = *encode_duration_secs;
                    cx.spawn(async move |this, cx| {
                        let (input_size_bytes, output_size_bytes) = cx
                            .background_executor()
                            .spawn(async move {
                                let in_bytes: u64 = srcs_bg
                                    .iter()
                                    .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
                                    .sum();
                                let out_bytes = if out_bg.is_dir() {
                                    amc_media::measure_dir_bytes(&out_bg)
                                } else {
                                    std::fs::metadata(&out_bg).map(|m| m.len()).unwrap_or(0)
                                };
                                (in_bytes, out_bytes)
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            let (dev_id, host) = local_history_device_identity();
                            let primary_src = srcs_for_rec
                                .first()
                                .cloned()
                                .unwrap_or_else(|| out_for_rec.clone());
                            this.encode_history.record(EncodeHistoryEntry {
                                id: uuid::Uuid::new_v4(),
                                timestamp_utc: now_utc_secs(),
                                source_path: primary_src,
                                output_path: Some(out_for_rec),
                                preset_name: preset_name_bg,
                                outcome: EncodeOutcome::Succeeded,
                                input_size_bytes,
                                output_size_bytes,
                                media_duration_secs: media_dur,
                                encode_duration_secs: encode_dur,
                                error_message: None,
                                device_id: Some(dev_id),
                                machine_name: Some(host),
                                source_paths: srcs_for_rec,
                                is_merge: true,
                                package_metadata: None,
                                source_url: None,
                                session_id: Some(this.app_session_id),
                                source_facts: None,
                                recipe: None,
                                group_name: None,
                            });
                            let _ = this.encode_history.save();
                            this.sync_history_view(cx);
                            this.sync_encode_history_if_enabled(cx);
                        });
                    })
                    .detach();
                }
                if output_path.is_file() {
                    amc_media::CompletedOutputLedger::update_default(|ledger| {
                        ledger.mark_completed(output_path);
                    });
                }
                this.status_notice = Some(format!(
                    "Merged clip saved: {}",
                    output_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("merged output")
                ));
                cx.notify();
            }
            MergeEvent::EnqueueOutput(path) => {
                this.enqueue_paths(vec![path.clone()], cx);
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
            MergeEvent::Close => {
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
            MergeEvent::ReopenGroup(gid) => {
                this.open_group_in_timeline(*gid, window, cx);
            }
            MergeEvent::ReplaceExistingChaptersChanged(replace) => {
                this.settings.replace_existing_stitch_chapters = *replace;
                this.save_settings_safely();
            }
            MergeEvent::ShowClipMetadata(id) => {
                if this.find_item(*id).is_some() {
                    this.open_metadata_popover(*id, window, cx);
                }
            }
            MergeEvent::PlayClipFullscreen(id) => {
                this.open_fullscreen_player(*id, cx);
            }
            MergeEvent::MoveClipOutOfGroup {
                group_id,
                clip_id,
                trim,
            } => {
                // Swift GroupEditorWindow.extractItem: the clip leaves the group and stays in
                // the queue on its own, with the trim it has in the editor.
                let Some(g) = this.groups.iter_mut().find(|g| g.id == *group_id) else {
                    return;
                };
                if amc_core::merge::group_timeline_locked(g) || g.items.len() <= 1 {
                    return;
                }
                let Some(pos) = g.items.iter().position(|i| i.id == *clip_id) else {
                    return;
                };
                let was_seq = g.sequential_naming_enabled;
                let mut item = g.items.remove(pos);
                if was_seq {
                    item.custom_output_stem = None;
                }
                if g.sequential_naming_enabled {
                    g.normalize_sequential_naming();
                }
                let remaining = g.to_merge_clips();
                g.markers.retain_mut(|m| m.resync_to_clips(&remaining));
                if item.trim != *trim {
                    item.trim = trim.clone();
                    item.reset();
                }
                // Swift `clearGroupOutputNameIndex`: the group's `_2` name no longer applies,
                // unless the clip has (or is writing) its output under that name.
                if !matches!(item.status, ConversionStatus::Converting | ConversionStatus::Done) {
                    item.output_name_index = None;
                }
                let group_name = g.name.clone();
                let names = crate::merge_view::GroupOutputNames::for_group(
                    g,
                    &this.settings,
                    this.selected_preset,
                );
                this.status_notice = Some(format!(
                    "Moved {} out of \"{group_name}\".",
                    item.file_name()
                ));
                this.items.push(item);
                this.merge_view.update(cx, |mv, cx| {
                    mv.forget_group_clip(*clip_id, cx);
                    mv.set_group_output_names(names, cx);
                });
                this.persist_last_session();
                cx.notify();
            }
        });

        let camera_card_sub = cx.subscribe_in(
            &camera_card_view,
            window,
            |this, _, event: &CameraCardEvent, window, cx| match event {
                CameraCardEvent::OpenInTimeline {
                    clips,
                    master_name,
                    preset,
                    preferred_mode,
                    conformance_ref_idx,
                } => {
                    let bins = this.binaries.clone();
                    let out_dir = this.settings.output_dir.clone();
                    let opts = this.settings.preset_options.clone();
                    let clips = clips.clone();
                    let master_name = master_name.clone();
                    let preset = *preset;
                    let preferred_mode = *preferred_mode;
                    let conf_ref = *conformance_ref_idx;
                    this.merge_view.update(cx, |mv, cx| {
                        mv.sync_config(bins, out_dir, opts, cx);
                        // Waits for Save / Discard when the editor holds unsaved group edits.
                        mv.run_after_leave_confirm(
                            Box::new(move |mv, window, cx| {
                                mv.load_from_camera_card(
                                    clips,
                                    master_name,
                                    preset,
                                    preferred_mode,
                                    window,
                                    cx,
                                );
                                if let Some(ref_idx) = conf_ref {
                                    mv.open_conformance_merge_dialog(ref_idx, cx);
                                }
                            }),
                            window,
                            cx,
                        );
                    });
                    this.active_page = ActivePage::Merge;
                    cx.notify();
                }
                CameraCardEvent::ImportAsGroups {
                    groups: incoming,
                    preset,
                    stream_copy_container,
                    upload_enabled,
                    upload_profile_id,
                    auto_encode,
                } => {
                    if let Some(pid) = upload_profile_id {
                        this.settings.rclone.active_profile_id = Some(*pid);
                        this.save_settings_safely();
                        let rc = this.settings.rclone.clone();
                        let bins = this.binaries.clone();
                        this.upload_view.update(cx, |uv, cx| {
                            uv.sync_config(bins, rc, cx);
                        });
                    }
                    if let Some(container) = stream_copy_container {
                        this.settings.preset_options.stream_copy_container = *container;
                        this.save_settings_safely();
                    }
                    let count = incoming.len();
                    let mut first_gid = None;
                    let mut probe_ids = Vec::new();
                    for (name, paths, group_concat) in incoming {
                        let items: Vec<QueueItem> = paths
                            .iter()
                            .cloned()
                            .map(|p| {
                                let mut it = QueueItem::new(p);
                                this.apply_default_item_flags(&mut it);
                                it
                            })
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        for it in &items {
                            probe_ids.push(it.id);
                        }
                        let mut grp = EncodingGroup::new(name, items);
                        grp.preset = Some(*preset);
                        grp.concat_enabled = *group_concat;
                        grp.upload_enabled = *upload_enabled;
                        if first_gid.is_none() {
                            first_gid = Some(grp.id);
                        }
                        this.groups.push(grp);
                    }
                    let wait_ids = probe_ids.clone();
                    for id in probe_ids {
                        this.spawn_probe_and_thumbnail(id, cx);
                    }
                    if let Some(gid) = first_gid {
                        this.select_group(gid, window, cx);
                    }
                    this.persist_last_session();
                    this.status_notice = Some(format!(
                        "Imported {count} encoding group(s) from memory card."
                    ));
                    this.active_page = ActivePage::Queue;
                    if *auto_encode {
                        this.schedule_auto_encode_after_probe(wait_ids, None, cx);
                    }
                    cx.notify();
                }
                CameraCardEvent::ImportConformanceGroup {
                    name,
                    paths,
                    reference_index,
                    preset,
                    stream_copy_container,
                    upload_enabled,
                    upload_profile_id,
                    auto_encode,
                } => {
                    if let Some(pid) = upload_profile_id {
                        this.settings.rclone.active_profile_id = Some(*pid);
                        this.save_settings_safely();
                        let rc = this.settings.rclone.clone();
                        let bins = this.binaries.clone();
                        this.upload_view.update(cx, |uv, cx| {
                            uv.sync_config(bins, rc, cx);
                        });
                    }
                    if let Some(container) = stream_copy_container {
                        this.settings.preset_options.stream_copy_container = *container;
                        this.save_settings_safely();
                    }
                    let items: Vec<QueueItem> = paths
                        .iter()
                        .cloned()
                        .map(|p| {
                            let mut it = QueueItem::new(p);
                            this.apply_default_item_flags(&mut it);
                            it
                        })
                        .collect();
                    if items.len() >= 2 {
                        let wait_ids: Vec<QueueItemId> = items.iter().map(|i| i.id).collect();
                        let reference_id = items.get(*reference_index).map(|i| i.id);
                        let mut grp = EncodingGroup::new(name.clone(), items);
                        grp.preset = Some(*preset);
                        grp.concat_enabled = true;
                        grp.upload_enabled = *upload_enabled;
                        grp.conformance_merge_enabled = true;
                        grp.conformance_reference_item_id = reference_id;
                        let gid = grp.id;
                        this.groups.push(grp);
                        for id in &wait_ids {
                            this.spawn_probe_and_thumbnail(*id, cx);
                        }
                        this.select_group(gid, window, cx);
                        this.persist_last_session();
                        this.status_notice =
                            Some(format!("Queued conformance merge \"{name}\" from memory card."));
                        if *auto_encode {
                            this.schedule_auto_encode_after_probe(wait_ids, None, cx);
                        }
                    }
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                CameraCardEvent::OpenUploadSettings => {
                    this.open_settings_tab(crate::settings_view::SettingsTab::Upload, window, cx);
                }
                CameraCardEvent::ImportToQueue {
                    paths,
                    preset,
                    stream_copy_container,
                    upload_enabled,
                    upload_profile_id,
                    auto_encode,
                } => {
                    if let Some(pid) = upload_profile_id {
                        this.settings.rclone.active_profile_id = Some(*pid);
                        this.save_settings_safely();
                        let rc = this.settings.rclone.clone();
                        let bins = this.binaries.clone();
                        this.upload_view.update(cx, |uv, cx| {
                            uv.sync_config(bins, rc, cx);
                        });
                    }
                    if let Some(container) = stream_copy_container {
                        this.settings.preset_options.stream_copy_container = *container;
                        this.save_settings_safely();
                    }
                    // P2 card files are added once rewrapped, so the import's preset,
                    // upload and encode choices go to the added items then.
                    let (preset, upload_enabled, auto_encode) = (*preset, *upload_enabled, *auto_encode);
                    this.enqueue_paths_then(
                        paths.clone(),
                        move |this, added, cx| {
                            for &id in &added {
                                if let Some(item) = this.find_item_mut(id) {
                                    item.preset_override = Some(preset);
                                    if upload_enabled {
                                        item.auto_upload = true;
                                    }
                                }
                            }
                            this.persist_last_session();
                            // A cancelled rewrap adds nothing and must not start the queue.
                            if auto_encode && !added.is_empty() {
                                this.schedule_auto_encode_after_probe(added, None, cx);
                            }
                            cx.notify();
                        },
                        cx,
                    );
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                CameraCardEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                CameraCardEvent::StreamCopyContainerChanged(container) => {
                    if this.settings.preset_options.stream_copy_container != *container {
                        this.settings.preset_options.stream_copy_container = *container;
                        this.save_settings_safely();
                    }
                }
            },
        );

        let capture_sub = cx.subscribe_in(
            &capture_view,
            window,
            |this, _, event: &CaptureEvent, window, cx| match event {
                CaptureEvent::EnqueueRecording(path) => {
                    this.enqueue_paths(vec![path.clone()], cx);
                    this.status_notice = Some(format!(
                        "Added screen capture to queue: {}",
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("recording")
                    ));
                    cx.notify();
                }
                CaptureEvent::OpenInTimeline(path) => {
                    let bins = this.binaries.clone();
                    let out_dir = this.settings.output_dir.clone();
                    let opts = this.settings.preset_options.clone();
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("ScreenCapture")
                        .to_string();
                    // Unprobed: the editor probes clips without a duration when it loads
                    // them, which may wait behind its unsaved-edits prompt.
                    let clip = MergeClip::from_metadata(
                        uuid::Uuid::new_v4(),
                        path.clone(),
                        TrimPlan::default(),
                        None,
                    );
                    this.merge_view.update(cx, |mv, cx| {
                        mv.sync_config(bins, out_dir, opts, cx);
                        mv.load_from_camera_card(
                            vec![clip],
                            stem,
                            ExportPreset::H264,
                            amc_core::MergeMode::StreamCopy,
                            window,
                            cx,
                        );
                    });
                    this.active_page = ActivePage::Merge;
                    cx.notify();
                }
                CaptureEvent::SettingsChanged(cap_settings) => {
                    this.settings.capture = cap_settings.clone();
                    this.save_settings_safely();
                }
                CaptureEvent::RecordingStateChanged { .. } => {
                    cx.notify();
                }
                CaptureEvent::ShowCapturePage => {
                    this.show_tools_menu = false;
                    this.active_page = ActivePage::Capture;
                    cx.notify();
                }
                CaptureEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            },
        );

        let transcription_sub = cx.subscribe_in(
            &transcription_view,
            window,
            |this, _, event: &TranscriptionEvent, window, cx| match event {
                TranscriptionEvent::AttachSubtitle { item_id, srt_path } => {
                    let keep_subs = this.settings.keep_subtitles;
                    if let Some(item) = this.find_item_mut(*item_id) {
                        item.subtitle = Some(SubtitleAttachment::new(srt_path.clone()));
                        let routing = Self::ensure_subtitle_routing_mut(item, keep_subs);
                        routing.add_external_file(srt_path.clone(), None, None);
                        this.persist_last_session();
                        this.status_notice = Some("Attached Whisper SRT subtitles to clip.".into());
                        cx.notify();
                    }
                }
                TranscriptionEvent::AttachSubtitles { item_id, tracks } => {
                    let keep_subs = this.settings.keep_subtitles;
                    if let Some(item) = this.find_item_mut(*item_id) {
                        let routing = Self::ensure_subtitle_routing_mut(item, keep_subs);
                        let mut first_att: Option<SubtitleAttachment> = None;
                        for tr in tracks {
                            let lang_opt = (tr.language != "und").then_some(tr.language.as_str());
                            routing.add_external_file(
                                tr.srt_path.clone(),
                                lang_opt,
                                tr.title.clone(),
                            );
                            if first_att.is_none() {
                                let mut att = SubtitleAttachment::new(tr.srt_path.clone());
                                att.language = tr.language.clone();
                                first_att = Some(att);
                            }
                        }
                        if item.subtitle.is_none() {
                            item.subtitle = first_att;
                        }
                        let n = tracks.len();
                        this.persist_last_session();
                        this.status_notice = Some(if n > 1 {
                            format!("Attached {n} language-tagged subtitle tracks to clip's Subtitle Routing.")
                        } else {
                            "Attached SRT subtitle track with language metadata to clip.".into()
                        });
                        cx.notify();
                    }
                }
                TranscriptionEvent::SeekPreview { item_id, time_secs } => {
                    let id = *item_id;
                    let target = (*time_secs).max(0.0);
                    this.active_page = ActivePage::Queue;
                    this.preview_item_at(id, Some(target), window, cx);
                    this.status_notice = Some(format!(
                        "Jumped preview to subtitle cue at {}.",
                        format_duration(target)
                    ));
                    cx.notify();
                }
                TranscriptionEvent::ConfigChanged(cfg) => {
                    this.settings.whisper_model = cfg.model;
                    this.settings.whisper_model_path = cfg.model_path.clone();
                    this.settings.whisper_language = cfg.language.clone();
                    this.settings.whisper_format = cfg.format;
                    this.settings.whisper_translate_to_english = cfg.translate_to_english;
                    this.settings.whisper_vad_enabled = cfg.vad_enabled;
                    this.settings.silero_vad_model_override = cfg.vad_model_path.clone();
                    this.settings.whisper_vad_threshold = cfg.vad_threshold;
                    this.settings.whisper_speaker_style = cfg.speaker_style;
                    this.settings.whisper_max_line_length = cfg.max_line_length;
                    this.settings.whisper_vocabulary = cfg.vocabulary.clone();
                    this.settings.whisper_faster_transcription = cfg.faster_transcription;
                    this.settings.wav2vec2_enabled = cfg.wav2vec2_enabled;
                    this.settings.wav2vec2_model_dir = cfg.wav2vec2_model_dir.clone();
                    this.save_settings_safely();
                }
                TranscriptionEvent::OcrLanguageChanged(lang) => {
                    this.settings.ocr_language = lang.clone();
                    this.save_settings_safely();
                }
                TranscriptionEvent::ModelPathChanged(path) => {
                    this.settings.whisper_model_path = path.clone();
                    this.save_settings_safely();
                }
                TranscriptionEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
            },
        );

        let upload_sub = cx.subscribe(&upload_view, |this, _, event: &UploadEvent, cx| match event {
            UploadEvent::ConfigChanged(cfg) => {
                let previous = std::mem::replace(&mut this.settings.rclone, cfg.clone());
                // The page's copy may predate the keyring load.
                this.settings.rclone.merge_keyring_state_from(&previous);
                this.save_settings_safely();
                this.sync_upload_secrets_after_edit(&previous, cx);
            }
            UploadEvent::RequestUploadCompletedQueue => {
                let mut completed: Vec<PathBuf> = this
                    .items
                    .iter()
                    .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                    .filter(|i| i.status == ConversionStatus::Done)
                    .filter_map(|i| i.output_path.clone())
                    .filter(|p| p.is_file() || p.is_dir())
                    .collect();
                for g in &this.groups {
                    if g.effective_status() == ConversionStatus::Done
                        && let Some(p) = &g.output_path
                        && (p.is_file() || p.is_dir())
                        && !completed.contains(p)
                    {
                        completed.push(p.clone());
                    }
                }
                if completed.is_empty() {
                    this.status_notice = Some("No completed converted files in the queue yet.".into());
                } else {
                    this.upload_view.update(cx, |uv, cx| {
                        for p in completed {
                            uv.enqueue_upload(p, cx);
                        }
                    });
                }
                cx.notify();
            }
            UploadEvent::Close => {
                this.active_page = ActivePage::Queue;
                cx.notify();
            }
            UploadEvent::PathStatus { local_path, status } => {
                let mut changed = false;
                for item in this
                    .items
                    .iter_mut()
                    .chain(this.groups.iter_mut().flat_map(|g| g.items.iter_mut()))
                {
                    let uploads_path = item.output_path.as_deref() == Some(local_path.as_path())
                        || (item.upload_source_file && item.source_path == *local_path);
                    if uploads_path && item.upload_status != *status {
                        item.upload_status = status.clone();
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            }
        });

        let download_sub = cx.subscribe(&download_view, |this, _, event: &DownloadEvent, cx| {
            match event {
                DownloadEvent::Scheduled {
                    job_id,
                    url,
                    title,
                    scheduled_at_utc,
                    thumbnail_url,
                    requested_section,
                    audio_only,
                    auto_encode,
                    auto_upload,
                } => {
                    if this.items.iter().any(|i| {
                        i.download.as_ref().is_some_and(|d| d.job_id == *job_id)
                    }) {
                        return;
                    }
                    let dl_state = QueueDownloadState {
                        job_id: *job_id,
                        url: url.clone(),
                        display_title: title.clone(),
                        engine_label: None,
                        stage: "Scheduled".to_string(),
                        progress: 0.0,
                        speed: None,
                        eta: None,
                        scheduled_at_utc: Some(*scheduled_at_utc),
                        thumbnail_url: thumbnail_url.clone(),
                        requested_section: requested_section.clone(),
                        section_padding_secs: if requested_section.is_some() {
                            crate::download_view::CLIP_SECTION_PADDING_SECS
                        } else {
                            0.0
                        },
                        audio_only: *audio_only,
                        is_completed: false,
                        auto_encode: *auto_encode,
                        ..Default::default()
                    };
                    let mut placeholder = QueueItem::new_download_placeholder(
                        dl_state,
                        &this.settings.download_dir,
                    );
                    this.apply_default_item_flags(&mut placeholder);
                    if *auto_upload {
                        placeholder.auto_upload = true;
                    }
                    let placeholder_id = placeholder.id;
                    this.items.push(placeholder);
                    if let Some(thumb_url) = thumbnail_url.clone() {
                        this.spawn_remote_thumbnail(placeholder_id, thumb_url, cx);
                    }
                    this.status_notice = Some(format!("Scheduled download in queue: {title}"));
                    cx.notify();
                }
                DownloadEvent::Started {
                    job_id,
                    scheduled_id,
                    url,
                    title,
                    thumbnail_url,
                    requested_section,
                    section_padding_secs,
                    audio_only,
                    auto_encode,
                    auto_upload,
                } => {
                    // Reuse the scheduled placeholder (scheduled -> active) or the failed row
                    // being retried.
                    let existing_idx = scheduled_id.and_then(|sid| {
                        this.items.iter().position(|i| {
                            i.download.as_ref().is_some_and(|d| d.job_id == sid)
                        })
                    });
                    let item_id = if let Some(idx) = existing_idx {
                        let item = &mut this.items[idx];
                        item.status = ConversionStatus::Downloading;
                        item.progress = 0.0;
                        item.error_message = None;
                        if *auto_upload {
                            item.auto_upload = true;
                        }
                        if let Some(dl) = item.download.as_mut() {
                            dl.job_id = *job_id;
                            dl.scheduled_at_utc = None;
                            dl.progress = 0.0;
                            dl.stage = "Starting download…".to_string();
                            dl.speed = None;
                            dl.eta = None;
                            if dl.display_title == dl.url && title != url {
                                dl.display_title = title.clone();
                            }
                            if dl.thumbnail_url.is_none() {
                                dl.thumbnail_url = thumbnail_url.clone();
                            }
                            dl.requested_section = requested_section.clone();
                            dl.section_padding_secs = *section_padding_secs;
                            dl.audio_only = *audio_only;
                            dl.is_completed = false;
                            dl.engine_label = None;
                            dl.engine_fallback_reason = None;
                            dl.file_already_exists_path = None;
                            dl.auto_encode = *auto_encode;
                            dl.queued_for_download = false;
                            dl.clear_live_state();
                        }
                        item.id
                    } else {
                        let dl_state = QueueDownloadState {
                            job_id: *job_id,
                            url: url.clone(),
                            display_title: title.clone(),
                            engine_label: None,
                            stage: "Starting download…".to_string(),
                            progress: 0.0,
                            speed: None,
                            eta: None,
                            scheduled_at_utc: None,
                            thumbnail_url: thumbnail_url.clone(),
                            requested_section: requested_section.clone(),
                            section_padding_secs: *section_padding_secs,
                            audio_only: *audio_only,
                            is_completed: false,
                            auto_encode: *auto_encode,
                            ..Default::default()
                        };
                        let mut placeholder = QueueItem::new_download_placeholder(
                            dl_state,
                            &this.settings.download_dir,
                        );
                        this.apply_default_item_flags(&mut placeholder);
                        if *auto_upload {
                            placeholder.auto_upload = true;
                        }
                        let id = placeholder.id;
                        this.items.push(placeholder);
                        id
                    };

                    if !this.thumbnails.contains_key(&item_id) {
                        let reused_overlay_thumb = this
                            .url_overlay.inspect
                            .as_ref()
                            .filter(|i| i.url == *url)
                            .and_then(|_| this.url_overlay.thumbnail.clone());
                        if let Some(img) = reused_overlay_thumb {
                            this.thumbnails.insert(item_id, img);
                        } else if let Some(thumb_url) = thumbnail_url.clone() {
                            this.spawn_remote_thumbnail(item_id, thumb_url, cx);
                        }
                    }
                    cx.notify();
                }
                DownloadEvent::Progress {
                    job_id,
                    progress,
                    stage,
                    speed,
                    eta,
                    filename,
                    engine_label,
                    fallback_reason,
                    is_live,
                    recorded_secs,
                    recorded_bytes,
                    growing_file,
                    waiting_for_stream,
                } => {
                    if let Some(item) = this.items.iter_mut().find(|i| {
                        i.download.as_ref().is_some_and(|d| d.job_id == *job_id)
                    }) {
                        item.progress = *progress;
                        if let Some(dl) = item.download.as_mut() {
                            dl.progress = *progress;
                            if !dl.is_stopping {
                                dl.stage = stage.clone();
                            }
                            dl.speed = speed.clone();
                            dl.eta = eta.clone();
                            if let Some(eng) = engine_label {
                                dl.engine_label = Some(eng.clone());
                            }
                            if let Some(reason) = fallback_reason {
                                dl.engine_fallback_reason = Some(reason.clone());
                            }
                            if let Some(live) = is_live {
                                dl.is_live = *live;
                            }
                            if recorded_secs.is_some() {
                                dl.live_recorded_secs = *recorded_secs;
                            }
                            if recorded_bytes.is_some() {
                                dl.live_recorded_bytes = *recorded_bytes;
                            }
                            if let Some(waiting) = waiting_for_stream {
                                dl.waiting_for_stream = *waiting;
                                if !*waiting {
                                    dl.stream_starts_at_utc = None;
                                }
                            }
                            if let Some(fname) = filename
                                && !fname.trim().is_empty()
                            {
                                dl.display_title = fname.clone();
                                item.source_path = this.settings.download_dir.join(fname);
                            }
                            // Row actions (reveal, drag, copy path) point at the growing
                            // recording while it is written (Swift `growingRecordingURL`).
                            if let Some(growing) = growing_file {
                                dl.is_live = true;
                                dl.growing_file = Some(growing.clone());
                                item.source_path = growing.clone();
                            }
                        }
                        cx.notify();
                    }
                }
                DownloadEvent::Completed {
                    job_id,
                    path,
                    url,
                    engine_label,
                    requested_section,
                    section_padding_secs,
                    auto_enqueue,
                    auto_encode,
                    auto_upload,
                    fallback_reason,
                    recovered_partial,
                } => {
                    let existing_id = this
                        .items
                        .iter()
                        .find(|i| i.download.as_ref().is_some_and(|d| d.job_id == *job_id))
                        .map(|i| i.id);

                    let mut queued_id = None;
                    if let Some(item_id) = existing_id {
                        if *auto_enqueue {
                            if let Some(item) = this.items.iter_mut().find(|i| i.id == item_id) {
                                item.source_path = path.clone();
                                item.source_url = Some(url.clone());
                                item.status = ConversionStatus::Waiting;
                                item.progress = 0.0;
                                item.speed_label = None;
                                item.eta_label = None;
                                item.error_message = None;
                                item.metadata_loaded = false;
                                if *auto_upload {
                                    item.auto_upload = true;
                                }
                                if let Some(sec) = requested_section {
                                    let (trim_s, trim_e) =
                                        sec.relative_trim_after_padding(*section_padding_secs);
                                    item.trim.start = trim_s;
                                    item.trim.end = trim_e;
                                }
                                if let Some(dl) = item.download.as_mut() {
                                    dl.is_completed = true;
                                    dl.progress = 1.0;
                                    dl.stage = if *recovered_partial {
                                        format!("Stopped — partial file kept ({engine_label})")
                                    } else {
                                        format!("Downloaded ({engine_label})")
                                    };
                                    dl.engine_label = Some(engine_label.clone());
                                    dl.engine_fallback_reason = fallback_reason.clone();
                                    dl.scheduled_at_utc = None;
                                    dl.file_already_exists_path = None;
                                    dl.clear_live_state();
                                }
                                queued_id = Some(item_id);
                            }
                            if let Some(id) = queued_id {
                                this.spawn_probe_and_thumbnail(id, cx);
                            }
                        } else {
                            // Auto-enqueue is disabled: remove the temporary download card now that it finished.
                            this.items.retain(|i| i.id != item_id);
                            this.thumbnails.remove(&item_id);
                            this.selected_item_ids.remove(&item_id);
                            if this.selected_item_id == Some(item_id) {
                                this.selected_item_id = this.items.first().map(|i| i.id);
                            }
                        }
                    } else if *auto_enqueue {
                        this.enqueue_paths(vec![path.clone()], cx);
                        if let Some(item) = this
                            .items
                            .iter_mut()
                            .rev()
                            .find(|i| i.source_path == *path)
                        {
                            item.source_url = Some(url.clone());
                            if *auto_upload {
                                item.auto_upload = true;
                            }
                            if let Some(sec) = requested_section {
                                let (trim_s, trim_e) =
                                    sec.relative_trim_after_padding(*section_padding_secs);
                                item.trim.start = trim_s;
                                item.trim.end = trim_e;
                            }
                            queued_id = Some(item.id);
                        }
                    }

                    if let Some(id) = queued_id {
                        this.persist_last_session();
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("media file");
                        this.status_notice = Some(if *recovered_partial {
                            format!("Stopped — partial file kept: {name}")
                        } else {
                            format!("Downloaded: {name}")
                        });
                        if *auto_encode {
                            this.schedule_auto_encode_after_probe(vec![id], Some(id), cx);
                        }
                    }
                    cx.notify();
                }
                DownloadEvent::Failed {
                    job_id,
                    error,
                    existing_path,
                } => {
                    if let Some(item) = this.items.iter_mut().find(|i| {
                        i.download.as_ref().is_some_and(|d| d.job_id == *job_id)
                    }) {
                        item.status = ConversionStatus::Failed;
                        item.progress = 0.0;
                        item.error_message = Some(match existing_path {
                            Some(p) => format!("{error}: {}", p.display()),
                            None => error.clone(),
                        });
                        if let Some(dl) = item.download.as_mut() {
                            dl.scheduled_at_utc = None;
                            dl.queued_for_download = false;
                            dl.clear_live_state();
                            dl.file_already_exists_path = existing_path.clone();
                            dl.stage = if existing_path.is_some() {
                                "File already exists".to_string()
                            } else {
                                "Download failed".to_string()
                            };
                        }
                        let has_partial = item.is_partial_download();
                        this.status_notice = Some(if existing_path.is_some() {
                            "File already exists — use Redownload on the item to overwrite it.".to_string()
                        } else if has_partial {
                            "Download failed (partial file saved) — click the warning icon on the item for details.".to_string()
                        } else {
                            "Download failed — click the warning icon on the item for details.".to_string()
                        });
                        cx.notify();
                    }
                }
                DownloadEvent::Cancelled { job_id } => {
                    if let Some(item) = this.items.iter_mut().find(|i| {
                        i.download.as_ref().is_some_and(|d| d.job_id == *job_id)
                            && i.status == ConversionStatus::Downloading
                    }) {
                        item.status = ConversionStatus::Cancelled;
                        item.progress = 0.0;
                        if let Some(dl) = item.download.as_mut() {
                            dl.scheduled_at_utc = None;
                            dl.queued_for_download = false;
                            dl.stage = "Cancelled".to_string();
                            dl.clear_live_state();
                        }
                        cx.notify();
                    }
                }
                DownloadEvent::PlaylistEntryQueued {
                    job_id,
                    batch_id,
                    url,
                    title,
                    audio_only,
                    auto_encode,
                    auto_upload,
                } => {
                    if this.items.iter().any(|i| {
                        i.download.as_ref().is_some_and(|d| d.job_id == *job_id)
                    }) {
                        return;
                    }
                    let dl_state = QueueDownloadState {
                        job_id: *job_id,
                        url: url.clone(),
                        display_title: title.clone(),
                        stage: "Queued".to_string(),
                        audio_only: *audio_only,
                        auto_encode: *auto_encode,
                        queued_for_download: true,
                        playlist_batch_id: Some(*batch_id),
                        ..Default::default()
                    };
                    let mut placeholder = QueueItem::new_download_placeholder(
                        dl_state,
                        &this.settings.download_dir,
                    );
                    this.apply_default_item_flags(&mut placeholder);
                    if *auto_upload {
                        placeholder.auto_upload = true;
                    }
                    this.items.push(placeholder);
                    cx.notify();
                }
                DownloadEvent::EnqueueFile(path) => {
                    this.enqueue_paths(vec![path.clone()], cx);
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                DownloadEvent::SettingsChanged {
                    quality,
                    cookie_source,
                    auto_enqueue,
                    prefer_ytdlp_rs,
                    download_dir,
                } => {
                    this.settings.ytdlp_quality = *quality;
                    this.settings.ytdlp_cookie_source = *cookie_source;
                    this.settings.ytdlp_auto_enqueue = *auto_enqueue;
                    this.settings.prefer_ytdlp_rs = *prefer_ytdlp_rs;
                    this.settings.download_dir = download_dir.clone();
                    this.save_settings_safely();
                    cx.notify();
                }
                DownloadEvent::BinariesUpdated => {
                    this.binaries = MediaBinaries::discover_from_settings(&this.settings);
                    this.sync_all_child_views(cx);
                    cx.notify();
                }
                DownloadEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                DownloadEvent::Stopping { job_id, forced } => {
                    if let Some(dl) = this
                        .items
                        .iter_mut()
                        .filter_map(|i| i.download.as_mut())
                        .find(|d| d.job_id == *job_id)
                    {
                        dl.is_stopping = true;
                        dl.stage = if *forced {
                            "Stopping immediately…".to_string()
                        } else if dl.is_live {
                            "Finishing recording…".to_string()
                        } else {
                            "Stopping…".to_string()
                        };
                        cx.notify();
                    }
                }
                DownloadEvent::UpcomingStreamInfo {
                    job_id,
                    starts_at_utc,
                    title,
                    thumbnail_url,
                } => {
                    let mut fetch_thumb = None;
                    if let Some(item) = this.items.iter_mut().find(|i| {
                        i.download.as_ref().is_some_and(|d| d.job_id == *job_id)
                    }) {
                        let item_id = item.id;
                        if let Some(dl) = item.download.as_mut()
                            && dl.waiting_for_stream
                        {
                            dl.stream_starts_at_utc = *starts_at_utc;
                            if let Some(t) = title
                                && dl.display_title == dl.url
                            {
                                dl.display_title = t.clone();
                            }
                            if dl.thumbnail_url.is_none() {
                                dl.thumbnail_url = thumbnail_url.clone();
                                fetch_thumb = thumbnail_url.clone().map(|u| (item_id, u));
                            }
                        }
                    }
                    if let Some((item_id, url)) = fetch_thumb
                        && !this.thumbnails.contains_key(&item_id)
                    {
                        this.spawn_remote_thumbnail(item_id, url, cx);
                    }
                    cx.notify();
                }
            }
        });

        let input_sub =
            cx.subscribe_in(&output_name_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input {
                    return;
                }
                if matches!(event, InputEvent::Change)
                    && let Some(sel_id) = this.selected_item_id
                    && let Some(item) = this.find_item_mut(sel_id)
                {
                    let raw = state.read(cx).value().trim().to_string();
                    item.custom_output_stem = if raw.is_empty() { None } else { Some(raw) };
                    cx.notify();
                }
            });

        let group_name_sub =
            cx.subscribe_in(&group_name_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input {
                    return;
                }
                if matches!(event, InputEvent::Change)
                    && let Some(gid) = this.selected_group_id
                    && let Some(grp) = this.groups.iter_mut().find(|g| g.id == gid)
                {
                    let raw = state.read(cx).value().trim().to_string();
                    if !raw.is_empty() {
                        grp.name = raw;
                        if grp.sequential_naming_enabled {
                            grp.normalize_sequential_naming();
                        }
                        cx.notify();
                    }
                }
            });

        let meta_title_sub =
            cx.subscribe_in(&meta_title_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.title = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_artist_sub =
            cx.subscribe_in(&meta_artist_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.artist = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_album_sub =
            cx.subscribe_in(&meta_album_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.album = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_copyright_sub =
            cx.subscribe_in(&meta_copyright_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.copyright = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_comment_sub =
            cx.subscribe_in(&meta_comment_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                let opt = if val.is_empty() { None } else { Some(val.clone()) };
                if let Some(id) = this.selected_item_id
                    && let Some(item) = this.find_item_mut(id)
                {
                    item.comment = opt.clone();
                }
                this.update_selected_metadata_edits(|e| e.comment = opt, cx);
            });
        let meta_desc_sub =
            cx.subscribe_in(&meta_desc_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.description = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });
        let meta_tc_sub =
            cx.subscribe_in(&meta_timecode_input, window, |this, state, event, _, cx| {
                if this.syncing_output_input || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = state.read(cx).value().trim().to_string();
                this.update_selected_metadata_edits(
                    |e| e.timecode_override = if val.is_empty() { None } else { Some(val) },
                    cx,
                );
            });

        let history_sub = cx.subscribe(&history_view, |this, _, event: &HistoryEvent, cx| {
            match event {
                HistoryEvent::RequeueFiles(paths) => {
                    this.enqueue_paths(paths.clone(), cx);
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::RequeueItems(saved_items) => {
                    let mut added_ids = Vec::new();
                    for saved in saved_items.iter().cloned() {
                        if !saved.source_path.exists() {
                            continue;
                        }
                        let item = saved.into_queue_item();
                        let id = item.id;
                        this.items.push(item);
                        added_ids.push(id);
                    }
                    if this.selected_item_id.is_none() {
                        this.selected_item_id = added_ids.first().copied();
                    }
                    for id in &added_ids {
                        this.spawn_probe_and_thumbnail(*id, cx);
                    }
                    this.persist_last_session();
                    this.status_notice = Some(format!(
                        "Re-queued {} item(s) with saved recipe.",
                        added_ids.len()
                    ));
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::RestoreSession(snap) => {
                    this.restore_last_session(snap.clone(), cx);
                    this.last_session_dismissed = true;
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::DiscardSession => {
                    LastSessionSnapshot::clear_saved();
                    this.last_session = None;
                    this.last_session_dismissed = true;
                    this.sync_history_view(cx);
                    this.status_notice = Some("Discarded saved last session.".into());
                    cx.notify();
                }
                HistoryEvent::RevealPath(path) => {
                    crate::reveal_path_on_disk(path);
                }
                HistoryEvent::RelinkSourcePaths(pairs) => {
                    let mut total_updated = 0usize;
                    for (old_p, new_p) in pairs {
                        total_updated += this.encode_history.relink_source_path(old_p, new_p);
                    }
                    if total_updated > 0 {
                        let _ = this.encode_history.save();
                        this.sync_history_view(cx);
                    }
                }
                HistoryEvent::RemoveEntry(id) => {
                    if this.encode_history.remove(*id) {
                        let _ = this.encode_history.save();
                        this.sync_history_view(cx);
                    }
                }
                HistoryEvent::ClearHistory => {
                    this.encode_history.clear();
                    let _ = this.encode_history.save();
                    this.sync_history_view(cx);
                }
                HistoryEvent::Close => {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                }
                HistoryEvent::StatisticsPeriodChanged(period) => {
                    this.settings.statistics_period = *period;
                    this.save_settings_safely();
                }
            }
        });

        let mut scanner = WatchFolderScanner::load_default();
        if settings.watch_folder_activate_on_launch
            && !settings.watch_folder_enabled
            && settings
                .watch_folder_path
                .as_deref()
                .is_some_and(|dir| dir.is_dir() && dir != settings.output_dir)
        {
            settings.watch_folder_enabled = true;
        }
        if settings.watch_folder_enabled
            && let Some(dir) = settings.watch_folder_path.as_deref()
        {
            let opts = WatchPollOptions {
                include_subfolders: settings.watch_folder_include_subfolders,
                retention_days: settings.watch_folder_ledger_retention_days,
                settling_secs: settings.watch_folder_settling_secs,
                ignore_older_days: settings.watch_folder_ignore_older_days,
                ignore_older_secs: settings.effective_watch_ignore_older_secs(),
            };
            scanner.seed_existing_with_options(dir, Some(&settings.output_dir), opts);
        }
        let init_watch_power_guard =
            (settings.watch_folder_enabled && settings.watch_folder_keep_awake)
                .then(|| PowerAssertionGuard::acquire("Watch folder monitoring active"));

        let init_url_auto_enqueue = settings.ytdlp_auto_enqueue;
        let init_dcp_kind =
            DcpContentKind::from_str_lossy(&settings.package_metadata.dcp_content_kind);
        let init_imf_kind =
            ImfContentKind::from_str_lossy(&settings.package_metadata.imf_content_kind);
        let init_meta_collapsed = settings.metadata_collapsed_sections.clone();

        let mut view = Self {
            focus_handle: cx.focus_handle(),
            binaries,
            settings,
            persisted_output_dir_before_cli,
            persisted_overwrite_before_cli,
            quit_on_complete,
            selected_preset,
            items: Vec::new(),
            groups: Vec::new(),
            queue_order: Vec::new(),
            queue_undo_stack: Vec::new(),
            queue_redo_stack: Vec::new(),
            copied_clip_settings: None,
            queue_filter: QueueFilter::All,
            queue_sort: QueueSortMode::Manual,
            queue_search_query: String::new(),
            show_queue_filter_overlay: false,
            queue_scroll_handle: ScrollHandle::new(),
            thumbnails: HashMap::new(),
            selected_item_id: None,
            selected_item_ids: HashSet::new(),
            selected_group_id: None,
            inline_comment_item_id: None,
            inline_rename_item_id: None,
            inline_rename_group_id: None,
            context_menu: None,
            confirm_action: None,
            tc_sheet_error: None,
            is_converting: false,
            batch_started_at: None,
            batch_start_progress: 0.0,
            last_window_title: "Aagedal Media Converter".to_string(),
            cancel_flag: None,
            active_item_cancel_flag: None,
            active_followups: 0,
            followup_cancel_flags: Vec::new(),
            item_subtitle_cancel_flags: HashMap::new(),
            pending_auto_clear_done: false,
            pending_quit_after_followups: false,
            pending_auto_encode_all: false,
            pending_auto_encode_items: Vec::new(),
            conversion_power_guard: None,
            watch_power_guard: init_watch_power_guard,
            active_page: ActivePage::Queue,
            active_sheet: None,
            show_tools_menu: false,
            show_preset_drawer: false,
            show_preset_quick_select: false,
            preset_quick_select_index: 0,
            preset_override_target: None,
            show_watch_pending_popover: false,
            url_overlay: UrlOverlayState {
                visible: false,
                audio_only: false,
                live_from_start: false,
                clip_enabled: false,
                auto_enqueue: init_url_auto_enqueue,
                auto_encode: false,
                auto_upload: false,
                pasted_from_clipboard: false,
                schedule_delay_secs: None,
                history_idx: None,
                error: None,
                inspect: None,
                inspecting: false,
                thumbnail: None,
                preview_pos: 0.0,
                timeline_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
                input: url_overlay_input,
                clip_start: url_overlay_clip_start,
                clip_end: url_overlay_clip_end,
                schedule_time: url_overlay_schedule_time,
                post_videos: None,
                post_loading_for: None,
                post_selected: HashSet::new(),
            },
            dcp_draft_kind: init_dcp_kind,
            imf_draft_kind: init_imf_kind,
            show_about_modal: false,
            show_about_licenses: false,
            about_license_idx: 0,
            update_banner_release: None,
            update_banner_dismissed: false,
            routing: RoutingSheetState::default(),
            show_watch_drawer: false,
            show_all_item_overrides: false,
            metadata_view: MetadataViewState {
                collapsed_sections: init_meta_collapsed.into_iter().collect(),
                ..Default::default()
            },
            camera_card_view,
            capture_view,
            analytics_view,
            merge_view,
            scene_encode_view,
            transcription_view,
            upload_view,
            settings_view,
            download_view,
            history_view,
            encode_history,
            app_session_id,
            last_session,
            last_session_dismissed: false,
            watch_scanner: Arc::new(Mutex::new(scanner)),
            watch_ingested_count: 0,
            watch_pending_count: 0,
            last_synced_page: ActivePage::Queue,
            _watch_task: None,
            status_notice: (recovered_interrupted > 0).then(|| {
                format!(
                    "Recovered {recovered_interrupted} interrupted encode(s) from previous session — view in Encode History."
                )
            }),
            status_notice_tracked: None,
            status_notice_gen: 0,
            _status_notice_task: None,
            settings_sync_notice: None,
            _settings_sync_notice_task: None,
            upload_secret_sync: Default::default(),
            agent_jobs: Default::default(),
            mpv_preview,
            output_name_input,
            group_name_input,
            meta_title_input,
            meta_artist_input,
            meta_album_input,
            meta_copyright_input,
            meta_comment_input,
            meta_desc_input,
            meta_popover_tab: MetadataPopoverTab::Comment,
            p2_import_progress: None,
            p2_import_failure_message: None,
            p2_import_cancel: None,
            p2_import_generation: 0,
            p2_pending_drops: Default::default(),
            p2_in_flight_sources: Vec::new(),
            group_created_toast: None,
            meta_timecode_input,
            metadata_search_input,
            queue_search_input,
            inline_comment_input,
            inline_rename_input,
            tc_sheet_input,
            pkg_title_input,
            pkg_annotation_input,
            pkg_rating_input,
            pkg_lang_input,
            subtitle_title_input,
            syncing_output_input: false,
            tip_index: (now_utc_secs() as usize) % WORKFLOW_TIPS.len(),
            _subscriptions: vec![
                mpv_sub,
                settings_sub,
                analytics_sub,
                scene_encode_sub,
                merge_sub,
                camera_card_sub,
                capture_sub,
                transcription_sub,
                subtitle_title_sub,
                upload_sub,
                download_sub,
                history_sub,
                input_sub,
                group_name_sub,
                meta_title_sub,
                meta_artist_sub,
                meta_album_sub,
                meta_copyright_sub,
                meta_comment_sub,
                meta_desc_sub,
                meta_tc_sub,
                meta_search_sub,
                queue_search_sub,
                inline_comment_sub,
                inline_rename_sub,
                tc_sheet_sub,
                url_overlay_sub,
                url_clip_start_sub,
                url_clip_end_sub,
                url_schedule_time_sub,
            ],
            quit_dont_ask_again: false,
            item_analytics_cancel_flags: HashMap::new(),
            merge_clips_enabled: false,
            recursive_prompt: None,
            launcher_progress: crate::launcher_entry::LauncherProgress::new(),
            output_cleanup_running: false,
        };

        // Launcher (dock) progress follows every notify rather than `render`, which stops
        // while the window is hidden or minimised on Wayland.
        view._subscriptions
            .push(cx.observe_self(|view, _| view.sync_launcher_progress()));
        view.start_watch_folder_loop(cx);
        view.start_settings_sync_loop(cx);
        view.load_upload_secrets(cx);
        view.start_managed_tool_update_loop(cx);
        view.start_agent_job_sync(cx);
        // Scheduled downloads return to the queue after a relaunch (Swift
        // `restoreScheduledDownloads`); rows still downloading aren't saved with the session.
        view.download_view
            .update(cx, |dv, cx| dv.restore_scheduled_placeholders(cx));
        if view.settings.output_cleanup_enabled {
            view.run_output_folder_cleanup(cx);
        }
        // Swift `OutputFolderCleanupService`: re-check expired outputs hourly while running.
        // This is the only automatic schedule; `run_output_folder_cleanup` drops overlapping runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(3600))
                    .await;
                let should_run = this
                    .update(cx, |view, cx| {
                        if view.settings.output_cleanup_enabled {
                            view.run_output_folder_cleanup(cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !should_run {
                    break;
                }
            }
        })
        .detach();
        let cache_policy = view.settings.preview_cache_policy;
        cx.background_executor()
            .spawn(async move {
                let _ = apply_preview_cache_policy(cache_policy);
            })
            .detach();

        // Automatic non-blocking GitHub Releases update check honoring frequency (Swift UpdateChecker parity).
        if view.settings.auto_check_updates {
            let now = now_utc_secs();
            let last = view.settings.last_update_check_utc.unwrap_or(0);
            let interval = view.settings.update_check_frequency.interval_secs();
            if now.saturating_sub(last) >= interval {
                cx.spawn(async move |this, cx| {
                    let check = cx
                        .background_executor()
                        .spawn(async move {
                            amc_media::check_latest_github_release(env!("CARGO_PKG_VERSION")).ok()
                        })
                        .await;
                    if let Some(res) = check {
                        let _ = this.update(cx, |v, cx| {
                            v.settings.last_update_check_utc = Some(now_utc_secs());
                            v.save_settings_safely();
                            if res.update_available {
                                v.update_banner_release = Some(res);
                                v.update_banner_dismissed = false;
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            }
        }

        // Check for crash-orphaned growing screen recordings from an interrupted session.
        {
            let stale: Vec<PathBuf> = GrowingRecordingRegistry::update_default(|reg| {
                reg.drain_stale()
                    .into_iter()
                    .filter(|p| p.is_file())
                    .collect()
            });
            if !stale.is_empty() {
                let count = stale.len();
                view.enqueue_paths(stale, cx);
                view.status_notice = Some(format!(
                    "Recovered {count} interrupted screen recording(s) into the queue."
                ));
            }
        }

        if !launch_opts.initial_files.is_empty() {
            view.enqueue_cli_files(launch_opts.initial_files, launch_opts.auto_start, None, cx);
        }

        view
    }

}

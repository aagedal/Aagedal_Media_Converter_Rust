use super::*;

impl ConverterAppView {
    pub(super) fn preview_item(&mut self, id: QueueItemId, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_item_at(id, None, window, cx);
    }

    pub(super) fn preview_item_at(
        &mut self,
        id: QueueItemId,
        initial_seek_secs: Option<f64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_item(id).is_some_and(|i| i.is_downloading()) {
            self.status_notice = Some("Wait for download to finish before previewing.".into());
            cx.notify();
            return;
        }
        self.select_item(id, window, cx);
        self.active_sheet = Some(ActiveSheet::Preview(id));
        self.show_tools_menu = false;
        if let Some(item) = self.find_item(id) {
            let path = item.source_path.clone();
            let fps = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.frame_rate.as_ref())
                .map(|fr| fr.as_f64());
            let dims = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.oriented_dimensions());
            let dur = item.metadata.as_ref().and_then(|m| m.duration);
            let trim = item.trim.clone();
            let loop_playback = item.loop_playback;
            let crop = item.crop.clone();
            let adjustments = item.adjustments.clone();
            let audio_tracks = item
                .metadata
                .as_ref()
                .map(|m| m.audio_streams.len())
                .unwrap_or(0);
            let sub_tracks = item
                .metadata
                .as_ref()
                .map(|m| m.subtitle_streams.len())
                .unwrap_or(0);
            let source_tc = item.metadata.as_ref().and_then(|m| m.timecode.clone());
            let chapters = item
                .metadata
                .as_ref()
                .map(|m| m.chapters.clone())
                .unwrap_or_default();
            let has_alpha = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| v.pixel_format.as_deref())
                .is_some_and(amc_core::pixel_format_has_alpha);
            let eff_preset = item.effective_preset(self.selected_preset);
            let is_stream_copy = eff_preset == ExportPreset::StreamCopy;
            let is_img_seq = item.image_sequence.is_some();
            // Unprobed items count as video until metadata says otherwise.
            let has_video = is_img_seq || item.metadata.as_ref().is_none_or(|m| m.has_video());
            let seq_fps = item
                .image_sequence
                .as_ref()
                .map(|s| s.effective_fps())
                .unwrap_or(25.0);
            let seq_mf_url = item
                .image_sequence
                .as_ref()
                .map(|s| PathBuf::from(s.mpv_mf_url()));
            let seq_audio = item
                .image_sequence
                .as_ref()
                .and_then(|s| s.associated_audio_path.clone());
            let dur = dur.or_else(|| item.image_sequence.as_ref().map(|s| s.estimated_duration()));
            let fps = fps.or_else(|| is_img_seq.then_some(seq_fps));
            let ffmpeg = self.binaries.ffmpeg.clone();
            let ffprobe = self.binaries.ffprobe.clone();
            let gain_db = adjustments.as_ref().map(|a| a.audio_gain_db).unwrap_or(0.0);
            let export_volume_on = adjustments
                .as_ref()
                .is_some_and(MediaAdjustments::export_volume_on);
            let loudness_on = item
                .effective_loudness(&self.settings.preset_options.loudness)
                .is_enabled();
            let wave_log_scale = self.settings.trim_waveform_log_scale;
            let wave_display_gain_db = self.settings.trim_waveform_display_gain_db;
            let spectrum_distribution =
                self.settings.preset_options.waveform_frequency_distribution;

            let audio_track_channels: Vec<u32> = item
                .metadata
                .as_ref()
                .map(|m| {
                    m.audio_streams
                        .iter()
                        .map(|a| a.channels.unwrap_or(2).clamp(1, 8))
                        .collect()
                })
                .unwrap_or_default();
            let audio_track_layouts: Vec<Option<String>> = item
                .metadata
                .as_ref()
                .map(|m| m.audio_streams.iter().map(|a| a.channel_layout.clone()).collect())
                .unwrap_or_default();
            let audio_labels: Vec<String> = item
                .metadata
                .as_ref()
                .map(|m| {
                    m.audio_streams
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let lang = a.language.as_deref().unwrap_or("und");
                            let codec = a.codec.as_deref().unwrap_or("audio");
                            let ch = a
                                .channel_layout
                                .as_deref()
                                .map(str::to_string)
                                .or_else(|| {
                                    a.channels.map(|c| match c {
                                        1 => "Mono".to_string(),
                                        2 => "Stereo".to_string(),
                                        6 => "5.1".to_string(),
                                        8 => "7.1".to_string(),
                                        n => format!("{n}ch"),
                                    })
                                })
                                .unwrap_or_default();
                            if ch.is_empty() {
                                format!("#{} · {lang} · {codec}", i + 1)
                            } else {
                                format!("#{} · {lang} · {ch} · {codec}", i + 1)
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sub_labels: Vec<String> = item
                .metadata
                .as_ref()
                .map(|m| {
                    m.subtitle_streams
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            format!(
                                "#{} · {} · {}",
                                i + 1,
                                s.language.as_deref().unwrap_or("und"),
                                s.title
                                    .as_deref()
                                    .or(s.codec.as_deref())
                                    .unwrap_or("sub")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let display_aspect_ratio = item
                .metadata
                .as_ref()
                .and_then(|m| m.primary_video())
                .and_then(|v| {
                    let dar = v
                        .display_aspect_ratio
                        .as_ref()
                        .filter(|r| r.numerator > 0 && r.denominator > 0)
                        .map(|r| r.numerator as f64 / r.denominator as f64);
                    dar.map(|d| if v.is_quarter_turn_rotated() { 1.0 / d } else { d })
                });

            self.mpv_preview.update(cx, |preview, cx| {
                preview.set_waveform_log_scale(wave_log_scale, cx);
                preview.set_waveform_display_gain(wave_display_gain_db);
                preview.set_spectrum_distribution(spectrum_distribution);
                // Before loading, so the first waveform is drawn at the export or display scale.
                preview.set_export_gain_state(gain_db, export_volume_on, loudness_on, cx);
                preview.set_sequence_media(seq_mf_url, is_img_seq.then_some(seq_fps), seq_audio);
                preview.set_track_counts(audio_tracks, sub_tracks, cx);
                preview.set_audio_track_channels(audio_track_channels, cx);
                preview.set_audio_track_layouts(audio_track_layouts);
                preview.set_track_labels(audio_labels, sub_labels, cx);
                preview.set_has_video(has_video, cx);
                preview.set_loop_playback(loop_playback);
                preview.load_item_at(
                    id,
                    &path,
                    fps,
                    dims,
                    dur,
                    trim,
                    crop,
                    ffmpeg,
                    ffprobe,
                    initial_seek_secs,
                    cx,
                );
                preview.set_display_aspect_ratio(display_aspect_ratio, cx);
                preview.set_media_context(source_tc, chapters, cx);
                preview.set_preview_flags(has_alpha, is_stream_copy, is_img_seq, seq_fps, cx);
                preview.sync_adjustments(adjustments.as_ref());
                preview.focus_view(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn open_fullscreen_player(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        // Capture Preview's live playhead for seamless handoff, then pause Preview so audio doesn't double.
        let handoff_pos_secs = if self.selected_item_id == Some(item_id) {
            let pos = self.mpv_preview.read(cx).current_position_secs();
            (pos > 0.05).then_some(pos)
        } else {
            None
        };
        self.mpv_preview.update(cx, |pv, cx| {
            pv.pause_playback(cx);
        });
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        if item.is_downloading() {
            self.status_notice = Some("Wait for download to finish before playing.".into());
            cx.notify();
            return;
        }
        let path = item.source_path.clone();
        let fps = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64());
        let dims = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.oriented_dimensions());
        let bit_depth = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.bit_depth)
            .unwrap_or(8) as u8;
        let has_alpha = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.pixel_format.as_deref())
            .is_some_and(amc_core::pixel_format_has_alpha);
        let audio_tracks = item
            .metadata
            .as_ref()
            .map(|m| m.audio_streams.len())
            .unwrap_or(0);
        let sub_tracks = item
            .metadata
            .as_ref()
            .map(|m| m.subtitle_streams.len())
            .unwrap_or(0);
        let duration = item
            .metadata
            .as_ref()
            .and_then(|m| m.duration)
            .or_else(|| item.image_sequence.as_ref().map(|s| s.estimated_duration()));
        let seq_fs = item.image_sequence.clone();
        let has_video_fs =
            seq_fs.is_some() || item.metadata.as_ref().is_none_or(|m| m.has_video());
        let fps = fps.or_else(|| seq_fs.as_ref().map(|s| s.effective_fps()));
        let trim = item.trim.clone();
        let crop_fs = item.crop.clone();
        let adj_fs = self.playback_adjustments(item);
        let title = format!("Timecode Player — {}", item.file_name());
        let ffmpeg = self.binaries.ffmpeg.clone();

        let audio_track_channels_fs: Vec<u32> = item
            .metadata
            .as_ref()
            .map(|m| {
                m.audio_streams
                    .iter()
                    .map(|a| a.channels.unwrap_or(2).clamp(1, 8))
                    .collect()
            })
            .unwrap_or_default();
        let audio_track_labels: Vec<String> = item
            .metadata
            .as_ref()
            .map(|m| {
                m.audio_streams
                    .iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let lang = a.language.as_deref().unwrap_or("und");
                        let codec = a.codec.as_deref().unwrap_or("audio");
                        let ch = a
                            .channel_layout
                            .as_deref()
                            .map(str::to_string)
                            .or_else(|| a.channels.map(|c| format!("{c}ch")))
                            .unwrap_or_default();
                        if ch.is_empty() {
                            format!("#{} · {lang} · {codec}", i + 1)
                        } else {
                            format!("#{} · {lang} · {codec} {ch}", i + 1)
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let subtitle_track_labels: Vec<String> = item
            .metadata
            .as_ref()
            .map(|m| {
                m.subtitle_streams
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let lang = s.language.as_deref().unwrap_or("und");
                        let codec = s.codec.as_deref().unwrap_or("sub");
                        match s.title.as_deref().filter(|t| !t.trim().is_empty()) {
                            Some(t) => format!("#{} · {lang} · {t}", i + 1),
                            None => format!("#{} · {lang} · {codec}", i + 1),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let source_tc_fs = item.metadata.as_ref().and_then(|m| m.timecode.clone());
        let mut playlist_fs: Vec<FullscreenPlaylistItem> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .filter(|q| !q.is_downloading())
            .map(|q| FullscreenPlaylistItem {
                item_id: q.id,
                path: q.source_path.clone(),
                fps: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|r| r.as_f64()),
                duration: q.metadata.as_ref().and_then(|m| m.duration),
                trim: q.trim.clone(),
                crop: q.crop.clone(),
                adjustments: self.playback_adjustments(q),
                source_dimensions: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.oriented_dimensions()),
                source_timecode: q.metadata.as_ref().and_then(|m| m.timecode.clone()),
                audio_track_count: q
                    .metadata
                    .as_ref()
                    .map(|m| m.audio_streams.len())
                    .unwrap_or(0),
                audio_track_channels: q
                    .metadata
                    .as_ref()
                    .map(|m| {
                        m.audio_streams
                            .iter()
                            .map(|a| a.channels.unwrap_or(2).clamp(1, 8))
                            .collect()
                    })
                    .unwrap_or_default(),
                subtitle_track_count: q
                    .metadata
                    .as_ref()
                    .map(|m| m.subtitle_streams.len())
                    .unwrap_or(0),
                audio_track_labels: q
                    .metadata
                    .as_ref()
                    .map(|m| {
                        m.audio_streams
                            .iter()
                            .enumerate()
                            .map(|(i, a)| {
                                format!(
                                    "#{} · {} · {}",
                                    i + 1,
                                    a.language.as_deref().unwrap_or("und"),
                                    a.codec.as_deref().unwrap_or("audio")
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                subtitle_track_labels: q
                    .metadata
                    .as_ref()
                    .map(|m| {
                        m.subtitle_streams
                            .iter()
                            .enumerate()
                            .map(|(i, s)| {
                                format!(
                                    "#{} · {} · {}",
                                    i + 1,
                                    s.language.as_deref().unwrap_or("und"),
                                    s.title
                                        .as_deref()
                                        .or(s.codec.as_deref())
                                        .unwrap_or("sub")
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                has_alpha: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .is_some_and(|v| {
                        v.has_alpha
                            || v.pixel_format
                                .as_deref()
                                .is_some_and(amc_core::pixel_format_has_alpha)
                    }),
                bit_depth: q
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.bit_depth)
                    .unwrap_or(8) as u8,
                has_video: q.image_sequence.is_some()
                    || q.metadata.as_ref().is_none_or(|m| m.has_video()),
                loop_playback: q.loop_playback,
            })
            .collect();
        // Next and previous follow the queue as shown.
        let clip_order = self.clip_ids_in_queue_order();
        playlist_fs.sort_by_cached_key(|p| {
            clip_order
                .iter()
                .position(|id| *id == p.item_id)
                .unwrap_or(usize::MAX)
        });
        let playlist_idx_fs = playlist_fs
            .iter()
            .position(|e| e.item_id == item_id)
            .unwrap_or(0);

        let (tx, rx) = mpsc::channel::<(QueueItemId, TrimPlan)>();
        let sync_cb: Arc<dyn Fn(QueueItemId, TrimPlan) + Send + Sync> =
            Arc::new(move |id, next_trim| {
                let _ = tx.send((id, next_trim));
            });
        let (pos_tx, pos_rx) = mpsc::channel::<(QueueItemId, f64)>();
        let pos_sync_cb: Arc<dyn Fn(QueueItemId, f64) + Send + Sync> =
            Arc::new(move |id, pos_secs| {
                let _ = pos_tx.send((id, pos_secs));
            });
        let (loop_tx, loop_rx) = mpsc::channel::<(QueueItemId, bool)>();
        let loop_sync_cb: crate::fullscreen_player::LoopSyncCallback =
            Arc::new(move |id, loop_playback| {
                let _ = loop_tx.send((id, loop_playback));
            });
        let (vol_tx, vol_rx) = mpsc::channel::<(f64, bool)>();
        let vol_sync_cb: Arc<dyn Fn(f64, bool) + Send + Sync> =
            Arc::new(move |vol, muted| {
                let _ = vol_tx.send((vol, muted));
            });

        // Poll trim edits & close-time playback position emitted by the fullscreen player window
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(msg) => latest = Some(msg),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if let Some((id, next_trim)) = latest {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(it) = view.find_item_mut(id) {
                            it.trim = next_trim.clone();
                            let crop = it.crop.clone();
                            view.mpv_preview.update(cx, |pv, cx| {
                                pv.sync_item_edits(id, next_trim, crop, cx);
                            });
                            view.persist_last_session();
                            cx.notify();
                        }
                    });
                }
                let mut latest_pos = None;
                while let Ok(p) = pos_rx.try_recv() {
                    latest_pos = Some(p);
                }
                if let Some((pos_id, pos_secs)) = latest_pos {
                    let _ = this.update(cx, |view, cx| {
                        if view.selected_item_id == Some(pos_id) {
                            view.mpv_preview.update(cx, |pv, cx| {
                                pv.seek_absolute(pos_secs, cx);
                            });
                        }
                    });
                }
                let loop_changes: Vec<(QueueItemId, bool)> = loop_rx.try_iter().collect();
                if !loop_changes.is_empty() {
                    let _ = this.update(cx, |view, cx| {
                        for (id, loop_playback) in loop_changes {
                            view.set_item_loop_playback(id, loop_playback, cx);
                            view.mpv_preview.update(cx, |pv, cx| {
                                pv.sync_loop_playback(id, loop_playback, cx);
                            });
                        }
                    });
                }
                let mut latest_vol = None;
                while let Ok(v) = vol_rx.try_recv() {
                    latest_vol = Some(v);
                }
                if let Some((vol_pct, muted)) = latest_vol {
                    let _ = this.update(cx, |view, _cx| {
                        view.settings.fullscreen_player_volume = vol_pct.clamp(0.0, 150.0);
                        view.settings.fullscreen_player_muted = muted;
                        view.save_settings_safely();
                    });
                }
                if disconnected {
                    break;
                }
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(800.0), px(520.0))),
            #[cfg(target_os = "macos")]
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };

        let item_preset_fs = self
            .find_item(item_id)
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let fallback_dir_fs = self.settings.resolved_output_dir_for(&path, item_preset_fs);
        let out_dir_fs = self.settings.screenshot.resolve_output_dir(&fallback_dir_fs);
        let shot_settings_fs = self.settings.screenshot.clone();
        let shortcuts_fs = self.settings.shortcuts.clone();
        let tc_pref_fs = self.settings.preferred_timecode_display_mode;
        let vol_pct_fs = self.settings.fullscreen_player_volume.clamp(0.0, 150.0);
        let muted_fs = self.settings.fullscreen_player_muted;
        let _ = cx.open_window(options, move |window, cx| {
            let fs_entity = cx.new(|cx| {
                let mut fs = FullscreenPlayerView::new(
                    item_id,
                    path,
                    fps,
                    duration,
                    trim,
                    ffmpeg,
                    Some(sync_cb),
                    window,
                    cx,
                )
                .with_screenshot_config(out_dir_fs, shot_settings_fs)
                .with_shortcuts(shortcuts_fs)
                .with_media_context(
                    dims,
                    crop_fs,
                    adj_fs,
                    bit_depth,
                    has_alpha,
                    audio_tracks,
                    sub_tracks,
                )
                .with_has_video(has_video_fs)
                .with_loop_sync(loop_sync_cb)
                .with_track_labels(audio_track_labels, subtitle_track_labels)
                .with_audio_track_channels(audio_track_channels_fs, cx)
                .with_initial_position(handoff_pos_secs);
                if let Some(seq) = seq_fs {
                    fs = fs.with_sequence_playback(
                        PathBuf::from(seq.mpv_mf_url()),
                        seq.effective_fps(),
                        seq.associated_audio_path,
                        handoff_pos_secs,
                    );
                }
                fs.set_initial_preferences(
                    tc_pref_fs,
                    vol_pct_fs,
                    muted_fs,
                    Some(vol_sync_cb),
                    cx,
                );
                fs.set_playlist(
                    playlist_fs,
                    playlist_idx_fs,
                    source_tc_fs,
                    Some(pos_sync_cb),
                    cx,
                );
                fs
            });
            let is_native_metal = fs_entity.read(cx).is_native_metal();
            cx.new(|cx| {
                let root = gpui_kit::base::Root::new(fs_entity, window, cx);
                if is_native_metal {
                    root.bg(rgba(0x00000000))
                } else {
                    root
                }
            })
        });
    }

    /// Tells an open trim view whether loudness normalization applies to its clip, so the
    /// volume line and playback gain follow a change made in the Inspector or Settings.
    pub(super) fn sync_trim_view_loudness(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.mpv_preview.read(cx).active_item_id() else {
            return;
        };
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        let adjustments = item.adjustments.as_ref();
        let gain_db = adjustments.map(|a| a.audio_gain_db).unwrap_or(0.0);
        let export_volume_on = adjustments.is_some_and(MediaAdjustments::export_volume_on);
        let loudness_on = item
            .effective_loudness(&self.settings.preset_options.loudness)
            .is_enabled();
        self.mpv_preview.update(cx, |preview, cx| {
            preview.set_export_gain_state(gain_db, export_volume_on, loudness_on, cx);
        });
    }

    /// A clip's adjustments as the fullscreen player should hear them. Loudness normalization
    /// re-targets the export level, so its export volume is not played (Swift
    /// `loudnessOverridesVolume`); the trim view gets the same rule from `set_export_gain_state`.
    fn playback_adjustments(&self, item: &QueueItem) -> Option<MediaAdjustments> {
        let mut adjustments = item.adjustments.clone()?;
        if item
            .effective_loudness(&self.settings.preset_options.loudness)
            .is_enabled()
        {
            adjustments.audio_gain_db = 0.0;
        }
        Some(adjustments)
    }

    /// Stores the per-item loop flag toggled in the trim view or the fullscreen player.
    pub(super) fn set_item_loop_playback(
        &mut self,
        item_id: QueueItemId,
        loop_playback: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.find_item_mut(item_id)
            && item.loop_playback != loop_playback
        {
            item.loop_playback = loop_playback;
            cx.notify();
        }
    }

    pub(super) fn take_item_screenshot(
        &mut self,
        item_id: QueueItemId,
        timestamp_secs: f64,
        cx: &mut Context<Self>,
    ) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.mpv_preview
                .update(cx, |pv, cx| pv.set_capturing_screenshot(false, cx));
            self.status_notice = Some("ffmpeg unavailable for frame capture.".into());
            cx.notify();
            return;
        };
        let Some(item) = self.find_item(item_id).cloned() else {
            self.mpv_preview
                .update(cx, |pv, cx| pv.set_capturing_screenshot(false, cx));
            return;
        };
        let dims = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.oriented_dimensions());
        let bit_depth = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.bit_depth)
            .unwrap_or(8) as u8;
        let has_alpha = item
            .metadata
            .as_ref()
            .and_then(|m| m.primary_video())
            .and_then(|v| v.pixel_format.as_deref())
            .is_some_and(amc_core::pixel_format_has_alpha);
        let item_preset = item.effective_preset(self.selected_preset);
        let fallback_dir = self
            .settings
            .resolved_output_dir_for(&item.source_path, item_preset);
        let out_dir = self.settings.screenshot.resolve_output_dir(&fallback_dir);
        let shot_settings = self.settings.screenshot.clone();
        self.status_notice = Some("Capturing still frame…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    capture_frame_screenshot(
                        &ffmpeg,
                        &item.source_path,
                        timestamp_secs,
                        dims,
                        item.crop.as_ref(),
                        item.adjustments.as_ref(),
                        bit_depth,
                        has_alpha,
                        &shot_settings,
                        &out_dir,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(saved) => {
                        let name = saved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("still.png")
                            .to_string();
                        view.mpv_preview.update(cx, |pv, cx| {
                            pv.set_last_screenshot_path(saved.clone(), cx);
                        });
                        view.status_notice = Some(format!("Saved still frame: {name}"));
                    }
                    Err(e) => {
                        view.mpv_preview.update(cx, |pv, cx| {
                            pv.set_capturing_screenshot(false, cx);
                        });
                        view.status_notice = Some(format!("Still frame capture failed: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sync_merge_clips_from_queue(&mut self, cx: &mut Context<Self>) {
        let clips: Vec<MergeClip> = self
            .items
            .iter()
            .map(|item| {
                MergeClip::from_metadata(
                    item.id,
                    item.source_path.clone(),
                    item.trim.clone(),
                    item.metadata.as_ref(),
                )
            })
            .collect();
        let bins = self.binaries.clone();
        let out_dir = self.settings.output_dir.clone();
        let opts = self.settings.preset_options.clone();
        self.merge_view.update(cx, |mv, cx| {
            mv.sync_config(bins, out_dir, opts, cx);
            mv.set_clips(clips, cx);
        });
    }

    pub(super) fn open_transcription_for_item(&mut self, focus_id: Option<QueueItemId>, cx: &mut Context<Self>) {
        let options: Vec<TranscribeItemOption> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .map(|item| TranscribeItemOption {
                id: item.id,
                label: item.file_name(),
                path: item.source_path.clone(),
                trim: item.trim.clone(),
            })
            .collect();
        let bins = self.binaries.clone();
        let out_dir = self.settings.output_dir.clone();
        let target_id = focus_id
            .or(self.selected_item_id)
            .or_else(|| options.first().map(|i| i.id));
        let tc_pref = self.settings.preferred_timecode_display_mode;
        let log_scale = self.settings.trim_waveform_log_scale;
        self.mpv_preview.update(cx, |pv, cx| {
            pv.set_preferred_timecode_mode(tc_pref, cx);
            pv.set_waveform_log_scale(log_scale, cx);
        });
        self.transcription_view.update(cx, |tv, cx| {
            tv.sync_from_app(bins, out_dir, options, target_id, cx);
        });
        self.active_page = ActivePage::Transcribe;
        cx.notify();
    }

    pub(super) fn open_analytics_for_item(&mut self, focus_id: Option<QueueItemId>, cx: &mut Context<Self>) {
        let options: Vec<AnalyticsItemOption> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .map(|item| AnalyticsItemOption {
                id: item.id,
                label: item.file_name(),
                source_path: item.source_path.clone(),
                output_path: item.output_path.clone(),
                duration: item.metadata.as_ref().and_then(|m| m.duration),
                fps: item
                    .metadata
                    .as_ref()
                    .and_then(|m| m.primary_video())
                    .and_then(|v| v.frame_rate.as_ref())
                    .map(|r| r.as_f64()),
                source_range: amc_core::QualitySourceRange::from_trim(item.trim.start, item.trim.end),
                audio_streams: item.metadata.as_ref().map(|m| m.audio_streams.clone()).unwrap_or_default(),
                auto_quality: item.analytics_quality.clone(),
            })
            .collect();
        let bins = self.binaries.clone();
        let target_id = focus_id
            .or(self.selected_item_id)
            .or_else(|| self.items.first().map(|i| i.id));
        self.analytics_view.update(cx, |av, cx| {
            av.sync_from_app(bins, options, target_id, cx);
        });
        self.active_page = ActivePage::Analytics;
        cx.notify();
    }

    /// SwiftUI-style Preview & Trim modal sheet (`SCR-20261210-qdnz`) with Quiet polish.
    pub(super) fn render_preview_sheet(&self, item_id: QueueItemId, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Preview".to_string());
        let dur_summary = item
            .and_then(|i| {
                let dur = i.metadata.as_ref()?.duration?;
                let start = i.trim.start.unwrap_or(0.0);
                let end = i.trim.end.unwrap_or(dur);
                let trimmed = (end - start).max(0.0);
                Some(format!(
                    "Input Duration: {}  |  Trimmed duration: {}",
                    format_duration(dur),
                    format_duration(trimmed)
                ))
            })
            .unwrap_or_else(|| "J/K/L scrub · I/O set trim in/out".to_string());

        div()
            .id("preview-sheet-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .p_5()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(960.0))
                    .max_h_full()
                    .p_4()
                    .rounded(px(14.0))
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .id("preview-sheet-scroll")
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(self.mpv_preview.clone()),
                    )
                    .child(design::divider_h())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .truncate()
                                            .child(file_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(dur_summary),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .items_end()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .child("Keyboard shortcuts:"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child({
                                                        let keys = &self.settings.shortcuts;
                                                        let k = |cmd: ShortcutCommand| {
                                                            keys.binding_for(cmd).display_label()
                                                        };
                                                        format!(
                                                            "J/K/L: scrub  |  {}/{}: trim  |  {}: crop  |  {}: still",
                                                            k(ShortcutCommand::PreviewSetIn),
                                                            k(ShortcutCommand::PreviewSetOut),
                                                            k(ShortcutCommand::PreviewToggleCropMode),
                                                            k(ShortcutCommand::PreviewScreenshot),
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("preview-sheet-close")
                                            .w(px(30.0))
                                            .h(px(30.0))
                                            .rounded(design::radius::PILL)
                                            .bg(design::surface::CAPSULE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                                this.active_sheet = None;
                                                cx.notify();
                                            }))
                                            .child(icon(AmcIcon::Close, 14.0, fg)),
                                    ),
                            ),
                    ),
            )
    }

}

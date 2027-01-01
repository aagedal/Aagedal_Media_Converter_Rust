use super::merge_clips::{MERGE_CLIPS_HELP, MergeClipsState, is_merge_eligible};
use crate::queue_card::DraggedQueueCard;
use amc_core::queue_order::QueueEntry;
use super::*;

impl Render for ConverterAppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_queue_order();
        if self.status_notice != self.status_notice_tracked {
            self.status_notice_tracked = self.status_notice.clone();
            self.status_notice_gen = self.status_notice_gen.wrapping_add(1);
            if self.status_notice.is_some() {
                let notice_gen = self.status_notice_gen;
                self._status_notice_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(4))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if view.status_notice_gen == notice_gen {
                            view.status_notice = None;
                            view.status_notice_tracked = None;
                            cx.notify();
                        }
                    });
                }));
            } else {
                self._status_notice_task = None;
            }
        }
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let has_waiting_groups = self.groups.iter().any(|g| g.has_waiting_work());
        let has_resettable_groups = self
            .groups
            .iter()
            .any(|g| g.effective_status().is_terminal() || g.items.iter().any(|i| i.status.is_terminal()));
        let can_start = (QueueState::has_waiting(&self.items) || has_waiting_groups)
            && !self.is_converting;
        let has_resettable = QueueState::has_resettable(&self.items) || has_resettable_groups;
        // Swift `evaluateMergeClipsState` turns the Merge Clips toggle off when the
        // clips can no longer be merged (or a conversion runs).
        let merge_clips_state = self.merge_clips_state();
        if matches!(merge_clips_state, MergeClipsState::Unavailable(_)) {
            self.merge_clips_enabled = false;
        }
        let merge_clips_active = self.merge_clips_enabled && merge_clips_state.is_available();

        let overall =
            (QueueState::overall_progress_with_groups(&self.items, &self.groups) * 100.0) as f32;

        let desired_title = if self.is_converting {
            format!("{overall:.0}% · Converting — Aagedal Media Converter")
        } else {
            "Aagedal Media Converter".to_string()
        };
        if self.active_page != self.last_synced_page {
            let prev_page = self.last_synced_page;
            self.last_synced_page = self.active_page;
            if prev_page == ActivePage::Merge {
                self.merge_view.update(cx, |mv, cx| mv.pause_playback(cx));
            }
            if prev_page == ActivePage::Settings {
                self.settings_view.update(cx, |sv, cx| {
                    sv.cancel_shortcut_recording(cx);
                    sv.set_page_visible(false, cx);
                });
            }
            if self.active_page == ActivePage::Settings {
                self.settings_view
                    .update(cx, |sv, cx| sv.set_page_visible(true, cx));
            }
        }
        if self.last_window_title != desired_title {
            window.set_window_title(&desired_title);
            self.last_window_title = desired_title;
        }

        let waiting_count = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Waiting)
            .count()
            + self.groups.iter().filter(|g| g.has_waiting_work()).count();
        let done_count = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Done)
            .count()
            + self
                .groups
                .iter()
                .filter(|g| g.effective_status() == ConversionStatus::Done)
                .count();

        let watch_pending_count = self
            .watch_scanner
            .try_lock()
            .map(|g| g.pending_files().len())
            .unwrap_or(self.watch_pending_count);
        let entity = cx.entity().clone();
        let on_queue_page = self.active_page == ActivePage::Queue;
        let shown_group_entries: Vec<QueueEntry> = self
            .groups
            .iter()
            .filter(|g| {
                self.queue_filter.matches(g.effective_status()) && self.group_matches_queue_search(g)
            })
            .map(|g| QueueEntry::Group(g.id))
            .collect();
        let shown_item_entries: Vec<QueueEntry> = self
            .items
            .iter()
            .filter(|item| {
                self.queue_filter.matches(item.status) && self.item_matches_queue_search(item)
            })
            .map(|item| QueueEntry::Item(item.id))
            .collect();
        let group_cards: Vec<AnyElement> = if on_queue_page {
            self.groups
                .iter()
                .filter(|g| {
                    self.queue_filter.matches(g.effective_status())
                        && self.group_matches_queue_search(g)
                })
                .map(|group| {
                let e_sel = entity.clone();
                let e_enc_grp = entity.clone();
                let e_exp = entity.clone();
                let e_con = entity.clone();
                let e_seq = entity.clone();
                let e_tl = entity.clone();
                let e_add = entity.clone();
                let e_sort = entity.clone();
                let e_ung = entity.clone();
                let e_rev = entity.clone();
                let e_cp = entity.clone();
                let e_rst = entity.clone();
                let e_rm = entity.clone();
                let e_drop_card = entity.clone();
                let e_drop_ext = entity.clone();
                let e_cprev = entity.clone();
                let e_crst = entity.clone();
                let e_cext = entity.clone();
                let e_crm = entity.clone();
                let e_cmv = entity.clone();
                let e_crev = entity.clone();
                let e_cctx = entity.clone();
                let e_greord = entity.clone();

                let e_ctx = entity.clone();
                let e_ren = entity.clone();
                let e_gpreset = entity.clone();
                let e_gup = entity.clone();
                let e_gup_cancel = entity.clone();
                let e_gsrt = entity.clone();
                let e_gqc = entity.clone();
                let callbacks = GroupCardCallbacks {
                    on_select: Box::new(move |gid, window, cx| {
                        e_sel.update(cx, |this, cx| {
                            this.select_group(gid, window, cx);
                        });
                    }),
                    on_context_menu: Box::new(move |gid, pos, _, cx| {
                        e_ctx.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.context_menu = Some(QueueContextMenu::Group {
                                id: gid,
                                position: pos,
                            });
                            cx.notify();
                        });
                    }),
                    on_encode_group: Box::new(move |gid, _, cx| {
                        e_enc_grp.update(cx, |this, cx| {
                            this.start_single_group_conversion(gid, cx);
                        });
                    }),
                    on_start_inline_rename: Box::new(move |gid, window, cx| {
                        e_ren.update(cx, |this, cx| {
                            this.start_inline_rename_group(gid, window, cx);
                        });
                    }),
                    on_preset_override: Box::new(move |gid, _, cx| {
                        e_gpreset.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.show_preset_drawer = false;
                            this.preset_override_target = Some(PresetOverrideTarget::Group(gid));
                            cx.notify();
                        });
                    }),
                    on_toggle_expand: Box::new(move |gid, _, cx| {
                        e_exp.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.is_expanded = !g.is_expanded;
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_concat: Box::new(move |gid, _, cx| {
                        e_con.update(cx, |this, cx| {
                            let global_preset = this.selected_preset;
                            let opts = this.settings.preset_options.clone();
                            let eff_tpl = this.settings.effective_filename_template().to_string();
                            let eff_proc = this.settings.effective_filename_processing();
                            let fallback_out = this.settings.output_dir.clone();
                            let out_dir = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.items.first().map(|i| (i.source_path.clone(), g.effective_preset(global_preset))))
                                .map(|(src, p)| this.settings.resolved_output_dir_for(&src, p))
                                .unwrap_or(fallback_out);
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.concat_enabled = !g.concat_enabled;
                                if g.concat_enabled {
                                    g.sequential_naming_enabled = false;
                                }
                                g.normalize_sequential_naming();
                                g.assign_collision_indices_with_processing(
                                    &out_dir,
                                    global_preset,
                                    &opts,
                                    &eff_tpl,
                                    &eff_proc,
                                );
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_sequential: Box::new(move |gid, _, cx| {
                        e_seq.update(cx, |this, cx| {
                            let global_preset = this.selected_preset;
                            let opts = this.settings.preset_options.clone();
                            let eff_tpl = this.settings.effective_filename_template().to_string();
                            let eff_proc = this.settings.effective_filename_processing();
                            let fallback_out = this.settings.output_dir.clone();
                            let out_dir = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.items.first().map(|i| (i.source_path.clone(), g.effective_preset(global_preset))))
                                .map(|(src, p)| this.settings.resolved_output_dir_for(&src, p))
                                .unwrap_or(fallback_out);
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.sequential_naming_enabled = !g.sequential_naming_enabled;
                                if g.sequential_naming_enabled {
                                    g.concat_enabled = false;
                                }
                                g.normalize_sequential_naming();
                                g.assign_collision_indices_with_processing(
                                    &out_dir,
                                    global_preset,
                                    &opts,
                                    &eff_tpl,
                                    &eff_proc,
                                );
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_upload: Box::new(move |gid, window, cx| {
                        let retry_failed = window.modifiers().alt;
                        e_gup.update(cx, |this, cx| {
                            if retry_failed {
                                // Alt-click retries the group's failed uploads (Swift
                                // `toggleGroupUpload(optionPressed: true)`).
                                let Some(g) = this.groups.iter().find(|g| g.id == gid) else {
                                    return;
                                };
                                let mut candidates: Vec<PathBuf> = g.output_path.iter().cloned().collect();
                                let mut failed: Vec<PathBuf> = Vec::new();
                                for i in &g.items {
                                    let target = if i.upload_source_file {
                                        Some(i.source_path.clone())
                                    } else {
                                        i.output_path.clone()
                                    };
                                    let Some(target) = target else { continue };
                                    if matches!(i.upload_status, FollowUpStatus::Failed(_)) {
                                        failed.push(target);
                                    } else {
                                        candidates.push(target);
                                    }
                                }
                                for p in this.upload_view.read(cx).failed_upload_paths(&candidates) {
                                    if !failed.contains(&p) {
                                        failed.push(p);
                                    }
                                }
                                if failed.is_empty() {
                                    this.status_notice = Some("No failed uploads in this group.".into());
                                } else {
                                    this.status_notice =
                                        Some(format!("Retrying {} failed upload(s).", failed.len()));
                                    this.upload_view.update(cx, |uv, cx| {
                                        for p in failed {
                                            uv.enqueue_upload(p, cx);
                                        }
                                    });
                                }
                                cx.notify();
                                return;
                            }
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.upload_enabled = !g.upload_enabled;
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_cancel_upload: Box::new(move |gid, _, cx| {
                        e_gup_cancel.update(cx, |this, cx| {
                            let paths: Vec<PathBuf> = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .map(|g| {
                                    let mut ps: Vec<PathBuf> = g
                                        .items
                                        .iter()
                                        .filter_map(|i| i.output_path.clone())
                                        .collect();
                                    if let Some(out) = &g.output_path {
                                        ps.push(out.clone());
                                    }
                                    ps
                                })
                                .unwrap_or_default();
                            if !paths.is_empty() {
                                this.upload_view.update(cx, |uv, cx| {
                                    uv.cancel_uploads_for_paths(&paths, cx);
                                });
                            }
                            cx.notify();
                        });
                    }),
                    on_toggle_transcription: Box::new(move |gid, _, cx| {
                        e_gsrt.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.transcription_enabled = !g.transcription_enabled;
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_analytics: Box::new(move |gid, _, cx| {
                        e_gqc.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                g.analytics_enabled = !g.analytics_enabled;
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_open_timeline: Box::new(move |gid, window, cx| {
                        e_tl.update(cx, |this, cx| {
                            this.open_group_in_timeline(gid, window, cx);
                        });
                    }),
                    on_add_files: Box::new(move |gid, _, cx| {
                        e_add.update(cx, |this, cx| {
                            this.open_add_files_to_group_dialog(gid, cx);
                        });
                    }),
                    on_sort: Box::new(move |gid, _, cx| {
                        e_sort.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                let next = g
                                    .last_sort_mode
                                    .map(GroupSortMode::next)
                                    .unwrap_or(GroupSortMode::NameAsc);
                                g.sort_items(next);
                                this.status_notice =
                                    Some(format!("Sorted \"{}\" by {}.", g.name, next.label()));
                                cx.notify();
                            }
                        });
                    }),
                    on_ungroup: Box::new(move |gid, _, cx| {
                        e_ung.update(cx, |this, cx| this.ungroup_in_place(gid, cx));
                    }),
                    on_reveal_output: Box::new(move |gid, _, cx| {
                        e_rev.update(cx, |this, _| {
                            if let Some(path) = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.output_path.as_ref())
                            {
                                crate::reveal_path_on_disk(path);
                            }
                        });
                    }),
                    on_copy_output: Box::new(move |gid, _, cx| {
                        e_cp.update(cx, |this, cx| {
                            if let Some(path) = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.output_path.as_ref())
                            {
                                let s = path.display().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                                this.status_notice = Some(format!("Copied path: {s}"));
                                cx.notify();
                            }
                        });
                    }),
                    on_reset: Box::new(move |gid, _, cx| {
                        e_rst.update(cx, |this, cx| {
                            let clear_edits = this.settings.reset_clears_edits;
                            let sel_id = this.selected_item_id;
                            let mut synced_selected = None;
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid)
                                && g.effective_status() != ConversionStatus::Converting
                            {
                                g.reset();
                                if clear_edits {
                                    for item in &mut g.items {
                                        Self::reset_item_with_policy(item, true);
                                        if sel_id == Some(item.id) {
                                            synced_selected =
                                                Some((item.id, item.trim.clone(), item.crop.clone()));
                                        }
                                    }
                                }
                                if let Some((id, trim, crop)) = synced_selected {
                                    this.mpv_preview.update(cx, |pv, cx| {
                                        pv.sync_item_edits(id, trim, crop, cx);
                                    });
                                }
                                cx.notify();
                            }
                        });
                    }),
                    on_remove: Box::new(move |gid, _, cx| {
                        e_rm.update(cx, |this, cx| {
                            this.confirm_action = Some(ConfirmAction::DeleteGroup(gid));
                            cx.notify();
                        });
                    }),
                    on_drop_queue_card: Box::new(move |gid, item_id, window, cx| {
                        e_drop_card.update(cx, |this, cx| {
                            this.drop_queue_items_into_group(gid, item_id, window, cx);
                        });
                    }),
                    on_drop_external_paths: Box::new(move |gid, paths, _, cx| {
                        e_drop_ext.update(cx, |this, cx| {
                            this.add_paths_to_group(gid, paths, cx);
                        });
                    }),
                    on_child_preview: Rc::new(move |_, cid, window, cx| {
                        e_cprev.update(cx, |this, cx| {
                            this.preview_item(cid, window, cx);
                        });
                    }),
                    on_child_reset: Rc::new(move |gid, cid, _, cx| {
                        e_crst.update(cx, |this, cx| {
                            let clear_edits = this.settings.reset_clears_edits;
                            let sel_id = this.selected_item_id;
                            let mut synced_selected = None;
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid)
                                && let Some(item) = g.items.iter_mut().find(|i| i.id == cid)
                                && item.status.is_terminal()
                            {
                                Self::reset_item_with_policy(item, clear_edits);
                                if clear_edits && sel_id == Some(cid) {
                                    synced_selected =
                                        Some((cid, item.trim.clone(), item.crop.clone()));
                                }
                                if let Some((id, trim, crop)) = synced_selected {
                                    this.mpv_preview.update(cx, |pv, cx| {
                                        pv.sync_item_edits(id, trim, crop, cx);
                                    });
                                }
                                cx.notify();
                            }
                        });
                    }),
                    on_child_extract: Rc::new(move |gid, cid, _, cx| {
                        e_cext.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid)
                                && let Some(pos) = g.items.iter().position(|i| i.id == cid)
                            {
                                let was_seq = g.sequential_naming_enabled;
                                let mut item = g.items.remove(pos);
                                if was_seq {
                                    item.custom_output_stem = None;
                                }
                                if g.sequential_naming_enabled {
                                    g.normalize_sequential_naming();
                                }
                                let is_empty = g.items.is_empty();
                                this.items.push(item);
                                if is_empty {
                                    this.groups.retain(|grp| grp.id != gid);
                                    if this.selected_group_id == Some(gid) {
                                        this.selected_group_id = None;
                                    }
                                }
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_child_remove: Rc::new(move |gid, cid, window, cx| {
                        e_crm.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                if g.items
                                    .iter()
                                    .any(|i| i.id == cid && i.status == ConversionStatus::Converting)
                                {
                                    return;
                                }
                                g.items.retain(|i| i.id != cid);
                                if g.sequential_naming_enabled {
                                    g.normalize_sequential_naming();
                                }
                                let is_empty = g.items.is_empty();
                                this.thumbnails.remove(&cid);
                                if this.selected_item_id == Some(cid) {
                                    this.selected_item_id = None;
                                    this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                    this.clear_inspector_inputs(window, cx);
                                }
                                if is_empty {
                                    this.groups.retain(|grp| grp.id != gid);
                                    if this.selected_group_id == Some(gid) {
                                        this.selected_group_id = None;
                                    }
                                }
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_child_move: Rc::new(move |gid, idx, delta, _, cx| {
                        e_cmv.update(cx, |this, cx| {
                            if let Some(g) = this.groups.iter_mut().find(|g| g.id == gid) {
                                let new_idx = idx as isize + delta;
                                if new_idx >= 0 && (new_idx as usize) < g.items.len() {
                                    g.items.swap(idx, new_idx as usize);
                                    if g.sequential_naming_enabled {
                                        g.normalize_sequential_naming();
                                    }
                                    cx.notify();
                                }
                            }
                        });
                    }),
                    on_child_reveal: Rc::new(move |gid, cid, _, cx| {
                        e_crev.update(cx, |this, _| {
                            if let Some(path) = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid)
                                .and_then(|g| g.items.iter().find(|i| i.id == cid))
                                .and_then(|i| i.output_path.as_ref())
                            {
                                crate::reveal_path_on_disk(path);
                            }
                        });
                    }),
                    on_reorder_group: Box::new(move |src_gid, dst_gid, _, cx| {
                        e_greord.update(cx, |this, cx| {
                            this.drop_group_in_queue(src_gid, Some(QueueEntry::Group(dst_gid)), cx);
                        });
                    }),
                    on_child_context_menu: Rc::new(move |cid, position, _, cx| {
                        e_cctx.update(cx, |this, cx| {
                            this.context_menu = Some(QueueContextMenu::Item { id: cid, position });
                            cx.notify();
                        });
                    }),
                };

                let grp_preset = group.effective_preset(self.selected_preset);
                let grp_out_dir = group
                    .items
                    .first()
                    .map(|i| self.settings.resolved_output_dir_for(&i.source_path, grp_preset))
                    .unwrap_or_else(|| self.settings.output_dir.clone());
                let grp_rename_input = (self.inline_rename_group_id == Some(group.id))
                    .then_some(&self.inline_rename_input);
                let grp_upload_paths: Vec<PathBuf> = if group.concat_enabled {
                    group.output_path.iter().cloned().collect()
                } else {
                    group
                        .items
                        .iter()
                        .filter_map(|i| i.output_path.clone())
                        .collect()
                };
                let grp_upload_summary = (!grp_upload_paths.is_empty()).then(|| {
                    self.upload_view
                        .read(cx)
                        .upload_summary_for_paths(&grp_upload_paths)
                });
                render_group_card(
                    group,
                    &self.thumbnails,
                    self.selected_group_id == Some(group.id),
                    self.is_converting,
                    self.settings.compact_queue_view,
                    grp_upload_summary,
                    grp_rename_input,
                    &grp_out_dir,
                    self.selected_preset,
                    &self.settings.preset_options,
                    self.settings.overwrite_existing,
                    callbacks,
                    cx,
                )
                .into_any_element()
            })
            .collect()
        } else {
            Vec::new()
        };

        let agent_cards = if on_queue_page {
            self.render_agent_job_cards(cx)
        } else {
            Vec::new()
        };
        // Both lists were built with the same filters as the entry lists above.
        let mut group_cards_by_entry: std::collections::HashMap<QueueEntry, AnyElement> =
            shown_group_entries.into_iter().zip(group_cards).collect();
        let multi_select_active = self.selected_item_ids.len() >= 2;
        let eff_proc = self.settings.effective_filename_processing();
        let date_tag_shortcut = self
            .settings
            .shortcuts
            .binding_for(ShortcutCommand::ToggleDateTag)
            .display_label();
        let cards: Vec<AnyElement> = if on_queue_page {
            self.items
                .iter()
                .filter(|item| {
                    self.queue_filter.matches(item.status) && self.item_matches_queue_search(item)
                })
                .map(|item| {
                let e_select = entity.clone();
                let e_ctx = entity.clone();
                let e_encode_item = entity.clone();
                let e_preset_ovr = entity.clone();
                let e_pkg_meta = entity.clone();
                let e_preview = entity.clone();
                let e_fs_play = entity.clone();
                let e_tc = entity.clone();
                let e_audio = entity.clone();
                let e_inspector = entity.clone();
                let e_meta_pop = entity.clone();
                let e_ocr_pick = entity.clone();
                let e_wf_toggle = entity.clone();
                let e_wf_bg = entity.clone();
                let e_inline_comment = entity.clone();
                let e_inline_rename = entity.clone();
                let e_err_details = entity.clone();
                let e_mute = entity.clone();
                let e_transcribe = entity.clone();
                let e_analytics = entity.clone();
                let e_upload = entity.clone();
                let e_metadata = entity.clone();
                let e_reveal = entity.clone();
                let e_copy = entity.clone();
                let e_reorder = entity.clone();
                let e_drop_group = entity.clone();
                let e_reset = entity.clone();
                let e_cancel = entity.clone();
                let e_cancel_sub = entity.clone();
                let e_reencode = entity.clone();
                let e_date = entity.clone();
                let e_remove = entity.clone();
                let e_download = entity.clone();

                let e_cancel_analytics = entity.clone();
                let e_recursive = entity.clone();
                let callbacks = QueueCardCallbacks {
                    on_select: Box::new(move |id, modifiers, window, cx| {
                        e_select.update(cx, |this, cx| {
                            this.handle_card_select(id, modifiers, window, cx);
                        });
                    }),
                    on_context_menu: Box::new(move |id, pos, _, cx| {
                        e_ctx.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.context_menu = Some(QueueContextMenu::Item { id, position: pos });
                            cx.notify();
                        });
                    }),
                    on_encode_item: Box::new(move |id, _, cx| {
                        e_encode_item.update(cx, |this, cx| {
                            this.start_conversion_interactive(ConversionTarget::SingleItem(id), cx);
                        });
                    }),
                    on_preset_override: Box::new(move |id, _, cx| {
                        e_preset_ovr.update(cx, |this, cx| {
                            this.show_tools_menu = false;
                            this.show_preset_drawer = false;
                            // Swift `canOverridePreset`: merging needs one shared preset.
                            if this.is_merging_ungrouped_items()
                                && this.items.iter().any(|i| i.id == id && is_merge_eligible(i))
                            {
                                this.status_notice =
                                    Some("Merged clips all use the queue preset.".to_string());
                                cx.notify();
                                return;
                            }
                            this.preset_override_target = Some(PresetOverrideTarget::Item(id));
                            cx.notify();
                        });
                    }),
                    on_package_metadata: Box::new(move |id, window, cx| {
                        e_pkg_meta.update(cx, |this, cx| {
                            this.open_package_metadata_for_item(id, window, cx);
                        });
                    }),
                    on_preview: Box::new(move |id, window, cx| {
                        e_preview.update(cx, |this, cx| {
                            this.preview_item(id, window, cx);
                        });
                    }),
                    on_fullscreen_play: Box::new(move |id, _, cx| {
                        e_fs_play.update(cx, |this, cx| {
                            this.open_fullscreen_player(id, cx);
                        });
                    }),
                    on_timecode: Box::new(move |id, window, cx| {
                        e_tc.update(cx, |this, cx| {
                            this.open_timecode_sheet(id, window, cx);
                        });
                    }),
                    on_audio_routing: Box::new(move |id, window, cx| {
                        e_audio.update(cx, |this, cx| {
                            this.open_audio_routing_sheet(id, window, cx);
                        });
                    }),
                    on_inspector: Box::new(move |id, window, cx| {
                        e_inspector.update(cx, |this, cx| {
                            this.open_inspector_sheet(id, window, cx);
                        });
                    }),
                    on_open_metadata_popover: Box::new(move |id, window, cx| {
                        e_meta_pop.update(cx, |this, cx| {
                            this.open_metadata_popover(id, window, cx);
                        });
                    }),
                    on_open_ocr_picker: Box::new(move |id, mods, window, cx| {
                        e_ocr_pick.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Ocr, window, cx);
                            } else if mods.alt {
                                if let Some(src) = this.find_item(id).map(|i| i.source_path.clone()) {
                                    if let Some(it) = this.find_item_mut(id) {
                                        it.subtitle_method = SubtitleConversionMethod::BitmapOcr;
                                    }
                                    this.spawn_post_conversion_transcription(
                                        id,
                                        src.clone(),
                                        false,
                                        false,
                                        src,
                                        false,
                                        cx,
                                    );
                                    this.status_notice = Some("Started standalone Bitmap OCR SRT generation.".into());
                                }
                            } else {
                                this.active_sheet =
                                    Some(ActiveSheet::TrackPicker(id, TrackPickerMode::BitmapOcr));
                            }
                            cx.notify();
                        });
                    }),
                    on_toggle_waveform_video: Box::new(move |id, _, cx| {
                        e_wf_toggle.update(cx, |this, cx| {
                            if let Some(it) = this.find_item_mut(id) {
                                it.waveform_video_enabled = !it.waveform_video_enabled;
                            }
                            this.persist_last_session();
                            cx.notify();
                        });
                    }),
                    on_pick_waveform_bg: Box::new(move |id, _, cx| {
                        e_wf_bg.update(cx, |this, cx| {
                            this.pick_waveform_bg_for_item(id, cx);
                        });
                    }),
                    on_start_inline_comment: Box::new(move |id, window, cx| {
                        e_inline_comment.update(cx, |this, cx| {
                            this.start_inline_comment(id, window, cx);
                        });
                    }),
                    on_start_inline_rename: Box::new(move |id, window, cx| {
                        e_inline_rename.update(cx, |this, cx| {
                            this.start_inline_rename_item(id, window, cx);
                        });
                    }),
                    on_error_details: Box::new(move |id, _, cx| {
                        e_err_details.update(cx, |this, cx| {
                            this.active_sheet = Some(ActiveSheet::ErrorDetails(id));
                            cx.notify();
                        });
                    }),
                    on_toggle_mute: Box::new(move |id, _, cx| {
                        e_mute.update(cx, |this, cx| {
                            this.toggle_mute_for_item(id, cx);
                        });
                    }),
                    on_transcribe: Box::new(move |id, mods, window, cx| {
                        e_transcribe.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Transcription, window, cx);
                            } else if mods.alt {
                                if let Some(src) = this.find_item(id).map(|i| i.source_path.clone()) {
                                    if let Some(it) = this.find_item_mut(id) {
                                        it.subtitle_method = SubtitleConversionMethod::Whisper;
                                    }
                                    this.spawn_post_conversion_transcription(
                                        id,
                                        src.clone(),
                                        false,
                                        false,
                                        src,
                                        false,
                                        cx,
                                    );
                                    this.status_notice = Some("Started standalone Whisper SRT generation.".into());
                                }
                            } else if mods.shift {
                                this.open_transcription_for_item(Some(id), cx);
                            } else {
                                this.open_subtitle_routing_sheet(id, window, cx);
                            }
                        });
                    }),
                    on_analytics: Box::new(move |id, mods, window, cx| {
                        e_analytics.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Analytics, window, cx);
                            } else {
                                this.open_analytics_for_item(Some(id), cx);
                            }
                        });
                    }),
                    on_upload: Box::new(move |id, mods, window, cx| {
                        e_upload.update(cx, |this, cx| {
                            if mods.shift && (mods.platform || mods.control) {
                                this.open_settings_tab(crate::settings_view::SettingsTab::Upload, window, cx);
                            } else if !(this.settings.rclone.is_ready() && this.binaries.rclone.is_some()) {
                                // Swift disables the button until upload is configured.
                                this.status_notice =
                                    Some("Configure an upload destination first.".into());
                                this.active_page = ActivePage::Upload;
                                cx.notify();
                            } else if mods.alt {
                                // Alt-click: upload the source file, starting right away.
                                let mut upload_now = None;
                                if let Some(it) = this.find_item_mut(id) {
                                    it.upload_source_file = !it.upload_source_file;
                                    if it.upload_source_file {
                                        it.auto_upload = true;
                                        upload_now = Some(it.source_path.clone());
                                    }
                                    let on = it.upload_source_file;
                                    this.status_notice = Some(if on {
                                        "Uploading the original source file.".into()
                                    } else {
                                        "Upload switched to encoded output file.".into()
                                    });
                                }
                                if let Some(path) = upload_now {
                                    this.upload_view.update(cx, |uv, cx| uv.enqueue_upload(path, cx));
                                }
                                this.persist_last_session();
                                cx.notify();
                            } else if let Some(it) = this.find_item_mut(id) {
                                // Plain click toggles upload after encoding (Swift `uploadEnabled`).
                                it.auto_upload = !it.auto_upload;
                                if !it.auto_upload {
                                    it.upload_source_file = false;
                                }
                                let on = it.auto_upload;
                                this.status_notice = Some(if on {
                                    "Upload after encoding enabled.".into()
                                } else {
                                    "Upload after encoding disabled.".into()
                                });
                                this.persist_last_session();
                                cx.notify();
                            }
                        });
                    }),
                    on_metadata: Box::new(move |id, _, cx| {
                        e_metadata.update(cx, |this, cx| {
                            let all_meta_items: Vec<QueueItem> = this
                                .items
                                .iter()
                                .chain(this.groups.iter().flat_map(|g| g.items.iter()))
                                .cloned()
                                .collect();
                            this.metadata_view.open_for_item(id, &all_meta_items);
                            this.active_page = ActivePage::Metadata;
                            cx.notify();
                        });
                    }),
                    on_reveal: Box::new(move |id, _, cx| {
                        e_reveal.update(cx, |this, cx| {
                            this.reveal_output_for_item(id, cx);
                        });
                    }),
                    on_copy_path: Box::new(move |id, _, cx| {
                        e_copy.update(cx, |this, cx| {
                            if let Some((path, _)) = this
                                .find_item(id)
                                .and_then(|i| i.quick_action_file_path())
                            {
                                let text = path.display().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                this.status_notice = Some(format!("Copied path: {text}"));
                                cx.notify();
                            }
                        });
                    }),
                    on_reorder: Box::new(move |dragged_id, target_id, _, cx| {
                        e_reorder.update(cx, |this, cx| {
                            this.drop_queue_items_on_item(dragged_id, Some(target_id), cx);
                        });
                    }),
                    on_drop_group: Box::new(move |gid, target_id, _, cx| {
                        e_drop_group.update(cx, |this, cx| {
                            this.drop_group_in_queue(gid, Some(QueueEntry::Item(target_id)), cx);
                        });
                    }),
                    on_toggle_date_tag: Box::new(move |id, _, cx| {
                        e_date.update(cx, |this, cx| {
                            if let Some(it) = this.find_item_mut(id) {
                                it.include_date_tag = !it.include_date_tag;
                                cx.notify();
                            }
                        });
                    }),
                    on_cancel_item: Box::new(move |id, _, cx| {
                        e_cancel.update(cx, |this, cx| {
                            this.cancel_single_item(id, cx);
                        });
                    }),
                    on_cancel_subtitle: Box::new(move |id, _, cx| {
                        e_cancel_sub.update(cx, |this, cx| {
                            if let Some(flag) = this.item_subtitle_cancel_flags.get(&id) {
                                flag.store(true, Ordering::Relaxed);
                            }
                            if let Some(it) = this.find_item_mut(id)
                                && matches!(
                                    it.subtitle_status,
                                    FollowUpStatus::Running(_) | FollowUpStatus::Pending
                                )
                            {
                                it.subtitle_status = FollowUpStatus::Running("Cancelling...".into());
                                cx.notify();
                            }
                        });
                    }),
                    on_reencode_output: Box::new(move |id, _, cx| {
                        e_reencode.update(cx, |this, cx| {
                            this.reencode_completed_output(id, cx);
                        });
                    }),
                    on_reset: Box::new(move |id, alt_held, _, cx| {
                        e_reset.update(cx, |this, cx| {
                            let clear_edits = this.settings.reset_clears_edits ^ alt_held;
                            let sel_id = this.selected_item_id;
                            let mut synced_selected = None;
                            if let Some(it) = this.find_item_mut(id)
                                && it.status.is_terminal()
                            {
                                Self::reset_item_with_policy(it, clear_edits);
                                if clear_edits && sel_id == Some(id) {
                                    synced_selected =
                                        Some((id, it.trim.clone(), it.crop.clone()));
                                }
                                if let Some((sid, trim, crop)) = synced_selected {
                                    this.mpv_preview.update(cx, |pv, cx| {
                                        pv.sync_item_edits(sid, trim, crop, cx);
                                    });
                                }
                                cx.notify();
                            }
                        });
                    }),
                    on_remove: Box::new(move |id, window, cx| {
                        e_remove.update(cx, |this, cx| {
                            if this
                                .items
                                .iter()
                                .any(|i| i.id == id && i.status == ConversionStatus::Converting)
                            {
                                this.status_notice = Some(
                                    "Cannot remove an item while it is actively encoding. Stop conversion first."
                                        .to_string(),
                                );
                                cx.notify();
                                return;
                            }
                            if let Some(dl_job_id) = this
                                .items
                                .iter()
                                .find(|i| i.id == id && i.is_downloading())
                                .and_then(|i| i.download.as_ref().map(|d| d.job_id))
                            {
                                this.download_view.update(cx, |dv, cx| {
                                    dv.cancel_job_or_scheduled(dl_job_id, cx);
                                });
                            }
                            this.items.retain(|i| i.id != id);
                            this.thumbnails.remove(&id);
                            this.selected_item_ids.remove(&id);
                            if this.inline_comment_item_id == Some(id) {
                                this.inline_comment_item_id = None;
                            }
                            if this.selected_item_id == Some(id) {
                                this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                if let Some(next_id) = this.items.first().map(|i| i.id) {
                                    this.select_item(next_id, window, cx);
                                } else {
                                    this.selected_item_id = None;
                                    this.clear_inspector_inputs(window, cx);
                                }
                            }
                            this.persist_last_session();
                            cx.notify();
                        });
                    }),
                    on_download_action: Box::new(move |id, action, _, cx| {
                        e_download.update(cx, |this, cx| {
                            this.handle_download_row_action(id, action, cx);
                        });
                    }),
                    on_cancel_analytics: Box::new(move |id, _, cx| {
                        e_cancel_analytics.update(cx, |this, cx| {
                            this.cancel_item_analytics(id, cx);
                        });
                    }),
                    on_recursive_encoding: Box::new(move |id, window, cx| {
                        e_recursive.update(cx, |this, cx| {
                            this.open_recursive_encoding_prompt(id, window, cx);
                        });
                    }),
                };

                let item_preset = item.effective_preset(self.selected_preset);
                let item_out_dir = self
                    .settings
                    .resolved_output_dir_for(&item.source_path, item_preset);
                let is_multi_sel = multi_select_active && self.selected_item_ids.contains(&item.id);
                let inline_editor = (self.inline_comment_item_id == Some(item.id))
                    .then_some(&self.inline_comment_input);
                let inline_rename = (self.inline_rename_item_id == Some(item.id))
                    .then_some(&self.inline_rename_input);
                render_queue_card(
                    item,
                    self.thumbnails.get(&item.id).cloned(),
                    self.selected_item_id == Some(item.id),
                    is_multi_sel,
                    self.is_converting,
                    inline_editor,
                    inline_rename,
                    &item_out_dir,
                    self.selected_preset,
                    &self.settings.preset_options,
                    self.settings.effective_filename_template(),
                    &eff_proc,
                    self.settings.overwrite_existing,
                    self.settings.compact_queue_view,
                    self.settings.show_date_tag_button,
                    &date_tag_shortcut,
                    self.settings.show_comment_field,
                    (merge_clips_state.is_available() && is_merge_eligible(item))
                        .then_some(merge_clips_active),
                    callbacks,
                    cx,
                )
                .into_any_element()
            })
            .collect()
        } else {
            Vec::new()
        };
        let mut item_cards_by_entry: std::collections::HashMap<QueueEntry, AnyElement> =
            shown_item_entries.into_iter().zip(cards).collect();
        let queue_cards: Vec<AnyElement> = self
            .queue_order
            .iter()
            .filter_map(|entry| match entry {
                QueueEntry::Group(_) => group_cards_by_entry.remove(entry),
                QueueEntry::Item(_) => item_cards_by_entry.remove(entry),
            })
            .collect();

        let watch_drawer = self
            .show_watch_drawer
            .then(|| self.render_watch_folder_drawer(cx).into_any_element());
        let metadata_panel = (self.active_page == ActivePage::Metadata).then(|| {
            let e_close = entity.clone();
            let e_mode = entity.clone();
            let e_left = entity.clone();
            let e_right = entity.clone();
            let e_extra = entity.clone();
            let e_diffs = entity.clone();
            let e_sec = entity.clone();
            let e_exp = entity.clone();
            let e_col = entity.clone();
            let e_copy = entity.clone();
            let e_copy_txt = entity.clone();
            let e_export = entity.clone();
            let e_clear = entity.clone();
            let all_meta_items: Vec<&QueueItem> = self
                .items
                .iter()
                .chain(self.groups.iter().flat_map(|g| g.items.iter()))
                .collect();
            render_metadata_viewer(
                &self.metadata_view,
                &self.metadata_search_input,
                &all_meta_items,
                &self.thumbnails,
                MetadataViewerCallbacks {
                    on_close: Box::new(move |_, cx| {
                        e_close.update(cx, |this, cx| {
                            this.metadata_view.open = false;
                            this.active_page = ActivePage::Queue;
                            cx.notify();
                        });
                    }),
                    on_set_mode: Box::new(move |mode, _, cx| {
                        e_mode.update(cx, |this, cx| {
                            this.metadata_view.mode = mode;
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_set_left: Box::new(move |target, _, cx| {
                        e_left.update(cx, |this, cx| {
                            this.metadata_view.left = Some(target);
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_set_right: Box::new(move |target, _, cx| {
                        e_right.update(cx, |this, cx| {
                            this.metadata_view.right = Some(target);
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_toggle_extra_target: Box::new(move |target, _, cx| {
                        e_extra.update(cx, |this, cx| {
                            this.metadata_view.toggle_extra_target(target);
                            this.metadata_view.copied_notice = false;
                            cx.notify();
                        });
                    }),
                    on_toggle_diffs_only: Box::new(move |_, cx| {
                        e_diffs.update(cx, |this, cx| {
                            this.metadata_view.diffs_only = !this.metadata_view.diffs_only;
                            cx.notify();
                        });
                    }),
                    on_toggle_section: Box::new(move |section, _, cx| {
                        e_sec.update(cx, |this, cx| {
                            this.metadata_view.toggle_section(&section);
                            this.settings.metadata_collapsed_sections =
                                this.metadata_view.collapsed_sections.iter().cloned().collect();
                            this.save_settings_safely();
                            cx.notify();
                        });
                    }),
                    on_expand_all: Box::new(move |_, cx| {
                        e_exp.update(cx, |this, cx| {
                            this.metadata_view.collapsed_sections.clear();
                            this.settings.metadata_collapsed_sections.clear();
                            this.save_settings_safely();
                            cx.notify();
                        });
                    }),
                    on_collapse_all: Box::new(move |sections, _, cx| {
                        e_col.update(cx, |this, cx| {
                            this.metadata_view.collapsed_sections =
                                sections.into_iter().collect();
                            this.settings.metadata_collapsed_sections =
                                this.metadata_view.collapsed_sections.iter().cloned().collect();
                            this.save_settings_safely();
                            cx.notify();
                        });
                    }),
                    on_copy_json: Box::new(move |json, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(json));
                        e_copy.update(cx, |this, cx| {
                            this.metadata_view.copied_notice = true;
                            cx.notify();
                        });
                    }),
                    on_copy_text: Box::new(move |txt, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        e_copy_txt.update(cx, |this, cx| {
                            this.metadata_view.copied_notice = true;
                            cx.notify();
                        });
                    }),
                    on_export_report: Box::new(move |default_name, contents, _, cx| {
                        e_export.update(cx, |_, cx| {
                            cx.spawn(async move |this, cx| {
                                let picked = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let mut dialog = rfd::FileDialog::new()
                                            .set_title("Export Metadata Report")
                                            .set_file_name(&default_name);
                                        if default_name
                                            .to_ascii_lowercase()
                                            .ends_with(".json")
                                        {
                                            dialog = dialog.add_filter("JSON Report", &["json"]);
                                        } else if default_name
                                            .to_ascii_lowercase()
                                            .ends_with(".md")
                                        {
                                            dialog = dialog.add_filter("Markdown Sidecar", &["md"]);
                                        } else {
                                            dialog = dialog.add_filter("HTML Report", &["html"]);
                                        }
                                        dialog.save_file()
                                    })
                                    .await;
                                if let Some(path) = picked {
                                    let path_bg = path.clone();
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move { std::fs::write(&path_bg, contents) })
                                        .await;
                                    let _ = this.update(cx, |view, cx| {
                                        view.status_notice = Some(match res {
                                            Ok(()) => format!(
                                                "Exported metadata report to {}",
                                                path.display()
                                            ),
                                            Err(e) => format!("Metadata export failed: {e}"),
                                        });
                                        cx.notify();
                                    });
                                }
                            })
                            .detach();
                        });
                    }),
                    on_extract_attachment: {
                        let e_att = entity.clone();
                        Box::new(move |src_path, stream_idx, suggested_name, _, cx| {
                            e_att.update(cx, |this, cx| {
                                let Some(ffmpeg) = this.binaries.ffmpeg.clone() else {
                                    this.status_notice = Some(
                                        "FFmpeg binary not found for attachment extraction.".into(),
                                    );
                                    cx.notify();
                                    return;
                                };
                                cx.spawn(async move |this, cx| {
                                    let picked = cx
                                        .background_executor()
                                        .spawn(async move {
                                            rfd::FileDialog::new()
                                                .set_title("Extract Container Attachment")
                                                .set_file_name(&suggested_name)
                                                .save_file()
                                        })
                                        .await;
                                    if let Some(dest) = picked {
                                        let dest_bg = dest.clone();
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move {
                                                amc_media::extract_container_attachment(
                                                    &ffmpeg,
                                                    &src_path,
                                                    stream_idx,
                                                    &dest_bg,
                                                )
                                            })
                                            .await;
                                        let _ = this.update(cx, |view, cx| {
                                            view.status_notice = Some(match res {
                                                Ok(()) => format!(
                                                    "Extracted attachment to {}",
                                                    dest.display()
                                                ),
                                                Err(e) => e,
                                            });
                                            cx.notify();
                                        });
                                    }
                                })
                                .detach();
                            });
                        })
                    },
                    on_clear_search: Box::new(move |window, cx| {
                        e_clear.update(cx, |this, cx| {
                            this.metadata_view.search_query.clear();
                            this.metadata_search_input.update(cx, |inp, cx| {
                                inp.set_value(String::new(), window, cx);
                            });
                            cx.notify();
                        });
                    }),
                },
                cx,
            )
            .into_any_element()
        });
        let watch_active = self.settings.watch_folder_enabled;
        let cap_is_recording = self.capture_view.read(cx).is_recording();
        let active_page = self.active_page;
        let active_downloads = self.download_view.read(cx).active_count();
        let preset_label = self
            .selected_preset
            .resolved_display_name(&self.settings.preset_options);
        let title_left_inset = if cfg!(target_os = "macos") {
            px(92.0)
        } else {
            px(12.0)
        };
        let shortcut_label =
            |cmd: ShortcutCommand| self.settings.shortcuts.binding_for(cmd).display_label();
        let start_sc = shortcut_label(ShortcutCommand::StartOrCancelConversion);
        let reset_all_sc = shortcut_label(ShortcutCommand::ResetAll);
        let alt_key = if cfg!(target_os = "macos") { "Option" } else { "Alt" };
        let has_queue_entries = !self.items.is_empty() || !self.groups.is_empty();
        let capsule_btn = |id: &'static str, active: bool| {
            div()
                .id(id)
                .w(px(30.0))
                .h(px(28.0))
                .rounded(design::radius::PILL)
                .bg(if active {
                    design::surface::CAPSULE_HOVER
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
        };

        let suppress_preview_metal = self.active_page != ActivePage::Queue
            || !matches!(self.active_sheet, Some(ActiveSheet::Preview(_)))
            || self.confirm_action.is_some()
            || self.show_about_modal
            || self.preset_override_target.is_some()
            || self.context_menu.is_some()
            || self.url_overlay.visible
            || self.show_preset_quick_select
            || self.show_watch_pending_popover
            || self.show_preset_drawer
            || self.show_tools_menu
            || self.show_watch_drawer;
        self.mpv_preview.update(cx, |pv, cx| {
            pv.set_native_layer_suppressed(suppress_preview_metal, cx);
        });

        div()
            .relative()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &crate::Quit, _, cx| {
                this.request_quit(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenFiles, _, cx| {
                this.open_add_files_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ImportCameraCard, _, cx| {
                this.open_camera_card_import(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenDownloadOverlay, window, cx| {
                this.show_tools_menu = false;
                if this.active_page == ActivePage::Downloads {
                    this.active_page = ActivePage::Queue;
                    cx.notify();
                } else if this.url_overlay.visible {
                    this.url_overlay.visible = false;
                    this.url_overlay.error = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                } else {
                    this.open_url_overlay(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::OpenSettings, window, cx| {
                if this.active_page == ActivePage::Settings {
                    this.settings_view
                        .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                    this.active_page = ActivePage::Queue;
                } else {
                    this.close_active_sheet_if_open(cx);
                    this.sync_history_view(cx);
                    let s = this.settings.clone();
                    let b = this.binaries.clone();
                    let mpv = this.mpv_preview.read(cx).is_available();
                    this.settings_view.update(cx, |sv, cx| {
                        sv.sync_from_app(s, b, mpv, window, cx);
                    });
                    this.active_page = ActivePage::Settings;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::StartOrCancelConversion, _, cx| {
                if this.is_converting {
                    this.cancel_conversion(cx);
                } else {
                    this.start_conversion_interactive(ConversionTarget::All, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleInspector, _, cx| {
                if this.active_sheet == Some(ActiveSheet::Inspector) {
                    this.active_sheet = None;
                } else {
                    this.close_active_sheet_if_open(cx);
                    this.active_sheet = Some(ActiveSheet::Inspector);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::ToggleMerge, window, cx| {
                if this.active_page == ActivePage::Merge {
                    this.active_page = ActivePage::Queue;
                } else {
                    this.close_active_sheet_if_open(cx);
                    let bins = this.binaries.clone();
                    let out_dir = this.settings.output_dir.clone();
                    let opts = this.settings.preset_options.clone();
                    let has_clips = this.merge_view.read(cx).has_clips();
                    this.merge_view.update(cx, |mv, cx| {
                        mv.sync_config(bins, out_dir, opts, cx);
                        mv.focus_view(window, cx);
                    });
                    if !has_clips && !this.items.is_empty() {
                        this.sync_merge_clips_from_queue(cx);
                    }
                    this.active_page = ActivePage::Merge;
                }
                cx.notify();
            }))
            // Swift `MainAppCommands` menu items.
            .on_action(cx.listener(|this, _: &crate::NewEncodingGroup, window, cx| {
                this.create_empty_group(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ValidateDcp, _, cx| {
                this.close_active_sheet_if_open(cx);
                this.show_tools_menu = false;
                this.sync_history_view(cx);
                this.history_view.update(cx, |hv, cx| hv.open_dcp_validator(cx));
                this.active_page = ActivePage::History;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::ExportSettings, window, cx| {
                this.close_active_sheet_if_open(cx);
                this.open_settings_tab(crate::settings_view::SettingsTab::ToolDiagnostics, window, cx);
                this.settings_view
                    .update(cx, |sv, cx| sv.export_settings_snapshot_dialog(cx));
            }))
            .on_action(cx.listener(|this, _: &crate::ImportSettings, window, cx| {
                this.close_active_sheet_if_open(cx);
                this.open_settings_tab(crate::settings_view::SettingsTab::ToolDiagnostics, window, cx);
                this.settings_view
                    .update(cx, |sv, cx| sv.import_settings_snapshot_dialog(cx));
            }))
            .on_action(cx.listener(|this, _: &crate::ShowMetadata, _, cx| {
                this.open_metadata_for_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::UndoQueue, window, cx| {
                if this.active_page == ActivePage::Queue && this.active_sheet.is_none() {
                    this.undo_queue(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::RedoQueue, window, cx| {
                if this.active_page == ActivePage::Queue && this.active_sheet.is_none() {
                    this.redo_queue(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::SelectAllQueue, _, cx| {
                if this.active_page == ActivePage::Queue {
                    let visible = this.visible_queue_item_ids();
                    this.selected_item_ids = visible.iter().copied().collect();
                    if this.selected_item_id.is_none() {
                        this.selected_item_id = visible.first().copied();
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::ShowAbout, _, cx| {
                this.show_about_modal = true;
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::handle_global_key_down))
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            .drag_over::<ExternalPaths>(|style, _, _, _| {
                style
                    .border_2()
                    .border_color(design::ring::DRAG_OVER)
                    .bg(design::surface::CARD_DRAG_OVER)
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let list = paths.paths();
                if list.len() == 1
                    && (is_camera_card_directory(&list[0])
                        || (this.active_page == ActivePage::CameraCard && list[0].is_dir()))
                {
                    let card_dir = list[0].clone();
                    this.open_camera_card_import(cx);
                    this.camera_card_view.update(cx, |cv, cx| {
                        cv.scan_folder(card_dir, window, cx);
                    });
                    cx.notify();
                } else {
                    // P2 card files are added once rewrapped, so sync the timeline then, but
                    // only for a drop on the Merge page whose timeline is still untouched:
                    // edits made during a long rewrap must not be replaced.
                    let merge_before = (this.active_page == ActivePage::Merge)
                        .then(|| this.merge_view.read(cx).timeline_fingerprint());
                    this.enqueue_paths_then(
                        list.to_vec(),
                        move |this, added, cx| {
                            let Some(before) = merge_before else {
                                return;
                            };
                            if !added.is_empty()
                                && this.active_page == ActivePage::Merge
                                && this.merge_view.read(cx).timeline_fingerprint() == before
                            {
                                this.sync_merge_clips_from_queue(cx);
                            }
                        },
                        cx,
                    );
                    if !matches!(this.active_page, ActivePage::Merge | ActivePage::Queue) {
                        this.active_page = ActivePage::Queue;
                    }
                    cx.notify();
                }
            }))
            // Unified SwiftUI-style Titlebar + Grouped Icon Toolbar Capsules (Quiet polish)
            .child(
                div()
                    .w_full()
                    .h(px(52.0))
                    .pl(title_left_inset)
                    .pr_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    // Left: Window Title (click returns to Queue; drags window)
                    .child(
                        div()
                            .id("titlebar-brand")
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.active_page != ActivePage::Queue {
                                    this.active_page = ActivePage::Queue;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme_fg)
                                    .truncate()
                                    .child("Aagedal Media Converter"),
                            )
                            .when(self.is_converting, |el| {
                                el.child(
                                    div()
                                        .px_2()
                                        .py(px(1.0))
                                        .rounded(design::radius::PILL)
                                        .bg(design::chip::BLUE.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::chip::BLUE.border)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(design::chip::BLUE.fg)
                                        .child(format!("{overall:.0}%")),
                                )
                            })
                            .when(watch_pending_count > 0, |el| {
                                let tip = if watch_pending_count == 1 {
                                    "1 watch-folder file is waiting to finish copying"
                                } else {
                                    "Watch-folder files are waiting to finish copying"
                                };
                                el.child(
                                    div()
                                        .id("watch-pending-pill")
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(design::radius::PILL)
                                        .bg(design::chip::AMBER.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(if self.show_watch_pending_popover {
                                            design::ring::SELECTED
                                        } else {
                                            design::chip::AMBER.border
                                        })
                                        .hover(|s| s.bg(design::c_rgba(0xf59e0b38)))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools_menu = false;
                                            this.show_preset_drawer = false;
                                            this.show_watch_pending_popover =
                                                !this.show_watch_pending_popover;
                                            cx.notify();
                                        }))
                                        .tooltip(design::tooltip(tip))
                                        .child(icon(AmcIcon::Clock, 12.0, rgb(0xfbbf24)))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(design::chip::AMBER.fg)
                                                .child(format!("{watch_pending_count} Waiting")),
                                        ),
                                )
                            }),
                    )
                    // Right: Grouped Icon Toolbar Capsules matching SwiftUI (SCR-20261210-qckc / qdko)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            // Screen recording status with Stop / Extend (Swift menu-bar item).
                            .when(cap_is_recording, |el| {
                                el.child(
                                    self.capture_view
                                        .update(cx, |cv, cx| cv.render_status_pill(cx)),
                                )
                            })
                            // Capsule 1: Convert / Stop + Merge / Stitch Timeline (matching SwiftUI SCR-20261214-pamr)
                            .child(
                                div()
                                    .px_1()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(if self.is_converting {
                                        capsule_btn("cancel-encode", true)
                                            .tooltip(design::tooltip(format!(
                                                "Cancel all conversions ({start_sc})"
                                            )))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_conversion(cx);
                                            }))
                                            .child(icon(AmcIcon::StopCircle, 16.0, rgb(0xf87171)))
                                    } else {
                                        capsule_btn("start-encode", false)
                                            // Swift `ConversionPlayButton` tooltips follow the queue state.
                                            .tooltip(design::tooltip(if !has_queue_entries {
                                                "Add files to begin conversion".to_string()
                                            } else if can_start {
                                                format!(
                                                    "Start converting all files ({start_sc}). Hold {alt_key} to select output folder first."
                                                )
                                            } else {
                                                "No files ready to convert".to_string()
                                            }))
                                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                if can_start {
                                                    if ev.modifiers().alt {
                                                        this.pick_output_folder_and_start_conversion(cx);
                                                    } else {
                                                        this.start_conversion_interactive(
                                                            ConversionTarget::All,
                                                            cx,
                                                        );
                                                    }
                                                }
                                            }))
                                            .child(icon(
                                                AmcIcon::PlayCircle,
                                                16.0,
                                                if can_start {
                                                    rgb(0x4ade80)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            ))
                                    })
                                    // Swift `ConversionToolbarView` "Merge Clips" toggle
                                    // (`play.square.stack.fill`, `.toggleStyle(.button)`).
                                    .child({
                                        let merge_sc = shortcut_label(ShortcutCommand::ToggleMerge);
                                        let merge_available = merge_clips_state.is_available();
                                        // While a clip's metadata loads, the toggle keeps its
                                        // state and can still be turned off.
                                        let merge_on = self.merge_clips_enabled;
                                        let merge_clickable = merge_available || merge_on;
                                        let tip = format!(
                                            "Merge Clips ({merge_sc})\n{}\n{MERGE_CLIPS_HELP}",
                                            merge_clips_state.status_line(self.merge_clips_enabled)
                                        );
                                        div()
                                            .id("merge-clips-toggle")
                                            .w(px(30.0))
                                            .h(px(28.0))
                                            .rounded(design::radius::PILL)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(merge_on, |el| {
                                                el.bg(design::surface::CAPSULE_HOVER)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::c_rgba(0x4ade8066))
                                            })
                                            .when(merge_clickable, |el| {
                                                el.hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.show_tools_menu = false;
                                                        this.toggle_merge_clips(cx);
                                                    }))
                                            })
                                            .tooltip(design::tooltip(tip))
                                            .child(icon(
                                                AmcIcon::PlaySquareStack,
                                                16.0,
                                                if merge_on {
                                                    rgb(0x4ade80)
                                                } else if merge_available {
                                                    rgb(0x86efac)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            ))
                                    }),
                            )
                            // Capsule 2: Watch Folder (yellow) | Capture (red) | Add Files (blue) | Memory Card (sky) | Download URL (teal)
                            .child({
                                let add_files_sc = self
                                    .settings
                                    .shortcuts
                                    .binding_for(ShortcutCommand::OpenFiles)
                                    .display_label();
                                let card_import_sc = self
                                    .settings
                                    .shortcuts
                                    .binding_for(ShortcutCommand::ImportCameraCard)
                                    .display_label();
                                let download_sc = self
                                    .settings
                                    .shortcuts
                                    .binding_for(ShortcutCommand::OpenQuickUrlOverlay)
                                    .display_label();
                                div()
                                    .px_1()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child({
                                        // Swift `ConversionToolbarView` Watch Mode toggle: click turns
                                        // watching on/off (asking for a folder if none is set);
                                        // right-click opens the watch folder drawer.
                                        let watch_sc = self
                                            .settings
                                            .shortcuts
                                            .binding_for(ShortcutCommand::ToggleWatchFolder)
                                            .display_label();
                                        let watch_tip = match self
                                            .settings
                                            .watch_folder_path
                                            .as_ref()
                                            .filter(|dir| dir.is_dir())
                                        {
                                            None if !watch_active => {
                                                "Select a watch folder to enable Watch Mode".to_string()
                                            }
                                            Some(dir) if !watch_active => {
                                                format!("Start watching {}", dir.display())
                                            }
                                            Some(dir) => format!("Stop watching {}", dir.display()),
                                            None => "Stop watching".to_string(),
                                        };
                                        capsule_btn(
                                            "watch-drawer-toggle",
                                            self.show_watch_drawer || watch_active,
                                        )
                                        .tooltip(design::tooltip(format!(
                                            "{watch_tip} ({watch_sc}) · Right-click for watch folder options"
                                        )))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools_menu = false;
                                            this.toggle_watch_mode_or_pick_folder(cx);
                                        }))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(|this, _, _, cx| {
                                                this.show_tools_menu = false;
                                                this.show_watch_drawer = !this.show_watch_drawer;
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon(
                                            if watch_active {
                                                AmcIcon::EyeFill
                                            } else {
                                                AmcIcon::Eye
                                            },
                                            16.0,
                                            rgb(0xfacc15),
                                        ))
                                    })
                                    .child(
                                        capsule_btn(
                                            "capture-toggle",
                                            active_page == ActivePage::Capture || cap_is_recording,
                                        )
                                        .tooltip(design::tooltip(tr(
                                            self.settings.app_language,
                                            UiKey::NavCapture,
                                        )))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_tools_menu = false;
                                            if this.active_page == ActivePage::Capture {
                                                this.active_page = ActivePage::Queue;
                                            } else {
                                                let bins = this.binaries.clone();
                                                let cap_cfg = this.settings.capture.clone();
                                                this.capture_view.update(cx, |cv, cx| {
                                                    cv.sync_config(bins, cap_cfg, cx);
                                                    cv.refresh_devices(cx);
                                                });
                                                this.active_page = ActivePage::Capture;
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon(AmcIcon::RecordCircle, 16.0, rgb(0xef4444))),
                                    )
                                    .child(
                                        capsule_btn("add-files", false)
                                            .tooltip(design::tooltip(format!(
                                                "{} ({add_files_sc})",
                                                tr(self.settings.app_language, UiKey::ActionAddFiles)
                                            )))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_tools_menu = false;
                                                this.open_add_files_dialog(cx);
                                            }))
                                            .child(icon(AmcIcon::PlusCircle, 16.0, rgb(0x3b82f6))),
                                    )
                                    .child(
                                        capsule_btn(
                                            "camera-card-toggle",
                                            active_page == ActivePage::CameraCard,
                                        )
                                        .tooltip(design::tooltip(format!(
                                            "{} ({card_import_sc})",
                                            tr(self.settings.app_language, UiKey::HeadingCameraCard)
                                        )))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.active_page == ActivePage::CameraCard {
                                                this.active_page = ActivePage::Queue;
                                                cx.notify();
                                            } else {
                                                this.open_camera_card_import(cx);
                                            }
                                        }))
                                        .child(icon(AmcIcon::SdCard, 16.0, rgb(0x38bdf8))),
                                    )
                                    .child(
                                        capsule_btn(
                                            "downloads-toggle",
                                            active_page == ActivePage::Downloads
                                                || self.url_overlay.visible
                                                || active_downloads > 0,
                                        )
                                        .tooltip(design::tooltip(format!(
                                            "Quick download URL overlay ({download_sc})"
                                        )))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.show_tools_menu = false;
                                            if this.active_page == ActivePage::Downloads {
                                                this.active_page = ActivePage::Queue;
                                                cx.notify();
                                            } else if this.url_overlay.visible {
                                                this.url_overlay.visible = false;
                                                cx.notify();
                                            } else {
                                                this.open_url_overlay(window, cx);
                                            }
                                        }))
                                        .child(icon(
                                            AmcIcon::DownloadCircle,
                                            16.0,
                                            rgb(0x2dd4bf),
                                        )),
                                    )
                            })
                            // Capsule 3: Reset All + Clear Queue (matching SwiftUI SCR-20261214-pamr)
                            .child(
                                div()
                                    .px_1()
                                    .py(px(2.0))
                                    .rounded(design::radius::PILL)
                                    .bg(design::surface::CAPSULE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .shadow(design::shadow::card())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        capsule_btn("reset-all", false)
                                            // Swift `ResetButton`: the tooltip follows the Reset Clears
                                            // Edits setting, and the button is off while encoding.
                                            .tooltip(design::tooltip(if self.settings.reset_clears_edits {
                                                format!(
                                                    "Reset all items (clears trim, crop, audio routing). Hold {alt_key} to only reset status. ({reset_all_sc})"
                                                )
                                            } else {
                                                format!(
                                                    "Reset all items to waiting status. Hold {alt_key} to also clear trim, crop, and audio routing. ({reset_all_sc})"
                                                )
                                            }))
                                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                if has_resettable && !this.is_converting {
                                                    let policy = if ev.modifiers().alt {
                                                        !this.settings.reset_clears_edits
                                                    } else {
                                                        this.settings.reset_clears_edits
                                                    };
                                                    this.reset_all_items_with_policy(policy, cx);
                                                }
                                            }))
                                            .child(icon(
                                                AmcIcon::ResetCircle,
                                                16.0,
                                                if has_resettable && !self.is_converting {
                                                    rgb(0xe4e4e7)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            )),
                                    )
                                    .child(
                                        capsule_btn("clear-all-toolbar", false)
                                            .tooltip(design::tooltip(tr(
                                                self.settings.app_language,
                                                UiKey::ActionClearQueue,
                                            )))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.is_converting
                                                    && (!this.items.is_empty()
                                                        || !this.groups.is_empty())
                                                {
                                                    this.show_tools_menu = false;
                                                    this.confirm_action =
                                                        Some(ConfirmAction::ClearQueue);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(icon(
                                                AmcIcon::LayersSlash,
                                                16.0,
                                                if !self.is_converting
                                                    && (!self.items.is_empty()
                                                        || !self.groups.is_empty())
                                                {
                                                    rgb(0xe4e4e7)
                                                } else {
                                                    design::c_rgb(0x63636c)
                                                },
                                            )),
                                    ),
                            )
                            // Capsule 4: Preset Picker Dropdown Pill (`VideoLoop ⇕`)
                            .child(
                                div()
                                    .id("preset-toggle")
                                    .h(px(32.0))
                                    .min_w(px(152.0))
                                    .max_w(px(210.0))
                                    .pl_3()
                                    .pr_2p5()
                                    .rounded(design::radius::PILL)
                                    .bg(if self.show_preset_drawer {
                                        design::surface::CAPSULE_HOVER
                                    } else {
                                        design::surface::CAPSULE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if self.show_preset_drawer {
                                        design::ring::SELECTED
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .shadow(design::shadow::card())
                                    // Swift `ConversionToolbarView`: the preset picker is disabled while encoding.
                                    .when(!self.is_converting, |el| {
                                        el.hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .tooltip(design::tooltip(if self.is_converting {
                                        "The preset can't be changed while encoding".to_string()
                                    } else {
                                        format!(
                                            "{} ({})",
                                            tr(self.settings.app_language, UiKey::ActionPresets),
                                            self.settings
                                                .shortcuts
                                                .binding_for(ShortcutCommand::TogglePresetQuickSelect)
                                                .display_label()
                                        )
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_tools_menu = false;
                                        if this.is_converting {
                                            this.show_preset_drawer = false;
                                        } else {
                                            this.show_preset_drawer = !this.show_preset_drawer;
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if self.is_converting {
                                                theme_muted
                                            } else {
                                                theme_fg
                                            })
                                            .truncate()
                                            .child(preset_label.clone()),
                                    )
                                    .child(icon(
                                        AmcIcon::ChevronsUpDown,
                                        13.0,
                                        theme_muted,
                                    )),
                            )
                            // Circle Button: Settings (`⚙`, blue)
                            .child(
                                div()
                                    .id("settings-toggle")
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded(design::radius::PILL)
                                    .bg(if active_page == ActivePage::Settings {
                                        design::surface::CAPSULE_HOVER
                                    } else {
                                        design::surface::CAPSULE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if active_page == ActivePage::Settings {
                                        design::ring::SELECTED
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .shadow(design::shadow::card())
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(design::tooltip(format!(
                                        "{} ({})",
                                        tr(self.settings.app_language, UiKey::NavSettings),
                                        self.settings
                                            .shortcuts
                                            .binding_for(ShortcutCommand::ToggleSettings)
                                            .display_label()
                                    )))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_tools_menu = false;
                                        if this.active_page == ActivePage::Settings {
                                            this.settings_view.update(cx, |sv, cx| {
                                                sv.cancel_shortcut_recording(cx)
                                            });
                                            this.active_page = ActivePage::Queue;
                                        } else {
                                            this.sync_history_view(cx);
                                            let s = this.settings.clone();
                                            let b = this.binaries.clone();
                                            let mpv = this.mpv_preview.read(cx).is_available();
                                            this.settings_view.update(cx, |sv, cx| {
                                                sv.sync_from_app(s, b, mpv, window, cx);
                                            });
                                            this.active_page = ActivePage::Settings;
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon(AmcIcon::Settings, 16.0, rgb(0x3b82f6))),
                            ),
                    ),
            )
            // Collapsible Watch Folder Drawer
            .when_some(watch_drawer, |el, drawer| el.child(drawer))
            // Main Split Area (Queue + Inspector | Metadata | Downloads | Settings)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when_some(metadata_panel, |el, panel| el.child(panel))
                    .when(active_page == ActivePage::CameraCard, |el| {
                        el.child(self.camera_card_view.clone())
                    })
                    .when(active_page == ActivePage::Capture, |el| {
                        el.child(self.capture_view.clone())
                    })
                    .when(active_page == ActivePage::Merge, |el| {
                        el.child(self.merge_view.clone())
                    })
                    .when(active_page == ActivePage::SceneOptimize, |el| {
                        el.child(self.scene_encode_view.clone())
                    })
                    .when(active_page == ActivePage::Analytics, |el| {
                        el.child(self.analytics_view.clone())
                    })
                    .when(active_page == ActivePage::Transcribe, |el| {
                        el.child(self.transcription_view.clone())
                    })
                    .when(active_page == ActivePage::Upload, |el| {
                        el.child(self.upload_view.clone())
                    })
                    .when(active_page == ActivePage::Downloads, |el| {
                        el.child(self.download_view.clone())
                    })
                    .when(active_page == ActivePage::History, |el| {
                        el.child(self.history_view.clone())
                    })
                    .when(active_page == ActivePage::Settings, |el| {
                        el.child(self.settings_view.clone())
                    })
                    .when(active_page == ActivePage::Queue, |el| {
                        let total_items = self.items.len() + self.groups.len();
                        let waiting_cnt = self
                            .items
                            .iter()
                            .filter(|i| {
                                matches!(
                                    i.status,
                                    ConversionStatus::Waiting | ConversionStatus::Converting
                                )
                            })
                            .count()
                            + self
                                .groups
                                .iter()
                                .filter(|g| {
                                    matches!(
                                        g.effective_status(),
                                        ConversionStatus::Waiting | ConversionStatus::Converting
                                    )
                                })
                                .count();
                        let done_cnt = self
                            .items
                            .iter()
                            .filter(|i| i.status == ConversionStatus::Done)
                            .count()
                            + self
                                .groups
                                .iter()
                                .filter(|g| g.effective_status() == ConversionStatus::Done)
                                .count();
                        let failed_cnt = self
                            .items
                            .iter()
                            .filter(|i| {
                                matches!(
                                    i.status,
                                    ConversionStatus::Failed | ConversionStatus::Cancelled
                                )
                            })
                            .count()
                            + self
                                .groups
                                .iter()
                                .filter(|g| {
                                    matches!(
                                        g.effective_status(),
                                        ConversionStatus::Failed | ConversionStatus::Cancelled
                                    )
                                })
                                .count();
                        let queue_is_truly_empty = self.items.is_empty()
                            && self.groups.is_empty()
                            && self.agent_jobs.visible.is_empty();
                        let has_active_filter = self.queue_filter != QueueFilter::All
                            || !self.queue_search_query.is_empty();
                        el.child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .id("queue-scroll-pane")
                                        .track_scroll(&self.queue_scroll_handle)
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .p_4()
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        // Multi-Select Batch Action Bar (Shift/Cmd-click or Cmd/Ctrl+A)
                                .when(multi_select_active, |el| {
                                    let sel_count = self.selected_item_ids.len();
                                    el.child(
                                        div()
                                            .w_full()
                                            .px_3()
                                            .py_1p5()
                                            .rounded(design::radius::MD)
                                            .bg(design::chip::BLUE.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SELECTED)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(0xbfdbfe))
                                                    .child(format!("{sel_count} clips selected")),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("batch-group-sel")
                                                            .primary()
                                                            .xsmall()
                                                            .disabled(self.is_converting)
                                                            .label(format!(
                                                                "Group Selected ({})",
                                                                self.settings
                                                                    .shortcuts
                                                                    .binding_for(ShortcutCommand::GroupSelected)
                                                                    .display_label()
                                                            ))
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.group_selected_items(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-preset-sel")
                                                            .outline()
                                                            .xsmall()
                                                            .disabled(self.is_converting)
                                                            .label("Set Preset…")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.preset_override_target =
                                                                        Some(PresetOverrideTarget::BatchSelected);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-mute-sel")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Toggle Mute")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.batch_toggle_mute_selected(
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-date-sel")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Toggle Date Tag")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.batch_toggle_date_tag_selected(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-copy-settings")
                                                            .outline()
                                                            .xsmall()
                                                            .label("Copy Settings")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.copy_selected_clip_settings(
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .when(self.copied_clip_settings.is_some(), |el| {
                                                        el.child(
                                                            Button::new("batch-paste-settings")
                                                                .primary()
                                                                .xsmall()
                                                                .label("Paste Settings")
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.paste_clip_settings_to_selected(
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .child(
                                                        Button::new("batch-reset-sel")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Reset")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.batch_reset_selected(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-remove-sel")
                                                            .danger()
                                                            .xsmall()
                                                            .disabled(self.is_converting)
                                                            .label("Remove")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.batch_remove_selected(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("batch-clear-sel")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Clear")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.selected_item_ids.clear();
                                                                    if let Some(s) =
                                                                        this.selected_item_id
                                                                    {
                                                                        this.selected_item_ids
                                                                            .insert(s);
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    )
                                })
                                .when(queue_is_truly_empty, |el| {
                                    // SwiftUI-faithful borderless empty state (SCR-20261210-qckc)
                                    el.items_center()
                                        .justify_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                if ev.click_count >= 2 {
                                                    this.open_add_files_dialog(cx);
                                                }
                                            }),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .max_w(px(520.0))
                                                .px_6()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div().mb_2().child(icon(
                                                        AmcIcon::FilmStack,
                                                        48.0,
                                                        design::c_rgb(0x8e8e98),
                                                    )),
                                                )
                                                .child(
                                                    div()
                                                        .text_lg()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(design::c_rgb(0xc8c8d0))
                                                        .child(tr(
                                                            self.settings.app_language,
                                                            UiKey::QueueEmptyTitle,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(tr(
                                                            self.settings.app_language,
                                                            UiKey::QueueEmptyHint,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .mt_5()
                                                        .w_full()
                                                        .text_center()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(
                                                            amc_core::shortcuts::expand_shortcut_placeholders(
                                                                WORKFLOW_TIPS[self.tip_index
                                                                    % WORKFLOW_TIPS.len()],
                                                                &self.settings.shortcuts,
                                                            ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("empty-cycle-tip")
                                                        .mt_1()
                                                        .text_xs()
                                                        .text_color(design::c_rgb(0x6e6e78))
                                                        .hover(|s| s.text_color(theme_muted))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.show_random_tip(cx);
                                                        }))
                                                        .child(format!(
                                                            "{} to load a new random tip",
                                                            self.settings
                                                                .shortcuts
                                                                .binding_for(ShortcutCommand::NextTip)
                                                                .display_label()
                                                        )),
                                                )
                                                .when_some(
                                                    // Not while this session's own P2 drop is
                                                    // being prepared: that drop is saved too.
                                                    self.last_session.clone().filter(|s| {
                                                        self.unprepared_p2_drop_paths().is_empty()
                                                            && (s.existing_clip_count() > 0
                                                                || !s.existing_pending_imports().is_empty())
                                                    }),
                                                    |el, snap| {
                                                        let cnt = snap.existing_clip_count()
                                                            + snap.existing_pending_imports().len();
                                                        el.child(
                                                            div().mt_4().child(
                                                                Button::new("empty-restore-session")
                                                                    .outline()
                                                                    .xsmall()
                                                                    .label(format!(
                                                                        "Restore Last Session ({cnt})"
                                                                    ))
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.restore_last_session(
                                                                                snap.clone(),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            ),
                                                        )
                                                    },
                                                ),
                                        )
                                })
                                .children(queue_cards)
                                .children(agent_cards)
                                // Swift: dropping below the last row moves clips to the
                                // end of the queue, taking grouped clips out of their group.
                                .when(has_queue_entries, |el| {
                                    let dragging = cx.has_active_drag();
                                    el.child(
                                        div()
                                            .id("queue-end-drop-zone")
                                            .w_full()
                                            .h(px(44.0))
                                            .rounded(design::radius::MD)
                                            .border(design::HAIRLINE)
                                            .border_color(rgba(0x00000000))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .drag_over::<DraggedQueueCard>(|style, _, _, _| {
                                                style
                                                    .border_color(design::ring::DRAG_OVER)
                                                    .bg(design::surface::CARD_DRAG_OVER)
                                            })
                                            .on_drop(cx.listener(
                                                |this, drag: &DraggedQueueCard, _, cx| {
                                                    this.drop_queue_items_on_item(drag.id, None, cx);
                                                },
                                            ))
                                            .drag_over::<crate::group_card::DraggedGroupCard>(
                                                |style, _, _, _| {
                                                    style
                                                        .border_color(design::ring::DRAG_OVER)
                                                        .bg(design::surface::CARD_DRAG_OVER)
                                                },
                                            )
                                            .on_drop(cx.listener(
                                                |this, drag: &crate::group_card::DraggedGroupCard, _, cx| {
                                                    this.drop_group_in_queue(drag.id, None, cx);
                                                },
                                            ))
                                            .when(dragging, |el| {
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child("Drop here to move to the end of the queue"),
                                                )
                                            }),
                                    )
                                }),
                                )
                                // Compact active-filter pill (only shown when overlay is closed AND a filter/search is hiding clips)
                                .when(!self.show_queue_filter_overlay && has_active_filter, |wrap| {
                                    let summary = match (
                                        self.queue_filter != QueueFilter::All,
                                        !self.queue_search_query.is_empty(),
                                    ) {
                                        (true, true) => format!(
                                            "{:?} · \"{}\"",
                                            self.queue_filter, self.queue_search_query
                                        ),
                                        (true, false) => format!("Filter: {:?}", self.queue_filter),
                                        (false, true) => {
                                            format!("Search: \"{}\"", self.queue_search_query)
                                        }
                                        _ => String::new(),
                                    };
                                    wrap.child(
                                        div()
                                            .absolute()
                                            .top_3()
                                            .right_4()
                                            .px_2p5()
                                            .py_1()
                                            .rounded(design::radius::PILL)
                                            .bg(design::surface::POPOVER)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SELECTED)
                                            .shadow(design::shadow::popover())
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .id("queue-active-filter-reopen")
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.show_queue_filter_overlay = true;
                                                        this.queue_search_input
                                                            .update(cx, |inp, cx| inp.focus(window, cx));
                                                        cx.notify();
                                                    }))
                                                    .child(icon(AmcIcon::Search, 12.0, rgb(0x60a5fa)))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0xdbeafe))
                                                            .child(summary),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("queue-active-filter-clear")
                                                    .w(px(18.0))
                                                    .h(px(18.0))
                                                    .rounded(design::radius::PILL)
                                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .tooltip(design::tooltip("Clear queue filter"))
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.queue_filter = QueueFilter::All;
                                                        this.queue_search_query.clear();
                                                        this.queue_search_input.update(cx, |inp, cx| {
                                                            inp.set_value(String::new(), window, cx);
                                                        });
                                                        cx.notify();
                                                    }))
                                                    .child(icon(AmcIcon::Close, 11.0, rgb(0xa1a1aa))),
                                            ),
                                    )
                                })
                                // Floating Cmd/Ctrl+F Filter, Search & Sort Overlay (keeps main queue completely clean when closed)
                                .when(self.show_queue_filter_overlay, |wrap| {
                                    wrap.child(
                                        div()
                                            .id("queue-filter-overlay")
                                            .absolute()
                                            .top_3()
                                            .left_4()
                                            .right_4()
                                            .occlude()
                                            .px_3()
                                            .py_2()
                                            .rounded(design::radius::XL)
                                            .bg(design::surface::POPOVER)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::STRONG)
                                            .shadow(design::shadow::popover())
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .w(px(210.0))
                                                            .child(
                                                                Input::new(&self.queue_search_input)
                                                                    .xsmall(),
                                                            ),
                                                    )
                                                    .when(!self.queue_search_query.is_empty(), |row| {
                                                        row.child(
                                                            Button::new("queue-clear-search")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("×")
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.queue_search_query
                                                                            .clear();
                                                                        this.queue_search_input
                                                                            .update(cx, |inp, cx| {
                                                                                inp.set_value(
                                                                                    String::new(),
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            });
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .children(
                                                        [
                                                            (
                                                                QueueFilter::All,
                                                                format!(
                                                                    "{} ({total_items})",
                                                                    tr(
                                                                        self.settings.app_language,
                                                                        UiKey::StatusAll
                                                                    )
                                                                ),
                                                            ),
                                                            (
                                                                QueueFilter::Waiting,
                                                                format!(
                                                                    "{} ({waiting_cnt})",
                                                                    tr(
                                                                        self.settings.app_language,
                                                                        UiKey::StatusWaiting
                                                                    )
                                                                ),
                                                            ),
                                                            (
                                                                QueueFilter::Done,
                                                                format!(
                                                                    "{} ({done_cnt})",
                                                                    tr(
                                                                        self.settings.app_language,
                                                                        UiKey::StatusDone
                                                                    )
                                                                ),
                                                            ),
                                                            (
                                                                QueueFilter::Failed,
                                                                format!(
                                                                    "{} ({failed_cnt})",
                                                                    tr(
                                                                        self.settings.app_language,
                                                                        UiKey::StatusFailed
                                                                    )
                                                                ),
                                                            ),
                                                        ]
                                                        .into_iter()
                                                        .map(|(flt, lbl)| {
                                                            let active = self.queue_filter == flt;
                                                            let btn = Button::new(
                                                                SharedString::from(format!(
                                                                    "qflt-{flt:?}"
                                                                )),
                                                            )
                                                            .xsmall()
                                                            .label(lbl);
                                                            let btn = if active {
                                                                btn.primary()
                                                            } else {
                                                                btn.ghost()
                                                            };
                                                            btn.on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.queue_filter = flt;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                        }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap_1()
                                                    .when(
                                                        self.items.len() >= 2 && !self.is_converting,
                                                        |row| {
                                                            row.child(
                                                                Button::new("queue-sort-cycle")
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label(self.queue_sort.label())
                                                                    .tooltip(if cfg!(target_os = "macos") {
                                                                        "Cycle queue sort mode (⌃S)".to_string()
                                                                    } else {
                                                                        format!(
                                                                            "Cycle queue sort mode ({})",
                                                                            self.settings
                                                                                .shortcuts
                                                                                .binding_for(ShortcutCommand::CycleQueueSort)
                                                                                .display_label()
                                                                        )
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.cycle_queue_sort(
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )
                                                        },
                                                    )
                                                    .child({
                                                        let compact =
                                                            self.settings.compact_queue_view;
                                                        let btn =
                                                            Button::new("queue-compact-toggle")
                                                                .xsmall()
                                                                .label(if compact {
                                                                    "Compact: On"
                                                                } else {
                                                                    "Compact"
                                                                });
                                                        let btn = if compact {
                                                            btn.primary()
                                                        } else {
                                                            btn.ghost()
                                                        };
                                                        btn.on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.settings.compact_queue_view =
                                                                    !this.settings.compact_queue_view;
                                                                this.save_settings_safely();
                                                                cx.notify();
                                                            },
                                                        ))
                                                    })
                                                    .when(
                                                        failed_cnt > 0 && !self.is_converting,
                                                        |row| {
                                                            row.child(
                                                                Button::new("queue-retry-failed")
                                                                    .outline()
                                                                    .xsmall()
                                                                    .label(format!(
                                                                        "{} ({failed_cnt})",
                                                                        tr(
                                                                            self.settings.app_language,
                                                                            UiKey::ActionRetryFailed
                                                                        )
                                                                    ))
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            for item in &mut this.items {
                                                                                if matches!(
                                                                                    item.status,
                                                                                    ConversionStatus::Failed
                                                                                        | ConversionStatus::Cancelled
                                                                                ) {
                                                                                    item.reset();
                                                                                }
                                                                            }
                                                                            for grp in &mut this.groups {
                                                                                if matches!(
                                                                                    grp.effective_status(),
                                                                                    ConversionStatus::Failed
                                                                                        | ConversionStatus::Cancelled
                                                                                ) {
                                                                                    grp.reset();
                                                                                }
                                                                            }
                                                                            this.queue_filter =
                                                                                QueueFilter::All;
                                                                            cx.notify();
                                                                        },
                                                                    )),
                                                            )
                                                        },
                                                    )
                                                    .when(
                                                        done_cnt > 0 && !self.is_converting,
                                                        |row| {
                                                            row.child(
                                                                Button::new("queue-clear-done")
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label(format!(
                                                                        "{} ({done_cnt})",
                                                                        tr(
                                                                            self.settings.app_language,
                                                                            UiKey::ActionClearDone
                                                                        )
                                                                    ))
                                                                    .on_click(cx.listener(
                                                                        |this, _, window, cx| {
                                                                            let removed_ids: Vec<QueueItemId> = this
                                                                                .items
                                                                                .iter()
                                                                                .filter(|i| i.status == ConversionStatus::Done)
                                                                                .map(|i| i.id)
                                                                                .chain(
                                                                                    this.groups
                                                                                        .iter()
                                                                                        .filter(|g| g.effective_status() == ConversionStatus::Done)
                                                                                        .flat_map(|g| g.items.iter().map(|i| i.id)),
                                                                                )
                                                                                .collect();
                                                                            this.items.retain(|i| i.status != ConversionStatus::Done);
                                                                            this.groups.retain(|g| g.effective_status() != ConversionStatus::Done);
                                                                            for id in removed_ids {
                                                                                this.thumbnails.remove(&id);
                                                                            }
                                                                            if this.selected_group_id.is_some_and(|gid| {
                                                                                !this.groups.iter().any(|g| g.id == gid)
                                                                            }) {
                                                                                this.selected_group_id = None;
                                                                            }
                                                                            if this.selected_item_id.is_some_and(|sel| {
                                                                                this.find_item(sel).is_none()
                                                                            }) {
                                                                                this.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                                                                                if let Some(next_id) = this.items.first().map(|i| i.id) {
                                                                                    this.select_item(next_id, window, cx);
                                                                                } else {
                                                                                    this.selected_item_id = None;
                                                                                    this.clear_inspector_inputs(window, cx);
                                                                                }
                                                                            }
                                                                            this.persist_last_session();
                                                                            cx.notify();
                                                                        },
                                                                    )),
                                                            )
                                                        },
                                                    )
                                                    .child(
                                                        div()
                                                            .id("queue-filter-overlay-close")
                                                            .w(px(24.0))
                                                            .h(px(24.0))
                                                            .rounded(design::radius::PILL)
                                                            .hover(|s| {
                                                                s.bg(design::surface::CAPSULE_HOVER)
                                                            })
                                                            .cursor_pointer()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .tooltip(design::tooltip("Close (Esc)"))
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.show_queue_filter_overlay =
                                                                        false;
                                                                    this.focus_handle
                                                                        .focus(window, cx);
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(icon(
                                                                AmcIcon::Close,
                                                                13.0,
                                                                rgb(0xa1a1aa),
                                                            )),
                                                    ),
                                            ),
                                    )
                                }),
                        )
                    }),
            )
            // Floating bottom-left History & Last Session corner controls (Swift HistoryCornerButtons)
            .when(active_page == ActivePage::Queue, |el| {
                let last_sess_count = (!self.last_session_dismissed)
                    .then(|| self.last_session.as_ref().map(|s| s.total_clip_count()))
                    .flatten()
                    .filter(|&n| n > 0);
                el.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .left_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("floating-history-btn")
                                .w(px(34.0))
                                .h(px(34.0))
                                .rounded(design::radius::LG)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(design::tooltip("Encode History & Statistics"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_tools_menu = false;
                                    this.sync_history_view(cx);
                                    this.history_view.update(cx, |hv, cx| {
                                        hv.set_embedded_tab(None, cx);
                                    });
                                    this.active_page = ActivePage::History;
                                    cx.notify();
                                }))
                                .child(icon(AmcIcon::History, 16.0, design::c_rgb(0xb4b4be))),
                        )
                        .child(
                            div()
                                .id("floating-tools-btn")
                                .w(px(34.0))
                                .h(px(34.0))
                                .rounded(design::radius::LG)
                                .bg(if self.show_tools_menu {
                                    design::surface::CAPSULE_HOVER
                                } else {
                                    design::surface::POPOVER
                                })
                                .border(design::HAIRLINE)
                                .border_color(if self.show_tools_menu {
                                    design::ring::SELECTED
                                } else {
                                    design::ring::STRONG
                                })
                                .shadow(design::shadow::popover())
                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(design::tooltip("Groups, Timeline, Analytics & Pro Tools"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_tools_menu = !this.show_tools_menu;
                                    cx.notify();
                                }))
                                .child(icon(
                                    AmcIcon::Layers,
                                    16.0,
                                    if self.show_tools_menu {
                                        rgb(0x60a5fa)
                                    } else {
                                        design::c_rgb(0xb4b4be)
                                    },
                                )),
                        )
                        .when_some(last_sess_count, |el, cnt| {
                            el.child(
                                div()
                                    .id("floating-last-session-pill")
                                    .h(px(34.0))
                                    .px_3()
                                    .rounded(design::radius::LG)
                                    .bg(design::surface::POPOVER)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::ACCENT_SUBTLE)
                                    .shadow(design::shadow::popover())
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0x93c5fd))
                                    .tooltip(design::tooltip(
                                        "Review and selectively restore clips from your previous session",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_tools_menu = false;
                                        this.sync_history_view(cx);
                                        this.history_view.update(cx, |hv, cx| {
                                            hv.open_last_session_tab(cx);
                                        });
                                        this.active_page = ActivePage::History;
                                        cx.notify();
                                    }))
                                    .child(format!("Last Session · {cnt}")),
                            )
                        }),
                )
            })
            // Floating bottom-center Conversion Progress Pill (only visible while converting)
            .when(self.is_converting && active_page == ActivePage::Queue, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded(design::radius::PILL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_3()
                                .child({
                                    let active_clip = self
                                        .items
                                        .iter()
                                        .chain(self.groups.iter().flat_map(|g| g.items.iter()))
                                        .find(|i| i.status == ConversionStatus::Converting);
                                    let total_batch = done_count + waiting_count + usize::from(active_clip.is_some());
                                    let current_num = (done_count + 1).min(total_batch.max(1));
                                    let queue_eta = self
                                        .batch_started_at
                                        .and_then(|started| {
                                            let elapsed = started.elapsed().as_secs_f64();
                                            let gained = overall as f64 - self.batch_start_progress;
                                            if elapsed > 5.0 && gained > 1.0 && overall < 99.5 {
                                                let rem =
                                                    elapsed * ((100.0 - overall as f64) / gained);
                                                Some(format!(" · Queue ~{}", format_duration(rem)))
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or_default();
                                    let clip_caption = if let Some(ac) = active_clip {
                                        let eta_part = ac
                                            .eta_label
                                            .as_deref()
                                            .map(|e| format!(" · File {e}"))
                                            .unwrap_or_default();
                                        format!(
                                            "{current_num}/{total_batch} · {} · {overall:.0}%{eta_part}{queue_eta}",
                                            ac.file_name()
                                        )
                                    } else {
                                        format!(
                                            "Converting · {overall:.0}%{queue_eta} ({done_count} done · {waiting_count} waiting)"
                                        )
                                    };
                                    div()
                                        .max_w(px(480.0))
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme_fg)
                                        .child(clip_caption)
                                })
                                .child(
                                    div().w(px(140.0)).child(
                                        Progress::new("overall-progress").value(overall),
                                    ),
                                )
                                .child(
                                    Button::new("floating-stop-btn")
                                        .danger()
                                        .xsmall()
                                        .label(tr(self.settings.app_language, UiKey::ActionStopEncoding))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_conversion(cx);
                                        })),
                                ),
                        ),
                )
            })
            .when(self.show_preset_drawer, |el| {
                el.child(self.render_preset_selector_drawer(cx))
            })
            .when(self.show_tools_menu, |el| {
                el.child(self.render_tools_popover(cx))
            })
            .when_some(self.active_sheet, |el, sheet| match sheet {
                ActiveSheet::Preview(id) => el.child(self.render_preview_sheet(id, cx)),
                ActiveSheet::AudioRouting(id) => el.child(self.render_audio_routing_sheet(id, cx)),
                ActiveSheet::SubtitleRouting(id) => {
                    el.child(self.render_subtitle_routing_sheet(id, cx))
                }
                ActiveSheet::Inspector => el.child(self.render_inspector_sheet(cx)),
                ActiveSheet::DcpMetadata(id) => el.child(self.render_dcp_metadata_sheet(id, cx)),
                ActiveSheet::ImfMetadata(id) => el.child(self.render_imf_metadata_sheet(id, cx)),
                ActiveSheet::Timecode(id) => el.child(self.render_timecode_sheet(id, cx)),
                ActiveSheet::ErrorDetails(id) => el.child(self.render_error_details_sheet(id, cx)),
                ActiveSheet::TrackPicker(id, mode) => {
                    el.child(self.render_track_picker_sheet(id, mode, cx))
                }
                ActiveSheet::MetadataPopover(id) => {
                    el.child(self.render_metadata_popover_sheet(id, cx))
                }
            })
            // Floating P2 Import Progress Overlay (Swift P2ImportProgressOverlay.swift)
            .when_some(self.p2_import_progress.clone(), |el, (frac, msg)| {
                el.child(
                    div()
                        .absolute()
                        .bottom_12()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_4()
                                .py_2()
                                .rounded(design::radius::PILL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme_fg)
                                        .child(msg),
                                )
                                .child(
                                    div()
                                        .w(px(120.0))
                                        .child(Progress::new("p2-import-prog").value(frac * 100.0)),
                                )
                                .child(
                                    Button::new("p2-import-cancel")
                                        .danger()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_p2_preparation(cx);
                                        })),
                                ),
                        ),
                )
            })
            // Floating P2 Import Failure Capsule (Swift P2ImportProgressOverlay.failureMessage)
            .when_some(self.p2_import_failure_message.clone(), |el, msg| {
                el.child(
                    div()
                        .absolute()
                        .bottom_12()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_4()
                                .py_2()
                                .rounded(design::radius::PILL)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!("⚠ {msg}")),
                                )
                                .child(
                                    Button::new("p2-fail-dismiss")
                                        .ghost()
                                        .xsmall()
                                        .label("Dismiss")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.p2_import_failure_message = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            // Swift `settingsSyncNoticeOverlay`: settings arrived from another machine.
            .when_some(self.settings_sync_notice.clone(), |el, msg| {
                el.child(
                    div()
                        .absolute()
                        .top_3()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("settings-sync-notice")
                                .max_w(px(560.0))
                                .px_3p5()
                                .py_2()
                                .rounded(design::radius::PILL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icon(AmcIcon::CloudSync, 14.0, theme_fg))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme_fg)
                                        .truncate()
                                        .child(msg),
                                ),
                        ),
                )
            })
            // Floating temporary status toast (auto-dismisses after 4s; never shifts queue layout)
            .when_some(self.status_notice.clone(), |el, msg| {
                let single_line = msg
                    .lines()
                    .next()
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let is_warn = single_line.to_ascii_lowercase().contains("fail")
                    || single_line.to_ascii_lowercase().contains("error")
                    || single_line.to_ascii_lowercase().contains("cannot")
                    || single_line.to_ascii_lowercase().contains("unavailable");
                el.child(
                    div()
                        .absolute()
                        .bottom_12()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .max_w(px(560.0))
                                .px_3p5()
                                .py_2()
                                .rounded(design::radius::PILL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(if is_warn {
                                    design::chip::AMBER.border
                                } else {
                                    design::ring::STRONG
                                })
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(is_warn, |row| {
                                    row.child(icon(AmcIcon::AlertTriangle, 13.0, rgb(0xfbbf24)))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_warn {
                                            design::banner::WARNING.fg.into()
                                        } else {
                                            theme_fg
                                        })
                                        .truncate()
                                        .child(single_line),
                                )
                                .child(
                                    div()
                                        .id("dismiss-status-notice")
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded(design::radius::PILL)
                                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.status_notice = None;
                                            this.status_notice_tracked = None;
                                            cx.notify();
                                        }))
                                        .child(icon(AmcIcon::Close, 11.0, rgb(0xa1a1aa))),
                                ),
                        ),
                )
            })
            // Floating Group Created Toast (Swift VideoFileListView GroupCreatedOverlay)
            .when_some(self.group_created_toast.clone(), |el, (gid, _gname)| {
                el.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .right_3()
                        .px_3()
                        .py_2()
                        .rounded(design::radius::LG)
                        .bg(design::surface::POPOVER)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::ACCENT_SUBTLE)
                        .shadow(design::shadow::popover())
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(AmcIcon::Layers, 14.0, rgb(0x60a5fa)))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0x93c5fd))
                                .child("New group created"),
                        )
                        .child(
                            Button::new("grp-toast-show")
                                .primary()
                                .xsmall()
                                .label("Scroll to group")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.selected_item_ids.clear();
                                    this.select_group(gid, window, cx);
                                    this.scroll_queue_to_group(gid);
                                    this.group_created_toast = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("grp-toast-dismiss")
                                .ghost()
                                .xsmall()
                                .label("✕")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.group_created_toast = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when_some(self.preset_override_target, |el, target| {
                el.child(self.render_preset_override_popover(target, cx))
            })
            .when_some(self.context_menu, |el, menu| {
                el.child(self.render_queue_context_menu(menu, window, cx))
            })
            .when_some(self.confirm_action, |el, action| {
                el.child(self.render_confirm_modal(action, cx))
            })
            .when(self.recursive_prompt.is_some(), |el| {
                el.child(self.render_recursive_encoding_prompt(cx))
            })
            .when(self.show_watch_pending_popover, |el| {
                el.child(self.render_watch_pending_popover(cx))
            })
            .when(self.url_overlay.visible, |el| {
                el.child(self.render_url_input_overlay(cx))
            })
            .when(self.show_preset_quick_select, |el| {
                el.child(self.render_preset_quick_select_overlay(cx))
            })
            .when(self.show_about_modal, |el| {
                el.child(self.render_about_modal(cx))
            })
            // Floating Update Notification Banner (Swift UpdateNotificationView parity)
            .when_some(
                (!self.update_banner_dismissed)
                    .then(|| self.update_banner_release.clone())
                    .flatten(),
                |el, rel| {
                    let rel_url = rel.release_url.clone();
                    el.child(
                        div()
                            .id("update-notif-banner")
                            .absolute()
                            .top(px(58.0))
                            .right_4()
                            .w(px(340.0))
                            .p_3()
                            .rounded(design::radius::LG)
                            .bg(design::surface::POPOVER)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SELECTED)
                            .shadow(design::shadow::popover())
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
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0x93c5fd))
                                            .child(format!("Update Available: v{}", rel.latest_version)),
                                    )
                                    .child(
                                        Button::new("update-banner-dismiss")
                                            .ghost()
                                            .xsmall()
                                            .label("Dismiss")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.update_banner_dismissed = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "Current: v{} → Latest: v{}",
                                        rel.current_version, rel.latest_version
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("update-banner-open")
                                            .primary()
                                            .xsmall()
                                            .label("Release Notes & Download ↗")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.open_url(&rel_url);
                                                this.update_banner_dismissed = true;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                },
            )
    }
}

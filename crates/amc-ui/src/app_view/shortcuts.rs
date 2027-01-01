use super::*;

impl ConverterAppView {
    pub(super) fn handle_global_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cmd_mod = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let alt_mod = event.keystroke.modifiers.alt;
        let shift_mod = event.keystroke.modifiers.shift;

        if cmd_mod
            && !alt_mod
            && !shift_mod
            && event.keystroke.key.eq_ignore_ascii_case("q")
        {
            self.request_quit(cx);
            return;
        }

        if event.keystroke.key.as_str() == "escape" {
            if self.show_about_modal {
                self.show_about_modal = false;
                cx.notify();
            } else if self.context_menu.is_some() {
                self.context_menu = None;
                cx.notify();
            } else if self.confirm_action.is_some() {
                self.confirm_action = None;
                cx.notify();
            } else if self.inline_rename_item_id.is_some() || self.inline_rename_group_id.is_some() {
                self.inline_rename_item_id = None;
                self.inline_rename_group_id = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.url_overlay.visible {
                self.url_overlay.visible = false;
                self.url_overlay.error = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.preset_override_target.is_some() {
                self.preset_override_target = None;
                cx.notify();
            } else if self.show_watch_pending_popover {
                self.show_watch_pending_popover = false;
                cx.notify();
            } else if self.show_queue_filter_overlay {
                self.show_queue_filter_overlay = false;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.show_preset_quick_select {
                self.show_preset_quick_select = false;
                cx.notify();
            } else if self.show_tools_menu {
                self.show_tools_menu = false;
                cx.notify();
            } else if self.active_sheet.is_some() {
                match self.active_sheet {
                    Some(ActiveSheet::Preview(_)) => {
                        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                    }
                    Some(ActiveSheet::DcpMetadata(id)) => {
                        self.save_dcp_metadata_sheet(id, cx);
                    }
                    Some(ActiveSheet::ImfMetadata(id)) => {
                        self.save_imf_metadata_sheet(id, cx);
                    }
                    _ => {}
                }
                self.active_sheet = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.show_preset_drawer {
                self.show_preset_drawer = false;
                cx.notify();
            } else if self.show_watch_drawer {
                self.show_watch_drawer = false;
                cx.notify();
            } else if self.inline_comment_item_id.is_some() {
                self.inline_comment_item_id = None;
            self.inline_rename_item_id = None;
            self.inline_rename_group_id = None;
            self.context_menu = None;
            self.confirm_action = None;
            self.tc_sheet_error = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.active_page == ActivePage::Queue && !self.queue_search_query.is_empty() {
                self.queue_search_query.clear();
                self.queue_search_input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.focus_handle.focus(window, cx);
                cx.notify();
            } else if self.active_page == ActivePage::Queue && self.selected_item_ids.len() > 1 {
                self.selected_item_ids.clear();
                if let Some(sel) = self.selected_item_id {
                    self.selected_item_ids.insert(sel);
                }
                cx.notify();
            } else if self.active_page == ActivePage::Metadata
                && !self.metadata_view.search_query.is_empty()
            {
                self.metadata_view.search_query.clear();
                self.metadata_search_input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                cx.notify();
            } else if self.active_page == ActivePage::Settings
                && self.settings_view.read(cx).is_recording_shortcut()
            {
                // Only exit shortcut recording mode; keep Settings open.
                self.settings_view
                    .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                cx.notify();
            } else if self.active_page != ActivePage::Queue {
                if self.active_page == ActivePage::Merge {
                    self.merge_view.update(cx, |mv, cx| mv.pause_playback(cx));
                    // Unsaved group edits: Escape closes the prompt or opens it, not the page.
                    let stay = self.merge_view.update(cx, |mv, cx| {
                        if mv.leave_prompt_open() {
                            mv.cancel_leave_prompt(cx);
                            true
                        } else {
                            !mv.request_leave(crate::merge_view::LeaveIntent::Back, cx)
                        }
                    });
                    if stay {
                        return;
                    }
                } else if self.active_page == ActivePage::Settings {
                    self.settings_view
                        .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                }
                self.active_page = ActivePage::Queue;
                cx.notify();
            }
            return;
        }

        // Block global shortcuts while modal overlays are open (Swift 4.8 modal isolation),
        // and route keyboard navigation directly to active overlays.
        if self.show_about_modal
            || self.preset_override_target.is_some()
            || self.confirm_action.is_some()
        {
            cx.stop_propagation();
            return;
        }

        // Sheet-scoped keyboard shortcuts for Audio Routing & Timecode sheets (Swift parity).
        if let Some(ActiveSheet::AudioRouting(item_id)) = self.active_sheet {
            let key = event.keystroke.key.as_str();
            if event.keystroke.modifiers.control
                && !alt_mod
                && !shift_mod
                && key.eq_ignore_ascii_case("m")
            {
                self.mutate_audio_routing(
                    item_id,
                    |r| r.mute_all = !r.mute_all,
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if cmd_mod && alt_mod && !shift_mod && key.eq_ignore_ascii_case("s") {
                let streams = self
                    .find_item(item_id)
                    .and_then(|i| i.metadata.as_ref())
                    .map(|m| m.audio_streams.clone())
                    .unwrap_or_default();
                self.mutate_audio_routing(
                    item_id,
                    |r| r.toggle_all_surround_downmix(&streams),
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if cmd_mod && alt_mod && !shift_mod && key.len() == 1
                && let Some(d) = key.chars().next().and_then(|c| c.to_digit(10))
                && (1..=9).contains(&d)
            {
                let out_idx = (d - 1) as usize;
                self.mutate_audio_routing(
                    item_id,
                    |r| {
                        let enabled_positions: Vec<usize> = r
                            .tracks
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| t.enabled)
                            .map(|(idx, _)| idx)
                            .collect();
                        if let Some(&raw_pos) = enabled_positions.get(out_idx)
                            && let Some(track) = r.tracks.get_mut(raw_pos)
                        {
                            track.downmix = if track.downmix == ChannelDownmix::Stereo {
                                ChannelDownmix::Original
                            } else {
                                ChannelDownmix::Stereo
                            };
                        }
                    },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if cmd_mod && !alt_mod && !shift_mod && key.len() == 1
                && let Some(d) = key.chars().next().and_then(|c| c.to_digit(10))
                && (1..=8).contains(&d)
            {
                let in_idx = (d - 1) as usize;
                self.mutate_audio_routing(
                    item_id,
                    |r| {
                        if let Some(pos) = r
                            .tracks
                            .iter()
                            .position(|t| t.source_audio_index == in_idx)
                        {
                            r.toggle_track(pos);
                        }
                    },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            if !cmd_mod && !alt_mod && (key == "backspace" || key == "delete")
                && !self.routing.audio_selected_tracks.is_empty()
            {
                let selected: Vec<usize> = self.routing.audio_selected_tracks.drain().collect();
                self.mutate_audio_routing(
                    item_id,
                    |r| {
                        for pos in selected {
                            if let Some(t) = r.tracks.get_mut(pos) {
                                t.enabled = false;
                            }
                        }
                    },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
        }

        if let Some(ActiveSheet::Timecode(item_id)) = self.active_sheet {
            let key = event.keystroke.key.as_str();
            if cmd_mod && !alt_mod && !shift_mod && matches!(key, "1" | "2" | "3") {
                let target_mode = match key {
                    "1" => TimecodeMode::PreserveSource,
                    "2" => TimecodeMode::Manual,
                    _ => TimecodeMode::Disable,
                };
                self.tc_sheet_error = None;
                let default_tc = self.settings.default_manual_timecode.clone();
                let mut sync_val: Option<String> = None;
                if let Some(it) = self.find_item_mut(item_id) {
                    let edits = it.metadata_edits.get_or_insert_with(MetadataEdits::default);
                    edits.timecode_mode = target_mode;
                    if target_mode != TimecodeMode::Manual {
                        edits.timecode_override = None;
                    } else if edits.timecode_override.is_none() {
                        let initial = it
                            .metadata
                            .as_ref()
                            .and_then(|m| m.timecode.clone())
                            .unwrap_or_else(|| default_tc.clone());
                        edits.timecode_override = Some(initial.clone());
                        sync_val = Some(initial);
                    }
                }
                if let Some(val) = sync_val {
                    self.tc_sheet_input.update(cx, |inp, cx| {
                        inp.set_value(val, window, cx);
                    });
                }
                if target_mode == TimecodeMode::Manual {
                    self.tc_sheet_input.update(cx, |inp, cx| inp.focus(window, cx));
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
            // Instant digit typing while in Preserve/Disable switches to Manual Override & enters digit
            if !cmd_mod && !alt_mod && !shift_mod && key.len() == 1
                && key.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                let cur_mode = self
                    .find_item(item_id)
                    .and_then(|i| i.metadata_edits.as_ref())
                    .map(|e| e.effective_timecode_mode())
                    .unwrap_or(TimecodeMode::PreserveSource);
                if cur_mode != TimecodeMode::Manual {
                    let digit = key.to_string();
                    if let Some(it) = self.find_item_mut(item_id) {
                        let edits = it.metadata_edits.get_or_insert_with(MetadataEdits::default);
                        edits.timecode_mode = TimecodeMode::Manual;
                        edits.timecode_override = Some(digit.clone());
                    }
                    self.tc_sheet_input.update(cx, |inp, cx| {
                        inp.set_value(digit, window, cx);
                        inp.focus(window, cx);
                    });
                    self.tc_sheet_error = None;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
        }

        if self.url_overlay.visible {
            let overlay_primary = if cfg!(target_os = "macos") {
                event.keystroke.modifiers.platform
            } else {
                cmd_mod
            };
            if self.settings.shortcuts.resolve(
                ShortcutScope::Global,
                &event.keystroke.key,
                overlay_primary,
                alt_mod,
                shift_mod,
            ) == Some(ShortcutCommand::OpenQuickUrlOverlay)
            {
                self.url_overlay.visible = false;
                self.url_overlay.error = None;
                self.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let key = event.keystroke.key.as_str();
            let url_input_focused = self
                .url_overlay.input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            if url_input_focused
                && !cmd_mod
                && !alt_mod
                && !shift_mod
                && (key == "up" || key == "down")
            {
                self.cycle_url_overlay_history(key == "up", window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if self.show_preset_quick_select {
            let visible = self.settings.visible_presets();
            let count = visible.len();
            if count > 0 {
                let key_norm = amc_core::normalize_key(event.keystroke.key.as_str());
                let key = key_norm.as_str();
                match key {
                    "right" | "down" => {
                        self.preset_quick_select_index =
                            (self.preset_quick_select_index + 1) % count;
                        cx.notify();
                    }
                    "left" | "up" => {
                        self.preset_quick_select_index =
                            (self.preset_quick_select_index + count - 1) % count;
                        cx.notify();
                    }
                    "enter" | "return" => {
                        if let Some(&preset) = visible.get(self.preset_quick_select_index) {
                            self.select_preset(preset, cx);
                            self.show_preset_quick_select = false;
                            cx.notify();
                        }
                    }
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "0" => {
                        let digit_idx = match key {
                            "0" => 9,
                            d => d.parse::<usize>().unwrap_or(1).saturating_sub(1),
                        };
                        if let Some(&preset) = visible.get(digit_idx) {
                            self.select_preset(preset, cx);
                            self.show_preset_quick_select = false;
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }
            cx.stop_propagation();
            return;
        }

        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && cmd_mod
            && !alt_mod
            && !shift_mod
        {
            let key_norm = amc_core::normalize_key(event.keystroke.key.as_str());
            if matches!(
                key_norm.as_str(),
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "0"
            ) {
                let digit_idx = match key_norm.as_str() {
                    "0" => 9,
                    d => d.parse::<usize>().unwrap_or(1).saturating_sub(1),
                };
                let visible = self.settings.visible_presets();
                if let Some(&preset) = visible.get(digit_idx) {
                    self.select_preset(preset, cx);
                    cx.stop_propagation();
                    return;
                }
            }
        }

        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && event.keystroke.key.eq_ignore_ascii_case("m")
            && let Some(sel_id) = self.selected_item_id
        {
            self.toggle_mute_for_item(sel_id, cx);
            cx.stop_propagation();
            return;
        }

        // SwiftUI parity on macOS: Control+S cycles queue sort modes.
        #[cfg(target_os = "macos")]
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && event.keystroke.modifiers.control
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && event.keystroke.key.eq_ignore_ascii_case("s")
        {
            self.cycle_queue_sort(cx);
            cx.stop_propagation();
            return;
        }

        // SwiftUI parity on macOS: Control+D toggles Date Tag while Command+D opens Download URL overlay.
        #[cfg(target_os = "macos")]
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && event.keystroke.modifiers.control
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && event.keystroke.key.eq_ignore_ascii_case("d")
        {
            if self.selected_item_ids.len() > 1 {
                self.batch_toggle_date_tag_selected(cx);
            } else if let Some(sel_id) = self.selected_item_id
                && let Some(item) = self.find_item_mut(sel_id)
            {
                item.include_date_tag = !item.include_date_tag;
                let state = if item.include_date_tag { "On" } else { "Off" };
                self.status_notice = Some(format!(
                    "Date tag {state} for {}",
                    item.file_name()
                ));
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }

        let allow_global_shortcut = self.confirm_action.is_none()
            && (cmd_mod
                || (self.active_sheet.is_none()
                    && self.active_page == ActivePage::Queue
                    && !self.any_inspector_input_focused(window, cx)));
        if allow_global_shortcut
            && let Some(cmd) = self.settings.shortcuts.resolve(
                ShortcutScope::Global,
                &event.keystroke.key,
                cmd_mod,
                alt_mod,
                shift_mod,
            )
        {
            match cmd {
                ShortcutCommand::OpenFiles => {
                    self.open_add_files_dialog(cx);
                }
                ShortcutCommand::ImportCameraCard => {
                    if self.active_page == ActivePage::CameraCard {
                        self.active_page = ActivePage::Queue;
                        cx.notify();
                    } else {
                        self.open_camera_card_import(cx);
                    }
                }
                ShortcutCommand::StartOrCancelConversion => {
                    if self.is_converting {
                        self.cancel_conversion(cx);
                    } else {
                        self.start_conversion(cx);
                    }
                }
                ShortcutCommand::TogglePresetQuickSelect => {
                    self.show_preset_quick_select = !self.show_preset_quick_select;
                    if self.show_preset_quick_select {
                        let visible = self.settings.visible_presets();
                        self.preset_quick_select_index = visible
                            .iter()
                            .position(|&p| p == self.selected_preset)
                            .unwrap_or(0);
                    }
                    cx.notify();
                }
                ShortcutCommand::ToggleSettings => {
                    if self.active_page == ActivePage::Settings {
                        self.settings_view
                            .update(cx, |sv, cx| sv.cancel_shortcut_recording(cx));
                        self.active_page = ActivePage::Queue;
                    } else {
                        self.close_active_sheet_if_open(cx);
                        self.sync_history_view(cx);
                        let s = self.settings.clone();
                        let b = self.binaries.clone();
                        let mpv = self.mpv_preview.read(cx).is_available();
                        self.settings_view.update(cx, |sv, cx| {
                            sv.sync_from_app(s, b, mpv, window, cx);
                        });
                        self.active_page = ActivePage::Settings;
                    }
                    cx.notify();
                }
                ShortcutCommand::ToggleInspector => {
                    if self.active_sheet == Some(ActiveSheet::Inspector) {
                        self.active_sheet = None;
                    } else {
                        if matches!(self.active_sheet, Some(ActiveSheet::Preview(_))) {
                            self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                        }
                        self.active_sheet = Some(ActiveSheet::Inspector);
                    }
                    cx.notify();
                }
                ShortcutCommand::ToggleWatchDrawer => {
                    self.show_watch_drawer = !self.show_watch_drawer;
                    cx.notify();
                }
                ShortcutCommand::FocusSearch => {
                    if self.active_page == ActivePage::Queue && self.active_sheet.is_none() {
                        if self.show_queue_filter_overlay
                            && self.queue_search_input.focus_handle(cx).is_focused(window)
                        {
                            self.show_queue_filter_overlay = false;
                            self.focus_handle.focus(window, cx);
                        } else {
                            self.show_tools_menu = false;
                            self.show_preset_drawer = false;
                            self.show_queue_filter_overlay = true;
                            self.queue_search_input.update(cx, |inp, cx| {
                                inp.focus(window, cx);
                            });
                        }
                        cx.notify();
                    } else if self.active_page == ActivePage::Metadata {
                        self.metadata_search_input.update(cx, |inp, cx| {
                            inp.focus(window, cx);
                        });
                    } else if self.active_page == ActivePage::History {
                        self.history_view.update(cx, |hv, cx| {
                            hv.focus_search(window, cx);
                        });
                    } else if self.active_page == ActivePage::Settings {
                        self.settings_view.update(cx, |sv, cx| {
                            sv.focus_search(window, cx);
                        });
                    }
                }
                ShortcutCommand::CycleQueueSort => {
                    if self.active_page == ActivePage::Queue && self.active_sheet.is_none() {
                        self.cycle_queue_sort(cx);
                    }
                }
                ShortcutCommand::ToggleDateTag => {
                    if self.active_page == ActivePage::Queue {
                        if self.selected_item_ids.len() > 1 {
                            self.batch_toggle_date_tag_selected(cx);
                        } else if let Some(sel_id) = self.selected_item_id
                            && let Some(item) = self.find_item_mut(sel_id)
                        {
                            item.include_date_tag = !item.include_date_tag;
                            let state = if item.include_date_tag { "On" } else { "Off" };
                            self.status_notice = Some(format!(
                                "Date tag {state} for {}",
                                item.file_name()
                            ));
                            cx.notify();
                        }
                    }
                }
                ShortcutCommand::OpenQuickUrlOverlay => {
                    if self.url_overlay.visible {
                        self.url_overlay.visible = false;
                        self.url_overlay.error = None;
                        self.focus_handle.focus(window, cx);
                        cx.notify();
                    } else {
                        self.open_url_overlay(window, cx);
                    }
                }
                ShortcutCommand::NextTip => {
                    self.tip_index = (self.tip_index + 1) % WORKFLOW_TIPS.len();
                    cx.notify();
                }
                ShortcutCommand::NewEncodingGroup => {
                    if !self.is_converting {
                        self.create_group_from_queue_or_picker(window, cx);
                    }
                }
                ShortcutCommand::GroupSelected => {
                    if self.active_page == ActivePage::Queue && !self.is_converting {
                        if self.selected_item_ids.len() >= 2 {
                            self.group_selected_items(window, cx);
                        } else {
                            self.create_group_from_queue_or_picker(window, cx);
                        }
                    }
                }
                ShortcutCommand::ToggleMuteSelected => {
                    if self.active_page == ActivePage::Queue
                        && let Some(sel_id) = self.selected_item_id
                    {
                        self.toggle_mute_for_item(sel_id, cx);
                    }
                }
                ShortcutCommand::OpenTrimPreview => {
                    if self.active_page == ActivePage::Queue
                        && let Some(sel_id) = self.selected_item_id
                    {
                        self.preview_item(sel_id, window, cx);
                    }
                }
                ShortcutCommand::OpenFullscreen => {
                    if self.active_page == ActivePage::Queue
                        && let Some(sel_id) = self.selected_item_id
                    {
                        self.open_fullscreen_player(sel_id, cx);
                    }
                }
                ShortcutCommand::OpenTimecode => {
                    if self.active_page == ActivePage::Queue
                        && let Some(sel_id) = self.selected_item_id
                    {
                        self.open_timecode_sheet(sel_id, window, cx);
                    }
                }
                ShortcutCommand::OpenAudioRouting => {
                    if self.active_page == ActivePage::Queue
                        && let Some(sel_id) = self.selected_item_id
                    {
                        self.open_audio_routing_sheet(sel_id, window, cx);
                    }
                }
                ShortcutCommand::OpenMetadata => {
                    if let Some(sel_id) = self.selected_item_id {
                        self.close_active_sheet_if_open(cx);
                        let all_meta_items: Vec<QueueItem> = self
                            .items
                            .iter()
                            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
                            .cloned()
                            .collect();
                        self.metadata_view.open_for_item(sel_id, &all_meta_items);
                        self.active_page = ActivePage::Metadata;
                        cx.notify();
                    }
                }
                ShortcutCommand::OpenCropMode => {
                    if self.active_page == ActivePage::Queue
                        && let Some(sel_id) = self.selected_item_id
                    {
                        self.preview_item(sel_id, window, cx);
                        self.mpv_preview.update(cx, |pv, cx| {
                            pv.enter_crop_mode(cx);
                        });
                    }
                }
                ShortcutCommand::SelectOutputFolder => {
                    self.open_output_folder_dialog(cx);
                }
                ShortcutCommand::ToggleMerge => {
                    if self.active_page == ActivePage::Merge {
                        self.active_page = ActivePage::Queue;
                    } else {
                        self.close_active_sheet_if_open(cx);
                        let bins = self.binaries.clone();
                        let out_dir = self.settings.output_dir.clone();
                        let opts = self.settings.preset_options.clone();
                        let has_clips = self.merge_view.read(cx).has_clips();
                        self.merge_view.update(cx, |mv, cx| {
                            mv.sync_config(bins, out_dir, opts, cx);
                            mv.focus_view(window, cx);
                        });
                        if !has_clips && !self.items.is_empty() {
                            self.sync_merge_clips_from_queue(cx);
                        }
                        self.active_page = ActivePage::Merge;
                    }
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }

        // Tab / Shift+Tab cycles inline comment editing across visible queue items (SwiftUI parity)
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && !cmd_mod
            && !alt_mod
            && event.keystroke.key.as_str() == "tab"
            && !self.settings.compact_queue_view
            && !self.items.is_empty()
            && (self.inline_comment_item_id.is_some()
                || !self.any_inspector_input_focused(window, cx))
        {
            self.cycle_inline_comment(shift_mod, window, cx);
            cx.stop_propagation();
            return;
        }

        // Cmd/Ctrl+Z (undo) & Cmd/Ctrl+Shift+Z (redo) on Queue page
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && cmd_mod
            && !alt_mod
            && !self.any_inspector_input_focused(window, cx)
            && amc_core::normalize_key(&event.keystroke.key) == "z"
        {
            if shift_mod {
                self.redo_queue(window, cx);
            } else {
                self.undo_queue(window, cx);
            }
            cx.stop_propagation();
            return;
        }

        // Cmd/Ctrl+A (select all visible) & Cmd/Ctrl+G (group selected) on Queue page
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && cmd_mod
            && !alt_mod
            && !shift_mod
            && !self.any_inspector_input_focused(window, cx)
        {
            let norm = amc_core::normalize_key(&event.keystroke.key);
            if norm == "a" && !self.items.is_empty() {
                let visible = self.visible_queue_item_ids();
                if !visible.is_empty() {
                    self.selected_item_ids = visible.iter().copied().collect();
                    if self.selected_item_id.is_none() {
                        self.selected_item_id = visible.first().copied();
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            } else if norm == "g" && !self.is_converting {
                if self.selected_item_ids.len() >= 2 {
                    self.group_selected_items(window, cx);
                } else {
                    self.create_group_from_queue_or_picker(window, cx);
                }
                cx.stop_propagation();
                return;
            }
        }

        // Command/Ctrl + Up/Down reorders selected queue items (SwiftUI parity)
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && cmd_mod
            && !alt_mod
            && !shift_mod
            && !self.any_inspector_input_focused(window, cx)
        {
            match event.keystroke.key.as_str() {
                "up" => {
                    self.move_selected_items_in_queue(true, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    self.move_selected_items_in_queue(false, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        // Queue navigation shortcuts when on the Queue page (strictly isolated from modal sheets)
        if self.active_page == ActivePage::Queue
            && self.active_sheet.is_none()
            && !cmd_mod
            && !alt_mod
            && !self.any_inspector_input_focused(window, cx)
        {
            match event.keystroke.key.as_str() {
                "down" => {
                    let visible = self.visible_queue_item_ids();
                    if !visible.is_empty() {
                        let next_idx = self
                            .selected_item_id
                            .and_then(|id| visible.iter().position(|&v| v == id))
                            .map(|idx| (idx + 1).min(visible.len() - 1))
                            .unwrap_or(0);
                        let next_id = visible[next_idx];
                        if !shift_mod {
                            self.selected_item_ids.clear();
                        }
                        self.selected_item_ids.insert(next_id);
                        self.select_item(next_id, window, cx);
                        self.scroll_queue_to_item(next_id);
                        cx.stop_propagation();
                    }
                }
                "up" => {
                    let visible = self.visible_queue_item_ids();
                    if !visible.is_empty() {
                        let prev_idx = self
                            .selected_item_id
                            .and_then(|id| visible.iter().position(|&v| v == id))
                            .map(|idx| idx.saturating_sub(1))
                            .unwrap_or(0);
                        let prev_id = visible[prev_idx];
                        if !shift_mod {
                            self.selected_item_ids.clear();
                        }
                        self.selected_item_ids.insert(prev_id);
                        self.select_item(prev_id, window, cx);
                        self.scroll_queue_to_item(prev_id);
                        cx.stop_propagation();
                    }
                }
                "space" if !shift_mod => {
                    if let Some(sel_id) = self.selected_item_id {
                        self.open_fullscreen_player(sel_id, cx);
                        cx.stop_propagation();
                    }
                }
                "enter" if !shift_mod => {
                    if let Some(sel_id) = self.selected_item_id {
                        self.preview_item(sel_id, window, cx);
                        cx.stop_propagation();
                    }
                }
                "delete" | "backspace" if !shift_mod => {
                    if self.selected_item_ids.len() > 1 {
                        self.batch_remove_selected(window, cx);
                        cx.stop_propagation();
                    } else if let Some(gid) = self.selected_group_id {
                        self.confirm_action = Some(ConfirmAction::DeleteGroup(gid));
                        cx.notify();
                        cx.stop_propagation();
                    } else if let Some(sel_id) = self.selected_item_id {
                        if let Some(pos) = self.items.iter().position(|i| i.id == sel_id)
                            && self.items[pos].status != ConversionStatus::Converting
                        {
                            self.push_queue_undo_snapshot();
                            let removed = self.items.remove(pos);
                            if let Some(dl) = removed.download {
                                self.download_view
                                    .update(cx, |dv, cx| dv.cancel_job_or_scheduled(dl.job_id, cx));
                            }
                            self.thumbnails.remove(&sel_id);
                            self.selected_item_ids.remove(&sel_id);
                            if self.inline_comment_item_id == Some(sel_id) {
                                self.inline_comment_item_id = None;
                                self.inline_rename_item_id = None;
                                self.inline_rename_group_id = None;
                                self.context_menu = None;
                                self.confirm_action = None;
                                self.tc_sheet_error = None;
                            }
                            self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                            let next_id = self
                                .items
                                .get(pos)
                                .or_else(|| self.items.last())
                                .map(|i| i.id);
                            if let Some(nid) = next_id {
                                self.selected_item_ids.insert(nid);
                                self.select_item(nid, window, cx);
                            } else {
                                self.selected_item_id = None;
                                self.clear_inspector_inputs(window, cx);
                            }
                            self.persist_last_session();
                            cx.notify();
                            cx.stop_propagation();
                        } else if let Some(g_idx) = self
                            .groups
                            .iter()
                            .position(|g| g.items.iter().any(|c| c.id == sel_id))
                            && self.groups[g_idx].effective_status() != ConversionStatus::Converting
                        {
                            self.push_queue_undo_snapshot();
                            self.groups[g_idx].items.retain(|c| c.id != sel_id);
                            self.thumbnails.remove(&sel_id);
                            self.selected_item_ids.remove(&sel_id);
                            self.selected_item_id = None;
                            if self.mpv_preview.read(cx).active_item_id() == Some(sel_id) {
                                self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                            }
                            self.clear_inspector_inputs(window, cx);
                            self.persist_last_session();
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                }
                _ => {}
            }
        }
    }

}

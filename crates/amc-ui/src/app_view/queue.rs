use super::*;
use amc_core::queue_order::QueueEntry;

impl ConverterAppView {
    pub(super) fn apply_default_item_flags(&mut self, item: &mut QueueItem) {
        item.include_date_tag = self.settings.comment_settings.include_date_tag_by_default;
        item.auto_analytics = self.settings.post_conversion.auto_analytics_default;
        item.auto_transcribe = self.settings.post_conversion.auto_transcribe_default;
        item.embed_subtitles = self.settings.post_conversion.embed_generated_subtitles;
        item.auto_upload = self.settings.rclone.upload_default_enabled;
        if self
            .settings
            .effective_filename_template()
            .contains("{counter}")
            && item.custom_counter_value.is_none()
        {
            item.custom_counter_value =
                Some(self.settings.filename_processing.reserve_counter());
            self.save_settings_safely();
        }
        if self.selected_preset == ExportPreset::VideoLoop
            && self.settings.videoloop_mute_by_default
            && item.preset_override.is_none()
        {
            let routing = item
                .audio_routing
                .get_or_insert_with(AudioRoutingConfig::default);
            routing.mute_all = true;
        }
        match self.settings.default_timecode_mode {
            TimecodeMode::PreserveSource => {}
            TimecodeMode::Disable => {
                let edits = item
                    .metadata_edits
                    .get_or_insert_with(MetadataEdits::default);
                edits.timecode_mode = TimecodeMode::Disable;
                edits.timecode_override = None;
            }
            TimecodeMode::Manual => {
                let tc = self.settings.default_manual_timecode.trim();
                if validate_timecode(tc) {
                    let edits = item
                        .metadata_edits
                        .get_or_insert_with(MetadataEdits::default);
                    edits.timecode_mode = TimecodeMode::Manual;
                    edits.timecode_override = Some(tc.to_string());
                }
            }
        }
    }

    pub(super) fn item_matches_queue_search(&self, item: &QueueItem) -> bool {
        let q = self.queue_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        if item.file_name().to_ascii_lowercase().contains(&q) {
            return true;
        }
        if item
            .comment
            .as_deref()
            .is_some_and(|c| c.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
        if item
            .metadata_edits
            .as_ref()
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|c| c.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
        if item
            .metadata
            .as_ref()
            .and_then(|m| m.video_format_summary())
            .is_some_and(|v| v.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
        false
    }

    pub(super) fn group_matches_queue_search(&self, group: &EncodingGroup) -> bool {
        let q = self.queue_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        if group.name.to_ascii_lowercase().contains(&q) {
            return true;
        }
        group.items.iter().any(|i| self.item_matches_queue_search(i))
    }

    /// Clips in the order the queue shows them: expanded groups' clips first
    /// (groups render above single clips), then the single clips. Arrow keys,
    /// Shift-click ranges and Select All follow this order.
    pub(super) fn visible_queue_item_ids(&self) -> Vec<QueueItemId> {
        let mut out: Vec<QueueItemId> = Vec::new();
        for entry in self.queue_entries() {
            match entry {
                QueueEntry::Group(gid) => {
                    let Some(g) = self.groups.iter().find(|g| g.id == gid) else {
                        continue;
                    };
                    if g.is_expanded
                        && self.queue_filter.matches(g.effective_status())
                        && self.group_matches_queue_search(g)
                    {
                        out.extend(
                            g.items
                                .iter()
                                .filter(|c| {
                                    self.queue_filter.matches(c.status)
                                        && self.item_matches_queue_search(c)
                                })
                                .map(|c| c.id),
                        );
                    }
                }
                QueueEntry::Item(id) => {
                    if self.items.iter().any(|i| {
                        i.id == id
                            && self.queue_filter.matches(i.status)
                            && self.item_matches_queue_search(i)
                    }) {
                        out.push(id);
                    }
                }
            }
        }
        out
    }

    pub(super) fn apply_queue_sort(&mut self, mode: QueueSortMode, cx: &mut Context<Self>) {
        self.queue_sort = mode;
        match mode {
            QueueSortMode::Manual => {}
            QueueSortMode::NameAsc => {
                self.items.sort_by(|a, b| {
                    a.file_name()
                        .to_ascii_lowercase()
                        .cmp(&b.file_name().to_ascii_lowercase())
                });
            }
            QueueSortMode::NameDesc => {
                self.items.sort_by(|a, b| {
                    b.file_name()
                        .to_ascii_lowercase()
                        .cmp(&a.file_name().to_ascii_lowercase())
                });
            }
            QueueSortMode::DurationDesc => {
                self.items.sort_by(|a, b| {
                    let da = a.metadata.as_ref().and_then(|m| m.duration).unwrap_or(0.0);
                    let db = b.metadata.as_ref().and_then(|m| m.duration).unwrap_or(0.0);
                    db.total_cmp(&da)
                });
            }
            QueueSortMode::SizeDesc => {
                self.items.sort_by(|a, b| {
                    let sa = a.metadata.as_ref().and_then(|m| m.size_bytes).unwrap_or(0);
                    let sb = b.metadata.as_ref().and_then(|m| m.size_bytes).unwrap_or(0);
                    sb.cmp(&sa)
                });
            }
            QueueSortMode::DateOldest | QueueSortMode::DateNewest => {
                let ts = |item: &QueueItem| -> u64 {
                    std::fs::metadata(&item.source_path)
                        .ok()
                        .and_then(|m| m.created().ok().or_else(|| m.modified().ok()))
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                };
                if mode == QueueSortMode::DateOldest {
                    self.items.sort_by_key(ts);
                } else {
                    self.items.sort_by_key(|a| std::cmp::Reverse(ts(a)));
                }
            }
        }
        if let Some(sel) = self.selected_item_id {
            self.scroll_queue_to_item(sel);
        }
        cx.notify();
    }

    pub(super) fn cycle_queue_sort(&mut self, cx: &mut Context<Self>) {
        if self.items.len() < 2 || self.is_converting {
            return;
        }
        let next = self.queue_sort.next();
        self.apply_queue_sort(next, cx);
        self.status_notice = Some(next.label().to_string());
        cx.notify();
    }

    /// Reorders selected elements one step up (`move_up = true`) or down (`move_up = false`)
    /// in-place while preserving relative order and avoiding boundary squashing.
    pub(super) fn reorder_selected_items_by_step<T>(
        items: &mut [T],
        is_selected: impl Fn(&T) -> bool,
        move_up: bool,
    ) -> bool {
        if items.len() < 2 {
            return false;
        }
        let mut moved = false;
        if move_up {
            for i in 1..items.len() {
                if is_selected(&items[i]) && !is_selected(&items[i - 1]) {
                    items.swap(i - 1, i);
                    moved = true;
                }
            }
        } else {
            for i in (0..items.len() - 1).rev() {
                if is_selected(&items[i]) && !is_selected(&items[i + 1]) {
                    items.swap(i, i + 1);
                    moved = true;
                }
            }
        }
        moved
    }

    /// Moves currently selected top-level queue item(s) one position up or down (`Cmd/Ctrl+Up/Down`).
    pub(super) fn move_selected_items_in_queue(&mut self, move_up: bool, cx: &mut Context<Self>) {
        if self.is_converting || self.items.is_empty() {
            return;
        }
        let mut selected = self.selected_item_ids.clone();
        if selected.is_empty()
            && let Some(id) = self.selected_item_id
        {
            selected.insert(id);
        }
        if selected.is_empty() {
            return;
        }
        // Rows move past single clips and whole groups alike (Swift `queueOrder`).
        let is_selected =
            |entry: &QueueEntry| matches!(entry, QueueEntry::Item(id) if selected.contains(id));
        let mut order = self.queue_entries();
        if !Self::reorder_selected_items_by_step(&mut order, is_selected, move_up) {
            return;
        }
        self.push_queue_undo_snapshot();
        self.apply_queue_order(order);
        self.queue_sort = QueueSortMode::Manual;
        self.persist_last_session();
        let focus_target = self
            .selected_item_id
            .filter(|id| selected.contains(id))
            .or_else(|| {
                self.items
                    .iter()
                    .find(|i| selected.contains(&i.id))
                    .map(|i| i.id)
            });
        if let Some(id) = focus_target {
            self.scroll_queue_to_item(id);
        }
        cx.notify();
    }

    /// Scrolls `queue-scroll-pane` so `target_id` (or its parent group card) is visible.
    pub(super) fn scroll_queue_to_item(&self, target_id: QueueItemId) {
        let mut child_idx = usize::from(self.selected_item_ids.len() >= 2);
        for entry in self.queue_entries() {
            let (shown, holds_target) = match entry {
                QueueEntry::Group(gid) => self
                    .groups
                    .iter()
                    .find(|g| g.id == gid)
                    .map(|g| {
                        (
                            self.queue_filter.matches(g.effective_status())
                                && self.group_matches_queue_search(g),
                            g.items.iter().any(|it| it.id == target_id),
                        )
                    })
                    .unwrap_or((false, false)),
                QueueEntry::Item(id) => self
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| {
                        (
                            self.queue_filter.matches(i.status)
                                && self.item_matches_queue_search(i),
                            id == target_id,
                        )
                    })
                    .unwrap_or((false, false)),
            };
            if shown {
                if holds_target {
                    self.queue_scroll_handle.scroll_to_item(child_idx);
                    return;
                }
                child_idx += 1;
            }
        }
    }

    pub(super) fn handle_card_select(
        &mut self,
        id: QueueItemId,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let toggle_mod = modifiers.control || modifiers.platform;
        if modifiers.shift {
            let visible = self.visible_queue_item_ids();
            let anchor = self.selected_item_id.unwrap_or(id);
            if let (Some(a_idx), Some(b_idx)) = (
                visible.iter().position(|&v| v == anchor),
                visible.iter().position(|&v| v == id),
            ) {
                let (lo, hi) = if a_idx <= b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                self.selected_item_ids.clear();
                for &vid in &visible[lo..=hi] {
                    self.selected_item_ids.insert(vid);
                }
                self.selected_item_id = Some(id);
                self.selected_group_id = None;
                cx.notify();
                return;
            }
        } else if toggle_mod {
            if self.selected_item_ids.is_empty()
                && let Some(prev) = self.selected_item_id
            {
                self.selected_item_ids.insert(prev);
            }
            if !self.selected_item_ids.remove(&id) {
                self.selected_item_ids.insert(id);
                self.select_item(id, window, cx);
            } else if self.selected_item_id == Some(id) {
                let next_primary = self
                    .visible_queue_item_ids()
                    .into_iter()
                    .find(|vid| self.selected_item_ids.contains(vid))
                    .or_else(|| self.selected_item_ids.iter().next().copied());
                if let Some(next_id) = next_primary {
                    self.select_item(next_id, window, cx);
                } else {
                    self.selected_item_id = None;
                    cx.notify();
                }
            } else {
                cx.notify();
            }
            return;
        }
        self.selected_item_ids.clear();
        self.selected_item_ids.insert(id);
        self.select_item(id, window, cx);
    }

    pub(super) fn start_inline_comment(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_item(id, window, cx);
        self.selected_item_ids.clear();
        self.selected_item_ids.insert(id);
        let current = self
            .find_item(id)
            .and_then(|i| {
                i.comment.clone().or_else(|| {
                    i.metadata_edits
                        .as_ref()
                        .and_then(|m| m.comment.clone())
                })
            })
            .unwrap_or_default();
        self.inline_comment_item_id = Some(id);
        self.syncing_output_input = true;
        self.inline_comment_input.update(cx, |inp, cx| {
            inp.set_value(current, window, cx);
            inp.focus(window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    pub(super) fn cycle_inline_comment(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.visible_queue_item_ids();
        if visible.is_empty() {
            return;
        }
        let next_id = if let Some(curr) = self.inline_comment_item_id.or(self.selected_item_id) {
            if let Some(pos) = visible.iter().position(|&v| v == curr) {
                let next_pos = if reverse {
                    (pos + visible.len() - 1) % visible.len()
                } else {
                    (pos + 1) % visible.len()
                };
                visible[next_pos]
            } else {
                visible[0]
            }
        } else {
            visible[0]
        };
        self.start_inline_comment(next_id, window, cx);
    }

    pub(super) fn group_selected_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting || self.selected_item_ids.len() < 2 {
            return;
        }
        self.push_queue_undo_snapshot();
        let selected = self.selected_item_ids.clone();
        let mut moved = Vec::new();
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.items) {
            if selected.contains(&item.id)
                && item.status != ConversionStatus::Converting
                && !item.is_downloading()
            {
                moved.push(item);
            } else {
                remaining.push(item);
            }
        }
        self.items = remaining;
        if moved.is_empty() {
            return;
        }
        let count = moved.len();
        let idx = self.groups.len() + 1;
        let name = format!("Group {idx}");
        let mut grp = EncodingGroup::new(name.clone(), moved);
        grp.preset = self.settings.default_group_preset;
        grp.concat_enabled = self.settings.default_group_merge;
        grp.sequential_naming_enabled =
            self.settings.default_group_sequential_naming && !grp.concat_enabled;
        let gid = grp.id;
        self.groups.push(grp);
        self.selected_item_ids.clear();
        self.selected_item_id = None;
        self.inline_comment_item_id = None;
        self.select_group(gid, window, cx);
        self.persist_last_session();
        self.status_notice = Some(format!(
            "Created encoding group \"{name}\" from {count} selected clip(s)."
        ));
        cx.notify();
    }

    /// Swift `RandomTips.randomTip(excluding:)` (⌃R): shows a different, random tip.
    pub(super) fn show_random_tip(&mut self, cx: &mut Context<Self>) {
        use std::hash::{BuildHasher as _, Hasher as _};
        let seed = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        self.tip_index = random_tip_index(self.tip_index, WORKFLOW_TIPS.len(), seed);
        cx.notify();
    }

    /// Swift `handleMetadataShortcut` / "Show Metadata": several selected clips
    /// open the comparison, one opens its metadata, none opens the empty viewer.
    pub(super) fn open_metadata_for_selection(&mut self, cx: &mut Context<Self>) {
        self.close_active_sheet_if_open(cx);
        let all_meta_items: Vec<QueueItem> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .cloned()
            .collect();
        let selected = self.selected_queue_item_ids();
        let ordered: Vec<QueueItemId> = all_meta_items
            .iter()
            .map(|i| i.id)
            .filter(|id| selected.contains(id))
            .collect();
        if ordered.is_empty() {
            self.metadata_view.open = true;
        } else {
            self.metadata_view.open_for_selection(&ordered, &all_meta_items);
        }
        self.active_page = ActivePage::Metadata;
        cx.notify();
    }

    /// Opens (or leaves) the Capture page, like the toolbar capture button (Swift ⌘⇧C).
    pub(super) fn open_capture_page(&mut self, cx: &mut Context<Self>) {
        self.show_tools_menu = false;
        if self.active_page == ActivePage::Capture {
            self.active_page = ActivePage::Queue;
        } else {
            self.close_active_sheet_if_open(cx);
            let bins = self.binaries.clone();
            let cap_cfg = self.settings.capture.clone();
            self.capture_view.update(cx, |cv, cx| {
                cv.sync_config(bins, cap_cfg, cx);
                cv.refresh_devices(cx);
            });
            self.active_page = ActivePage::Capture;
        }
        cx.notify();
    }

    /// Clips the queue keyboard commands act on (Swift `selection`): the multi-selection
    /// when two or more clips are selected (as the batch bar shows), otherwise the primary
    /// selected clip, if any.
    pub(super) fn selected_queue_item_ids(&self) -> Vec<QueueItemId> {
        if self.selected_item_ids.len() >= 2 {
            self.selected_item_ids.iter().copied().collect()
        } else {
            self.selected_item_id.into_iter().collect()
        }
    }

    /// Every clip id in queue order, grouped clips where their group sits.
    pub(super) fn clip_ids_in_queue_order(&self) -> Vec<QueueItemId> {
        self.queue_entries()
            .into_iter()
            .flat_map(|entry| match entry {
                QueueEntry::Item(id) => vec![id],
                QueueEntry::Group(gid) => self
                    .groups
                    .iter()
                    .find(|g| g.id == gid)
                    .map(|g| g.items.iter().map(|i| i.id).collect())
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// Swift queue drag: dragging a clip that is part of a multi-selection
    /// carries the whole selection, in queue order.
    pub(super) fn dragged_queue_item_ids(&self, dragged: QueueItemId) -> Vec<QueueItemId> {
        let selection = self.selected_queue_item_ids();
        if selection.len() < 2 || !selection.contains(&dragged) {
            return vec![dragged];
        }
        self.clip_ids_in_queue_order()
            .into_iter()
            .filter(|id| selection.contains(id))
            .collect()
    }

    /// Swift drop on a group header: moves the dragged clips (and the rest of
    /// the selection) into the group and clears their own presets, since
    /// grouped clips follow the group's preset.
    pub(super) fn drop_queue_items_into_group(
        &mut self,
        gid: EncodingGroupId,
        dragged: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .groups
            .iter()
            .any(|g| g.id == gid && g.effective_status() != ConversionStatus::Converting)
        {
            return;
        }
        let ids = self.dragged_queue_item_ids(dragged);
        let snapshot = self.queue_undo_state();
        let mut moved =
            take_dragged_queue_items(&mut self.items, &mut self.groups, &ids, Some(gid));
        if moved.is_empty() {
            return;
        }
        if !self.is_converting {
            self.push_queue_undo_state(snapshot);
        }
        for item in &mut moved {
            item.preset_override = None;
        }
        let moved_ids: Vec<QueueItemId> = moved.iter().map(|i| i.id).collect();
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
            g.items.extend(moved);
            if g.sequential_naming_enabled {
                g.normalize_sequential_naming();
            }
        }
        self.selected_item_ids.retain(|id| !moved_ids.contains(id));
        if self.selected_item_id.is_some_and(|id| moved_ids.contains(&id)) {
            self.selected_item_id = None;
            self.clear_inspector_inputs(window, cx);
        }
        self.persist_last_session();
        cx.notify();
    }

    /// Swift drop between rows: moves the dragged clips (and the rest of the
    /// selection) next to `target`. Clips dragged out of a group become
    /// ungrouped. `target` of `None` means the end of the queue.
    pub(super) fn drop_queue_items_on_item(
        &mut self,
        dragged: QueueItemId,
        target: Option<QueueItemId>,
        cx: &mut Context<Self>,
    ) {
        let ids = self.dragged_queue_item_ids(dragged);
        if target.is_some_and(|t| ids.contains(&t)) {
            return;
        }
        if target.is_some_and(|t| !self.items.iter().any(|i| i.id == t)) {
            return;
        }
        let moves_out_of_groups = ids
            .iter()
            .any(|id| !self.items.iter().any(|i| i.id == *id));
        let snapshot = self.queue_undo_state();
        // Work out the landing side while the dragged rows are still in place.
        let order = self.queue_entries();
        let moved = take_dragged_queue_items(&mut self.items, &mut self.groups, &ids, None);
        if moved.is_empty() {
            return;
        }
        if moves_out_of_groups && !self.is_converting {
            self.push_queue_undo_state(snapshot);
        }
        let moving: Vec<QueueEntry> = moved.iter().map(|i| QueueEntry::Item(i.id)).collect();
        self.items.extend(moved);
        self.move_queue_rows(order, &moving, target.map(QueueEntry::Item));
        self.persist_last_session();
        cx.notify();
    }

    pub(super) fn batch_toggle_mute_selected(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_queue_item_ids();
        if ids.len() == 1 {
            self.toggle_mute_for_item(ids[0], cx);
            return;
        }
        if ids.is_empty() {
            return;
        }
        let all_muted = ids.iter().all(|id| {
            self.find_item(*id)
                .and_then(|i| i.audio_routing.as_ref())
                .is_some_and(|r| r.mute_all)
        });
        let next_muted = !all_muted;
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                let streams = item
                    .metadata
                    .as_ref()
                    .map(|m| m.audio_streams.clone())
                    .unwrap_or_default();
                let routing = item
                    .audio_routing
                    .get_or_insert_with(|| AudioRoutingConfig::from_streams(&streams));
                routing.mute_all = next_muted;
            }
        }
        self.status_notice = Some(format!(
            "{} {} selected clip(s).",
            if next_muted { "Muted" } else { "Unmuted" },
            ids.len()
        ));
        self.persist_last_session();
        cx.notify();
    }

    pub(super) fn batch_toggle_date_tag_selected(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<QueueItemId> = self.selected_item_ids.iter().copied().collect();
        if ids.is_empty() {
            return;
        }
        let all_on = ids
            .iter()
            .all(|id| self.find_item(*id).is_some_and(|i| i.include_date_tag));
        let next_on = !all_on;
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                item.include_date_tag = next_on;
            }
        }
        self.status_notice = Some(format!(
            "Date tag {} for {} selected clip(s).",
            if next_on { "On" } else { "Off" },
            ids.len()
        ));
        cx.notify();
    }

    pub(super) fn batch_reset_selected(&mut self, cx: &mut Context<Self>) {
        let clear_edits = self.settings.reset_clears_edits;
        let ids = self.selected_queue_item_ids();
        let mut reset_count = 0usize;
        for id in ids {
            // Swift `handleFileReset` leaves waiting and converting clips alone, so the
            // clear-edits policy never wipes the trim/crop of a clip that hasn't run yet.
            if let Some(item) = self.find_item_mut(id)
                && item.status.is_terminal()
            {
                Self::reset_item_with_policy(item, clear_edits);
                reset_count += 1;
            }
        }
        if reset_count > 0 {
            self.status_notice = Some(format!("Reset {reset_count} selected clip(s)."));
            self.persist_last_session();
            cx.notify();
        }
    }

    /// Swift `handleToggleUploadShortcut` (⌘U): flips upload on the selected clips; turning
    /// it off also clears source-file upload. Does nothing until upload is configured.
    pub(super) fn toggle_upload_selected(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_queue_item_ids();
        if ids.is_empty() || !self.upload_configured_or_notice(cx) {
            return;
        }
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                item.auto_upload = !item.auto_upload;
                if !item.auto_upload {
                    item.upload_source_file = false;
                }
            }
        }
        self.notice_for_selection_toggle("Upload", &ids, |i| i.auto_upload);
        self.persist_last_session();
        cx.notify();
    }

    /// Swift `handleToggleSourceUploadShortcut` (⌘⌥U): flips source-file upload on the
    /// selected clips; turning it on also turns upload on.
    pub(super) fn toggle_source_upload_selected(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_queue_item_ids();
        if ids.is_empty() || !self.upload_configured_or_notice(cx) {
            return;
        }
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                item.upload_source_file = !item.upload_source_file;
                if item.upload_source_file {
                    item.auto_upload = true;
                }
            }
        }
        self.notice_for_selection_toggle("Source file upload", &ids, |i| i.upload_source_file);
        self.persist_last_session();
        cx.notify();
    }

    /// Swift `handleToggleSubtitlesShortcut` (⌘⌥T): flips post-encode transcription.
    pub(super) fn toggle_transcription_selected(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_queue_item_ids();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            if let Some(item) = self.find_item_mut(*id) {
                item.auto_transcribe = !item.auto_transcribe;
            }
        }
        self.notice_for_selection_toggle("Transcription", &ids, |i| i.auto_transcribe);
        self.persist_last_session();
        cx.notify();
    }

    /// Swift `handleToggleAutoEncodeShortcut` (⌘E): flips auto-encode-after-download on the
    /// selected clips that are still downloading or scheduled.
    pub(super) fn toggle_auto_encode_selected(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(QueueItemId, uuid::Uuid)> = self
            .selected_queue_item_ids()
            .into_iter()
            .filter_map(|id| self.find_item(id))
            .filter(|i| i.is_downloading())
            .filter_map(|i| i.download.as_ref().map(|d| (i.id, d.job_id)))
            .collect();
        if targets.is_empty() {
            return;
        }
        let mut states = Vec::new();
        for (item_id, job_id) in targets {
            if let Some(on) = self
                .download_view
                .update(cx, |dv, cx| dv.toggle_job_auto_encode(job_id, cx))
            {
                // The row's button and tooltip read the queue item, as after a click on it.
                if let Some(d) = self.find_item_mut(item_id).and_then(|i| i.download.as_mut()) {
                    d.auto_encode = on;
                }
                states.push(on);
            }
        }
        if let Some(&first) = states.first() {
            self.persist_last_session();
            self.status_notice = Some(if states.len() == 1 {
                format!("Auto-encode {} for this download.", if first { "on" } else { "off" })
            } else {
                format!("Toggled auto-encode for {} downloads.", states.len())
            });
            cx.notify();
        }
    }

    /// Swift `onDeselectAll` (⌥D): clears the queue selection.
    pub(super) fn deselect_all_queue_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_item_ids.clear();
        self.selected_item_id = None;
        self.selected_group_id = None;
        self.inline_comment_item_id = None;
        self.clear_inspector_inputs(window, cx);
        cx.notify();
    }

    fn upload_configured_or_notice(&mut self, cx: &mut Context<Self>) -> bool {
        if self.settings.rclone.is_ready() && self.binaries.rclone.is_some() {
            return true;
        }
        self.status_notice =
            Some("Upload isn't configured. Set it up in Settings › Upload.".to_string());
        cx.notify();
        false
    }

    fn notice_for_selection_toggle(
        &mut self,
        what: &str,
        ids: &[QueueItemId],
        flag: impl Fn(&QueueItem) -> bool,
    ) {
        let on = ids
            .iter()
            .filter(|id| self.find_item(**id).is_some_and(&flag))
            .count();
        self.status_notice = Some(if ids.len() == 1 {
            format!("{what} {}.", if on == 1 { "on" } else { "off" })
        } else {
            format!("{what} on for {on} of {} selected clips.", ids.len())
        });
    }

    pub fn enqueue_external_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if !paths.is_empty() {
            self.enqueue_paths(paths, cx);
        }
        cx.activate(true);
    }

    /// Applies CLI launch options forwarded from a second invocation via single-instance IPC.
    pub fn apply_forwarded_cli_options(
        &mut self,
        opts: crate::CliLaunchOptions,
        cx: &mut Context<Self>,
    ) {
        let had_new_files = !opts.initial_files.is_empty();
        let preset_for_new_items = match forwarded_preset_target(
            opts.preset_override,
            self.selected_preset,
            self.is_converting,
            had_new_files,
        ) {
            ForwardedPreset::Queue(preset) => {
                self.select_preset(preset, cx);
                None
            }
            ForwardedPreset::NewItems(preset) => Some(preset),
            ForwardedPreset::Unchanged => None,
        };
        let mut settings_changed = false;
        if let Some(out_dir) = opts.output_dir_override {
            if self.persisted_output_dir_before_cli.is_none() {
                self.persisted_output_dir_before_cli = Some(self.settings.output_dir.clone());
            }
            self.settings.output_dir = out_dir;
            settings_changed = true;
        }
        if opts.overwrite {
            if self.persisted_overwrite_before_cli.is_none() {
                self.persisted_overwrite_before_cli = Some(self.settings.overwrite_existing);
            }
            self.settings.overwrite_existing = true;
            settings_changed = true;
        }
        if settings_changed {
            self.sync_all_child_views(cx);
        }
        if opts.quit_on_complete {
            self.quit_on_complete = true;
        }
        self.enqueue_cli_files(opts.initial_files, opts.auto_start, preset_for_new_items, cx);
        cx.activate(true);
        cx.notify();
    }

    /// Waits briefly for async `ffprobe` tasks on `wait_ids` to populate metadata before starting
    /// an auto-triggered conversion, and queues the request if a single-item/group encode is active.
    pub(super) fn schedule_auto_encode_after_probe(
        &mut self,
        wait_ids: Vec<QueueItemId>,
        single_item: Option<QueueItemId>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            if !wait_ids.is_empty() {
                for _ in 0..40 {
                    let ready = this
                        .update(cx, |v, _| {
                            wait_ids
                                .iter()
                                .all(|id| v.find_item(*id).is_none_or(|i| i.metadata_loaded))
                        })
                        .unwrap_or(true);
                    if ready {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                }
            }
            let _ = this.update(cx, |v, cx| {
                if v.is_converting {
                    if let Some(id) = single_item {
                        if !v.pending_auto_encode_items.contains(&id) {
                            v.pending_auto_encode_items.push(id);
                        }
                    } else {
                        v.pending_auto_encode_all = true;
                    }
                } else if let Some(id) = single_item {
                    if v.find_item(id)
                        .is_some_and(|i| i.status == ConversionStatus::Waiting)
                    {
                        v.start_single_item_conversion(id, cx);
                    }
                } else {
                    v.start_conversion(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn push_queue_undo_snapshot(&mut self) {
        let state = self.queue_undo_state();
        self.push_queue_undo_state(state);
    }

    fn queue_undo_state(&self) -> QueueUndoState {
        (self.items.clone(), self.groups.clone(), self.queue_entries())
    }

    /// Records a queue state taken earlier (e.g. before a drag moved clips).
    fn push_queue_undo_state(&mut self, state: QueueUndoState) {
        self.queue_undo_stack.push(state);
        if self.queue_undo_stack.len() > 20 {
            self.queue_undo_stack.remove(0);
        }
        self.queue_redo_stack.clear();
    }

    pub(super) fn restore_missing_thumbnails(&self, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            return;
        };
        let missing: Vec<(QueueItemId, PathBuf, Option<f64>)> = self
            .items
            .iter()
            .chain(self.groups.iter().flat_map(|g| g.items.iter()))
            .filter(|i| !i.is_downloading() && !self.thumbnails.contains_key(&i.id))
            .map(|i| {
                (
                    i.id,
                    i.source_path.clone(),
                    i.metadata.as_ref().and_then(|m| m.duration),
                )
            })
            .collect();
        for (id, path, dur) in missing {
            let ff = ffmpeg.clone();
            cx.spawn(async move |this, cx| {
                let thumb = cx
                    .background_executor()
                    .spawn(async move {
                        extract_thumbnail_png(&ff, &path, dur, 240, 136)
                            .ok()
                            .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;
                if let Some(img) = thumb {
                    let _ = this.update(cx, |view, cx| {
                        if view.find_item(id).is_some() {
                            view.thumbnails.insert(id, img);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    pub(super) fn undo_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        let Some((prev_items, prev_groups, prev_order)) = self.queue_undo_stack.pop() else {
            return;
        };
        let current = self.queue_undo_state();
        self.queue_redo_stack.push(current);
        self.items = prev_items;
        self.groups = prev_groups;
        self.queue_order = prev_order;
        self.selected_item_ids
            .retain(|id| self.items.iter().any(|i| i.id == *id));
        if self
            .selected_group_id
            .is_some_and(|gid| !self.groups.iter().any(|g| g.id == gid))
        {
            self.selected_group_id = None;
        }
        if self
            .selected_item_id
            .is_none_or(|id| !self.items.iter().any(|i| i.id == id))
        {
            if let Some(first) = self.items.first().map(|i| i.id) {
                self.selected_item_ids.insert(first);
                self.select_item(first, window, cx);
            } else {
                self.selected_item_id = None;
                self.clear_inspector_inputs(window, cx);
            }
        }
        self.restore_missing_thumbnails(cx);
        self.persist_last_session();
        self.status_notice = Some("Undid last queue change.".into());
        cx.notify();
    }

    pub(super) fn redo_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        let Some((next_items, next_groups, next_order)) = self.queue_redo_stack.pop() else {
            return;
        };
        let current = self.queue_undo_state();
        self.queue_undo_stack.push(current);
        self.items = next_items;
        self.groups = next_groups;
        self.queue_order = next_order;
        self.selected_item_ids
            .retain(|id| self.items.iter().any(|i| i.id == *id));
        if self
            .selected_group_id
            .is_some_and(|gid| !self.groups.iter().any(|g| g.id == gid))
        {
            self.selected_group_id = None;
        }
        if self
            .selected_item_id
            .is_none_or(|id| !self.items.iter().any(|i| i.id == id))
        {
            if let Some(first) = self.items.first().map(|i| i.id) {
                self.selected_item_ids.insert(first);
                self.select_item(first, window, cx);
            } else {
                self.selected_item_id = None;
                self.clear_inspector_inputs(window, cx);
            }
        }
        self.restore_missing_thumbnails(cx);
        self.persist_last_session();
        self.status_notice = Some("Redid queue change.".into());
        cx.notify();
    }

    pub(super) fn copy_selected_clip_settings(&mut self, cx: &mut Context<Self>) {
        let Some(sel_id) = self.selected_item_id else {
            return;
        };
        if let Some((copied, fname)) = self.find_item(sel_id).map(|item| {
            (
                CopiedClipSettings {
                    preset_override: item.preset_override,
                    adjustments: item.adjustments.clone(),
                    crop: item.crop.clone(),
                    loudness_override: item.loudness_override.clone(),
                    subtitle_routing: item.subtitle_routing.clone(),
                    auto_analytics: item.auto_analytics,
                    auto_transcribe: item.auto_transcribe,
                    embed_subtitles: item.embed_subtitles,
                    auto_upload: item.auto_upload,
                },
                item.file_name(),
            )
        }) {
            self.copied_clip_settings = Some(copied);
            self.status_notice = Some(format!(
                "Copied clip settings (adjustments/crop/loudness/preset) from {fname}."
            ));
            cx.notify();
        }
    }

    pub(super) fn paste_clip_settings_to_selected(&mut self, cx: &mut Context<Self>) {
        let Some(copied) = self.copied_clip_settings.clone() else {
            return;
        };
        let targets: Vec<QueueItemId> = if !self.selected_item_ids.is_empty() {
            self.selected_item_ids.iter().copied().collect()
        } else if let Some(sel) = self.selected_item_id {
            vec![sel]
        } else {
            return;
        };
        self.push_queue_undo_snapshot();
        let mut applied = 0usize;
        for id in &targets {
            if let Some(item) = self.find_item_mut(*id)
                && item.status != ConversionStatus::Converting
            {
                item.preset_override = copied.preset_override;
                item.adjustments = copied.adjustments.clone();
                item.crop = copied.crop.clone();
                item.loudness_override = copied.loudness_override.clone();
                item.subtitle_routing = copied.subtitle_routing.clone();
                item.auto_analytics = copied.auto_analytics;
                item.auto_transcribe = copied.auto_transcribe;
                item.embed_subtitles = copied.embed_subtitles;
                item.auto_upload = copied.auto_upload;
                applied += 1;
            }
        }
        if applied > 0 {
            if let Some(sel_id) = self.selected_item_id
                && let Some(item) = self.find_item(sel_id)
            {
                let adj = item.adjustments.clone();
                self.mpv_preview.update(cx, |pv, _| {
                    pv.sync_adjustments(adj.as_ref());
                });
            }
            self.sync_trim_view_loudness(cx);
            self.persist_last_session();
            self.status_notice = Some(format!("Pasted clip settings to {applied} clip(s)."));
            cx.notify();
        }
    }

    pub(super) fn pick_lut_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select 3D LUT File (.cube / .3dl)")
                        .add_filter("3D LUT Files", &["cube", "3dl", "dat", "m3d"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(item) = view.find_item_mut(item_id) {
                        let mut adj = item.adjustments.clone().unwrap_or_default();
                        adj.lut_path = Some(path.clone());
                        item.adjustments = Some(adj.clone());
                        if view.selected_item_id == Some(item_id) {
                            view.mpv_preview.update(cx, |pv, _| {
                                pv.sync_adjustments(Some(&adj));
                            });
                        }
                        view.persist_last_session();
                        view.status_notice = Some(format!(
                            "Applied 3D LUT: {}",
                            path.file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("LUT")
                        ));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Removes the selected clips (or asks before deleting the selected group). Returns
    /// whether anything was handled (Swift `removeSelected`, ⌫ / ⌘⌫).
    pub(super) fn remove_selected_from_queue(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.selected_item_ids.len() > 1 {
            self.batch_remove_selected(window, cx);
            return true;
        } else if let Some(gid) = self.selected_group_id {
            self.confirm_action = Some(ConfirmAction::DeleteGroup(gid));
            cx.notify();
            return true;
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
                return true;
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
                return true;
            }
        }
        false
    }

    pub(super) fn batch_remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_item_ids.clone();
        if selected.is_empty() {
            return;
        }
        if self
            .items
            .iter()
            .any(|i| selected.contains(&i.id) && i.status != ConversionStatus::Converting)
        {
            self.push_queue_undo_snapshot();
        }
        let mut removed_ids: Vec<QueueItemId> = Vec::new();
        let mut download_jobs_to_cancel: Vec<uuid::Uuid> = Vec::new();
        self.items.retain(|i| {
            if selected.contains(&i.id) && i.status != ConversionStatus::Converting {
                removed_ids.push(i.id);
                if let Some(dl) = &i.download {
                    download_jobs_to_cancel.push(dl.job_id);
                }
                false
            } else {
                true
            }
        });
        for job_id in download_jobs_to_cancel {
            self.download_view
                .update(cx, |dv, cx| dv.cancel_job_or_scheduled(job_id, cx));
        }
        let removed = removed_ids.len();
        for id in &removed_ids {
            self.thumbnails.remove(id);
            self.selected_item_ids.remove(id);
            if self.inline_comment_item_id == Some(*id) {
                self.inline_comment_item_id = None;
                self.inline_rename_item_id = None;
                self.inline_rename_group_id = None;
                self.context_menu = None;
                self.confirm_action = None;
                self.tc_sheet_error = None;
            }
        }
        if self
            .selected_item_id
            .is_some_and(|id| removed_ids.contains(&id))
        {
            self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
            if let Some(next_id) = self.items.first().map(|i| i.id) {
                self.select_item(next_id, window, cx);
            } else {
                self.selected_item_id = None;
                self.clear_inspector_inputs(window, cx);
            }
        }
        if removed > 0 {
            self.persist_last_session();
            self.status_notice = Some(format!("Removed {removed} clip(s) from queue."));
            cx.notify();
        }
    }

    pub(super) fn reveal_output_for_item(&mut self, item_id: QueueItemId, _cx: &mut Context<Self>) {
        let Some((path, _)) = self
            .find_item(item_id)
            .and_then(|i| i.quick_action_file_path())
        else {
            return;
        };
        crate::reveal_path_on_disk(&path);
    }

    pub(super) fn spawn_remote_thumbnail(
        &self,
        item_id: QueueItemId,
        thumb_url: String,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let img = cx
                .background_executor()
                .spawn(async move {
                    let bytes = amc_media::fetch_remote_thumbnail_bytes(&thumb_url)?;
                    png_bytes_to_render_image(&bytes)
                })
                .await;
            if let Some(render_img) = img {
                let _ = this.update(cx, |view, cx| {
                    if view.items.iter().any(|i| i.id == item_id) {
                        view.thumbnails.insert(item_id, render_img);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn spawn_probe_output(&self, item_id: QueueItemId, output_path: PathBuf, cx: &mut Context<Self>) {
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            return;
        };
        let mxf2raw = self.binaries.mxf2raw.clone();
        cx.spawn(async move |this, cx| {
            let meta = cx
                .background_executor()
                .spawn(async move {
                    probe_file_with_bmx(&ffprobe, mxf2raw.as_deref(), &output_path).ok()
                })
                .await;
            if let Some(meta) = meta {
                let _ = this.update(cx, |view, cx| {
                    if let Some(item) = view.find_item_mut(item_id) {
                        item.output_metadata = Some(meta);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn pick_subtitle_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Attach Subtitle File")
                        .add_filter("Subtitles", &["srt", "vtt", "ass", "ssa"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    if let Some(item) = view.find_item_mut(item_id) {
                        let mode = item
                            .subtitle
                            .as_ref()
                            .map(|s| s.mode)
                            .unwrap_or(SubtitleMode::SoftMux);
                        let mut sub = SubtitleAttachment::new(path);
                        sub.mode = mode;
                        item.subtitle = Some(sub);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn apply_lossless_mp4_xmp_write(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        let Some(edits) = item.metadata_edits.clone() else {
            self.status_notice = Some("Enter at least one metadata tag first.".into());
            cx.notify();
            return;
        };
        let src = item.source_path.clone();
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let is_isobmff = matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "m4a");
        let creators = edits
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| vec![s.to_string()])
            .unwrap_or_default();
        let desc = edits
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                edits
                    .comment
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string);
        let xmp = amc_metadata::XmpData {
            title: edits.title.clone(),
            creators,
            description: desc,
            rights: edits.copyright.clone(),
            ..Default::default()
        };
        if xmp.title.is_none()
            && xmp.creators.is_empty()
            && xmp.description.is_none()
            && xmp.rights.is_none()
        {
            self.status_notice = Some(
                "Enter Title, Artist/Creator, Copyright, Comment, or Description to write XMP."
                    .into(),
            );
            cx.notify();
            return;
        }
        if !is_isobmff {
            // For non-MP4/MOV containers, write a lossless `.xmp` sidecar alongside the file.
            let sidecar_path = src.with_extension("xmp");
            let xml = xmp.to_xml();
            match std::fs::write(&sidecar_path, xml) {
                Ok(()) => {
                    self.status_notice = Some(format!(
                        "Wrote XMP sidecar {}",
                        sidecar_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("sidecar.xmp")
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Failed to write XMP sidecar: {e}"));
                }
            }
            cx.notify();
            return;
        }

        let ffprobe = self.binaries.ffprobe.clone();
        let mxf2raw = self.binaries.mxf2raw.clone();
        self.status_notice = Some("Writing lossless XMP packet in-place…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let src_bg = src.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let existing = amc_metadata::mp4::read_mp4_metadata(&src_bg)
                        .ok()
                        .and_then(|m| m.xmp)
                        .unwrap_or_default();
                    let mut merged = existing;
                    if xmp.title.is_some() {
                        merged.title = xmp.title;
                    }
                    if !xmp.creators.is_empty() {
                        merged.creators = xmp.creators;
                    }
                    if xmp.description.is_some() {
                        merged.description = xmp.description;
                    }
                    if xmp.rights.is_some() {
                        merged.rights = xmp.rights;
                    }
                    amc_metadata::write_mp4_xmp(&src_bg, &merged).map_err(|e| e.to_string())?;
                    let refreshed = ffprobe
                        .as_deref()
                        .and_then(|p| probe_file_with_bmx(p, mxf2raw.as_deref(), &src_bg).ok());
                    Ok::<Option<amc_core::MediaMetadata>, String>(refreshed)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(refreshed_meta) => {
                        if let Some(meta) = refreshed_meta
                            && let Some(it) = view.find_item_mut(item_id)
                        {
                            it.metadata = Some(meta);
                        }
                        view.status_notice = Some(format!(
                            "Wrote lossless XMP packet into {}",
                            src.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("file")
                        ));
                    }
                    Err(e) => {
                        view.status_notice = Some(format!("Lossless XMP write failed: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_fast_metadata_remux(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.status_notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        let Some(edits) = item.metadata_edits.clone() else {
            self.status_notice = Some("Enter at least one metadata tag or timecode first.".into());
            cx.notify();
            return;
        };
        let src = item.source_path.clone();
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4");
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output");
        let dst = self.settings.output_dir.join(format!("{stem}_tagged.{ext}"));
        let dur = item.metadata.as_ref().and_then(|m| m.duration);
        let cmd = FfmpegCommandBuilder::build_metadata_remux(&src, &dst, &edits, dur);

        self.status_notice = Some("Remuxing metadata tags…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    run_conversion(&ffmpeg, &cmd, Arc::new(AtomicBool::new(false)), |_| {})
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(()) => {
                        view.status_notice = Some(format!(
                            "Metadata remux complete → {}",
                            dst.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("tagged file")
                        ));
                    }
                    Err(err) => {
                        view.status_notice = Some(format!("Metadata remux failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn select_item(&mut self, id: QueueItemId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_item_id = Some(id);
        self.selected_group_id = None;
        let (stem, title, artist, album, copyright, comment, tc) = self
            .find_item(id)
            .map(|i| {
                let e = i.metadata_edits.as_ref();
                (
                    i.custom_output_stem.clone().unwrap_or_default(),
                    e.and_then(|m| m.title.clone()).unwrap_or_default(),
                    e.and_then(|m| m.artist.clone()).unwrap_or_default(),
                    e.and_then(|m| m.album.clone()).unwrap_or_default(),
                    e.and_then(|m| m.copyright.clone()).unwrap_or_default(),
                    e.and_then(|m| m.comment.clone()).unwrap_or_default(),
                    e.and_then(|m| m.timecode_override.clone())
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        self.syncing_output_input = true;
        self.output_name_input
            .update(cx, |input, cx| input.set_value(stem, window, cx));
        self.meta_title_input
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.meta_artist_input
            .update(cx, |input, cx| input.set_value(artist, window, cx));
        self.meta_album_input
            .update(cx, |input, cx| input.set_value(album, window, cx));
        self.meta_copyright_input
            .update(cx, |input, cx| input.set_value(copyright, window, cx));
        self.meta_comment_input
            .update(cx, |input, cx| input.set_value(comment, window, cx));
        self.meta_timecode_input
            .update(cx, |input, cx| input.set_value(tc, window, cx));
        self.syncing_output_input = false;
        cx.notify();
    }

    pub fn enqueue_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.enqueue_paths_then(paths, |_, _, _| {}, cx);
    }

    /// [`Self::enqueue_paths`], then `on_added` with the ids of the items it added once
    /// they're in the queue: right away, or after P2 card files are rewrapped, which
    /// happens in the background. Follow-up work on the new items belongs in `on_added`.
    pub(super) fn enqueue_paths_then(
        &mut self,
        paths: Vec<PathBuf>,
        on_added: impl FnOnce(&mut Self, Vec<QueueItemId>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        // Expand dropped folders into supported media files (Swift FolderImportScanner parity):
        // natural import order, image sequences beside other media, IMF packages with CPL
        // virtual track display stems. See `amc_media::camera_card::expand_dropped_paths`.
        fn collect_media_paths(
            paths: &[PathBuf],
            out: &mut Vec<(PathBuf, Option<amc_core::ImageSequenceImport>, Option<String>)>,
            imf_notes: &mut Vec<String>,
        ) {
            let dropped = amc_media::camera_card::expand_dropped_paths(paths);
            out.extend(
                dropped
                    .entries
                    .into_iter()
                    .map(|e| (e.path, e.image_sequence, e.custom_stem)),
            );
            imf_notes.extend(dropped.imf_notes);
        }

        let mut expanded = Vec::new();
        let mut imf_notes = Vec::new();
        collect_media_paths(&paths, &mut expanded, &mut imf_notes);

        // Files on P2 cards become one rewrapped file per shot first (Swift P2CardImporter).
        let expanded_paths: Vec<PathBuf> = expanded.iter().map(|(p, _, _)| p.clone()).collect();
        if let Some(plan) = amc_media::camera_card::plan_p2_drop(&expanded_paths) {
            self.resolve_p2_drop(
                plan,
                expanded_paths,
                move |this, resolved, cx| {
                    let mut by_path: HashMap<PathBuf, (Option<amc_core::ImageSequenceImport>, Option<String>)> =
                        expanded.into_iter().map(|(p, seq, stem)| (p, (seq, stem))).collect();
                    let entries = resolved
                        .into_iter()
                        .map(|p| {
                            let (seq, stem) = by_path.remove(&p).unwrap_or_default();
                            (p, seq, stem)
                        })
                        .collect();
                    let added = this.enqueue_expanded_paths(entries, imf_notes, cx);
                    on_added(this, added, cx);
                },
                cx,
            );
            return;
        }
        let added = self.enqueue_expanded_paths(expanded, imf_notes, cx);
        on_added(self, added, cx);
    }

    /// Adds files given on the command line (or forwarded from a second launch) and, with
    /// `auto_start`, encodes once they're in the queue and probed.
    /// `preset_for_new_items` becomes a preset override on the clips this adds (a forwarded
    /// `--preset` while the queue preset is locked by an encode).
    pub(super) fn enqueue_cli_files(
        &mut self,
        files: Vec<PathBuf>,
        auto_start: bool,
        preset_for_new_items: Option<ExportPreset>,
        cx: &mut Context<Self>,
    ) {
        if files.is_empty() {
            if auto_start {
                if self.is_converting {
                    self.pending_auto_encode_all = true;
                } else if !self.items.is_empty() {
                    self.start_conversion(cx);
                }
            }
            return;
        }
        self.enqueue_paths_then(
            files,
            move |view, added, cx| {
                if let Some(preset) = preset_for_new_items {
                    if added.is_empty() {
                        // Nothing new (already queued): say that the queue preset is locked
                        // instead of dropping it silently.
                        view.select_preset(preset, cx);
                    } else {
                        let global_preset = view.selected_preset;
                        let mute_default = view.settings.videoloop_mute_by_default;
                        for item in view.items.iter_mut().filter(|i| added.contains(&i.id)) {
                            item.preset_override = Some(preset);
                            Self::apply_videoloop_auto_mute_transition(
                                item,
                                global_preset,
                                preset,
                                mute_default,
                            );
                        }
                        view.persist_last_session();
                    }
                }
                if auto_start && !view.items.is_empty() {
                    view.schedule_auto_encode_after_probe(added, None, cx);
                }
            },
            cx,
        );
    }

    /// Adds expanded drop entries (path, image sequence, display stem) to the queue and
    /// returns the ids of the items added (paths already queued are skipped).
    fn enqueue_expanded_paths(
        &mut self,
        expanded: Vec<(PathBuf, Option<amc_core::ImageSequenceImport>, Option<String>)>,
        imf_notes: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Vec<QueueItemId> {
        let mut added_ids = Vec::new();
        for (path, detected_seq, custom_stem) in expanded {
            if self.items.iter().any(|item| item.source_path == path) {
                continue;
            }
            if let Ok(mut guard) = self.watch_scanner.lock() {
                guard.mark_processed(path.clone());
            }
            let mut item = QueueItem::new(path);
            self.apply_default_item_flags(&mut item);
            item.image_sequence = detected_seq;
            if let Some(stem) = custom_stem {
                item.custom_output_stem = Some(stem);
            }
            let id = item.id;
            self.items.push(item);
            added_ids.push(id);
        }

        if self.selected_item_id.is_none() {
            self.selected_item_id = added_ids.first().copied();
        }

        for &id in &added_ids {
            self.spawn_probe_and_thumbnail(id, cx);
        }

        self.persist_last_session();
        self.status_notice = (!imf_notes.is_empty()).then(|| imf_notes.join(" · "));
        cx.notify();
        added_ids
    }

    /// Rewraps the P2 shots of a drop one by one, with progress and Cancel in the P2 overlay
    /// (Swift `P2CardImporter.resolveCards`), then hands the drop's paths, with rewrapped
    /// shots in place of their card files, to `finish`. Problems show in the failure capsule.
    /// One drop is prepared at a time; a drop made meanwhile (ordinary files and all) waits
    /// for its turn, so nothing is lost, not even watch-folder files the scanner has marked.
    ///
    /// `sources` are the drop's files; until they're added they're saved with the session,
    /// so watch-folder files aren't lost if the app quits first.
    fn resolve_p2_drop(
        &mut self,
        plan: amc_media::camera_card::P2DropPlan,
        sources: Vec<PathBuf>,
        finish: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if plan.shots.is_empty() {
            let notes = p2_plan_notes(&plan);
            self.p2_import_failure_message = (!notes.is_empty()).then(|| notes.join(" "));
            finish(self, plan.resolve(&[]), cx);
            return;
        }
        if self.p2_import_cancel.is_some() {
            self.p2_pending_drops.push_back(PendingP2Drop {
                plan,
                sources,
                finish: Box::new(finish),
            });
            self.persist_last_session();
            self.status_notice =
                Some("These P2 clips will be prepared when the ones in progress are done.".into());
            cx.notify();
            return;
        }
        self.start_p2_preparation(plan, sources, Box::new(finish), cx);
    }

    /// The dropped files of P2 drops being prepared or waiting to be, which aren't in the
    /// queue yet.
    pub(super) fn unprepared_p2_drop_paths(&self) -> Vec<PathBuf> {
        self.p2_in_flight_sources
            .iter()
            .chain(self.p2_pending_drops.iter().flat_map(|drop| drop.sources.iter()))
            .cloned()
            .collect()
    }

    /// The P2 overlay's Cancel: stops the preparation in progress (shots it finished and the
    /// drop's other files are still added) and starts the next waiting drop.
    pub(super) fn cancel_p2_preparation(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = self.p2_import_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.p2_import_progress = None;
        // What the cancelled preparation finished is still added; the rest was let go.
        self.p2_in_flight_sources.clear();
        self.start_next_p2_drop(cx);
        self.persist_last_session();
        cx.notify();
    }

    fn start_next_p2_drop(&mut self, cx: &mut Context<Self>) {
        if self.p2_import_cancel.is_none()
            && let Some(next) = self.p2_pending_drops.pop_front()
        {
            self.start_p2_preparation(next.plan, next.sources, next.finish, cx);
        }
    }

    fn start_p2_preparation(
        &mut self,
        plan: amc_media::camera_card::P2DropPlan,
        sources: Vec<PathBuf>,
        finish: P2DropFinish,
        cx: &mut Context<Self>,
    ) {
        // A cancelled task can still be winding down when the next one starts; the
        // generation keeps it from clearing the new task's overlay when it ends.
        self.p2_import_generation += 1;
        let generation = self.p2_import_generation;
        let mut notes = p2_plan_notes(&plan);
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        self.p2_import_cancel = Some(cancel.clone());
        self.p2_import_progress = Some((0.0, "Preparing P2 clips…".into()));
        self.p2_in_flight_sources = sources;
        self.persist_last_session();
        cx.notify();
        let binaries = self.binaries.clone();
        let cache_dir = crate::camera_card_view::CameraCardImportView::p2_cache_dir();
        cx.spawn(async move |this, cx| {
            let shots: Vec<amc_core::P2Shot> = plan.shots.iter().map(|(_, shot)| shot.clone()).collect();
            let (space_error, sizes) = {
                let (shots, cache_dir, binaries) = (shots.clone(), cache_dir.clone(), binaries.clone());
                cx.background_executor()
                    .spawn(async move {
                        let refs: Vec<&amc_core::P2Shot> = shots.iter().collect();
                        let space = amc_media::camera_card::check_p2_rewrap_space(&refs, &cache_dir, &binaries)
                            .err()
                            .map(|e| e.to_string());
                        let sizes: Vec<u64> = shots
                            .iter()
                            .map(|s| {
                                s.source_paths()
                                    .iter()
                                    .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                                    .sum()
                            })
                            .collect();
                        (space, sizes)
                    })
                    .await
            };
            let mut results: Vec<Option<PathBuf>> = vec![None; shots.len()];
            let mut failures = Vec::new();
            match space_error {
                Some(err) => notes.push(err),
                None => {
                    let total = sizes.iter().sum::<u64>().max(1) as f32;
                    let mut done = 0u64;
                    for (idx, shot) in shots.iter().enumerate() {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let name = shot.name().to_string();
                        let count = shots.len();
                        let frac = done as f32 / total;
                        let _ = this.update(cx, |view, cx| {
                            if view.p2_import_generation == generation && view.p2_import_progress.is_some() {
                                view.p2_import_progress =
                                    Some((frac, format!("Preparing P2 clip {} of {count} ({name})…", idx + 1)));
                                cx.notify();
                            }
                        });
                        let (shot_bg, dir, bins, flag) =
                            (shot.clone(), cache_dir.clone(), binaries.clone(), cancel.clone());
                        let prepared = cx
                            .background_executor()
                            .spawn(async move { amc_media::camera_card::prepare_p2_shot(&shot_bg, &dir, &bins, flag) })
                            .await;
                        match prepared {
                            Ok(path) => results[idx] = Some(path),
                            Err(amc_media::camera_card::CameraCardError::Cancelled) => break,
                            Err(err) => failures.push(format!("{name} ({err})")),
                        }
                        done += sizes.get(idx).copied().unwrap_or(0);
                    }
                }
            }
            if !failures.is_empty() {
                notes.push(format!("Couldn't prepare P2 clip(s): {}.", failures.join(", ")));
            }
            let _ = this.update(cx, |view, cx| {
                let current = view.p2_import_generation == generation;
                if current {
                    view.p2_import_progress = None;
                    view.p2_import_cancel = None;
                    // `finish` adds them and saves the session without them.
                    view.p2_in_flight_sources.clear();
                }
                if current || !notes.is_empty() {
                    view.p2_import_failure_message = (!notes.is_empty()).then(|| notes.join(" "));
                }
                finish(view, plan.resolve(&results), cx);
                if current {
                    view.start_next_p2_drop(cx);
                }
                view.persist_last_session();
            });
        })
        .detach();
    }

    pub(super) fn find_item(&self, id: QueueItemId) -> Option<&QueueItem> {
        self.items.iter().find(|i| i.id == id).or_else(|| {
            self.groups
                .iter()
                .flat_map(|g| g.items.iter())
                .find(|i| i.id == id)
        })
    }

    pub(super) fn find_item_mut(&mut self, id: QueueItemId) -> Option<&mut QueueItem> {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            return Some(item);
        }
        self.groups
            .iter_mut()
            .flat_map(|g| g.items.iter_mut())
            .find(|i| i.id == id)
    }

    pub(super) fn select_group(&mut self, gid: EncodingGroupId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_group_id = Some(gid);
        self.selected_item_id = None;
        if let Some(name) = self
            .groups
            .iter()
            .find(|g| g.id == gid)
            .map(|g| g.name.clone())
        {
            self.syncing_output_input = true;
            self.group_name_input.update(cx, |input, cx| {
                input.set_value(name, window, cx);
            });
            self.syncing_output_input = false;
        }
        cx.notify();
    }

    /// New Encoding Group (Swift `.createEncodingGroup` without item IDs, ⌘N): appends an
    /// empty group with the default group preset / merge / sequential-naming settings,
    /// selects it and shows the "New group created" toast with a "Scroll to group" action.
    pub(super) fn create_empty_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut grp = EncodingGroup::new("New Group", Vec::new());
        grp.preset = self.settings.default_group_preset;
        grp.concat_enabled = self.settings.default_group_merge;
        grp.sequential_naming_enabled =
            self.settings.default_group_sequential_naming && !grp.concat_enabled;
        let gid = grp.id;
        let name = grp.name.clone();
        if !self.is_converting {
            self.push_queue_undo_snapshot();
        }
        self.groups.push(grp);
        self.selected_item_ids.clear();
        self.inline_comment_item_id = None;
        self.select_group(gid, window, cx);
        self.show_group_created_toast(gid, name, cx);
        self.persist_last_session();
        cx.notify();
    }

    /// Shows the bottom-right "New group created" toast; it dismisses itself after 5 s
    /// like Swift's `GroupCreatedOverlay`.
    pub(super) fn show_group_created_toast(
        &mut self,
        gid: EncodingGroupId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        self.group_created_toast = Some((gid, name));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |view, cx| {
                if view.group_created_toast.as_ref().is_some_and(|(id, _)| *id == gid) {
                    view.group_created_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Scrolls `queue-scroll-pane` so the card of group `gid` is visible.
    pub(super) fn scroll_queue_to_group(&self, gid: EncodingGroupId) {
        let mut child_idx = usize::from(self.selected_item_ids.len() >= 2);
        for g in &self.groups {
            if self.queue_filter.matches(g.effective_status()) && self.group_matches_queue_search(g)
            {
                if g.id == gid {
                    self.queue_scroll_handle.scroll_to_item(child_idx);
                    return;
                }
                child_idx += 1;
            }
        }
    }

    pub(super) fn create_group_from_queue_or_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        // If there are waiting standalone items, bundle them into a new Encoding Group!
        let waiting_count = self
            .items
            .iter()
            .filter(|i| i.status == ConversionStatus::Waiting)
            .count();
        if waiting_count > 0 {
            let mut moved = Vec::new();
            let mut remaining = Vec::new();
            for item in std::mem::take(&mut self.items) {
                if item.status == ConversionStatus::Waiting {
                    moved.push(item);
                } else {
                    remaining.push(item);
                }
            }
            self.items = remaining;
            let idx = self.groups.len() + 1;
            let name = format!("Group {idx}");
            let mut grp = EncodingGroup::new(name.clone(), moved);
            grp.preset = self.settings.default_group_preset;
            grp.concat_enabled = self.settings.default_group_merge;
            grp.sequential_naming_enabled =
                self.settings.default_group_sequential_naming && !grp.concat_enabled;
            let gid = grp.id;
            self.groups.push(grp);
            self.select_group(gid, window, cx);
            self.show_group_created_toast(gid, name.clone(), cx);
            self.persist_last_session();
            self.status_notice = Some(format!(
                "Created encoding group \"{name}\" from {waiting_count} waiting clip(s)."
            ));
            cx.notify();
            return;
        }

        // Otherwise prompt for files to create a fresh group
        cx.spawn_in(window, async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Files for New Encoding Group")
                        .pick_files()
                })
                .await;
            if let Some(paths) = picked
                && !paths.is_empty()
            {
                let _ = this.update_in(cx, |view, window, cx| {
                    let items: Vec<QueueItem> = paths
                        .into_iter()
                        .map(|p| {
                            let mut it = QueueItem::new(p);
                            view.apply_default_item_flags(&mut it);
                            it
                        })
                        .collect();
                    let ids: Vec<QueueItemId> = items.iter().map(|i| i.id).collect();
                    let idx = view.groups.len() + 1;
                    let mut grp = EncodingGroup::new(format!("Group {idx}"), items);
                    grp.preset = view.settings.default_group_preset;
                    grp.concat_enabled = view.settings.default_group_merge;
                    grp.sequential_naming_enabled =
                        view.settings.default_group_sequential_naming && !grp.concat_enabled;
                    let gid = grp.id;
                    view.groups.push(grp);
                    for id in ids {
                        view.spawn_probe_and_thumbnail(id, cx);
                    }
                    view.persist_last_session();
                    view.select_group(gid, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn add_paths_to_group(&mut self, gid: EncodingGroupId, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        // Same folder expansion as queue drops: recursive, natural order, image sequences.
        let expanded = amc_media::camera_card::expand_dropped_paths(&paths).entries;
        // Files on P2 cards become one rewrapped file per shot first (Swift P2CardImporter).
        let expanded_paths: Vec<PathBuf> = expanded.iter().map(|e| e.path.clone()).collect();
        if let Some(plan) = amc_media::camera_card::plan_p2_drop(&expanded_paths) {
            self.resolve_p2_drop(
                plan,
                expanded_paths,
                move |this, resolved, cx| {
                    let mut by_path: HashMap<PathBuf, amc_media::camera_card::DroppedMediaEntry> =
                        expanded.into_iter().map(|e| (e.path.clone(), e)).collect();
                    let entries = resolved
                        .into_iter()
                        .map(|path| {
                            by_path.remove(&path).unwrap_or(amc_media::camera_card::DroppedMediaEntry {
                                path,
                                image_sequence: None,
                                custom_stem: None,
                            })
                        })
                        .collect();
                    this.add_entries_to_group(gid, entries, cx);
                },
                cx,
            );
            return;
        }
        self.add_entries_to_group(gid, expanded, cx);
    }

    /// Adds expanded drop entries to a group.
    fn add_entries_to_group(
        &mut self,
        gid: EncodingGroupId,
        expanded: Vec<amc_media::camera_card::DroppedMediaEntry>,
        cx: &mut Context<Self>,
    ) {
        let mut added_ids = Vec::new();
        let default_date_tag = self.settings.comment_settings.include_date_tag_by_default;
        let default_auto_analytics = self.settings.post_conversion.auto_analytics_default;
        let default_auto_transcribe = self.settings.post_conversion.auto_transcribe_default;
        let default_embed_subtitles = self.settings.post_conversion.embed_generated_subtitles;
        let default_auto_upload = self.settings.rclone.upload_default_enabled;
        if let Some(grp) = self.groups.iter_mut().find(|g| g.id == gid) {
            for entry in expanded {
                if grp.items.iter().any(|i| i.source_path == entry.path) {
                    continue;
                }
                let mut item = QueueItem::new(entry.path);
                item.image_sequence = entry.image_sequence;
                if let Some(stem) = entry.custom_stem {
                    item.custom_output_stem = Some(stem);
                }
                item.include_date_tag = default_date_tag;
                item.auto_analytics = default_auto_analytics;
                item.auto_transcribe = default_auto_transcribe;
                item.embed_subtitles = default_embed_subtitles;
                item.auto_upload = default_auto_upload;
                added_ids.push(item.id);
                grp.items.push(item);
            }
            if grp.sequential_naming_enabled {
                grp.normalize_sequential_naming();
            }
        }
        for id in added_ids {
            self.spawn_probe_and_thumbnail(id, cx);
        }
        self.persist_last_session();
        cx.notify();
    }

    pub(super) fn open_add_files_to_group_dialog(&mut self, gid: EncodingGroupId, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Files to Encoding Group")
                        .pick_files()
                })
                .await;
            if let Some(paths) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.add_paths_to_group(gid, paths, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn open_group_in_timeline(
        &mut self,
        gid: EncodingGroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.groups.iter().any(|g| g.id == gid) {
            return;
        }
        // Unsaved edits from an earlier open: the editor asks Save / Discard / Cancel first
        // and reopens the group once answered.
        if !self
            .merge_view
            .update(cx, |mv, cx| mv.request_leave(crate::merge_view::LeaveIntent::Reopen(gid), cx))
        {
            self.active_page = ActivePage::Merge;
            self.merge_view.update(cx, |mv, cx| mv.focus_view(window, cx));
            cx.notify();
            return;
        }
        let Some(grp) = self.groups.iter().find(|g| g.id == gid) else {
            return;
        };
        let clips = grp.to_merge_clips();
        let markers = grp.markers.clone();
        let name = grp.name.clone();
        let preset = grp.effective_preset(self.selected_preset);
        let compat = grp.merge_compatibility();
        let preferred_mode = if preset == ExportPreset::StreamCopy && compat.is_compatible() {
            amc_core::MergeMode::StreamCopy
        } else {
            amc_core::MergeMode::Reencode
        };
        let target_preset = if preset == ExportPreset::StreamCopy {
            ExportPreset::H264
        } else {
            preset
        };
        let locked = amc_core::merge::group_timeline_locked(grp);
        let merges_clips = grp.concat_enabled;
        let output_names =
            crate::merge_view::GroupOutputNames::for_group(grp, &self.settings, self.selected_preset);
        let app = cx.entity().downgrade();
        let lock_probe: crate::merge_view::GroupLockProbe = std::rc::Rc::new(move |cx: &App| {
            app.upgrade().is_some_and(|app| {
                app.read(cx)
                    .groups
                    .iter()
                    .find(|g| g.id == gid)
                    .is_some_and(amc_core::merge::group_timeline_locked)
            })
        });
        let bins = self.binaries.clone();
        let out_dir = self.settings.output_dir.clone();
        let opts = self.settings.preset_options.clone();
        self.merge_view.update(cx, |mv, cx| {
            mv.sync_config(bins, out_dir, opts, cx);
            mv.load_from_group(
                gid,
                clips,
                markers,
                name,
                target_preset,
                preferred_mode,
                window,
                cx,
            );
            mv.set_group_lock_probe(locked, Some(lock_probe), cx);
            mv.set_merges_clips(merges_clips, cx);
            mv.set_group_output_names(output_names, cx);
            mv.focus_view(window, cx);
        });
        self.active_page = ActivePage::Merge;
        cx.notify();
    }

    pub(super) fn spawn_probe_and_thumbnail(&self, id: QueueItemId, cx: &mut Context<Self>) {
        let Some(path) = self.find_item(id).map(|i| i.source_path.clone()) else {
            return;
        };

        let ffprobe = self.binaries.ffprobe.clone();
        let mxf2raw = self.binaries.mxf2raw.clone();
        let ffmpeg = self.binaries.ffmpeg.clone();

        cx.spawn(async move |this, cx| {
            let (meta, thumb) = cx
                .background_executor()
                .spawn(async move {
                    let meta = ffprobe
                        .as_deref()
                        .and_then(|bin| probe_file_with_bmx(bin, mxf2raw.as_deref(), &path).ok())
                        .or_else(|| probe_file_native(&path).ok());
                    let dur = meta.as_ref().and_then(|m| m.duration);
                    let thumb = ffmpeg
                        .as_deref()
                        .and_then(|bin| extract_thumbnail_png(bin, &path, dur, 240, 136).ok())
                        .and_then(|png| png_bytes_to_render_image(&png));
                    (meta, thumb)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let default_wf = view.settings.default_waveform_video_enabled;
                let mute_vl = view.settings.videoloop_mute_by_default;
                let fallback_preset = view.selected_preset;
                if let Some(item) = view.find_item_mut(id) {
                    if item.audio_routing.is_none()
                        && let Some(ref m) = meta
                        && !m.audio_streams.is_empty()
                    {
                        let mut routing = AudioRoutingConfig::from_streams(&m.audio_streams);
                        if mute_vl
                            && item.preset_override.unwrap_or(fallback_preset)
                                == ExportPreset::VideoLoop
                        {
                            routing.mute_all = true;
                        }
                        item.audio_routing = Some(routing);
                    }
                    if default_wf
                        && let Some(ref m) = meta
                        && m.video_streams.is_empty()
                        && !m.audio_streams.is_empty()
                    {
                        item.waveform_video_enabled = true;
                    }
                    item.metadata = meta;
                    item.metadata_loaded = true;
                    if let Some(img) = thumb {
                        view.thumbnails.insert(id, img);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_add_image_sequence_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select First Frame of Numbered Image Sequence")
                        .add_filter(
                            "Image Sequence Frames",
                            &[
                                "png", "jpg", "jpeg", "tif", "tiff", "webp", "exr", "dpx", "bmp",
                                "tga", "sgi", "jxl", "jp2", "j2k", "j2c",
                            ],
                        )
                        .pick_file()
                })
                .await;

            if let Some(frame_path) = picked {
                let _ = this.update(cx, |view, cx| {
                    let Some(seq) = detect_image_sequence(&frame_path) else {
                        view.status_notice = Some(
                            "Could not detect a numbered image sequence from that filename (expected e.g. frame_0001.png)."
                                .into(),
                        );
                        cx.notify();
                        return;
                    };
                    let mut item = QueueItem::new(frame_path);
                    view.apply_default_item_flags(&mut item);
                    let count = seq.frame_count;
                    item.image_sequence = Some(seq);
                    let id = item.id;
                    view.items.push(item);
                    if view.selected_item_id.is_none() {
                        view.selected_item_id = Some(id);
                    }
                    view.spawn_probe_and_thumbnail(id, cx);
                    view.persist_last_session();
                    view.status_notice = Some(format!("Imported image sequence ({count} frames @ 24 fps)."));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn open_add_files_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Media Files")
                        .add_filter(
                            "Media Files",
                            &[
                                "mp4", "mov", "mkv", "mxf", "avi", "webm", "m4v", "ts", "mts",
                                "m2ts", "flv", "wmv", "mpg", "mpeg", "wav", "flac", "mp3", "m4a",
                                "aac", "opus", "ogg", "aiff",
                            ],
                        )
                        .pick_files()
                })
                .await;

            if let Some(files) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.enqueue_paths(files, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn open_output_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.output_dir.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new().set_title("Select Output Folder");
                    if current.is_dir() {
                        dialog = dialog.set_directory(&current);
                    }
                    dialog.pick_folder()
                })
                .await;

            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    if view.settings.watch_folder_path.as_deref() == Some(dir.as_path())
                        && view.settings.watch_folder_enabled
                    {
                        view.settings.watch_folder_enabled = false;
                        view.status_notice = Some(
                            "Output folder matched Watch Folder — paused watch mode to prevent an encode loop."
                                .to_string(),
                        );
                    }
                    view.settings.output_dir = dir;
                    view.persisted_output_dir_before_cli = None;
                    view.save_settings_safely();
                    view.sync_all_child_views(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn apply_videoloop_auto_mute_transition(
        item: &mut QueueItem,
        prev_preset: ExportPreset,
        next_preset: ExportPreset,
        mute_by_default: bool,
    ) {
        if item.status != ConversionStatus::Waiting || prev_preset == next_preset {
            return;
        }
        if next_preset == ExportPreset::VideoLoop && mute_by_default {
            let routing = item
                .audio_routing
                .get_or_insert_with(AudioRoutingConfig::default);
            routing.mute_all = true;
        } else if prev_preset == ExportPreset::VideoLoop
            && let Some(r) = item.audio_routing.as_mut()
            && r.mute_all
        {
            r.mute_all = false;
        }
    }

    pub(super) fn select_preset(&mut self, preset: ExportPreset, cx: &mut Context<Self>) {
        // Swift disables the toolbar preset picker while encoding
        // (`ConversionToolbarView` `.disabled(isConverting)`); block every entry point here.
        if self.is_converting {
            if preset != self.selected_preset {
                self.status_notice =
                    Some("The preset can't be changed while encoding.".to_string());
                cx.notify();
            }
            return;
        }
        let prev = self.selected_preset;
        self.selected_preset = preset;
        self.settings.default_preset = preset;
        let mute_default = self.settings.videoloop_mute_by_default;
        if prev != preset {
            for item in self
                .items
                .iter_mut()
                .chain(self.groups.iter_mut().flat_map(|g| g.items.iter_mut()))
            {
                if item.preset_override.is_some() {
                    continue;
                }
                Self::apply_videoloop_auto_mute_transition(item, prev, preset, mute_default);
            }
        }
        self.save_settings_safely();
        cx.notify();
    }

    pub(super) fn update_options(&mut self, f: impl FnOnce(&mut AppSettings), cx: &mut Context<Self>) {
        f(&mut self.settings);
        self.save_settings_safely();
        cx.notify();
    }

    pub(super) fn clear_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            return;
        }
        self.items.clear();
        self.groups.clear();
        self.thumbnails.clear();
        self.selected_item_id = None;
        self.selected_item_ids.clear();
        self.selected_group_id = None;
        self.inline_comment_item_id = None;
        self.queue_search_query.clear();
        self.queue_search_input
            .update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
        self.clear_inspector_inputs(window, cx);
        self.persist_last_session();
        cx.notify();
    }

    pub(super) fn toggle_mute_for_item(&mut self, id: QueueItemId, cx: &mut Context<Self>) {
        if let Some(item) = self.find_item_mut(id) {
            let streams = item
                .metadata
                .as_ref()
                .map(|m| m.audio_streams.clone())
                .unwrap_or_default();
            let routing = item
                .audio_routing
                .get_or_insert_with(|| AudioRoutingConfig::from_streams(&streams));
            routing.mute_all = !routing.mute_all;
            let muted = routing.mute_all;
            let name = item.file_name();
            self.status_notice = Some(if muted {
                format!("Muted audio for {name}")
            } else {
                format!("Unmuted audio for {name}")
            });
            self.persist_last_session();
            cx.notify();
        }
    }

    pub(super) fn start_inline_rename_item(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id) else {
            return;
        };
        let eff_preset = item.effective_preset(self.selected_preset);
        let out_dir = self
            .settings
            .resolved_output_dir_for(&item.source_path, eff_preset);
        let current_stem = item
            .custom_output_stem
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let eff_proc = self.settings.effective_filename_processing();
                item.expected_output_path_with_processing(
                    &out_dir,
                    self.selected_preset,
                    &self.settings.preset_options,
                    self.settings.effective_filename_template(),
                    &eff_proc,
                    None,
                    self.settings.overwrite_existing,
                )
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output")
                .to_string()
            });
        self.inline_comment_item_id = None;
        self.inline_rename_group_id = None;
        self.inline_rename_item_id = Some(id);
        self.syncing_output_input = true;
        self.inline_rename_input.update(cx, |inp, cx| {
            inp.set_value(current_stem, window, cx);
            inp.focus(window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    pub(super) fn start_inline_rename_group(
        &mut self,
        gid: EncodingGroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .groups
            .iter()
            .find(|g| g.id == gid)
            .map(|g| g.name.clone())
        else {
            return;
        };
        self.inline_comment_item_id = None;
        self.inline_rename_item_id = None;
        self.inline_rename_group_id = Some(gid);
        self.syncing_output_input = true;
        self.inline_rename_input.update(cx, |inp, cx| {
            inp.set_value(name, window, cx);
            inp.focus(window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    pub(super) fn commit_inline_rename(
        &mut self,
        raw: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(item_id) = self.inline_rename_item_id.take() {
            let opt = if raw.is_empty() { None } else { Some(raw.clone()) };
            if let Some(it) = self.find_item_mut(item_id) {
                it.custom_output_stem = opt;
            }
            if self.selected_item_id == Some(item_id) {
                self.syncing_output_input = true;
                self.output_name_input.update(cx, |inp, cx| {
                    inp.set_value(raw, window, cx);
                });
                self.syncing_output_input = false;
            }
            self.persist_last_session();
            self.focus_handle.focus(window, cx);
            cx.notify();
        } else if let Some(gid) = self.inline_rename_group_id.take() {
            if !raw.is_empty()
                && let Some(grp) = self.groups.iter_mut().find(|g| g.id == gid)
            {
                grp.name = raw.clone();
                if grp.sequential_naming_enabled {
                    grp.normalize_sequential_naming();
                }
                if self.selected_group_id == Some(gid) {
                    self.syncing_output_input = true;
                    self.group_name_input.update(cx, |inp, cx| {
                        inp.set_value(raw, window, cx);
                    });
                    self.syncing_output_input = false;
                }
                self.persist_last_session();
            }
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn pick_replacement_audio_for_item(&mut self, item_id: QueueItemId, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            rfd::FileDialog::new()
                .set_title("Choose External Audio File")
                .add_filter(
                    "Audio / Media",
                    &["wav", "aiff", "aif", "flac", "mp3", "m4a", "aac", "ogg", "opus", "mov", "mp4"],
                )
                .pick_file()
        });
        cx.spawn(async move |this, cx| {
            if let Some(path) = task.await {
                let _ = this.update(cx, |view, cx| {
                    if let Some(it) = view.find_item_mut(item_id) {
                        let adj = it.adjustments.get_or_insert_with(MediaAdjustments::default);
                        adj.replacement_audio_path = Some(path.clone());
                        view.status_notice = Some(format!(
                            "Attached replacement audio: {}",
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("audio")
                        ));
                        view.persist_last_session();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn delete_group_confirmed(
        &mut self,
        gid: EncodingGroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pos) = self.groups.iter().position(|g| g.id == gid) {
            if self.groups[pos].effective_status() == ConversionStatus::Converting {
                self.status_notice =
                    Some("Cannot remove a group while it is actively encoding.".into());
                cx.notify();
                return;
            }
            self.push_queue_undo_snapshot();
            let grp = self.groups.remove(pos);
            let mut removed_selected_child = false;
            for it in grp.items {
                if self.selected_item_id == Some(it.id) {
                    removed_selected_child = true;
                }
                self.thumbnails.remove(&it.id);
            }
            if self.selected_group_id == Some(gid) {
                self.selected_group_id = None;
            }
            if removed_selected_child {
                self.selected_item_id = None;
                self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
                self.clear_inspector_inputs(window, cx);
            }
            self.persist_last_session();
            cx.notify();
        }
    }

    pub(super) fn clear_queue_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_converting {
            self.status_notice = Some("Stop active conversion before clearing the queue.".into());
            cx.notify();
            return;
        }
        if !self.items.is_empty() || !self.groups.is_empty() {
            self.push_queue_undo_snapshot();
        }
        let download_jobs: Vec<uuid::Uuid> = self
            .items
            .iter()
            .filter_map(|i| i.download.as_ref().map(|d| d.job_id))
            .collect();
        for job_id in download_jobs {
            self.download_view
                .update(cx, |dv, cx| dv.cancel_job_or_scheduled(job_id, cx));
        }
        self.items.clear();
        self.groups.clear();
        self.thumbnails.clear();
        self.active_sheet = None;
        self.selected_item_id = None;
        self.selected_item_ids.clear();
        self.selected_group_id = None;
        self.inline_comment_item_id = None;
        self.inline_rename_item_id = None;
        self.inline_rename_group_id = None;
        self.mpv_preview.update(cx, |pv, cx| pv.clear(cx));
        self.clear_inspector_inputs(window, cx);
        self.persist_last_session();
        self.status_notice = Some("Cleared queue.".into());
        cx.notify();
    }

    pub(super) fn apply_preset_override(
        &mut self,
        target: PresetOverrideTarget,
        preset: Option<ExportPreset>,
        cx: &mut Context<Self>,
    ) {
        let effective_override = preset.filter(|&p| p != self.selected_preset);
        let global_preset = self.selected_preset;
        let mute_default = self.settings.videoloop_mute_by_default;
        match target {
            PresetOverrideTarget::Item(id) => {
                if let Some(item) = self.find_item_mut(id) {
                    let prev_eff = item.effective_preset(global_preset);
                    item.preset_override = effective_override;
                    let next_eff = item.effective_preset(global_preset);
                    Self::apply_videoloop_auto_mute_transition(
                        item,
                        prev_eff,
                        next_eff,
                        mute_default,
                    );
                    if !next_eff.supports_recursive_encoding() {
                        item.recursive_generations = None;
                    }
                    let name = item.file_name();
                    self.status_notice = Some(match effective_override {
                        Some(p) => format!(
                            "Preset override for {name}: {}",
                            p.resolved_display_name(&self.settings.preset_options)
                        ),
                        None => format!("{name} now uses the queue preset."),
                    });
                }
            }
            PresetOverrideTarget::Group(gid) => {
                if let Some(grp) = self.groups.iter_mut().find(|g| g.id == gid) {
                    let prev_grp_eff = grp.effective_preset(global_preset);
                    grp.preset = effective_override;
                    let next_grp_eff = grp.effective_preset(global_preset);
                    for it in &mut grp.items {
                        if it.preset_override.is_none() {
                            Self::apply_videoloop_auto_mute_transition(
                                it,
                                prev_grp_eff,
                                next_grp_eff,
                                mute_default,
                            );
                        }
                    }
                    let name = grp.name.clone();
                    self.status_notice = Some(match effective_override {
                        Some(p) => format!(
                            "Preset for group \"{name}\": {}",
                            p.resolved_display_name(&self.settings.preset_options)
                        ),
                        None => format!("Group \"{name}\" now uses the queue preset."),
                    });
                }
            }
            PresetOverrideTarget::BatchSelected => {
                let ids = self.selected_item_ids.clone();
                let mut count = 0usize;
                for item in &mut self.items {
                    if ids.contains(&item.id) && item.status != ConversionStatus::Converting {
                        let prev_eff = item.effective_preset(global_preset);
                        item.preset_override = effective_override;
                        let next_eff = item.effective_preset(global_preset);
                        Self::apply_videoloop_auto_mute_transition(
                            item,
                            prev_eff,
                            next_eff,
                            mute_default,
                        );
                        if !next_eff.supports_recursive_encoding() {
                            item.recursive_generations = None;
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    self.status_notice = Some(match effective_override {
                        Some(p) => format!(
                            "Set preset override ({}) on {count} selected clip(s).",
                            p.resolved_display_name(&self.settings.preset_options)
                        ),
                        None => format!("Reset {count} selected clip(s) to queue preset."),
                    });
                }
            }
        }
        self.preset_override_target = None;
        self.persist_last_session();
        cx.notify();
    }

}

/// Adds a P2 drop's resolved paths to the queue or a group.
type P2DropFinish = Box<dyn FnOnce(&mut ConverterAppView, Vec<PathBuf>, &mut Context<ConverterAppView>)>;

/// A P2 drop waiting for the preparation in progress to end (see `resolve_p2_drop`).
pub(super) struct PendingP2Drop {
    plan: amc_media::camera_card::P2DropPlan,
    sources: Vec<PathBuf>,
    finish: P2DropFinish,
}

/// Notes for the P2 failure capsule about a drop's unreadable and incomplete shots.
fn p2_plan_notes(plan: &amc_media::camera_card::P2DropPlan) -> Vec<String> {
    let mut notes = Vec::new();
    if plan.has_unread_files() {
        notes.push("Some P2 clip metadata couldn't be read. Those files were added as they are.".to_string());
    }
    match plan.incomplete.as_slice() {
        [] => {}
        [one] => notes.push(format!(
            "P2 clip {one} is missing part of its recording. Import all of its cards together to join it."
        )),
        many => notes.push(format!(
            "P2 clips {} are missing parts of their recordings. Import all of their cards together to join them.",
            many.join(", ")
        )),
    }
    notes
}

/// Takes the dragged clips out of the ungrouped queue and their groups, in
/// order. Clips that are encoding or downloading stay put unless they only
/// move within the ungrouped queue; clips already in `target_group` and clips
/// in a group that is encoding stay too.
pub(super) fn take_dragged_queue_items(
    items: &mut Vec<QueueItem>,
    groups: &mut [EncodingGroup],
    ids: &[QueueItemId],
    target_group: Option<EncodingGroupId>,
) -> Vec<QueueItem> {
    let mut moved = Vec::new();
    for &id in ids {
        if let Some(pos) = items.iter().position(|i| i.id == id) {
            let busy = items[pos].status == ConversionStatus::Converting || items[pos].is_downloading();
            if target_group.is_some() && busy {
                continue;
            }
            moved.push(items.remove(pos));
            continue;
        }
        let Some(g) = groups.iter_mut().find(|g| g.items.iter().any(|i| i.id == id)) else {
            continue;
        };
        if Some(g.id) == target_group || g.effective_status() == ConversionStatus::Converting {
            continue;
        }
        let Some(pos) = g.items.iter().position(|i| {
            i.id == id && i.status != ConversionStatus::Converting && !i.is_downloading()
        }) else {
            continue;
        };
        let mut item = g.items.remove(pos);
        // Swift `clearGroupOutputNameIndex`: group naming no longer applies, though a
        // finished clip keeps the `_2` name its output already has.
        if g.sequential_naming_enabled {
            item.custom_output_stem = None;
            g.normalize_sequential_naming();
        }
        if item.status != ConversionStatus::Done {
            item.output_name_index = None;
        }
        moved.push(item);
    }
    moved
}

/// Picks a tip index other than `current` from `seed` (Swift `randomTip(excluding:)`).
pub(super) fn random_tip_index(current: usize, len: usize, seed: u64) -> usize {
    if len <= 1 {
        return 0;
    }
    let offset = 1 + (seed % (len as u64 - 1)) as usize;
    (current % len + offset) % len
}

/// Where a `--preset` forwarded from a second launch goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForwardedPreset {
    /// Becomes the queue preset.
    Queue(ExportPreset),
    /// Becomes a preset override on the clips that launch adds, because the queue
    /// preset is locked while encoding (Swift `.disabled(isConverting)`).
    NewItems(ExportPreset),
    /// Nothing to change.
    Unchanged,
}

/// Decides where a forwarded `--preset` applies. While encoding, it goes to the clips
/// the same launch adds; with no clips added, it goes through `select_preset`, which
/// keeps the queue preset and says why.
pub(super) fn forwarded_preset_target(
    preset: Option<ExportPreset>,
    queue_preset: ExportPreset,
    is_converting: bool,
    adds_files: bool,
) -> ForwardedPreset {
    match preset {
        None => ForwardedPreset::Unchanged,
        Some(p) if !is_converting || !adds_files => ForwardedPreset::Queue(p),
        Some(p) if p == queue_preset => ForwardedPreset::Unchanged,
        Some(p) => ForwardedPreset::NewItems(p),
    }
}

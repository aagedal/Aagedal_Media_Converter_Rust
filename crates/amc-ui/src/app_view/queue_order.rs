//! One shared order for the queue's single clips and encoding groups (Swift `queueOrder`).
//! `ConverterAppView::queue_order` records the rows; see `amc_core::queue_order`.

use super::*;
use amc_core::queue_order::{
    QueueEntry, move_queue_entries, reconcile_queue_order, sort_by_queue_order,
};

impl ConverterAppView {
    /// The queue's top-level rows in display order.
    pub(super) fn queue_entries(&self) -> Vec<QueueEntry> {
        let items: Vec<QueueItemId> = self.items.iter().map(|i| i.id).collect();
        let groups: Vec<EncodingGroupId> = self.groups.iter().map(|g| g.id).collect();
        reconcile_queue_order(&self.queue_order, &items, &groups)
    }

    /// Records new clips and groups (at the end) and drops removed ones.
    pub(super) fn sync_queue_order(&mut self) {
        self.queue_order = self.queue_entries();
    }

    /// Adopts `order` and sorts the clip and group lists to follow it.
    pub(super) fn apply_queue_order(&mut self, order: Vec<QueueEntry>) {
        sort_by_queue_order(&mut self.items, &order, |i| QueueEntry::Item(i.id));
        sort_by_queue_order(&mut self.groups, &order, |g| QueueEntry::Group(g.id));
        self.queue_order = order;
        self.sync_queue_order();
    }

    /// Swift row drag: moves `moving` next to `target` (or to the end) within `order`, the
    /// queue order from before the drag. A block coming from above the target lands after
    /// it, anything else before it.
    pub(super) fn move_queue_rows(
        &mut self,
        order: Vec<QueueEntry>,
        moving: &[QueueEntry],
        target: Option<QueueEntry>,
    ) {
        let first_from = moving
            .iter()
            .filter_map(|m| order.iter().position(|e| e == m))
            .min();
        let target_pos = target.and_then(|t| order.iter().position(|e| *e == t));
        let after = matches!((first_from, target_pos), (Some(f), Some(t)) if f < t);
        self.apply_queue_order(move_queue_entries(&order, moving, target, after));
    }

    /// Drops an encoding group next to `target` (or at the end of the queue).
    pub(super) fn drop_group_in_queue(
        &mut self,
        group: EncodingGroupId,
        target: Option<QueueEntry>,
        cx: &mut Context<Self>,
    ) {
        if target == Some(QueueEntry::Group(group)) {
            return;
        }
        let order = self.queue_entries();
        self.move_queue_rows(order, &[QueueEntry::Group(group)], target);
        self.queue_sort = QueueSortMode::Manual;
        self.persist_last_session();
        cx.notify();
    }

    /// Dissolves a group; its clips take its place in the queue.
    pub(super) fn ungroup_in_place(&mut self, gid: EncodingGroupId, cx: &mut Context<Self>) {
        let Some(pos) = self.groups.iter().position(|g| g.id == gid) else {
            return;
        };
        if self.groups[pos].effective_status() == ConversionStatus::Converting {
            self.status_notice = Some("Cannot ungroup while encoding is active.".into());
            cx.notify();
            return;
        }
        self.push_queue_undo_snapshot();
        let order = self.queue_entries();
        let grp = self.groups.remove(pos);
        let was_seq = grp.sequential_naming_enabled;
        if self.selected_group_id == Some(gid) {
            self.selected_group_id = None;
        }
        let clips: Vec<QueueEntry> = grp.items.iter().map(|i| QueueEntry::Item(i.id)).collect();
        for mut item in grp.items {
            if was_seq {
                item.custom_output_stem = None;
            }
            self.items.push(item);
        }
        self.apply_queue_order(
            order
                .into_iter()
                .flat_map(|entry| {
                    if entry == QueueEntry::Group(gid) {
                        clips.clone()
                    } else {
                        vec![entry]
                    }
                })
                .collect(),
        );
        self.persist_last_session();
        cx.notify();
    }

    /// The first row, in queue order, that a whole-queue conversion would work on next: a
    /// merge group waiting to run, a group with a waiting clip, or a waiting clip.
    pub(super) fn first_waiting_queue_entry(&self) -> Option<QueueEntry> {
        self.queue_entries().into_iter().find(|entry| match entry {
            QueueEntry::Item(id) => self
                .items
                .iter()
                .any(|i| i.id == *id && i.status == ConversionStatus::Waiting),
            QueueEntry::Group(gid) => self
                .groups
                .iter()
                .any(|g| g.id == *gid && g.has_waiting_work()),
        })
    }
}

//! One order for the queue's single clips and encoding groups (Swift `queueOrder`). The clips
//! and groups live in their own lists; the order records which rows hold a clip and which a
//! group, and the rows are filled from those lists in their own order.

use crate::group::EncodingGroupId;
use crate::queue::QueueItemId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A top-level queue row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueEntry {
    Item(QueueItemId),
    Group(EncodingGroupId),
}

/// Brings `order` in line with the queue: rows of removed clips and groups go, rows for new
/// ones are added at the end, and the clip rows and group rows are filled from `items` and
/// `groups` in their list order. Code that only reorders one of the lists therefore keeps
/// where clips and groups sit relative to each other.
pub fn reconcile_queue_order(
    order: &[QueueEntry],
    items: &[QueueItemId],
    groups: &[EncodingGroupId],
) -> Vec<QueueEntry> {
    let item_set: HashSet<_> = items.iter().collect();
    let group_set: HashSet<_> = groups.iter().collect();
    let mut seen = HashSet::new();
    let mut slots: Vec<bool> = order
        .iter()
        .filter(|entry| match entry {
            QueueEntry::Item(id) => item_set.contains(id),
            QueueEntry::Group(id) => group_set.contains(id),
        })
        .filter(|entry| seen.insert(**entry))
        .map(|entry| matches!(entry, QueueEntry::Group(_)))
        .collect();
    let item_slots = slots.iter().filter(|is_group| !**is_group).count();
    let group_slots = slots.len() - item_slots;
    slots.extend(std::iter::repeat_n(
        false,
        items.len().saturating_sub(item_slots),
    ));
    slots.extend(std::iter::repeat_n(
        true,
        groups.len().saturating_sub(group_slots),
    ));
    let (mut items, mut groups) = (items.iter(), groups.iter());
    slots
        .into_iter()
        .filter_map(|is_group| {
            if is_group {
                groups.next().map(|id| QueueEntry::Group(*id))
            } else {
                items.next().map(|id| QueueEntry::Item(*id))
            }
        })
        .collect()
}

/// Moves `moving` (in that order) next to `target`: after it when `after`, else before it. With
/// no target, or one that is itself moving, they go to the end. Entries of `moving` that aren't
/// in `order` yet are added.
pub fn move_queue_entries(
    order: &[QueueEntry],
    moving: &[QueueEntry],
    target: Option<QueueEntry>,
    after: bool,
) -> Vec<QueueEntry> {
    let moving_set: HashSet<_> = moving.iter().collect();
    let mut out: Vec<QueueEntry> = order
        .iter()
        .filter(|entry| !moving_set.contains(entry))
        .copied()
        .collect();
    let at = target
        .and_then(|t| out.iter().position(|entry| *entry == t))
        .map(|pos| if after { pos + 1 } else { pos })
        .unwrap_or(out.len());
    out.splice(at..at, moving.iter().copied());
    out
}

/// Sorts `values` to follow `order`, keeping values it doesn't list at the end.
pub fn sort_by_queue_order<T>(
    values: &mut [T],
    order: &[QueueEntry],
    entry: impl Fn(&T) -> QueueEntry,
) {
    let position = |value: &T| {
        let e = entry(value);
        order.iter().position(|o| *o == e).unwrap_or(usize::MAX)
    };
    values.sort_by_cached_key(position);
}

/// One row of a saved queue order: the index of a saved clip or group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "snake_case")]
pub enum SavedQueueSlot {
    Item(usize),
    Group(usize),
}

/// `order` as indices into `items` and `groups`, skipping rows not in either.
pub fn saved_queue_slots(
    order: &[QueueEntry],
    items: &[QueueItemId],
    groups: &[EncodingGroupId],
) -> Vec<SavedQueueSlot> {
    order
        .iter()
        .filter_map(|entry| match entry {
            QueueEntry::Item(id) => items.iter().position(|i| i == id).map(SavedQueueSlot::Item),
            QueueEntry::Group(id) => groups
                .iter()
                .position(|g| g == id)
                .map(SavedQueueSlot::Group),
        })
        .collect()
}

/// Keeps the rows of `slots` whose clip or group survives in a subset of a saved queue,
/// renumbered: `kept_items` and `kept_groups` list the old indices that survive, in order.
pub fn remap_saved_queue_slots(
    slots: &[SavedQueueSlot],
    kept_items: &[usize],
    kept_groups: &[usize],
) -> Vec<SavedQueueSlot> {
    slots
        .iter()
        .filter_map(|slot| match slot {
            SavedQueueSlot::Item(i) => kept_items
                .iter()
                .position(|k| k == i)
                .map(SavedQueueSlot::Item),
            SavedQueueSlot::Group(g) => kept_groups
                .iter()
                .position(|k| k == g)
                .map(SavedQueueSlot::Group),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn ids(n: usize) -> Vec<Uuid> {
        (0..n).map(|_| Uuid::new_v4()).collect()
    }

    #[test]
    fn reconciling_keeps_where_groups_sit_between_clips() {
        let i = ids(3);
        let g = ids(2);
        let order = vec![
            QueueEntry::Item(i[0]),
            QueueEntry::Group(g[0]),
            QueueEntry::Item(i[1]),
        ];
        // A new clip and a new group go to the end.
        assert_eq!(
            reconcile_queue_order(&order, &i, &g),
            vec![
                QueueEntry::Item(i[0]),
                QueueEntry::Group(g[0]),
                QueueEntry::Item(i[1]),
                QueueEntry::Item(i[2]),
                QueueEntry::Group(g[1]),
            ]
        );
        // Reordering the clip list swaps clips, but the group stays between them.
        assert_eq!(
            reconcile_queue_order(&order, &[i[1], i[0]], &[g[0]]),
            vec![
                QueueEntry::Item(i[1]),
                QueueEntry::Group(g[0]),
                QueueEntry::Item(i[0]),
            ]
        );
        // A removed clip takes its row with it.
        assert_eq!(
            reconcile_queue_order(&order, &[i[1]], &[g[0]]),
            vec![QueueEntry::Group(g[0]), QueueEntry::Item(i[1])]
        );
    }

    #[test]
    fn moves_entries_next_to_a_target() {
        let i = ids(3);
        let g = ids(1);
        let order = vec![
            QueueEntry::Item(i[0]),
            QueueEntry::Item(i[1]),
            QueueEntry::Group(g[0]),
        ];
        assert_eq!(
            move_queue_entries(
                &order,
                &[QueueEntry::Group(g[0])],
                Some(QueueEntry::Item(i[0])),
                false
            ),
            vec![
                QueueEntry::Group(g[0]),
                QueueEntry::Item(i[0]),
                QueueEntry::Item(i[1]),
            ]
        );
        // A clip coming out of a group lands after the target.
        assert_eq!(
            move_queue_entries(
                &order,
                &[QueueEntry::Item(i[2])],
                Some(QueueEntry::Item(i[0])),
                true
            ),
            vec![
                QueueEntry::Item(i[0]),
                QueueEntry::Item(i[2]),
                QueueEntry::Item(i[1]),
                QueueEntry::Group(g[0]),
            ]
        );
        assert_eq!(
            move_queue_entries(&order, &[QueueEntry::Item(i[0])], None, false),
            vec![
                QueueEntry::Item(i[1]),
                QueueEntry::Group(g[0]),
                QueueEntry::Item(i[0]),
            ]
        );
    }

    #[test]
    fn saves_the_order_as_indices() {
        let i = ids(2);
        let g = ids(1);
        let order = vec![
            QueueEntry::Item(i[1]),
            QueueEntry::Group(g[0]),
            QueueEntry::Item(Uuid::new_v4()),
            QueueEntry::Item(i[0]),
        ];
        assert_eq!(
            saved_queue_slots(&order, &i, &g),
            vec![
                SavedQueueSlot::Item(1),
                SavedQueueSlot::Group(0),
                SavedQueueSlot::Item(0),
            ]
        );
        assert_eq!(
            remap_saved_queue_slots(
                &[
                    SavedQueueSlot::Item(1),
                    SavedQueueSlot::Group(0),
                    SavedQueueSlot::Item(0)
                ],
                &[1],
                &[0],
            ),
            vec![SavedQueueSlot::Item(0), SavedQueueSlot::Group(0)]
        );
        let mut values = vec![i[0], i[1]];
        sort_by_queue_order(&mut values, &order, |id| QueueEntry::Item(*id));
        assert_eq!(values, vec![i[1], i[0]]);
    }
}

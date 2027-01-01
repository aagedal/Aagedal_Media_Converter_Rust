use super::*;

#[::core::prelude::v1::test]
fn queue_filter_matches_expected_statuses() {
    assert!(QueueFilter::All.matches(ConversionStatus::Waiting));
    assert!(QueueFilter::All.matches(ConversionStatus::Failed));
    assert!(QueueFilter::Waiting.matches(ConversionStatus::Waiting));
    assert!(QueueFilter::Waiting.matches(ConversionStatus::Converting));
    assert!(!QueueFilter::Waiting.matches(ConversionStatus::Done));
    assert!(QueueFilter::Done.matches(ConversionStatus::Done));
    assert!(QueueFilter::Failed.matches(ConversionStatus::Failed));
    assert!(QueueFilter::Failed.matches(ConversionStatus::Cancelled));
    assert!(!QueueFilter::Failed.matches(ConversionStatus::Done));
}

#[::core::prelude::v1::test]
fn reset_item_with_policy_respects_clear_edits_flag() {
    let mut item = QueueItem::new(PathBuf::from("/tmp/sample.mov"));
    item.status = ConversionStatus::Failed;
    item.error_message = Some("error".into());
    item.trim = TrimPlan {
        start: Some(2.0),
        end: Some(8.0),
    };
    item.crop = Some(amc_core::CropRect {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        preset: None,
    });

    ConverterAppView::reset_item_with_policy(&mut item, false);
    assert_eq!(item.status, ConversionStatus::Waiting);
    assert!(item.error_message.is_none());
    assert_eq!(item.trim.start, Some(2.0));
    assert!(item.crop.is_some());

    item.status = ConversionStatus::Done;
    ConverterAppView::reset_item_with_policy(&mut item, true);
    assert_eq!(item.status, ConversionStatus::Waiting);
    assert!(item.trim.start.is_none());
    assert!(item.crop.is_none());
}

#[::core::prelude::v1::test]
fn sanitizes_and_clamps_timecode_and_redacts_diagnostics() {
    assert_eq!(
        sanitize_and_clamp_timecode("29:99:75:45", Some(25.0)).as_deref(),
        Some("23:59:59:24")
    );
    // Drop-frame skips frames 00 and 01 on non-10th minutes
    assert_eq!(
        sanitize_and_clamp_timecode("01:01:00;00", Some(29.97)).as_deref(),
        Some("01:01:00;02")
    );
    // 10th minutes keep frame 00
    assert_eq!(
        sanitize_and_clamp_timecode("01:10:00;00", Some(29.97)).as_deref(),
        Some("01:10:00;00")
    );
    let red = redact_diagnostic_text("Download failed https://example.com/v?token=secret123 now");
    assert!(red.contains("https://example.com/v?<redacted>"));
    assert!(!red.contains("secret123"));
}

#[::core::prelude::v1::test]
fn reorders_single_and_multi_selected_queue_items_safely() {
    // Single item move up & boundary clamp
    let mut list = vec!["a", "b", "c", "d"];
    assert!(ConverterAppView::reorder_selected_items_by_step(
        &mut list,
        |x| *x == "c",
        true
    ));
    assert_eq!(list, vec!["a", "c", "b", "d"]);
    assert!(!ConverterAppView::reorder_selected_items_by_step(
        &mut list,
        |x| *x == "a",
        true
    ));

    // Multi-selected contiguous block moves up/down preserving relative order
    let mut block = vec!["a", "b", "c", "d"];
    assert!(ConverterAppView::reorder_selected_items_by_step(
        &mut block,
        |x| *x == "b" || *x == "c",
        false
    ));
    assert_eq!(block, vec!["a", "d", "b", "c"]);
    assert!(!ConverterAppView::reorder_selected_items_by_step(
        &mut block,
        |x| *x == "b" || *x == "c",
        false
    ));
    assert!(ConverterAppView::reorder_selected_items_by_step(
        &mut block,
        |x| *x == "b" || *x == "c",
        true
    ));
    assert_eq!(block, vec!["a", "b", "c", "d"]);
}

#[::core::prelude::v1::test]
fn random_tip_index_never_repeats_the_current_tip() {
    for current in 0..5 {
        for seed in 0..50u64 {
            let next = queue::random_tip_index(current, 5, seed);
            assert!(next < 5);
            assert_ne!(next, current);
        }
    }
    assert_eq!(queue::random_tip_index(0, 1, 7), 0);
}

#[::core::prelude::v1::test]
fn output_dir_writability_check_creates_missing_folders() {
    let root = std::env::temp_dir().join(format!("amc-outdir-test-{}", std::process::id()));
    let nested = root.join("a").join("b");
    let _ = std::fs::remove_dir_all(&root);
    assert!(conversion::output_dir_is_writable(&nested));
    assert!(nested.is_dir());
    // The probe file is cleaned up again.
    assert_eq!(std::fs::read_dir(&nested).unwrap().count(), 0);
    // A path below a regular file can never be created.
    let file = root.join("file.txt");
    std::fs::write(&file, b"x").unwrap();
    assert!(!conversion::output_dir_is_writable(&file.join("sub")));
    let _ = std::fs::remove_dir_all(&root);
}

#[::core::prelude::v1::test]
fn recursive_generations_prompt_accepts_two_to_one_hundred() {
    use super::sheets::parse_recursive_generations;
    assert_eq!(parse_recursive_generations("10"), Some(10));
    assert_eq!(parse_recursive_generations(" 2 "), Some(2));
    assert_eq!(parse_recursive_generations("100"), Some(100));
    assert_eq!(parse_recursive_generations("1"), None);
    assert_eq!(parse_recursive_generations("101"), None);
    assert_eq!(parse_recursive_generations("5.5"), None);
    assert_eq!(parse_recursive_generations(""), None);
}

#[::core::prelude::v1::test]
fn dragging_clips_out_of_groups_and_into_other_groups() {
    use super::queue::take_dragged_queue_items;
    let clip = |name: &str| QueueItem::new(PathBuf::from(format!("/clips/{name}")));
    let a = clip("a.mov");
    let b = clip("b.mov");
    let mut busy = clip("busy.mov");
    busy.status = ConversionStatus::Converting;
    let mut grouped = clip("g.mov");
    grouped.custom_output_stem = Some("Show_001".into());
    grouped.output_name_index = Some(2);
    let mut group = EncodingGroup::new("Show", vec![grouped.clone(), clip("h.mov")]);
    group.concat_enabled = false;
    group.sequential_naming_enabled = true;
    let gid = group.id;
    let mut items = vec![a.clone(), b.clone(), busy.clone()];
    let mut groups = vec![group];

    // Into a group: encoding clips stay; clips of the target group stay.
    let moved = take_dragged_queue_items(
        &mut items,
        &mut groups,
        &[a.id, busy.id, grouped.id],
        Some(gid),
    );
    assert_eq!(moved.iter().map(|i| i.id).collect::<Vec<_>>(), vec![a.id]);
    assert_eq!(items.len(), 2);
    assert_eq!(groups[0].items.len(), 2);

    // Out of a group: the clip leaves with its group naming cleared.
    let moved = take_dragged_queue_items(&mut items, &mut groups, &[grouped.id, busy.id], None);
    assert_eq!(
        moved.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![grouped.id, busy.id],
        "reordering within the queue may move an encoding clip"
    );
    assert_eq!(moved[0].custom_output_stem, None);
    assert_eq!(moved[0].output_name_index, None);
    assert_eq!(groups[0].items.len(), 1);

    // A finished clip keeps the `_2` name its output was written under.
    let mut done = clip("d.mov");
    done.status = ConversionStatus::Done;
    done.output_name_index = Some(2);
    groups[0].items.push(done.clone());
    let moved = take_dragged_queue_items(&mut items, &mut groups, &[done.id], None);
    assert_eq!(moved[0].output_name_index, Some(2));
}

#[::core::prelude::v1::test]
fn forwarded_preset_overrides_new_clips_while_encoding() {
    use super::queue::{ForwardedPreset, forwarded_preset_target};
    use ExportPreset::{H264, ProRes};
    assert_eq!(forwarded_preset_target(None, H264, true, true), ForwardedPreset::Unchanged);
    // Idle: the forwarded preset becomes the queue preset, as before.
    assert_eq!(forwarded_preset_target(Some(ProRes), H264, false, true), ForwardedPreset::Queue(ProRes));
    // Encoding: the queue preset stays and the clips this launch adds use the forwarded one.
    assert_eq!(forwarded_preset_target(Some(ProRes), H264, true, true), ForwardedPreset::NewItems(ProRes));
    assert_eq!(forwarded_preset_target(Some(H264), H264, true, true), ForwardedPreset::Unchanged);
    // Encoding with no clips added: `select_preset` refuses and explains.
    assert_eq!(forwarded_preset_target(Some(ProRes), H264, true, false), ForwardedPreset::Queue(ProRes));
}

#[::core::prelude::v1::test]
fn restoring_a_session_rebuilds_its_queue_order() {
    use amc_core::queue_order::{QueueEntry, SavedQueueSlot};
    let existing = QueueEntry::Item(uuid::Uuid::new_v4());
    let (a, b, g) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    // Saved: clip 1, group 0, clip 0 (clip 2 was missing on disk and not restored).
    let saved = [
        SavedQueueSlot::Item(1),
        SavedQueueSlot::Group(0),
        SavedQueueSlot::Item(2),
        SavedQueueSlot::Item(0),
    ];
    assert_eq!(
        restored_queue_order(vec![existing], &saved, &[(0, a), (1, b)], &[(0, g)]),
        vec![
            existing,
            QueueEntry::Item(b),
            QueueEntry::Group(g),
            QueueEntry::Item(a),
        ]
    );
    // Older snapshots have no order: groups first, as the queue used to show them.
    assert_eq!(
        restored_queue_order(Vec::new(), &[], &[(0, a)], &[(0, g)]),
        vec![QueueEntry::Group(g), QueueEntry::Item(a)]
    );
}

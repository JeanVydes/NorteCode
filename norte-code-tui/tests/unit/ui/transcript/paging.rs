//! The complete UI-side page lifecycle exercised with host-shaped replies.
use super::*;
use norte_code_wire::HistoryPage;
use terminalui::{Theme, Tree, node};

fn page(turns: &[u64], more: bool) -> HistoryPage {
    let items = turns
        .iter()
        .map(|n| {
            let mut item = history_item(
                &format!("item-{n}"),
                HistoryItemKind::User,
                &format!("message-{n}"),
            );
            item.turn_id = Some(format!("turn_{n}"));
            item
        })
        .collect();
    HistoryPage {
        earlier_history_unavailable: false,
        items,
        has_more: more,
        next: more
            .then(|| turns.first().map(|n| format!("turn_{n}")))
            .flatten(),
    }
}

fn top(reader: &mut Transcript) -> crate::history_paging::HistoryQuery {
    reader.compute_heights(42, Theme::default());
    reader.first_visible = 0;
    reader.scroll(-1);
    reader
        .take_history_query()
        .expect("a new page has been requested")
}

#[test]
fn retries_and_replaced_session_pages_cannot_overwrite_the_new_history() {
    let mut reader = Transcript::new();
    reader.replace_history(page(&[4, 5], true));
    let first = top(&mut reader);
    for _ in 0..4 {
        reader.scroll(-1);
        assert!(reader.take_history_query().is_none());
    }
    assert!(reader.fail_history_query(&first, "offline"));
    assert!(reader.older.feedback().is_some_and(|s| s.contains("retry")));
    let retry = top(&mut reader);
    assert_ne!(first, retry);
    assert!(!reader.prepend_history(&first, page(&[1, 2, 3], false)));
    reader.replace_history(page(&[9], false));
    assert!(!reader.prepend_history(&retry, page(&[1, 2, 3], false)));
    reader.scroll(-1);
    assert!(reader.take_history_query().is_none());
}

#[test]
fn overlapping_boundary_is_not_duplicated_and_last_page_stops_requests() {
    let mut reader = Transcript::new();
    reader.replace_history(page(&[4, 5], true));
    let query = top(&mut reader);
    assert!(reader.prepend_history(&query, page(&[2, 3, 4], false)));
    assert!(!reader.prepend_history(&query, page(&[2, 3, 4], false)));
    assert_eq!(reader.items.len(), 4);
    reader.first_visible = 0;
    reader.scroll(-1);
    assert!(reader.take_history_query().is_none());
    assert_eq!(reader.older.feedback(), Some("Beginning of conversation"));
}

#[test]
fn bounded_reader_pages_both_ways_while_the_live_turn_continues() {
    let mut reader = Transcript::with_retention(norte_code_config::cli_runtime::RetentionConfig {
        transcript_max_items: 5,
        transcript_keep_items: 4,
        ..Default::default()
    });
    reader.view_height = 2;
    reader.replace_history(page(&[7, 8, 9], true));
    let query = top(&mut reader);
    assert!(reader.prepend_history(&query, page(&[4, 5, 6], true)));
    assert!(reader.archive.is_some());
    reader.push_assistant_text("live output", None);
    assert!(matches!(reader.items.last(),Some(Item::Assistant {text,..}) if text=="live output"));
    let archive = reader.archive.as_mut().unwrap();
    archive.page.view_height = 2;
    archive.page.compute_heights(42, Theme::default());
    archive.page.first_visible = 0;
    reader.scroll(-1);
    let older = reader.take_history_query().unwrap();
    assert_eq!(older.before, "turn_4");
    assert!(reader.prepend_history(&older, page(&[1, 2, 3], false)));
    reader.scroll(1);
    let newer = reader.take_history_query().unwrap();
    assert_eq!(newer.before, "turn_7");
    assert!(reader.prepend_history(&newer, page(&[4, 5, 6], true)));
    assert!(reader.archive.as_ref().unwrap().page.items.len() <= 5);
    reader.jump_live();
    assert!(reader.archive.is_none() && reader.follow_tail);
    assert!(matches!(reader.items.last(),Some(Item::Assistant {text,..}) if text=="live output"));
}

#[test]
fn logical_rows_continue_past_terminal_coordinate_limits() {
    let mut rows = super::super::viewport::RowIndex::default();
    rows.refresh(&[40_000, 40_000, 5], 0);
    assert_eq!(rows.total(), 80_005);
    assert_eq!(rows.item(80_003), Some((2, 80_000)));
    assert_eq!(rows.visible(79_999, 4), 1..3);
    rows.refresh(&[40_000, 3], 1);
    assert_eq!(rows.total(), 40_003);
}

#[test]
fn late_streaming_delta_keeps_earlier_rendered_markdown() {
    let mut reader = Transcript::new();
    reader.replace_history(page(&[1, 2, 3], false));
    reader.push_assistant_text("new", None);
    reader.compute_heights(42, Theme::default());
    let before = reader
        .docs
        .first()
        .and_then(Option::as_ref)
        .unwrap()
        .lines
        .as_ptr();
    reader.push_assistant_text(" answer", None);
    reader.compute_heights(42, Theme::default());
    let after = reader
        .docs
        .first()
        .and_then(Option::as_ref)
        .unwrap()
        .lines
        .as_ptr();
    assert_eq!(
        before, after,
        "unchanged prefixes keep their cached allocation"
    );
}

#[test]
#[ignore = "offline performance measurement, not a timing threshold"]
fn benchmark_streaming_history_frames() {
    // Same debug build and buffers. The reference explicitly dirties the full
    // Markdown cache each delta, matching the former render algorithm.
    let run = |full: bool| {
        let mut reader = Transcript::new();
        let turns: Vec<_> = (1..=800).collect();
        reader.replace_history(page(&turns, false));
        reader.push_assistant_text("Answer:", None);
        let theme = Theme::default();
        let area = Rect::new(0, 0, 92, 28);
        let mut tree = Tree::new(node("stream", reader));
        let mut buf = Buffer::empty(area);
        tree.render(area, &mut buf, &theme);
        let now = std::time::Instant::now();
        for _ in 0..40 {
            let reader = tree.find_mut::<Transcript>("stream").unwrap();
            reader.push_assistant_text(" next", None);
            if full {
                reader.invalidate_from(0);
            }
            tree.render(area, &mut buf, &theme);
        }
        (now.elapsed(), buffer_text(&buf, area))
    };
    let (baseline, full) = run(true);
    let (improved, cached) = run(false);
    assert_eq!(full, cached);
    eprintln!(
        "800 history turns, 40 streamed 92x28 buffer frames: full {baseline:?}; incremental {improved:?}"
    );
}

#[test]
fn jumping_to_live_invalidates_pending_reply_without_losing_older_cursor() {
    let mut reader = Transcript::new();
    reader.replace_history(page(&[4, 5], true));
    let old = top(&mut reader);
    reader.jump_live();
    assert!(!reader.prepend_history(&old, page(&[1, 2, 3], false)));
    let retry = top(&mut reader);
    assert_ne!(old, retry);
    assert_eq!(old.before, retry.before);
}

#[test]
fn optimistic_rows_bind_only_their_own_receipts_and_block_unknown_rewind() {
    let mut r = Transcript::new();
    for id in [4, 8, 9] {
        r.push(Item::User {
            text: "same submitted text".into(),
            turn: None,
            request: Some(id),
        });
    }
    assert!(r.submitted(8, norte_code_wire::PublicTurnId::new("opaque-42").ok()));
    assert!(!r.submitted(8, norte_code_wire::PublicTurnId::new("opaque-99").ok()));
    assert!(r.submitted(4, norte_code_wire::PublicTurnId::new("opaque-41").ok()));
    assert!(matches!(
        r.items.as_slice(),
        [
            Item::User { turn: Some(first), .. },
            Item::User { turn: Some(second), .. },
            Item::User { turn: None, .. }
        ] if first.as_str() == "opaque-41" && second.as_str() == "opaque-42"
    ));
    r.menu = Some(super::super::MessageMenu {
        item: 2,
        column: 0,
        row: 0,
    });
    r.activate_menu(2);
    assert_eq!(r.message_actions, []);
    assert!(r.toasts.iter().any(|t| t.text.contains("confirmed turn")));
}

#[test]
fn turn_names_are_not_sort_keys_for_paging() {
    let mut reader = Transcript::new();
    let mut current = page(&[1], true);
    current.items[0].turn_id = Some("turn_1".into());
    reader.replace_history(current);
    let query = top(&mut reader);
    let mut previous = page(&[900, 900, 1], false);
    previous.items[1].id = "distinct-old-item".into();
    previous.items[1].content = "second item of old turn".into();
    assert!(reader.prepend_history(&query, previous));
    assert_eq!(reader.items.len(), 3);
}

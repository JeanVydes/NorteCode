use super::*;
use raep_types::Modality;

fn queued(turn_id: &str, text: &str) -> QueuedTurn {
    QueuedTurn {
        turn_id: TurnId::new(turn_id).expect("turn id"),
        text: text.to_owned(),
        attachments: Vec::new(),
        reasoning: None,
        metadata: None,
        output: vec![Modality::Text],
        response_format: None,
        replaces_turn_id: None,
    }
}

fn id(value: &str) -> TurnId {
    TurnId::new(value).expect("turn id")
}

#[test]
fn reserving_and_releasing_leaves_the_session_free() {
    let mut book = TurnBook::default();
    let _lease = book.reserve("s", id("turn-1"));
    assert_eq!(book.reserved("s"), Some(id("turn-1")));

    book.release("s", &id("turn-1"));
    assert_eq!(book.reserved("s"), None);
}

#[test]
fn a_second_reservation_does_not_replace_the_running_turn() {
    let mut book = TurnBook::default();
    let _lease = book.reserve("s", id("turn-1"));

    assert!(book.reserve("s", id("turn-2")).is_none());

    assert_eq!(book.reserved("s"), Some(id("turn-1")));
}

#[test]
fn a_stale_release_does_not_clear_the_running_turn() {
    let mut book = TurnBook::default();
    let _lease = book.reserve("s", id("turn-2"));

    book.release("s", &id("turn-1"));

    assert_eq!(book.reserved("s"), Some(id("turn-2")));
}

#[test]
fn a_preflight_cancel_is_transferred_only_to_its_own_start() {
    let mut book = TurnBook::default();
    let _lease = book.reserve("s", id("first"));
    assert!(!book.defer_cancel("s", &id("other")));
    assert!(book.defer_cancel("s", &id("first")));
    assert!(!book.started("s", &id("other")));
    assert!(book.started("s", &id("first")));
    assert!(book.reserved("s").is_none());
    assert!(!book.started("s", &id("first")));
}

#[test]
fn a_queue_drains_in_order_and_keeps_no_empty_entry() {
    let mut book = TurnBook::default();
    assert_eq!(book.enqueue("s", queued("a", "first"), false), 1);
    assert_eq!(book.enqueue("s", queued("b", "second"), false), 2);
    assert_eq!(book.queue_len("s"), 2);

    assert_eq!(book.dequeue("s").map(|turn| turn.turn_id), Some(id("a")));
    assert_eq!(book.dequeue("s").map(|turn| turn.turn_id), Some(id("b")));
    assert_eq!(book.queue_len("s"), 0);
    assert!(book.dequeue("s").is_none());
}

#[test]
fn an_interrupting_input_takes_the_front() {
    let mut book = TurnBook::default();
    book.enqueue("s", queued("behind", "queued"), false);

    assert_eq!(book.enqueue("s", queued("next", "interrupt"), true), 1);
    assert_eq!(book.dequeue("s").map(|turn| turn.turn_id), Some(id("next")));
}

#[test]
fn removing_a_queued_turn_reports_whether_it_was_there() {
    let mut book = TurnBook::default();
    book.enqueue("s", queued("a", "first"), false);

    assert!(book.remove_queued("s", &id("a")));
    assert!(!book.remove_queued("s", &id("a")));
    assert_eq!(book.queue_len("s"), 0);
}

#[test]
fn publication_receipts_are_scoped_and_disappear_at_terminal_or_drop() {
    let mut book = TurnBook::default();
    let first = book.publishing("a", 1, id("opaque"));
    let second = book.publishing("b", 1, id("other"));
    assert!(book.awaiting("a", &first));
    assert_eq!(book.alias("a", 1), Some(id("opaque")));
    assert_eq!(book.alias("b", 1), Some(id("other")));
    book.published("a", 1);
    assert!(!book.awaiting("a", &first));
    assert_eq!(book.alias("a", 1), None);
    assert!(book.awaiting("b", &second));
    drop(second);
    assert_eq!(book.alias("b", 1), None);
}

#[tokio::test]
async fn dropping_an_unstarted_dispatch_unblocks_the_next_input() {
    let mut book = TurnBook::default();
    let lease = book.reserve("s", id("abandoned")).expect("admitted");
    let mut waiter = book.waiter("s").expect("known reservation");
    drop(lease);
    assert!(waiter.changed().await.is_err());
    assert!(book.reserved("s").is_none());
    assert!(book.reserve("s", id("next")).is_some());
}

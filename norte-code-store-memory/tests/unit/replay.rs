use raep_types::{Envelope, FrameType, StandardFrameType};
use serde_json::json;

use norte_code_protocol::replay::{ReplayFrame, ReplayJournal};
use norte_code_store_memory::MemoryReplayJournal;

fn frame(session: &str, seq: u64) -> ReplayFrame {
    let mut envelope = Envelope::new(
        FrameType::Standard(StandardFrameType::TokenDelta),
        json!({ "seq": seq }),
        i64::try_from(seq).expect("test sequence fits in i64"),
    );
    session.clone_into(&mut envelope.session_id);
    envelope.seq = Some(seq);
    ReplayFrame {
        session: session.to_owned(),
        envelope,
    }
}

#[tokio::test]
async fn a_window_starts_after_the_requested_sequence() {
    let journal = MemoryReplayJournal::new(64 * 1024);
    for seq in 1..=3 {
        journal
            .append(&frame("session-a", seq))
            .await
            .expect("append");
    }
    let window = journal.after("session-a", 1).await.expect("window");
    let sequences: Vec<Option<u64>> = window.frames.iter().map(ReplayFrame::seq).collect();
    assert_eq!(sequences, [Some(2), Some(3)]);
    assert_eq!(window.meta.from_seq, Some(2));
    assert_eq!(window.meta.to_seq, Some(3));
    assert!(!window.meta.truncated);
    assert_eq!(journal.last_seq("session-a").await.expect("last"), Some(3));
}

#[tokio::test]
async fn the_cap_drops_the_oldest_frames_and_reports_truncation() {
    let journal = MemoryReplayJournal::new(400);
    for seq in 1..=20 {
        journal
            .append(&frame("session-a", seq))
            .await
            .expect("append");
    }
    let window = journal.after("session-a", 0).await.expect("window");
    assert!(window.meta.truncated, "the start of the log is gone");
    assert_eq!(window.frames.last().and_then(ReplayFrame::seq), Some(20));
    assert!(
        window.frames.len() < 20,
        "the cap drops frames instead of growing"
    );
}

#[tokio::test]
async fn a_session_is_removed_and_cleared() {
    let journal = MemoryReplayJournal::new(64 * 1024);
    journal
        .append(&frame("session-a", 1))
        .await
        .expect("append");
    journal
        .append(&frame("session-b", 1))
        .await
        .expect("append");
    let (frames, _) = journal.total().await.expect("total");
    assert_eq!(frames, 2);
    journal.remove("session-a").await.expect("remove");
    let window = journal.after("session-a", 0).await.expect("window");
    assert_eq!(window.frames.len(), 0);
    journal.clear().await.expect("clear");
    assert_eq!(journal.total().await.expect("total"), (0, 0));
}

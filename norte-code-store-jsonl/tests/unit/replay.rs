//! The JSON Lines replay journal: what it keeps, and what it refuses to hide.

use super::JsonlReplayJournal;
use norte_code_core::replay::{ReplayFrame, ReplayJournal};
use raep_types::Envelope;

fn frame(session: &str, seq: u64) -> ReplayFrame {
    let mut envelope = Envelope::new(
        raep_types::FrameType::Extension("test".to_owned()),
        serde_json::json!({"seq": seq}),
        0,
    );
    envelope.session_id = session.to_owned();
    envelope.seq = Some(seq);
    ReplayFrame {
        session: session.to_owned(),
        envelope,
    }
}

fn root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("norte-code-replay-{}", uuid::Uuid::new_v4()))
}

#[tokio::test]
async fn appended_frames_come_back_in_order() {
    let root = root();
    let journal = JsonlReplayJournal::open(&root, 1 << 20);
    for seq in 1..=3 {
        journal.append(&frame("s", seq)).await.expect("append");
    }
    let window = journal.after("s", 1).await.expect("after");
    assert_eq!(
        window
            .frames
            .iter()
            .filter_map(ReplayFrame::seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(journal.last_seq("s").await.expect("last"), Some(3));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_corrupt_line_is_an_error_not_an_empty_window() {
    let root = root();
    let journal = JsonlReplayJournal::open(&root, 1 << 20);
    journal.append(&frame("s", 1)).await.expect("append");
    let path = root.join("s.jsonl");
    let mut text = std::fs::read_to_string(&path).expect("read");
    text.push_str("not a frame\n");
    std::fs::write(&path, text).expect("write");

    let error = journal.after("s", 0).await.expect_err("must not hide it");
    assert!(error.to_string().contains("corrupt"), "{error}");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn trimming_keeps_the_newest_frames_and_says_it_was_truncated() {
    let root = root();
    // Room for a few frames, not for all of them.
    let journal = JsonlReplayJournal::open(&root, 400);
    for seq in 1..=20 {
        journal.append(&frame("s", seq)).await.expect("append");
    }
    let window = journal.after("s", 0).await.expect("after");
    assert!(window.meta.truncated, "the window says frames are gone");
    let seqs: Vec<u64> = window.frames.iter().filter_map(ReplayFrame::seq).collect();
    assert_eq!(seqs.last(), Some(&20), "the newest frame is kept");
    let _ = std::fs::remove_dir_all(root);
}

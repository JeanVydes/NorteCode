use crate::SqliteStore;
use norte_code_core::replay::{ReplayFrame, ReplayJournal};
use raep_types::{Envelope, FrameType, StandardFrameType};
use serde_json::json;

fn frame(session: &str, seq: u64) -> ReplayFrame {
    let mut envelope = Envelope::new(
        FrameType::Standard(StandardFrameType::TokenDelta),
        json!({ "seq": seq }),
        i64::try_from(seq).expect("test sequence fits in i64"),
    );
    envelope.session_id = session.to_owned();
    envelope.seq = Some(seq);
    ReplayFrame {
        session: session.to_owned(),
        envelope,
    }
}

#[tokio::test]
async fn frames_survive_a_reopen_and_keep_their_order() {
    let directory = std::env::temp_dir().join(format!("norte-replay-{}", uuid::Uuid::new_v4()));
    let path = directory.join("sessions.db");
    {
        let store = SqliteStore::open(&path).await.expect("open");
        let journal = store.replay(64 * 1024);
        for seq in 1..=3 {
            journal
                .append(&frame("session-a", seq))
                .await
                .expect("append");
        }
    }
    let store = SqliteStore::open(&path).await.expect("reopen");
    let journal = store.replay(64 * 1024);
    let window = journal.after("session-a", 1).await.expect("window");
    let sequences: Vec<Option<u64>> = window.frames.iter().map(ReplayFrame::seq).collect();
    assert_eq!(sequences, [Some(2), Some(3)]);
    assert_eq!(journal.last_seq("session-a").await.expect("last"), Some(3));
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn the_cap_trims_the_oldest_frames() {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = store.replay(500);
    for seq in 1..=20 {
        journal
            .append(&frame("session-a", seq))
            .await
            .expect("append");
    }
    let window = journal.after("session-a", 0).await.expect("window");
    assert!(window.meta.truncated, "the start of the log is gone");
    assert_eq!(window.frames.last().and_then(ReplayFrame::seq), Some(20));
    assert!(window.frames.len() < 20, "the cap drops frames");
}

#[tokio::test]
async fn a_session_is_removed_and_the_journal_cleared() {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = store.replay(64 * 1024);
    journal
        .append(&frame("session-a", 1))
        .await
        .expect("append");
    journal
        .append(&frame("session-b", 1))
        .await
        .expect("append");
    journal.remove("session-a").await.expect("remove");
    assert_eq!(
        journal
            .after("session-a", 0)
            .await
            .expect("window")
            .frames
            .len(),
        0
    );
    journal.clear().await.expect("clear");
    assert_eq!(journal.total().await.expect("total"), (0, 0));
}

#[tokio::test]
async fn preexisting_unicode_bytes_are_counted_and_eviction_is_atomic() {
    let store = SqliteStore::in_memory().await.expect("open");
    let name = "sesión-東京";
    let old = frame(name, 1);
    let next = frame(name, 2);
    let bytes = serde_json::to_vec(&next.envelope).expect("encode").len() as u64;
    let journal = store.replay(bytes);
    journal.append(&old).await.expect("append");
    // A pre-accounting database has retained frames but no balances.
    store
        .execute("DELETE FROM replay_usage", vec![])
        .await
        .expect("legacy shape");
    store.execute("CREATE TRIGGER fail_trim BEFORE DELETE ON replay_frames BEGIN SELECT RAISE(ABORT, 'fixture'); END", vec![])
        .await.expect("fail eviction");
    assert!(journal.append(&next).await.is_err());
    assert_eq!(journal.last_seq(name).await.expect("last"), Some(1));
    store
        .execute("DROP TRIGGER fail_trim", vec![])
        .await
        .expect("recover");
    journal.append(&next).await.expect("append and trim");
    let result = journal.after(name, 0).await.expect("suffix");
    assert_eq!(result.frames, vec![next]);
    assert!(result.meta.truncated);
    assert_eq!(journal.total().await.expect("physical bytes"), (1, bytes));
    assert_eq!(
        journal
            .after(name, u64::MAX)
            .await
            .expect("past end")
            .frames,
        Vec::<ReplayFrame>::new()
    );
}

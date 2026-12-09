//! The conversation graph over JSON Lines: what a commit promises.

use std::sync::Arc;

use norte::{Message, NodeId, SessionId};
use norte_code_protocol::store::{Commit, Node, Store, StoreError};
use norte_code_wire::Phase;

use super::JsonlStore;

fn file(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "norte-jsonl-graph-{name}-{}-{}.jsonl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

fn create(session: SessionId) -> Commit {
    let node = Node::message(Message::user("one"), None);
    Commit {
        session_id: session,
        expected_version: None,
        head: Some(node.id),
        nodes: vec![node],
        phase: Phase::Idle,
        turn: 0,
        metadata: None,
    }
}

fn next(session: SessionId, version: u64, parent: NodeId) -> Commit {
    let node = Node::message(Message::user("two"), Some(parent));
    Commit {
        session_id: session,
        expected_version: Some(version),
        head: Some(node.id),
        nodes: vec![node],
        phase: Phase::Idle,
        turn: 0,
        metadata: None,
    }
}

#[tokio::test]
async fn a_reopened_store_has_the_last_committed_version() {
    let path = file("reopen");
    let session = SessionId::new();
    {
        let store = JsonlStore::open(&path).expect("open");
        let created = store.commit(create(session)).await.expect("create");
        let head = created.head.expect("head");
        store
            .commit(next(session, created.version, head))
            .await
            .expect("second");
    }
    let store = JsonlStore::open(&path).expect("reopen");
    let loaded = store.load(session).await.expect("load");
    assert_eq!(loaded.version, 2, "every commit is in the file");
    let history = store.history(loaded.head).await.expect("history");
    assert_eq!(history.len(), 2);
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn concurrent_commits_are_written_in_the_order_they_were_applied() {
    let path = file("concurrent");
    let session = SessionId::new();
    let store = Arc::new(JsonlStore::open(&path).expect("open"));
    let created = store.commit(create(session)).await.expect("create");
    let mut head = created.head.expect("head");
    let mut version = created.version;
    // One at a time from the outside, so the expected version is known, but
    // each commit's write and publication race with nothing else holding the
    // lock between them.
    for _ in 0..8 {
        let committed = store
            .commit(next(session, version, head))
            .await
            .expect("commit");
        version = committed.version;
        head = committed.head.expect("head");
    }
    // A commit that names a stale version is refused, and changes nothing.
    let error = store
        .commit(next(session, 1, head))
        .await
        .expect_err("a stale version conflicts");
    assert!(matches!(error, StoreError::Conflict { .. }), "{error:?}");
    drop(store);

    let reopened = JsonlStore::open(&path).expect("reopen");
    let loaded = reopened.load(session).await.expect("load");
    assert_eq!(loaded.version, version, "the file and memory agree");
    assert_eq!(loaded.head, Some(head));
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_failed_write_publishes_nothing() {
    let path = file("failed");
    let session = SessionId::new();
    let store = JsonlStore::open(&path).expect("open");
    let created = store.commit(create(session)).await.expect("create");
    let head = created.head.expect("head");
    // A directory where the file should be: the append cannot open it.
    std::fs::remove_file(&path).expect("remove");
    std::fs::create_dir(&path).expect("directory");
    let error = store
        .commit(next(session, created.version, head))
        .await
        .expect_err("the write fails");
    drop(error);
    // The session in memory is the one that was committed, not the one that
    // failed to be.
    let loaded = store.load(session).await.expect("load");
    assert_eq!(
        loaded.version, created.version,
        "a failed write is no commit"
    );
    assert_eq!(loaded.head, Some(head));
    let _ = std::fs::remove_dir_all(&path);
}

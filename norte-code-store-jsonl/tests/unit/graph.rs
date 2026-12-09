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
async fn commits_are_written_in_the_order_they_were_applied() {
    let path = file("concurrent");
    let session = SessionId::new();
    let store = Arc::new(JsonlStore::open(&path).expect("open"));
    let created = store.commit(create(session)).await.expect("create");
    let mut head = created.head.expect("head");
    let mut version = created.version;
    // One at a time from the outside, so the expected version is known: this
    // is the sequential order test. The races are below, on a threaded
    // runtime.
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_of_two_commits_of_the_same_version_wins() {
    let path = file("same-version");
    let session = SessionId::new();
    let store = Arc::new(JsonlStore::open(&path).expect("open"));
    let created = store.commit(create(session)).await.expect("create");
    let head = created.head.expect("head");
    // Both expect the same version: exactly one compare-and-swap can win.
    let first = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.commit(next(session, created.version, head)).await })
    };
    let second = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.commit(next(session, created.version, head)).await })
    };
    let results = [first.await.expect("task"), second.await.expect("task")];
    let winners = results.iter().filter(|result| result.is_ok()).count();
    let conflicts = results
        .iter()
        .filter(|result| matches!(result, Err(StoreError::Conflict { .. })))
        .count();
    assert_eq!(winners, 1, "one commit wins: {results:?}");
    assert_eq!(conflicts, 1, "the other conflicts: {results:?}");
    drop(store);
    let reopened = JsonlStore::open(&path).expect("reopen");
    let loaded = reopened.load(session).await.expect("load");
    assert_eq!(loaded.version, 2, "the winner is the only one on disk");
    let _ = std::fs::remove_file(&path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_successful_commit_of_many_sessions_survives_a_reopen() {
    let path = file("many-sessions");
    let store = Arc::new(JsonlStore::open(&path).expect("open"));
    let sessions: Vec<SessionId> = (0..4).map(|_| SessionId::new()).collect();
    for session in &sessions {
        store.commit(create(*session)).await.expect("create");
    }
    // Four tasks, each adding to its own session, so no compare-and-swap can
    // fail and every commit must be recovered.
    let mut tasks = Vec::new();
    for session in &sessions {
        let store = Arc::clone(&store);
        let session = *session;
        tasks.push(tokio::spawn(async move {
            let mut loaded = store.load(session).await.expect("load");
            for _ in 0..4 {
                let head = loaded.head.expect("head");
                loaded = store
                    .commit(next(session, loaded.version, head))
                    .await
                    .expect("commit");
            }
        }));
    }
    for task in tasks {
        task.await.expect("task");
    }
    drop(store);
    let reopened = JsonlStore::open(&path).expect("reopen");
    for session in sessions {
        let loaded = reopened.load(session).await.expect("load");
        assert_eq!(loaded.version, 5, "the create and four commits");
        let history = reopened.history(loaded.head).await.expect("history");
        assert_eq!(history.len(), 5);
    }
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_commit_that_cycles_is_refused_before_it_is_written() {
    let path = file("cycle");
    let session = SessionId::new();
    let store = JsonlStore::open(&path).expect("open");
    store.commit(create(session)).await.expect("create");
    // Two new nodes, each the other's parent: a reader could never walk it.
    let first = Node::message(Message::user("a"), None);
    let second = Node::message(Message::user("b"), Some(first.id));
    let mut first = first;
    first.parent = Some(second.id);
    let loaded = store.load(session).await.expect("load");
    let error = store
        .commit(Commit {
            session_id: session,
            expected_version: Some(loaded.version),
            head: Some(second.id),
            nodes: vec![first, second],
            phase: Phase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect_err("a cycle is refused");
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
    let loaded = store.load(session).await.expect("load");
    assert_eq!(loaded.version, 1, "nothing was written");
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_node_that_names_itself_is_refused() {
    let path = file("self-parent");
    let session = SessionId::new();
    let store = JsonlStore::open(&path).expect("open");
    store.commit(create(session)).await.expect("create");
    let mut node = Node::message(Message::user("a"), None);
    node.parent = Some(node.id);
    let loaded = store.load(session).await.expect("load");
    let error = store
        .commit(Commit {
            session_id: session,
            expected_version: Some(loaded.version),
            head: Some(node.id),
            nodes: vec![node],
            phase: Phase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect_err("a self parent is refused");
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_last_record_without_a_newline_is_refused_on_reopen() {
    let path = file("unterminated");
    let session = SessionId::new();
    {
        let store = JsonlStore::open(&path).expect("open");
        store.commit(create(session)).await.expect("create");
    }
    // A write that died after the bytes but before the newline: appending after
    // it would glue two records into one line that is not JSON.
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.trim_end_matches('\n')).expect("write");
    let error = JsonlStore::open(&path).expect_err("an unterminated tail is refused");
    assert!(error.to_string().contains("no newline"), "{error}");
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_store_that_may_have_written_refuses_more_commits() {
    let path = file("poisoned");
    let session = SessionId::new();
    let store = JsonlStore::open(&path).expect("open");
    let created = store.commit(create(session)).await.expect("create");
    let head = created.head.expect("head");
    // The file is replaced by a directory after it was opened: the append can
    // no longer reach it, and this process cannot know what is on disk.
    std::fs::remove_file(&path).expect("remove");
    std::fs::create_dir(&path).expect("directory");
    store
        .commit(next(session, created.version, head))
        .await
        .expect_err("the write fails");
    // Every later write is refused, even one that would otherwise succeed.
    let error = store
        .commit(next(session, created.version, head))
        .await
        .expect_err("the store is poisoned");
    assert!(
        error.to_string().contains("reopened"),
        "the error says why: {error}"
    );
    let _ = std::fs::remove_dir_all(&path);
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

//! Exercise the indexed history query on a conversation deep enough to expose
//! repeated graph walks. Timing is diagnostic, never a machine-dependent gate.
use norte::{Message, SessionId};
use norte_code_core::{Commit, Node, Store};
use norte_code_store_sqlite::SqliteStore;
use norte_code_wire::Phase;

#[tokio::test]
async fn deep_branch_history_stays_ordered() {
    const DEPTH: usize = 2_048;
    let store = SqliteStore::in_memory().await.unwrap();
    let mut head = None;
    let mut nodes = Vec::with_capacity(DEPTH);
    for i in 0..DEPTH {
        let node = Node::message(Message::user(i.to_string()), head);
        head = Some(node.id);
        nodes.push(node);
    }
    let expected_ids = nodes.iter().map(|node| node.id).collect::<Vec<_>>();
    store
        .commit(Commit {
            session_id: SessionId::new(),
            expected_version: None,
            nodes,
            head,
            phase: Phase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .unwrap();
    let index_start = std::time::Instant::now();
    let ids = store
        .ancestors(head.expect("nonempty fixture"))
        .await
        .expect("index");
    eprintln!(
        "SQLite in-memory {DEPTH}-node ID-only index: {:?}",
        index_start.elapsed()
    );
    assert_eq!(ids, expected_ids);
    let start = std::time::Instant::now();
    let history = store.history(head).await.unwrap();
    eprintln!(
        "SQLite in-memory {DEPTH}-node history: {:?}",
        start.elapsed()
    );
    assert_eq!(history.len(), DEPTH);
    assert!(
        history
            .iter()
            .enumerate()
            .all(|(i, message)| message.text() == i.to_string())
    );
}

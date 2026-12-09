//! The invariants every `Store` adapter must share.
//!
//! Included by each store crate's test module, so the same commit is run
//! against memory, JSON Lines and SQLite: a rule fixed in two adapters and
//! forgotten in the third fails here.

use std::sync::Arc;

use norte::{Message, NodeId, SessionId};
use norte_code_protocol::store::{Commit, Node, Store, StoreError};
use norte_code_wire::Phase;

fn create(session: SessionId) -> Commit {
    Commit {
        session_id: session,
        expected_version: None,
        nodes: Vec::new(),
        head: None,
        phase: Phase::Idle,
        turn: 0,
        metadata: None,
    }
}

fn append(session: SessionId, version: u64, nodes: Vec<Node>, head: Option<NodeId>) -> Commit {
    Commit {
        session_id: session,
        expected_version: Some(version),
        nodes,
        head,
        phase: Phase::Idle,
        turn: 0,
        metadata: None,
    }
}

/// Runs the suite against one adapter.
pub async fn conformance(store: Arc<dyn Store>) {
    let session = SessionId::new();
    store.commit(create(session)).await.expect("create");
    let before = accepts_a_valid_graph(&*store, session).await;
    refuses_an_invalid_commit(&*store, session, before).await;
}

/// The commits a store must accept, and the version the last one left.
async fn accepts_a_valid_graph(store: &dyn Store, session: SessionId) -> u64 {
    // A root node, then a child of it: a parent inside the store.
    let root = Node::message(Message::user("root"), None);
    let committed = store
        .commit(append(session, 1, vec![root.clone()], Some(root.id)))
        .await
        .expect("a root is accepted");
    let child = Node::message(Message::user("child"), Some(root.id));
    let committed = store
        .commit(append(
            session,
            committed.version,
            vec![child.clone()],
            Some(child.id),
        ))
        .await
        .expect("an existing parent is accepted");

    // Two nodes in one commit, the second under the first.
    let first = Node::message(Message::user("first"), Some(child.id));
    let second = Node::message(Message::user("second"), Some(first.id));
    let committed = store
        .commit(append(
            session,
            committed.version,
            vec![first, second.clone()],
            Some(second.id),
        ))
        .await
        .expect("a parent inside the commit is accepted");

    // A fork: a second child of a node that already has one.
    let fork = Node::message(Message::user("fork"), Some(root.id));
    let committed = store
        .commit(append(
            session,
            committed.version,
            vec![fork.clone()],
            Some(fork.id),
        ))
        .await
        .expect("a fork shares its parent");
    committed.version
}

/// What the stored graph held before the refused commits.
struct Snapshot {
    head: Option<NodeId>,
    nodes: Vec<NodeId>,
    children: Vec<Vec<NodeId>>,
}

/// The chain from `head`, and the children of every node in it.
async fn snapshot(store: &dyn Store, session: SessionId) -> Snapshot {
    let loaded = store.load(session).await.expect("load");
    let mut nodes = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut cursor = loaded.head;
    while let Some(current) = cursor {
        if !seen.insert(current) {
            break;
        }
        let node = store.node(current).await.expect("node");
        nodes.push(current);
        cursor = node.parent;
    }
    let mut children = Vec::new();
    for id in &nodes {
        children.push(store.children(*id).await.expect("children"));
    }
    Snapshot {
        head: loaded.head,
        nodes,
        children,
    }
}

/// Commits `commit`, expecting `expected`, and checks that no node it carried
/// was stored.
///
async fn refuses(store: &dyn Store, commit: Commit, expected: fn(&StoreError) -> bool, what: &str) {
    // Every node of the commit, taken before it is consumed; a duplicate id is
    // checked once, which is all the store can hold.
    let ids: std::collections::BTreeSet<NodeId> = commit.nodes.iter().map(|node| node.id).collect();
    let error = store.commit(commit).await.expect_err(what);
    assert!(expected(&error), "{what}: unexpected error {error:?}");
    for id in ids {
        match store.node(id).await {
            Err(StoreError::NodeNotFound(missing)) => assert_eq!(missing, id),
            other => panic!("{what}: node {id} was stored: {other:?}"),
        }
    }
}

/// The commits a store must refuse, and the check that none of them changed
/// anything.
async fn refuses_an_invalid_commit(store: &dyn Store, session: SessionId, before: u64) {
    // A rejection may not add a node or a relation either, not only leave the
    // session where it was.
    let was = snapshot(store, session).await;
    let invalid = |error: &StoreError| matches!(error, StoreError::InvalidInput(_));

    // A parent that never existed.
    let orphan = Node::message(Message::user("orphan"), Some(NodeId::new()));
    refuses(
        store,
        append(session, before, vec![orphan.clone()], Some(orphan.id)),
        invalid,
        "unknown parent",
    )
    .await;

    // A node that names itself.
    let mut itself = Node::message(Message::user("itself"), None);
    itself.parent = Some(itself.id);
    refuses(
        store,
        append(session, before, vec![itself.clone()], Some(itself.id)),
        invalid,
        "self parent",
    )
    .await;

    // A cycle of two, and one of three.
    let mut a = Node::message(Message::user("a"), None);
    let b = Node::message(Message::user("b"), Some(a.id));
    a.parent = Some(b.id);
    refuses(
        store,
        append(session, before, vec![a, b], None),
        invalid,
        "two-node cycle",
    )
    .await;
    let mut a = Node::message(Message::user("a"), None);
    let b = Node::message(Message::user("b"), Some(a.id));
    let c = Node::message(Message::user("c"), Some(b.id));
    a.parent = Some(c.id);
    refuses(
        store,
        append(session, before, vec![a, b, c], None),
        invalid,
        "three-node cycle",
    )
    .await;

    // The same id twice in one commit.
    let duplicate = Node::message(Message::user("twice"), None);
    refuses(
        store,
        append(session, before, vec![duplicate.clone(), duplicate], None),
        invalid,
        "duplicate id",
    )
    .await;

    // A version that is no longer the stored one: a conflict, not invalid
    // input, and the node is not stored either.
    let stale = Node::message(Message::user("stale"), None);
    refuses(
        store,
        append(session, 1, vec![stale.clone()], Some(stale.id)),
        |error| matches!(error, StoreError::Conflict { .. }),
        "stale version",
    )
    .await;

    // None of the refused commits changed anything: not the session, not the
    // nodes, not the child lists.
    let loaded_after = store.load(session).await.expect("load");
    assert_eq!(
        loaded_after.version, before,
        "a refused commit changes nothing"
    );
    assert_eq!(loaded_after.head, was.head);
    for (id, children) in was.nodes.iter().zip(&was.children) {
        assert_eq!(
            &store.children(*id).await.expect("children"),
            children,
            "the children of {id} are unchanged"
        );
    }
}

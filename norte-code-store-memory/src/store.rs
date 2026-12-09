//! A [`Store`] that keeps the conversation graph in memory.

use std::collections::HashMap;

use async_trait::async_trait;
use norte::{NodeId, SessionId};
use norte_code_protocol::store::{Commit, Node, Session, Store, StoreError, StoreResult};
use tokio::sync::RwLock;

/// The graph as the store holds it.
#[derive(Default)]
struct Tables {
    sessions: HashMap<SessionId, Session>,
    nodes: HashMap<NodeId, Node>,
    children: HashMap<NodeId, Vec<NodeId>>,
}

/// Complete in-memory store.
#[derive(Default)]
pub struct InMemoryStore {
    tables: RwLock<Tables>,
}

impl InMemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl Store for InMemoryStore {
    async fn commit(&self, commit: Commit) -> StoreResult<Session> {
        commit.validate().map_err(StoreError::from)?;
        let session_id = commit.session_id;
        let mut tables = self.tables.write().await;

        let mut session = match commit.expected_version {
            None => {
                if let Some(existing) = tables.sessions.get(&session_id) {
                    return Err(StoreError::Conflict {
                        session: session_id,
                        expected: None,
                        actual: existing.version,
                    });
                }
                let mut session = Session::new();
                session.id = session_id;
                session
            }
            Some(expected) => {
                let existing = tables
                    .sessions
                    .get(&session_id)
                    .cloned()
                    .ok_or(StoreError::SessionNotFound(session_id))?;
                if existing.version != expected {
                    return Err(StoreError::Conflict {
                        session: session_id,
                        expected: Some(expected),
                        actual: existing.version,
                    });
                }
                existing
            }
        };

        for node in &commit.nodes {
            if tables.nodes.contains_key(&node.id) {
                return Err(StoreError::InvalidInput(format!(
                    "node {} already exists",
                    node.id
                )));
            }
        }
        // A parent is an older node, shared by a fork, or one this commit
        // brings: anything else is an id that never existed.
        commit
            .check_parents(|parent| tables.nodes.contains_key(&parent))
            .map_err(StoreError::from)?;
        for node in &commit.nodes {
            tables.children.entry(node.id).or_default();
            if let Some(parent) = node.parent {
                tables.children.entry(parent).or_default().push(node.id);
            }
        }
        for node in &commit.nodes {
            tables.nodes.insert(node.id, node.clone());
        }

        commit.apply(&mut session);
        tables.sessions.insert(session.id, session.clone());
        Ok(session)
    }

    async fn load(&self, session: SessionId) -> StoreResult<Session> {
        self.tables
            .read()
            .await
            .sessions
            .get(&session)
            .cloned()
            .ok_or(StoreError::SessionNotFound(session))
    }

    async fn node(&self, id: NodeId) -> StoreResult<Node> {
        self.tables
            .read()
            .await
            .nodes
            .get(&id)
            .cloned()
            .ok_or(StoreError::NodeNotFound(id))
    }

    async fn ancestors(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        let tables = self.tables.read().await;
        if !tables.nodes.contains_key(&id) {
            return Err(StoreError::NodeNotFound(id));
        }
        let mut chain = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = Some(id);
        while let Some(current) = cursor {
            // The graph is data: a cycle would walk forever.
            if !seen.insert(current) {
                return Err(StoreError::InvalidInput(format!(
                    "the stored graph has a cycle at node {current}"
                )));
            }
            chain.push(current);
            cursor = tables.nodes.get(&current).and_then(|node| node.parent);
        }
        chain.reverse();
        Ok(chain)
    }

    async fn children(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        Ok(self
            .tables
            .read()
            .await
            .children
            .get(&id)
            .cloned()
            .unwrap_or_default())
    }
}

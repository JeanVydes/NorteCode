//! The durable-state contracts used by Norte Code's own runtime.
//!
//! This module replaces the storage contracts that used to come from
//! `norte::harness`. They live here so the runtime no longer depends on
//! that crate.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use norte::{Error, Message, NodeId, Result, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error as ThisError;
use tokio::sync::RwLock;

/// Result returned by the conversation store.
pub type StoreResult<T> = std::result::Result<T, StoreError>;

/// A typed failure while reading or committing conversation state.
#[derive(Clone, Debug, ThisError, PartialEq, Eq)]
pub enum StoreError {
    /// A compare-and-swap commit lost a race.
    #[error("store conflict on session {session}: expected version {expected:?}, found {actual}")]
    Conflict {
        /// Session being committed.
        session: SessionId,
        /// Version the commit expected, or `None` for a new session.
        expected: Option<u64>,
        /// Version currently stored.
        actual: u64,
    },
    /// The requested session does not exist.
    #[error("session not found: {0}")]
    SessionNotFound(SessionId),
    /// The requested conversation node does not exist.
    #[error("node not found: {0}")]
    NodeNotFound(NodeId),
    /// A commit contains invalid data.
    #[error("invalid store input: {0}")]
    InvalidInput(String),
    /// Storage failed for another reason.
    #[error("store operation failed: {0}")]
    Failure(String),
}

impl From<norte::Error> for StoreError {
    fn from(error: norte::Error) -> Self {
        match error {
            norte::Error::InvalidInput(message) => Self::InvalidInput(message),
            error => Self::Failure(error.to_string()),
        }
    }
}

impl From<StoreError> for norte::Error {
    fn from(error: StoreError) -> Self {
        Self::Other(error.to_string())
    }
}

/// An immutable node in the conversation graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    /// This node's id.
    pub id: NodeId,
    /// The node it grew from, or `None` for a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    /// What the node holds.
    pub kind: NodeKind,
    /// The message it carries.
    pub message: Message,
    /// When it was written.
    pub created_at: DateTime<Utc>,
    /// Anything the host attached to it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, Value>,
    /// The shape version of this node, so an older reader can refuse it.
    #[serde(default = "node_schema_version")]
    pub schema_version: u16,
}

/// What a node holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NodeKind {
    /// One conversation message.
    Message,
}

/// The node shape this build writes.
#[must_use]
pub const fn node_schema_version() -> u16 {
    1
}

impl Node {
    /// A node of `kind` carrying `message`, grown from `parent`.
    #[must_use]
    pub fn new(kind: NodeKind, message: Message, parent: Option<NodeId>) -> Self {
        Self {
            id: NodeId::new(),
            parent,
            kind,
            message,
            created_at: Utc::now(),
            metadata: BTreeMap::new(),
            schema_version: node_schema_version(),
        }
    }

    /// A message node grown from `parent`.
    #[must_use]
    pub fn message(message: Message, parent: Option<NodeId>) -> Self {
        Self::new(NodeKind::Message, message, parent)
    }
}

/// Durable conversation state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// The session id.
    pub id: SessionId,
    /// The newest node, when the session has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<NodeId>,
    /// What the session is doing.
    pub phase: norte_code_wire::Phase,
    /// Bumped by every commit, for compare-and-swap.
    pub version: u64,
    /// The turn counter.
    pub turn: u64,
    /// Anything the host attached to it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, Value>,
    /// When it was created.
    pub created_at: DateTime<Utc>,
    /// When it last changed.
    pub updated_at: DateTime<Utc>,
}

impl Session {
    /// An idle session at version zero.
    #[must_use]
    pub fn new() -> Self {
        let now = Utc::now();
        Self {
            id: SessionId::new(),
            head: None,
            phase: norte_code_wire::Phase::Idle,
            version: 0,
            turn: 0,
            metadata: BTreeMap::new(),
            created_at: now,
            updated_at: now,
        }
    }
    /// Whether no turn is running.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.phase.is_idle()
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// One atomic transition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    /// The session it changes.
    pub session_id: SessionId,
    /// The version it expects to find, or `None` to create the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<u64>,
    /// The nodes it appends.
    pub nodes: Vec<Node>,
    /// The head after it, when it moves one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<NodeId>,
    /// The phase after it.
    pub phase: norte_code_wire::Phase,
    /// The turn counter after it.
    pub turn: u64,
    /// Metadata to replace, when the commit sets any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, Value>>,
}

impl Commit {
    /// Validates commit.
    /// # Errors
    /// Returns invalid input.
    pub fn validate(&self) -> Result<()> {
        let mut seen = BTreeSet::new();
        for node in &self.nodes {
            if !seen.insert(node.id) {
                return Err(Error::InvalidInput(format!(
                    "commit contains duplicate node {}",
                    node.id
                )));
            }
        }
        if let Some(head) = self.head
            && !seen.contains(&head)
        {
            return Err(Error::InvalidInput(format!(
                "commit head {head} is not part of the commit"
            )));
        }
        Ok(())
    }

    /// Applies this commit to the session it was built for.
    pub fn apply(self, session: &mut Session) {
        if let Some(metadata) = self.metadata {
            session.metadata = metadata;
        }
        session.head = self.head.or(session.head);
        session.phase = self.phase;
        session.turn = self.turn;
        session.version = session.version.saturating_add(1);
        session.updated_at = Utc::now();
    }
}

/// Persistence port.
#[async_trait]
pub trait Store: Send + Sync {
    /// Appends the commit's nodes and moves the session to its phase.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Conflict`] when the expected version is not the
    /// stored one, and a storage error when the write fails.
    async fn commit(&self, commit: Commit) -> StoreResult<Session>;
    /// Reads one stored session.
    async fn load(&self, session: SessionId) -> StoreResult<Session>;
    /// Reads one node by id.
    async fn node(&self, id: NodeId) -> StoreResult<Node>;
    /// The chain from a node up to its root, oldest first.
    async fn ancestors(&self, id: NodeId) -> StoreResult<Vec<NodeId>>;
    /// The nodes directly below `id`.
    async fn children(&self, id: NodeId) -> StoreResult<Vec<NodeId>>;
    /// The messages from the root down to `head`.
    async fn history(&self, head: Option<NodeId>) -> StoreResult<Vec<norte::Message>> {
        let Some(head) = head else {
            return Ok(Vec::new());
        };
        let mut messages = Vec::new();
        for id in self.ancestors(head).await? {
            messages.push(self.node(id).await?.message);
        }
        Ok(messages)
    }
}

/// The blob contracts, re-exported from Norte core.
pub use norte::blob::InMemoryBlobStore;
/// The blob id and the port it is stored behind.
pub use norte::{BlobId, BlobStore};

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

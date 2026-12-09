//! The conversation graph kept in JSON Lines.
//!
//! Every session and node is one line, appended as it changes and replayed
//! when the store opens, so the last line for an id wins. The store answers
//! from memory after that, and writes are serialized against each other in
//! this process.
//!
//! A node is never rewritten and a session only moves forward, so the append
//! is the whole change: the commit is validated and applied to the in-memory
//! state first, and the records it produced are written before it answers.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use norte::{Error, Message, NodeId, Result, SessionId};
use norte_code_protocol::store::{Commit, Node, Session, Store, StoreError, StoreResult};
use serde::{Deserialize, Serialize};

/// One recorded change to the graph.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Record {
    /// A session as it stood after a commit.
    Session(Box<Session>),
    /// One node.
    Node(Box<Node>),
}

/// The graph as the file has it.
#[derive(Debug, Default)]
struct Graph {
    sessions: BTreeMap<SessionId, Session>,
    nodes: BTreeMap<NodeId, Node>,
    children: BTreeMap<NodeId, Vec<NodeId>>,
}

impl Graph {
    /// Adds a session, replacing the one with its id.
    fn put_session(&mut self, session: Session) {
        self.sessions.insert(session.id, session);
    }

    /// Adds a node the first time it is seen.
    ///
    /// A replayed file may hold the same node twice if a crash happened
    /// between the write and the answer; the second line is the same node.
    fn put_node(&mut self, node: Node) {
        if self.nodes.contains_key(&node.id) {
            return;
        }
        self.children.entry(node.id).or_default();
        if let Some(parent) = node.parent {
            self.children.entry(parent).or_default().push(node.id);
        }
        self.nodes.insert(node.id, node);
    }

    /// The chain from a node up to its root, oldest first.
    ///
    /// A parent that loops back on itself ends the walk with an error instead
    /// of running forever: the file is data, and data can be wrong.
    fn ancestors(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        if !self.nodes.contains_key(&id) {
            return Err(StoreError::NodeNotFound(id));
        }
        let mut chain = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = Some(id);
        while let Some(current) = cursor {
            if !seen.insert(current) {
                return Err(StoreError::InvalidInput(format!(
                    "the stored graph has a cycle at node {current}"
                )));
            }
            chain.push(current);
            cursor = self.nodes.get(&current).and_then(|node| node.parent);
        }
        chain.reverse();
        Ok(chain)
    }
}

/// The conversation graph, backed by one JSON Lines file.
#[derive(Debug)]
pub struct JsonlStore {
    path: PathBuf,
    graph: Mutex<Graph>,
}

impl JsonlStore {
    /// Opens the graph at `path`, replaying what is already there.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or holds a line this
    /// build cannot parse.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let store = Self {
            path,
            graph: Mutex::new(Graph::default()),
        };
        store.replay()?;
        Ok(store)
    }

    /// Loads the file into the graph.
    fn replay(&self) -> Result<()> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::Other(format!("jsonl graph: {error}"))),
        };
        let mut graph = self
            .graph
            .lock()
            .map_err(|_| Error::Other("jsonl graph lock is poisoned".to_owned()))?;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<Record>(line) {
                Ok(Record::Session(session)) => graph.put_session(*session),
                Ok(Record::Node(node)) => graph.put_node(*node),
                Err(error) => {
                    return Err(Error::Other(format!("jsonl graph is corrupt: {error}")));
                }
            }
        }
        Ok(())
    }

    /// Appends records, one line each.
    fn append(&self, records: &[Record]) -> Result<()> {
        use std::io::Write as _;

        if records.is_empty() {
            return Ok(());
        }
        let mut text = String::new();
        for record in records {
            text.push_str(
                &serde_json::to_string(record)
                    .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?,
            );
            text.push('\n');
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
        file.write_all(text.as_bytes())
            .map_err(|error| Error::Other(format!("jsonl graph: {error}")))
    }

    /// Runs `work` on the graph with it locked.
    fn locked<T>(&self, work: impl FnOnce(&mut Graph) -> T) -> Result<T> {
        let mut graph = self
            .graph
            .lock()
            .map_err(|_| Error::Other("jsonl graph lock is poisoned".to_owned()))?;
        Ok(work(&mut graph))
    }
}

#[async_trait]
impl Store for JsonlStore {
    async fn commit(&self, commit: Commit) -> StoreResult<Session> {
        commit.validate().map_err(StoreError::from)?;
        let mut records = Vec::new();
        let session = self
            .locked(|graph| {
                let session_id = commit.session_id;
                let mut session = match commit.expected_version {
                    None => {
                        if let Some(existing) = graph.sessions.get(&session_id) {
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
                        let existing = graph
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
                    if graph.nodes.contains_key(&node.id) {
                        return Err(StoreError::InvalidInput(format!(
                            "node {} already exists",
                            node.id
                        )));
                    }
                }
                let nodes = commit.nodes.clone();
                commit.apply(&mut session);
                for node in nodes {
                    graph.put_node(node.clone());
                    records.push(Record::Node(Box::new(node)));
                }
                graph.put_session(session.clone());
                records.push(Record::Session(Box::new(session.clone())));
                Ok(session)
            })
            .map_err(StoreError::from)??;
        self.append(&records).map_err(StoreError::from)?;
        Ok(session)
    }

    async fn load(&self, session: SessionId) -> StoreResult<Session> {
        self.locked(|graph| graph.sessions.get(&session).cloned())
            .map_err(StoreError::from)?
            .ok_or(StoreError::SessionNotFound(session))
    }

    async fn node(&self, id: NodeId) -> StoreResult<Node> {
        self.locked(|graph| graph.nodes.get(&id).cloned())
            .map_err(StoreError::from)?
            .ok_or(StoreError::NodeNotFound(id))
    }

    async fn ancestors(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        self.locked(|graph| graph.ancestors(id))
            .map_err(StoreError::from)?
    }

    async fn children(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        self.locked(|graph| graph.children.get(&id).cloned().unwrap_or_default())
            .map_err(StoreError::from)
    }

    async fn history(&self, head: Option<NodeId>) -> StoreResult<Vec<Message>> {
        let Some(head) = head else {
            return Ok(Vec::new());
        };
        self.locked(|graph| {
            let chain = graph.ancestors(head)?;
            chain
                .into_iter()
                .map(|id| {
                    graph
                        .nodes
                        .get(&id)
                        .map(|node| node.message.clone())
                        .ok_or(StoreError::NodeNotFound(id))
                })
                .collect::<StoreResult<Vec<_>>>()
        })
        .map_err(StoreError::from)?
    }
}

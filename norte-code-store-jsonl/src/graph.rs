//! The conversation graph kept in JSON Lines.
//!
//! Every commit is one line, appended as it happens and replayed when the
//! store opens, so the last line for an id wins. The store answers from memory
//! after that.
//!
//! A commit is one step: it is checked against the graph, the line it produced
//! is written and synced, and only then is the new state published. The lock is
//! held across all of them, so what the file holds and what memory answers with
//! cannot disagree, and a commit that failed before touching the file leaves no
//! trace.
//!
//! A failure that may have reached the file is different: the line could be
//! there, whole or torn, and the caller was told the commit failed. The store
//! refuses every later write rather than append to a file whose last line it
//! does not know, and the file is read again by reopening it. A torn line is
//! corrupt, and the next open says so instead of silently dropping it.
//!
//! The lock is this process's. Two processes on one file would still race.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use norte::{Error, Message, NodeId, Result, SessionId};
use norte_code_core::store::{Commit, Node, Session, Store, StoreError, StoreResult};
use serde::{Deserialize, Serialize};

/// One recorded change to the graph.
///
/// A commit is one line, not one line per node and one more for the session:
/// the unit the store persists has to be the unit it promises, or a process
/// that dies between two lines leaves a valid file with half a commit in it.
/// The tag is not `kind`: a node carries its own `kind` field, and two of them
/// on one line is a file that cannot be read back.
#[derive(Deserialize, Serialize)]
#[serde(tag = "record", rename_all = "snake_case")]
enum Record {
    /// A whole commit: the nodes it added and the session after it.
    Commit {
        /// The session as the commit left it.
        session: Box<Session>,
        /// The nodes it appended, in the order it appended them.
        nodes: Vec<Node>,
    },
}

/// A commit checked against the graph, and the work it leaves to do.
///
/// Nothing in the graph has changed yet: the caller writes the record and only
/// then applies this. That is what keeps a failed write from being visible, and
/// what keeps the store from copying the whole graph to get it.
struct Prepared {
    session: Session,
    nodes: Vec<Node>,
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

    /// Applies a node the prepared commit already validated.
    fn apply_node(&mut self, node: Node) {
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

/// Appends one record as one line, syncing it before the caller publishes.
fn append(path: &Path, record: &Record) -> Result<()> {
    use std::io::Write as _;

    let mut text = serde_json::to_string(record)
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    text.push('\n');
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    file.write_all(text.as_bytes())
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    // The line is the commit: an answer before the bytes are with the kernel
    // would let a crash lose a commit the caller was told about.
    file.sync_data()
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))
}

/// The conversation graph, backed by one JSON Lines file.
#[derive(Debug)]
pub struct JsonlStore {
    path: PathBuf,
    graph: Arc<Mutex<Graph>>,
    /// Set when a write may have reached the file without being published: the
    /// store then refuses every later write until it is reopened. Shared with
    /// the blocking task that performs the write.
    poisoned: Arc<std::sync::atomic::AtomicBool>,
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
            graph: Arc::new(Mutex::new(Graph::default())),
            poisoned: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        store.replay()?;
        Ok(store)
    }

    /// Loads the file into the graph.
    ///
    /// The file must end with a newline: a last record without one is a write
    /// that did not finish, and appending after it would glue two records into
    /// a line that is not JSON. It is refused rather than repaired, because a
    /// process that died there cannot say whether the record was meant.
    fn replay(&self) -> Result<()> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::Other(format!("jsonl graph: {error}"))),
        };
        if !text.is_empty() && !text.ends_with('\n') {
            return Err(Error::Other(format!(
                "jsonl graph {} is corrupt: its last record has no newline, so the write that made \
                 it did not finish",
                self.path.display()
            )));
        }
        let mut graph = self
            .graph
            .lock()
            .map_err(|_| Error::Other("jsonl graph lock is poisoned".to_owned()))?;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<Record>(line) {
                Ok(Record::Commit { session, nodes }) => {
                    for node in nodes {
                        // A replayed file may hold the same node twice if a
                        // crash landed between the write and the answer; the
                        // second line is the same node.
                        if !graph.nodes.contains_key(&node.id) {
                            graph.apply_node(node);
                        }
                    }
                    graph.put_session(*session);
                }
                Err(error) => {
                    return Err(Error::Other(format!("jsonl graph is corrupt: {error}")));
                }
            }
        }
        Ok(())
    }

    /// Appends one record as one line.
    /// Checks one commit against `graph`, returning what it would change.
    ///
    /// Nothing is changed when it returns an error, and nothing is changed at
    /// all: the caller writes the record and only then applies it.
    fn prepare(graph: &Graph, commit: Commit) -> StoreResult<Prepared> {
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
        // A parent is an older node, shared by a fork, or one this commit
        // brings: anything else is an id that never existed. The cycle among
        // the commit's own nodes is already refused by `validate`.
        commit
            .check_parents(|parent| graph.nodes.contains_key(&parent))
            .map_err(StoreError::from)?;
        let nodes = commit.nodes.clone();
        commit.apply(&mut session);
        Ok(Prepared { session, nodes })
    }

    /// The graph after `prepared`, in one step.
    fn apply(graph: &mut Graph, prepared: Prepared) {
        for node in prepared.nodes {
            graph.apply_node(node);
        }
        graph.put_session(prepared.session);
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
        // The whole step - check, write, publish - is one blocking task that
        // holds the lock throughout. Released before the write, a later commit
        // could reach the file first and a replay (which keeps the last line)
        // would then restore the older version. On the blocking pool, the
        // executor thread is free while the line is written and synced.
        let graph = Arc::clone(&self.graph);
        let path = self.path.clone();
        let poisoned = Arc::clone(&self.poisoned);
        norte_code_core::offload::offload(move || {
            let mut graph = graph.lock().map_err(|_| {
                StoreError::from(Error::Other("jsonl graph lock is poisoned".to_owned()))
            })?;
            let prepared = Self::prepare(&graph, commit)?;
            let session_id = prepared.session.id;
            if poisoned.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(StoreError::from(Error::Other(format!(
                    "jsonl graph: a previous write to {} may have reached the file without being \
                     applied, so it is read-only until it is reopened",
                    path.display()
                ))));
            }
            let record = Record::Commit {
                session: Box::new(prepared.session.clone()),
                nodes: prepared.nodes.clone(),
            };
            if let Err(error) = append(&path, &record) {
                // Past the open, a failure may have written part of the line:
                // the file and memory would disagree from here on, and the next
                // write would append to a tail this process does not know.
                poisoned.store(true, std::sync::atomic::Ordering::SeqCst);
                return Err(StoreError::from(error));
            }
            let session = prepared.session.clone();
            Self::apply(&mut graph, prepared);
            debug_assert_eq!(graph.sessions.get(&session_id), Some(&session));
            Ok(session)
        })
        .await
        .map_err(|error| StoreError::from(Error::Other(format!("jsonl graph: {error}"))))?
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

//! Persistence port for the JSON Lines graph.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{Error, Message, NodeId, SessionId};
use norte_code_core::store::{Commit, Node, Session, Store, StoreError, StoreResult};

use super::log::append;
use super::{JsonlStore, Record};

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
        self.locked(move |graph| graph.sessions.get(&session).cloned())
            .await
            .map_err(StoreError::from)?
            .ok_or(StoreError::SessionNotFound(session))
    }

    async fn node(&self, id: NodeId) -> StoreResult<Node> {
        self.locked(move |graph| graph.nodes.get(&id).cloned())
            .await
            .map_err(StoreError::from)?
            .ok_or(StoreError::NodeNotFound(id))
    }

    async fn ancestors(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        self.locked(move |graph| graph.ancestors(id))
            .await
            .map_err(StoreError::from)?
    }

    async fn children(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        self.locked(move |graph| graph.children.get(&id).cloned().unwrap_or_default())
            .await
            .map_err(StoreError::from)
    }

    async fn history(&self, head: Option<NodeId>) -> StoreResult<Vec<Message>> {
        let Some(head) = head else {
            return Ok(Vec::new());
        };
        self.locked(move |graph| {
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
        .await
        .map_err(StoreError::from)?
    }
}

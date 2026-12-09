//! Child sessions: the delegation tree and what it remembers.

use std::collections::BTreeMap;
use std::sync::{Arc, MutexGuard, PoisonError};

use norte_code_wire::{
    Phase as ProtocolPhase, ServerEvent, ServerEventKind, SessionInfo, SessionKey,
};

use crate::provider::ModelSpec as ProviderModelSpec;

use super::session_record::{ChildSessionMetadata, ChildTerminalState, SessionRecord};
use super::steering::Steered;
use super::{Service, ServiceError};
use crate::provider::ModelSpec;

impl Service {
    /// Where a child stands, as the protocol spells it: its recorded end
    /// first, then what its phase says.
    fn child_state(record: &SessionRecord) -> norte_code_wire::ChildState {
        match record.durable.delegation.child_terminal {
            Some(ChildTerminalState::Failed) => norte_code_wire::ChildState::Failed,
            Some(ChildTerminalState::Stopped) => norte_code_wire::ChildState::Stopped,
            None => match record.phase() {
                ProtocolPhase::Running => norte_code_wire::ChildState::Running,
                ProtocolPhase::AwaitingTool => norte_code_wire::ChildState::AwaitingApproval,
                _ => norte_code_wire::ChildState::Idle,
            },
        }
    }

    pub(super) async fn create_session_child(
        &self,
        metadata: ChildSessionMetadata,
        spec: ModelSpec,
        tool_selection: super::ToolSelection,
    ) -> Result<SessionKey, ServiceError> {
        let _tree_guard = self.session_tree_lock.lock().await;
        self.require_record(&metadata.parent)?;
        let ChildSessionMetadata {
            parent,
            tool_call_id,
            title,
            task_summary,
            lifetime,
            agent_profile,
            system_prompt,
            cancel,
        } = metadata;
        let key = self
            .create_session_with_settings(
                title,
                &system_prompt,
                Some(spec.clone()),
                tool_selection,
                Some(agent_profile.clone()),
            )
            .await?;
        let (allowed_tools, denied_tools) = {
            let mut sessions = self.lock_sessions();
            let (depth, allowed_tools, denied_tools) = sessions.get(&parent).map_or_else(
                || (1, Vec::new(), Vec::new()),
                |record| {
                    (
                        record.durable.delegation.depth.saturating_add(1),
                        record.durable.allowed_tools.clone(),
                        record.durable.denied_tools.clone(),
                    )
                },
            );
            if let Some(record) = sessions.get_mut(&key) {
                record.durable.delegation.parent_client = Some(parent.clone());
                // Spawning the child with a task is its first interaction.
                // Do not let an unstarted-but-created child remain forever
                // without an idle timestamp.
                record.live.last_interaction_at_ms = Some(chrono::Utc::now().timestamp_millis());
                record.durable.delegation.parent_tool_call_id = Some(tool_call_id.clone());
                record.durable.delegation.child_terminal = None;
                record.durable.delegation.child_lifetime = Some(lifetime);
                record.durable.agent_profile = Some(agent_profile.clone());
                record.durable.delegation.depth = depth;
                record.durable.allowed_tools.clone_from(&allowed_tools);
                record.durable.denied_tools.clone_from(&denied_tools);
            }
            (allowed_tools, denied_tools)
        };
        let child_id = self.require_record(&key)?.0;
        for tool in allowed_tools {
            self.approval_rules.allow_session(child_id, &tool);
        }
        for tool in denied_tools {
            self.approval_rules.deny_session(child_id, &tool);
        }
        self.persist(&key).await?;
        let mut child = super::delegator::Child::new(key.clone(), tool_call_id.clone());
        child.turn_scoped = lifetime == super::subagents::ChildLifetime::Turn;
        self.children.register(parent.clone(), child);
        self.children.set_cancel(&parent, &key, Arc::clone(&cancel));
        self.emit_delegation(ServerEvent::new(
            0,
            Some(parent),
            ServerEventKind::ChildSessionStarted(norte_code_wire::ChildSessionStarted {
                child_session_id: key.as_str().to_owned(),
                agent_id: agent_profile,
                tool_call_id,
                lifetime,
                task_summary: task_summary.chars().take(512).collect(),
            }),
        ));
        Ok(key)
    }

    /// The delegation depth of `key`: 0 for a session the client made.
    pub(super) fn depth_of(&self, key: &SessionKey) -> u32 {
        self.lock_sessions()
            .get(key)
            .map_or(0, |record| record.durable.delegation.depth)
    }

    pub(super) fn child_for_tool_call(
        &self,
        parent: &SessionKey,
        tool_call_id: &str,
    ) -> Option<SessionKey> {
        self.lock_sessions()
            .iter()
            .find(|(_, record)| {
                record.durable.delegation.parent_client.as_ref() == Some(parent)
                    && record.durable.delegation.parent_tool_call_id.as_deref()
                        == Some(tool_call_id)
            })
            .map(|(key, _)| key.clone())
    }

    /// Whether `key`'s delegator is suspended (RFC 8.2.11).
    pub fn delegator_suspended(&self, key: &SessionKey) -> bool {
        self.lock_sessions()
            .get(key)
            .is_some_and(|record| record.live.delegator_suspended)
    }

    /// Suspends or releases `key`'s delegator (RFC 8.2.11), returning the
    /// new state and how many messages were held. Releasing flushes the
    /// queue into the session's steering: a held message is a message that
    /// still has to reach the child. The updated state is persisted.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when `key` is not known or a
    /// persistence error when the updated state cannot be saved.
    pub async fn set_delegator_suspended(
        &self,
        key: &SessionKey,
        suspended: bool,
    ) -> Result<(bool, usize), ServiceError> {
        let service = self;
        let (parent, nid, held) = {
            let mut sessions = service.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record.live.delegator_suspended = suspended;
            let held = if suspended {
                Vec::new()
            } else {
                std::mem::take(&mut record.live.delegator_queue)
            };
            (
                record.durable.delegation.parent_client.clone(),
                record.id(),
                held,
            )
        };
        let queued = held.len();
        if let Some(parent) = &parent {
            let _ = service.children.set_suspended(parent, key, suspended);
        }
        for text in held {
            let message = Steered::new(
                uuid::Uuid::new_v4().to_string(),
                text,
                Vec::new(),
                Vec::new(),
            )
            .from(norte_code_wire::MessageOrigin::Delegator {
                parent_session_id: parent
                    .as_ref()
                    .map_or_else(String::new, ToString::to_string),
            });
            if let Some(record) = service.lock_sessions().get_mut(key) {
                record.live.pending_steers.push(message.clone());
            }
            service.steering.push(nid, message);
        }
        service.persist(key).await?;
        Ok((suspended, queued))
    }

    pub(super) async fn persist_pending_child_messages(
        &self,
        parent: &SessionKey,
        child: &SessionKey,
    ) -> Result<(), ServiceError> {
        let pending = self.children.pending_messages(parent, child);
        if let Some(record) = self.lock_sessions().get_mut(child) {
            record.live.pending_delegator_messages = pending;
        } else {
            return Err(ServiceError::UnknownSession(child.to_string()));
        }
        self.persist(child).await
    }

    /// Holds a message for `key` while its delegator is suspended (RFC
    /// 8.2.11). Returns how many messages are held now.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when `key` is not known,
    /// [`ServiceError::Delegation`] when the held-message limit is reached, or
    /// a persistence error when the queue cannot be saved.
    pub async fn hold_delegator_message(
        &self,
        key: &SessionKey,
        text: String,
    ) -> Result<usize, ServiceError> {
        let max_held = self.delegation_limits().max_held_messages;
        let (parent, held) = {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            if record.live.delegator_queue.len() >= max_held {
                return Err(ServiceError::Delegation(format!(
                    "DELEGATOR_SUSPENDED: at most {max_held} messages may be queued"
                )));
            }
            record.live.delegator_queue.push(text.clone());
            (
                record.durable.delegation.parent_client.clone(),
                record.live.delegator_queue.len(),
            )
        };
        if let Some(parent) = &parent {
            let _ = self.children.hold(parent, key, text.clone());
        }
        if let Err(error) = self.persist(key).await {
            if let Some(record) = self.lock_sessions().get_mut(key)
                && record
                    .live
                    .delegator_queue
                    .last()
                    .is_some_and(|message| message == &text)
            {
                record.live.delegator_queue.pop();
            }
            if let Some(parent) = &parent {
                self.children.unhold_last(parent, key, &text);
            }
            return Err(error);
        }
        Ok(held)
    }

    /// The sessions the client can see.
    /// The sessions the store can still open.
    ///
    /// A record can outlive its stored session: a delete that removed the
    /// row but not the in-memory record, or a database restored from an older
    /// copy. Such a record lists fine and then fails on the first attach with
    /// a store error naming an id nobody sent, which is a ghost the client
    /// cannot clear. They are pruned here, once, and never listed again.
    pub async fn list_live_sessions(&self) -> Vec<SessionInfo> {
        self.prune_orphaned_sessions().await;
        self.list_sessions()
    }

    /// Drops the records whose stored session is gone.
    ///
    /// A record can outlive its stored session: a delete that removed the row
    /// but not the in-memory record, or a database restored from an older copy.
    /// Such a record lists fine and then fails on the first attach with a store
    /// error naming an id nobody sent, which is a ghost the client cannot
    /// clear. This runs when a client attaches or the host starts, never from a
    /// list refresh.
    pub async fn prune_orphaned_sessions(&self) {
        let records = {
            let sessions = self.lock_sessions();
            sessions
                .iter()
                .map(|(key, record)| (key.clone(), record.id()))
                .collect::<Vec<_>>()
        };
        let mut dead = Vec::new();
        for (key, id) in &records {
            // Only a store that says the session does not exist proves the
            // record is an orphan. Any other failure: a busy database, a
            // decode problem: is a reason to keep the session, not to delete
            // it.
            if let Err(error) = self.store.load(*id).await
                && error.to_string().contains("not found")
            {
                dead.push(key.clone());
            }
        }
        if dead.is_empty() {
            return;
        }
        {
            let mut sessions = self.lock_sessions();
            for key in &dead {
                sessions.remove(key);
            }
        }
        for key in &dead {
            tracing::warn!(session = %key, "dropped a session with no stored state");
            if let Err(error) = self.directory.delete_session(key.as_str()).await {
                tracing::warn!(session = %key, %error, "could not drop the orphaned session row");
            }
        }
    }

    /// Every session the service holds, as the wire describes it.
    pub fn list_sessions(&self) -> Vec<SessionInfo> {
        self.lock_sessions()
            .iter()
            .map(|(key, record)| SessionInfo {
                session: key.clone(),
                title: record.durable.title.clone(),
                title_source: record.durable.title_source,
                provider: record.durable.spec.as_ref().map(|s| s.provider.clone()),
                model: record.durable.spec.as_ref().map(|s| s.model.clone()),
                created_at: Some(record.durable.created_at.to_rfc3339()),
                updated_at: record.live.activity_at_ms.and_then(|milliseconds| {
                    chrono::DateTime::from_timestamp_millis(milliseconds)
                        .map(|moment| moment.to_rfc3339())
                }),
                last_activity_at: record.live.last_interaction_at_ms.and_then(|milliseconds| {
                    chrono::DateTime::from_timestamp_millis(milliseconds)
                        .map(|moment| moment.to_rfc3339())
                }),
                turn_count: Some(record.live.last_turn),
                phase: record.phase(),
                reasoning: record.durable.reasoning.clone(),
                parent: record.durable.delegation.parent_client.clone(),
                archived: record.durable.archived,
            })
            .collect()
    }

    /// Gives the session a new title.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when the session key is not known.
    pub async fn rename(&self, key: &SessionKey, title: &str) -> Result<(), ServiceError> {
        {
            let mut lock = self.lock_sessions();
            let record = lock
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record.durable.title = Some(title.to_owned());
            record.durable.title_source = norte_code_wire::SessionTitleSource::User;
        }
        self.persist(key).await
    }

    /// Forgets the session and its row.
    pub(super) async fn delete(self: &Arc<Self>, key: &SessionKey) -> Result<(), ServiceError> {
        self.delete_session_tree(key).await
    }

    /// The record of a session, with the model and the phase it is in.
    pub(super) fn require_record(
        &self,
        key: &SessionKey,
    ) -> Result<(norte::SessionId, Option<ProviderModelSpec>, ProtocolPhase), ServiceError> {
        self.lock_sessions()
            .get(key)
            .map(|record| (record.id(), record.durable.spec.clone(), record.phase()))
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))
    }

    /// Finds the logical session that currently owns an engine session id.
    ///
    /// Norte Code's session key survives compaction, so plugins that retain an
    /// engine id must resolve it at delivery time instead of assuming that the
    /// engine id is the public session key.
    #[must_use]
    pub fn session_key_for_engine_id(&self, id: norte::SessionId) -> Option<SessionKey> {
        super::session_index::key_in(&self.lock_sessions(), id)
    }

    /// The session a client named, which may be a prefix of its id.
    ///
    /// The footer names a session by the first eight characters of its id, and
    /// that is not enough to ask for it back: `resume 801605a1` answered
    /// "session `801605a1` is not known" while the footer on screen showed
    /// exactly those eight. A name that matches one session resolves to it; one
    /// that matches several is an error naming them, because silently taking
    /// the first would continue the wrong conversation; and one that matches
    /// none stays unknown, so the message people already know is unchanged.
    pub(super) fn resolve_key(&self, key: &SessionKey) -> Result<SessionKey, ServiceError> {
        let sessions = self.lock_sessions();
        if sessions.contains_key(key) {
            return Ok(key.clone());
        }
        let prefix = key.as_str();
        let matches: Vec<&SessionKey> = sessions
            .keys()
            .filter(|candidate| candidate.as_str().starts_with(prefix))
            .collect();
        match matches.as_slice() {
            [only] => Ok((*only).clone()),
            [] => Err(ServiceError::UnknownSession(prefix.to_owned())),
            many => Err(ServiceError::AmbiguousSession {
                prefix: prefix.to_owned(),
                matches: many.iter().map(ToString::to_string).collect(),
            }),
        }
    }

    /// The sessions the service holds.
    pub(super) fn lock_sessions(&self) -> MutexGuard<'_, BTreeMap<SessionKey, SessionRecord>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The children of `parent`: sessions whose `parent_client` is `parent`,
    /// oldest first. Used by `list_agents` and the delegator tools, which
    /// address a child by the id `spawn_agent` returned.
    pub fn children_of(&self, parent: &SessionKey) -> Vec<norte_code_wire::ChildSessionSummary> {
        let sessions = self.lock_sessions();
        let mut children: Vec<_> = sessions
            .iter()
            .filter(|(_, record)| record.durable.delegation.parent_client.as_ref() == Some(parent))
            .map(|(key, record)| norte_code_wire::ChildSessionSummary {
                session_id: key.to_string(),
                agent: record.durable.agent_profile.clone(),
                title: record.durable.title.clone(),
                state: Self::child_state(record),
                ..norte_code_wire::ChildSessionSummary::default()
            })
            .collect();
        children.sort_by_key(|child| child.session_id.clone());
        children
    }

    /// Rebuilds the in-memory child registry from the persisted
    /// `parent_client` links (point 2 of the delegation cleanup).
    ///
    /// The registry is the tools' live view (`spawn_agent` registers there);
    /// the session records are the durable one. After a restart only the
    /// records remain, so the registry is rebuilt from them: a child that
    /// survived the restart is still inspectable, messageable and stoppable
    /// by its parent. The registry is rebuilt, not merged, so a child that
    /// was deleted while down does not reappear.
    pub fn restore_child_registry(&self) {
        let links = {
            let sessions = self.lock_sessions();
            sessions
                .iter()
                // Only a settled child is restored: one whose turn is still
                // running belongs to the process running it, and a second copy
                // here would list it twice and answer for it.
                .filter(|(_, record)| {
                    record.durable.delegation.child_terminal.is_some()
                        || record.phase() == ProtocolPhase::Idle
                })
                .filter_map(|(key, record)| {
                    record
                        .durable
                        .delegation
                        .parent_client
                        .as_ref()
                        .map(|parent| {
                            (
                                parent.clone(),
                                key.clone(),
                                record
                                    .durable
                                    .delegation
                                    .parent_tool_call_id
                                    .clone()
                                    .unwrap_or_default(),
                                record.live.delegator_suspended,
                                record.live.delegator_queue.clone(),
                                record.live.pending_delegator_messages.clone(),
                                matches!(record.phase(), ProtocolPhase::Idle),
                                record.durable.delegation.child_terminal,
                                record.durable.delegation.child_lifetime,
                            )
                        })
                })
                .collect::<Vec<_>>()
        };
        self.children.clear();
        for (parent, child, tool_call_id, suspended, held, pending, finished, terminal, lifetime) in
            links
        {
            let mut entry = super::delegator::Child::new(child, tool_call_id);
            entry.suspended = suspended;
            entry.held = held;
            entry.pending_messages = pending;
            entry.turn_scoped = lifetime == Some(super::subagents::ChildLifetime::Turn);
            entry.state = match terminal {
                Some(ChildTerminalState::Failed) => super::delegator::ChildState::Failed,
                Some(ChildTerminalState::Stopped) => super::delegator::ChildState::Stopped,
                None if finished => super::delegator::ChildState::Idle,
                None => super::delegator::ChildState::Running,
            };
            self.children.register(parent, entry);
        }
    }
}

//! Exporting, importing and forking a session.

mod create;
mod summary;

use chrono::Utc;

use norte_code_wire::{Phase as ProtocolPhase, SessionKey, SessionTitleSource};

use super::SessionRecord;
use super::session_parts::{Accounting, DelegationLinks, DurableSession, EphemeralSession};
use super::session_record::TurnBoundary;
use super::{Service, ServiceError};

impl Service {
    /// Portable transcript bundles cannot retain the fixed operator execution restriction.
    #[must_use]
    pub fn has_fixed_execution_ceiling(&self, key: &SessionKey) -> bool {
        self.sessions.read(key, |r| r.live.fixed_text) == Some(true)
    }
    /// Copies a session into a new one, under a new key.
    #[allow(clippy::too_many_lines)]
    pub(super) async fn fork_session(
        &self,
        from: &SessionKey,
        title: Option<String>,
        from_turn_id: Option<&str>,
        inclusive: bool,
        carry_usage: bool,
    ) -> Result<(SessionKey, Option<String>), ServiceError> {
        if self.has_fixed_execution_ceiling(from) {
            return Err(ServiceError::Delegation(
                "fixed operator sessions cannot be forked".into(),
            ));
        }
        let (
            source,
            spec,
            model_selection,
            mut prompt_revisions,
            binding_content,
            agent_profile,
            agent_binding,
            tool_selection,
            last_turn,
            boundaries,
            source_phase,
            usage,
        ) = {
            self.sessions
                .read(from, |record| {
                    (
                        record.id(),
                        record.durable.spec.clone(),
                        record.durable.model_selection,
                        record.durable.prompt_revisions.clone(),
                        record.durable.binding_content,
                        record.durable.agent_profile.clone(),
                        record.durable.agent_binding.clone(),
                        record.durable.tool_selection.clone(),
                        record.live.last_turn,
                        record.durable.turn_boundaries.clone(),
                        record.phase(),
                        (
                            record.durable.accounting.billed,
                            record.durable.accounting.requests,
                            record.durable.accounting.cost,
                            record.durable.accounting.unpriced,
                            record.durable.accounting.input_tokens,
                            record.durable.accounting.context_used,
                            record.durable.accounting.output_tokens,
                            record.durable.accounting.cache_read_tokens,
                            record.durable.accounting.cache_write_tokens,
                        ),
                    )
                })
                .ok_or_else(|| ServiceError::UnknownSession(from.to_string()))?
        };
        let spec = spec.ok_or_else(|| ServiceError::UnknownSession(from.to_string()))?;
        let requested_turn = match from_turn_id {
            Some(id) => Some(
                self.history_turn_number(from, id)
                    .ok_or_else(|| ServiceError::History("TURN_NOT_FOUND".to_owned()))?,
            ),
            None => boundaries.iter().map(|boundary| boundary.turn).max(),
        };
        let requested_turn = requested_turn.ok_or_else(|| {
            ServiceError::History("TURN_NOT_FOUND: no terminal turn is available".to_owned())
        })?;
        let target = boundaries
            .iter()
            .find(|boundary| boundary.turn == requested_turn)
            .ok_or_else(|| {
                if requested_turn > last_turn && !matches!(source_phase, ProtocolPhase::Idle) {
                    ServiceError::History("TURN_NOT_ACTIVE".to_owned())
                } else {
                    ServiceError::History("TURN_NOT_FOUND".to_owned())
                }
            })?;
        let included_boundary = if inclusive {
            Some(target)
        } else {
            boundaries
                .iter()
                .filter(|boundary| boundary.turn < requested_turn)
                .max_by_key(|boundary| boundary.turn)
        };
        let effective_turn = included_boundary.map_or(0, |boundary| boundary.turn);
        // A historic fork inherits only transitions that were effective on its included turns.
        prompt_revisions.retain(|r| r.after_turn < effective_turn);
        let first_boundary = boundaries.iter().min_by_key(|boundary| boundary.turn);
        let source_session = included_boundary
            .or(first_boundary)
            .map_or(source, |boundary| boundary.session);
        let source_state = self.store.load(source_session).await?;
        let mut source_nodes = if let Some(head) = included_boundary.and_then(|b| b.head) {
            self.store.ancestors(head).await?
        } else if let Some(head) = first_boundary.and_then(|boundary| boundary.head) {
            self.store
                .ancestors(head)
                .await?
                .into_iter()
                .take(1)
                .collect()
        } else {
            Vec::new()
        };
        let new_id = norte::SessionId::new();
        let mut parent = None;
        let mut nodes = Vec::with_capacity(source_nodes.len());
        let mut remapped = Vec::with_capacity(source_nodes.len());
        for old_id in source_nodes.drain(..) {
            let old_node = self.store.node(old_id).await?;
            let node = crate::runtime::Node::message(old_node.message, parent);
            parent = Some(node.id);
            remapped.push((old_id, node.id));
            nodes.push(node);
        }
        let turn_boundaries = boundaries
            .iter()
            .filter(|boundary| boundary.turn <= effective_turn)
            .filter_map(|boundary| {
                let head = boundary.head?;
                let new_head = remapped
                    .iter()
                    .find_map(|(old, new)| (*old == head).then_some(*new))?;
                Some(TurnBoundary {
                    public_id: boundary.public_id.clone(),
                    turn: boundary.turn,
                    session: new_id,
                    head: Some(new_head),
                })
            })
            .collect();
        let imported = self
            .store
            .commit(crate::runtime::Commit {
                session_id: new_id,
                expected_version: None,
                nodes,
                head: parent,
                phase: crate::runtime::Phase::Idle,
                turn: effective_turn,
                metadata: Some(source_state.metadata),
            })
            .await
            .map_err(ServiceError::from)?;
        let key = SessionKey::new(uuid::Uuid::new_v4().to_string());
        let (
            billed,
            requests,
            cost,
            unpriced,
            input_tokens,
            context_used,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        ) = if carry_usage {
            usage
        } else {
            (0, 0, 0.0, 0, 0, 0, 0, 0, 0)
        };
        // Order a fork with durable rule edits at publication, not before the
        // potentially long history copy. Only negative decisions cross branches.
        let source_writer = self.sessions.writer(from).await?;
        let denied_tools = self
            .sessions
            .read(from, |r| r.durable.denied_tools.clone())
            .ok_or_else(|| ServiceError::UnknownSession(from.to_string()))?;
        let record = SessionRecord::new(
            imported.id,
            DurableSession {
                title,
                title_source: SessionTitleSource::User,
                spec: Some(spec),
                model_selection,
                extension_state: norte_code_core::extension_state::ExtensionState::default(),
                input_receipts:
                    norte_code_core::session_stats::input_receipts::InputReceipts::default(),
                supervised_work: norte_code_core::supervised_work::WorkLedger::default(),
                child_messages: norte_code_core::supervised_work::MessageReceipts::default(),
                active_projection: None,
                prompt_revisions,
                agent_profile,
                agent_binding,
                binding_content,
                pending_model: None,
                created_at: Utc::now(),
                reasoning: None,
                pending_reasoning: None,
                pinned_turn_ids: std::collections::HashSet::new(),
                // A fork copies the conversation, so it copies the tool set the
                // conversation was held in: a branch that quietly gained a tool the
                // source did not have would answer the same history differently.
                tool_selection,
                denied_tools,
                allowed_tools: Vec::new(),
                // A fork is a new branch, not a compaction of the source.
                compacted_from: None,
                compaction_baseline: 0,
                turn_boundaries,
                pending_terminal_turn: None,
                pending_public_id: None,
                rewound_history: Vec::new(),
                imported_from: None,
                imported_suspended: false,
                archived: false,
                delegation: DelegationLinks {
                    parent_client: None,
                    parent_tool_call_id: None,
                    child_lifetime: None,
                    child_terminal: None,
                    depth: 0,
                },
                accounting: Accounting {
                    billed,
                    requests,
                    cost,
                    unpriced,
                    input_tokens,
                    output_tokens,
                    cache_read_tokens,
                    cache_write_tokens,
                    context_used,
                },
            },
            EphemeralSession {
                phase: ProtocolPhase::Idle,
                last_turn: effective_turn,
                ..EphemeralSession::default()
            },
        );
        // Inherit restrictions before publishing the branch. Grants and pending consent belong to the source only.
        self.approval_rules
            .load_session(imported.id, &record.durable.denied_tools, &[]);
        self.sessions.register(key.clone(), record)?;
        drop(source_writer);
        self.persist(&key).await?;
        Ok((
            key,
            self.public_turn_id(from, requested_turn)
                .map(|id| id.to_string()),
        ))
    }
}

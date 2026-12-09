//! Exporting, importing and forking a session.

use chrono::Utc;

use norte_code_wire::{Phase as ProtocolPhase, SessionKey, SessionTitleSource};

use crate::provider::ModelSpec as ProviderModelSpec;

use super::session_parts::{Accounting, DelegationLinks, DurableSession, EphemeralSession};
use super::session_record::{SessionRecord, TurnBoundary};
use super::{Service, ServiceError};

impl Service {
    /// Returns the usage counters in the portable RAEP usage shape.
    #[must_use]
    pub fn session_usage_total(
        &self,
        key: &SessionKey,
    ) -> Option<norte_code_wire::usage::UsageTotal> {
        let sessions = self.lock_sessions();
        let record = sessions.get(key)?;
        Some(norte_code_wire::usage::UsageTotal {
            input_tokens: Some(record.durable.accounting.input_tokens),
            output_tokens: Some(record.durable.accounting.output_tokens),
            cached_tokens: Some(
                record
                    .durable
                    .accounting
                    .cache_read_tokens
                    .saturating_add(record.durable.accounting.cache_write_tokens),
            ),
            reasoning_tokens: None,
            tool_calls: None,
            duration_ms: None,
            cost: Some(norte_code_wire::usage::UsageCost {
                amount: record.durable.accounting.cost.max(0.0),
                currency: "USD".to_owned(),
            }),
            extra: norte_code_wire::usage::UsageExtra {
                requests: Some(record.durable.accounting.requests),
                unpriced_requests: Some(record.durable.accounting.unpriced),
            },
        })
    }

    /// Returns importer provenance stored with a portable session.
    #[must_use]
    pub fn session_imported_from(&self, key: &SessionKey) -> Option<norte_code_wire::ImportedFrom> {
        self.lock_sessions()
            .get(key)
            .and_then(|record| record.durable.imported_from.clone())
    }

    /// Whether a portable session is waiting for its first controller attach.
    #[must_use]
    pub fn session_imported_suspended(&self, key: &SessionKey) -> bool {
        self.lock_sessions()
            .get(key)
            .is_some_and(|record| record.durable.imported_suspended)
    }

    /// Activates an imported session when its first controller attaches.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is unknown or its directory record
    /// cannot be updated.
    /// Returns whether the imported session was activated.
    ///
    /// # Errors
    /// Returns an error when the session is unknown.
    pub async fn activate_imported_session(&self, key: &SessionKey) -> Result<bool, ServiceError> {
        let was_suspended = {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            let was_suspended = record.durable.imported_suspended;
            record.durable.imported_suspended = false;
            was_suspended
        };
        if was_suspended {
            self.persist(key).await?;
        }
        Ok(was_suspended)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) async fn create_session_with_settings(
        &self,
        title: Option<String>,
        system_prompt: &str,
        stored_spec: Option<ProviderModelSpec>,
        tool_selection: super::ToolSelection,
        agent_profile: Option<String>,
    ) -> Result<SessionKey, ServiceError> {
        // A session can outlive the rest of the engine: it is nothing but a
        // row and a system message. With no model there is no engine to build
        // one with, so the session is committed directly and carries no
        // history until a model is chosen.
        let session = if let Some(spec) = &stored_spec {
            let engine = self.engine(spec, None)?;
            let session = engine.create().await?;
            engine
                .append_history(
                    session.id,
                    vec![norte::Message::system(system_prompt.to_owned())],
                )
                .await?;
            session
        } else {
            let session = crate::runtime::Session::new();
            self.store
                .commit(crate::runtime::Commit {
                    session_id: session.id,
                    expected_version: None,
                    nodes: Vec::new(),
                    head: None,
                    phase: crate::runtime::Phase::Idle,
                    turn: 0,
                    metadata: None,
                })
                .await?
        };
        let key = SessionKey::new(uuid::Uuid::new_v4().to_string());
        let owner = agent_profile.unwrap_or_else(|| self.config().id.clone());
        let record = SessionRecord {
            durable: DurableSession {
                id: session.id,
                title,
                title_source: SessionTitleSource::User,
                spec: stored_spec,
                agent_profile: Some(owner),
                pending_model: None,
                created_at: Utc::now(),
                reasoning: None,
                pending_reasoning: None,
                pinned_turn_ids: std::collections::HashSet::new(),
                // Frozen here, at the one moment the prefix is not yet cached:
                // the tool declarations are part of it, so the set a session
                // starts with is the set it keeps.
                tool_selection,
                denied_tools: Vec::new(),
                allowed_tools: Vec::new(),
                compacted_from: None,
                compaction_baseline: 0,
                turn_boundaries: Vec::new(),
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
                accounting: Accounting::default(),
            },
            live: EphemeralSession {
                phase: ProtocolPhase::Idle,
                ..EphemeralSession::default()
            },
        };
        self.lock_sessions().insert(key.clone(), record);
        self.persist(&key).await?;
        Ok(key)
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
        let (
            source,
            spec,
            agent_profile,
            tool_selection,
            last_turn,
            boundaries,
            source_phase,
            usage,
        ) = {
            let sessions = self.lock_sessions();
            let record = sessions
                .get(from)
                .ok_or_else(|| ServiceError::UnknownSession(from.to_string()))?;
            (
                record.id(),
                record.durable.spec.clone(),
                record.durable.agent_profile.clone(),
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
        };
        let spec = spec.ok_or_else(|| ServiceError::UnknownSession(from.to_string()))?;
        let requested_turn = match from_turn_id {
            Some(id) => Some(
                id.strip_prefix("turn_")
                    .unwrap_or(id)
                    .parse::<u64>()
                    .map_err(|_| ServiceError::History("TURN_NOT_FOUND".to_owned()))?,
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
        let record = SessionRecord {
            durable: DurableSession {
                id: imported.id,
                title,
                title_source: SessionTitleSource::User,
                spec: Some(spec),
                agent_profile,
                pending_model: None,
                created_at: Utc::now(),
                reasoning: None,
                pending_reasoning: None,
                pinned_turn_ids: std::collections::HashSet::new(),
                // A fork copies the conversation, so it copies the tool set the
                // conversation was held in: a branch that quietly gained a tool the
                // source did not have would answer the same history differently.
                tool_selection,
                denied_tools: Vec::new(),
                allowed_tools: Vec::new(),
                // A fork is a new branch, not a compaction of the source.
                compacted_from: None,
                compaction_baseline: 0,
                turn_boundaries,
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
            live: EphemeralSession {
                phase: ProtocolPhase::Idle,
                last_turn: effective_turn,
                ..EphemeralSession::default()
            },
        };
        self.lock_sessions().insert(key.clone(), record);
        self.persist(&key).await?;
        self.plans
            .copy_session(source, imported.id)
            .await
            .map_err(ServiceError::Plan)?;
        Ok((key, Some(format!("turn_{requested_turn}"))))
    }
}

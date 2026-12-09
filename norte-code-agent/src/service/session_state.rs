//! The reads and writes of one session's state.

use std::sync::PoisonError;

use norte_code_wire::{
    ContextUsage, Phase as ProtocolPhase, Reasoning, ReasoningScope, SessionKey,
};

use super::EventStream;
use super::session_record::TurnBoundary;
use crate::provider::ModelSpec;

#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    /// The `provider/model` reference a session is on, if it is known.
    ///
    /// A client needs it to change one half of the reference while keeping the
    /// other: `/provider` swaps the provider and keeps the model, and it cannot
    /// read that from anywhere of its own while a turn is running.
    #[must_use]
    pub fn session_model(&self, session: &SessionKey) -> Option<String> {
        self.lock_sessions()
            .get(session)
            .and_then(|record| record.durable.spec.as_ref().map(ModelSpec::label))
    }
    /// The model a session is on right now, with its capabilities.
    ///
    /// The whole spec and not just its label: `/debug` reports what the model in
    /// play can do, and after a `/model` those are the new model's capabilities,
    /// not the ones the process started with.
    #[must_use]
    pub fn session_spec(&self, session: &SessionKey) -> Option<ModelSpec> {
        self.lock_sessions()
            .get(session)
            .and_then(|record| record.durable.spec.clone())
    }
    /// The turn currently running for a session, if one has started.
    #[must_use]
    pub fn session_active_turn_id(&self, session: &SessionKey) -> Option<u64> {
        self.active_turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .copied()
    }
    /// The phase the session is in, as the host reports it.
    #[must_use]
    pub fn session_phase(&self, session: &SessionKey) -> norte_code_wire::Phase {
        self.lock_sessions().get(session).map_or(
            norte_code_wire::Phase::Idle,
            super::session_record::SessionRecord::phase,
        )
    }
    /// How much of its model's context a session is using.
    ///
    /// The used part is what the last request carried: the whole
    /// conversation goes again every time: and the window is what the
    /// catalogue says the model holds. A session that has made no request yet
    /// has used nothing.
    #[must_use]
    pub fn session_context(&self, session: &SessionKey) -> ContextUsage {
        self.lock_sessions()
            .get(session)
            .map_or_else(ContextUsage::default, |record| ContextUsage {
                used: record.durable.accounting.context_used,
                window: match &record.durable.spec {
                    Some(s) => s.capabilities.max_context,
                    None => None,
                },
            })
    }
    /// The reasoning override a session carries, if it has one.
    ///
    /// `None` is not "no reasoning": it means the session set none, so the
    /// answer is the config's default as the model resolves it: a different
    /// thing, because a model that cannot reason turns `auto` into `off`.
    #[must_use]
    pub fn session_reasoning(&self, session: &SessionKey) -> Option<Reasoning> {
        self.lock_sessions()
            .get(session)
            .and_then(|record| record.durable.reasoning.clone())
    }
    /// The agent profile selected when the session was created, when known.
    ///
    /// Every service loads the same session table, so callers asking about a
    /// session get the same answer regardless of which service answers.
    pub fn stored_agent_profile(&self, session: &SessionKey) -> Option<Option<String>> {
        self.lock_sessions()
            .get(session)
            .map(|record| record.durable.agent_profile.clone())
    }
    /// The title a session has, if one was set.
    ///
    /// `None` means the session is still known by its key alone. The renderer
    /// reads this so the footer can show the title instead of the key.
    #[must_use]
    pub fn session_title(&self, session: &SessionKey) -> Option<String> {
        self.lock_sessions()
            .get(session)
            .and_then(|record| record.durable.title.clone())
    }
    /// Whether the session has a background job still running.
    ///
    /// The CLI asks before deciding what `Ctrl-C` means: it ends a job when
    /// there is one and does nothing otherwise. A plain `bool` rather than a
    /// borrow, so the answer does not hold the sessions lock across a redraw.
    #[must_use]
    pub fn has_running_jobs(&self, session: &SessionKey) -> bool {
        self.lock_sessions()
            .get(session)
            .is_some_and(|record| self.jobs.any_running(record.id()))
    }

    /// Consumes the pending overrides this turn started with, without removing
    /// entries a concurrent `SetReasoning` or `Steer` appended after the turn
    /// read them.
    pub(super) fn clear_pending(
        &self,
        key: &SessionKey,
        pending_reasoning: Option<&Reasoning>,
        pending_steers: &[Steered],
    ) {
        let mut sessions = self.lock_sessions();
        let Some(record) = sessions.get_mut(key) else {
            return;
        };
        if let Some(pending) = pending_reasoning
            && record.durable.pending_reasoning.as_ref() == Some(pending)
        {
            record.durable.pending_reasoning = None;
        }
        if !pending_steers.is_empty() && record.live.pending_steers.starts_with(pending_steers) {
            record.live.pending_steers.drain(..pending_steers.len());
        }
    }

    /// Drops the durable copy of the steering messages the engine applied.
    ///
    /// The messages are named, so the copy that goes is the one that was
    /// applied and not a message that arrived after it.
    pub(super) async fn clear_applied_steers(&self, key: &SessionKey, applied: &[Steered]) {
        if applied.is_empty() {
            return;
        }
        {
            let mut sessions = self.lock_sessions();
            let Some(record) = sessions.get_mut(key) else {
                return;
            };
            record.live.pending_steers.retain(|steered| {
                !applied
                    .iter()
                    .any(|done| done.id == steered.id && done.text == steered.text)
            });
        }
        if let Err(error) = self.persist(key).await {
            tracing::warn!(%error, "could not store the applied steering messages");
        }
    }

    /// The usage counters of a session.
    pub(super) fn stats(&self, key: &SessionKey, turn: u64) -> Stats {
        self.lock_sessions().get(key).map_or(
            Stats {
                turn,
                billed: 0,
                requests: 0,
                cost: 0.0,
                unpriced: 0,
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                context_used: 0,
                pending: std::collections::VecDeque::new(),
            },
            |record| Stats {
                turn,
                billed: record.durable.accounting.billed,
                requests: record.durable.accounting.requests,
                cost: record.durable.accounting.cost,
                unpriced: record.durable.accounting.unpriced,
                input_tokens: record.durable.accounting.input_tokens,
                output_tokens: record.durable.accounting.output_tokens,
                cache_read_tokens: record.durable.accounting.cache_read_tokens,
                cache_write_tokens: record.durable.accounting.cache_write_tokens,
                context_used: record.durable.accounting.context_used,
                pending: std::collections::VecDeque::new(),
            },
        )
    }

    /// Writes the usage counters back.
    pub(super) async fn store_stats(&self, key: &SessionKey, stats: &Stats) {
        if let Some(record) = self.lock_sessions().get_mut(key) {
            record.durable.accounting.billed = stats.billed;
            record.durable.accounting.requests = stats.requests;
            record.durable.accounting.cost = stats.cost;
            record.durable.accounting.unpriced = stats.unpriced;
            record.durable.accounting.input_tokens = stats.input_tokens;
            record.durable.accounting.output_tokens = stats.output_tokens;
            // The cache counters are the session's, like the token totals, and
            // live in the same record. They were the two the record never took
            // back, so a resumed session reported a cache share over only the
            // requests it had made since the restart: the footer showed 2.5%
            // for a session whose prompts had almost all been served cached.
            record.durable.accounting.cache_read_tokens = stats.cache_read_tokens;
            record.durable.accounting.cache_write_tokens = stats.cache_write_tokens;
            // The context is what the last request carried, not what the
            // session spent: a long conversation is sent whole every time.
            record.durable.accounting.context_used = stats.context_used;
        }
        if let Err(error) = self.persist(key).await {
            tracing::warn!(session = %key, %error, "could not persist session counters");
        }
    }

    /// Persists the graph head reached by a terminal turn.
    pub(super) async fn record_turn_boundary(
        &self,
        key: &SessionKey,
        turn: u64,
    ) -> Result<(), ServiceError> {
        let session_id = self
            .lock_sessions()
            .get(key)
            .map(super::session_record::SessionRecord::id)
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let session = self.store.load(session_id).await?;
        {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record
                .durable
                .turn_boundaries
                .retain(|boundary| boundary.turn != turn);
            record.durable.turn_boundaries.push(TurnBoundary {
                turn,
                session: session_id,
                head: session.head,
            });
            record
                .durable
                .turn_boundaries
                .sort_by_key(|boundary| boundary.turn);
            record.live.last_turn = record.live.last_turn.max(turn);
            let now = chrono::Utc::now().timestamp_millis();
            record.live.activity_at_ms = Some(now);
            record.live.last_interaction_at_ms = Some(now);
        }
        self.persist(key).await
    }

    /// Closes `turn` if it is still the session's active one, settling the phase
    /// to `Idle` in the same critical section.
    ///
    /// Returns false when a later turn already owns the session, in which case
    /// nothing is changed: the phase belongs to that turn now.
    pub(super) async fn close_turn_if_current(&self, key: &SessionKey, turn: u64) -> bool {
        let settled = {
            let mut active_turns = self
                .active_turns
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if active_turns.get(key) != Some(&turn) {
                return false;
            }
            active_turns.remove(key);
            match self.lock_sessions().get_mut(key) {
                Some(record) => {
                    record.live.phase = ProtocolPhase::Idle;
                    true
                }
                None => false,
            }
        };
        if !settled {
            return false;
        }
        if let Err(error) = self.persist(key).await {
            tracing::warn!(session = %key, %error, "could not persist session phase");
        }
        self.emit_session_phase(key, ProtocolPhase::Idle);
        true
    }

    /// Records the phase the session is in.
    ///
    /// The phase is the session's observable state and it changes only through
    /// this method: a writer that set the field directly would leave the
    /// persisted copy and the phase event out of step with what it changed.
    pub(super) async fn set_phase(&self, key: &SessionKey, phase: ProtocolPhase) {
        let changed = {
            let mut sessions = self.lock_sessions();
            sessions.get_mut(key).and_then(|record| {
                (record.phase() != phase).then(|| {
                    record.live.phase = phase;
                    record.durable.delegation.parent_client.clone()
                })
            })
        };
        if let Err(error) = self.persist(key).await {
            tracing::warn!(session = %key, %error, "could not persist session phase");
        }
        if changed.is_some() {
            // The session's own phase goes to its own stream, with the turn it
            // belongs to, so a late frame is not painted over a later turn.
            self.emit_session_phase(key, phase);
        }
        if let Some(Some(parent)) = changed {
            // And a child's phase is also its parent's business: the parent
            // rail lists its children, and a phase it only learns when it
            // polls is a child shown idle while it works.
            self.emit_child_phase(&parent, key, phase);
        }
    }

    /// Announces a session's own phase, with the turn it belongs to.
    ///
    /// A child is a session too: when the person opens one in the interface,
    /// its own phase is as relevant as its parent's view of it.
    pub(super) fn emit_session_phase(&self, key: &SessionKey, phase: ProtocolPhase) {
        let turn = self.active_turn(key);
        self.emit_delegation(ServerEvent::new(
            0,
            Some(key.clone()),
            ServerEventKind::SessionPhaseChanged(norte_code_wire::events::SessionPhaseChanged {
                turn,
                phase,
            }),
        ));
    }

    /// Reports one child's phase to the delegation stream.
    fn emit_child_phase(&self, parent: &SessionKey, child: &SessionKey, phase: ProtocolPhase) {
        let registered = self.children.get(parent, child);
        let state = registered.as_ref().map_or_else(
            || super::subagents::child_state_label(phase),
            |child| super::subagents::registered_child_state(child, Some(phase)),
        );
        self.emit_delegation(ServerEvent::new(
            0,
            Some(parent.clone()),
            ServerEventKind::ChildSessionUpdated(norte_code_wire::ChildSessionUpdated {
                child_session_id: child.as_str().to_owned(),
                state,
                phase: Some(phase),
                reason: norte_code_wire::ChildStateReason::PhaseChanged,
                result: None,
                output_schema_valid: None,
            }),
        ));
    }

    /// Sets the reasoning override of the session or of its next turn.
    pub(super) async fn set_reasoning(
        &self,
        _request_id: u64,
        key: SessionKey,
        scope: ReasoningScope,
        reasoning: Reasoning,
    ) -> Result<EventStream, ServiceError> {
        let (_, spec, _) = self.require_record(&key)?;
        let spec = spec.ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        // Validate at the point the setting is chosen, not on the next turn:
        // an effort the selected model does not declare is never downgraded.
        super::resolve_reasoning(
            Some(&reasoning),
            &self.config().reasoning.default,
            &spec.capabilities.reasoning,
        )?;
        {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(&key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            match scope {
                ReasoningScope::Session => record.durable.reasoning = Some(reasoning),
                ReasoningScope::Message => record.durable.pending_reasoning = Some(reasoning),
            }
        }
        self.persist(&key).await?;
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

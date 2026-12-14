//! A turn's directory intent is written before running its engine. The completion
//! replaces that intent and its graph boundary in one directory row write.
use super::turn::input::ReservedInput;
use super::{
    Service, ServiceError, StoredSession, mapping::to_phase, session_record::TurnBoundary,
};
use norte_code_core::session_stats::PublicTurnId;
use norte_code_wire::{Phase, SessionKey};
use std::num::NonZeroU64;
use uuid::Uuid;

pub(super) enum TerminalIntent {
    Local(Option<PublicTurnId>),
    Submitted(Box<ReservedInput>),
}

impl From<Option<PublicTurnId>> for TerminalIntent {
    fn from(name: Option<PublicTurnId>) -> Self {
        Self::Local(name)
    }
}

impl Service {
    // Take snapshots only after acquiring the directory's per-session writer.
    pub(super) fn terminal_snapshot(
        &self,
        key: &SessionKey,
    ) -> Result<StoredSession, ServiceError> {
        self.sessions
            .read(key, |record| {
                Self::stored_session(record, key, self.workspace_root.display().to_string())
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))
    }

    /// The admission owner persists this before exposing `TurnStarted` or letting
    /// the model perform work. No graph activity is required to recover an empty turn.
    pub(super) async fn begin_terminal_turn(
        &self,
        key: &SessionKey,
        turn: u64,
        intent: impl Into<TerminalIntent>,
    ) -> Result<Option<Uuid>, ServiceError> {
        let writer = self.sessions.writer(key).await?;
        let mut stored = self.terminal_snapshot(key)?;
        let stats = stored
            .stats
            .as_mut()
            .ok_or_else(|| ServiceError::History("missing session bookkeeping".into()))?;
        if stats.pending_terminal_turn.is_some() {
            return Err(ServiceError::History(
                "previous turn still requires recovery".into(),
            ));
        }
        let (requested, execution) = match intent.into() {
            TerminalIntent::Local(name) => (name, None),
            TerminalIntent::Submitted(input) => {
                let ordinal = NonZeroU64::new(turn).ok_or(ServiceError::TurnGateClosed)?;
                let (token, retain) = input.validate(self, key)?;
                let id = stats
                    .input_receipts
                    .accept(token, ordinal)
                    .map_err(|_| ServiceError::TurnGateClosed)?;
                stats.archived = false;
                let now = chrono::Utc::now().timestamp_millis();
                stats.last_interaction_at_ms = stats.last_interaction_at_ms.max(Some(now));
                (None, Some((id, retain)))
            }
        };
        let name = super::turn_names::select_public_id(
            &stats.turn_boundaries,
            &stats.rewound_history,
            turn,
            requested,
        )?;
        stats.pending_public_id = Some(name.clone());
        stats.pending_terminal_turn = Some(turn);
        self.directory.save_session(&stored).await?;
        let saved = stored.stats.ok_or(ServiceError::TurnGateClosed)?;
        self.sessions.require_mut(key, |r| {
            if execution.is_some() {
                r.durable.input_receipts = saved.input_receipts;
                r.durable.archived = saved.archived;
                // An attach can touch the live record while its writer waits.
                r.live.last_interaction_at_ms = r
                    .live
                    .last_interaction_at_ms
                    .max(saved.last_interaction_at_ms);
            }
            r.durable.pending_terminal_turn = Some(turn);
            r.durable.pending_public_id = Some(name);
        })?;
        drop(writer);
        Ok(execution.map(|(id, retain)| {
            retain(id);
            id
        }))
    }

    /// Called under exclusive admission or at startup. Do not run the model or
    /// replay effects. The engine graph, not a guessed successful result, determines
    /// the recovered head and phase. A failed repair leaves the intent in place.
    pub(super) async fn recover_pending_terminal(
        &self,
        key: &SessionKey,
    ) -> Result<bool, ServiceError> {
        let Some((id, turn)) = self
            .sessions
            .read(key, |r| {
                r.durable.pending_terminal_turn.map(|turn| (r.id(), turn))
            })
            .flatten()
        else {
            return Ok(false);
        };
        let mut session = self.store.load(id).await?;
        if session.phase == crate::runtime::Phase::Running {
            self.settle_streaming_to_idle(id).await;
            session = self.store.load(id).await?;
            if session.phase == crate::runtime::Phase::Running {
                return Err(ServiceError::History(
                    "cannot reconcile interrupted running turn".into(),
                ));
            }
        }
        self.save_terminal_boundary(key, turn, to_phase(session.phase))
            .await?;
        Ok(true)
    }

    /// Required for publication. Keep the journal intent and the observable
    /// boundary unchanged if either graph lookup or the directory write fails.
    pub(super) async fn save_terminal_boundary(
        &self,
        key: &SessionKey,
        turn: u64,
        phase: Phase,
    ) -> Result<(), ServiceError> {
        let _writer = self.sessions.writer(key).await?;
        let mut stored = self.terminal_snapshot(key)?;
        let stats = stored
            .stats
            .as_mut()
            .ok_or_else(|| ServiceError::History("missing session bookkeeping".into()))?;
        if stats.pending_terminal_turn != Some(turn) {
            return Err(ServiceError::History(
                "terminal publication does not own the pending turn".into(),
            ));
        }
        let mut graph = self.store.load(stored.norte).await?;
        if graph.phase == crate::runtime::Phase::Running && phase == Phase::Idle {
            self.settle_streaming_to_idle(stored.norte).await;
            graph = self.store.load(stored.norte).await?;
        }
        if graph.phase == crate::runtime::Phase::Running || to_phase(graph.phase) != phase {
            return Err(ServiceError::History(
                "terminal graph phase is not settled".into(),
            ));
        }
        let boundary = TurnBoundary {
            public_id: stats.pending_public_id.take(),
            turn,
            session: stored.norte,
            head: graph.head,
        };
        insert_boundary(&mut stats.turn_boundaries, boundary.clone());
        stats.pending_terminal_turn = None;
        stats.last_turn = stats.last_turn.max(turn);
        let now = chrono::Utc::now().timestamp_millis();
        stats.activity_at_ms = Some(now);
        stats.last_interaction_at_ms = Some(now);
        stored.phase = phase;
        self.directory.save_session(&stored).await?;
        let changed = self.sessions.require_mut(key, |r| {
            insert_boundary(&mut r.durable.turn_boundaries, boundary);
            r.durable.pending_terminal_turn = None;
            r.durable.pending_public_id = None;
            r.live.last_turn = r.live.last_turn.max(turn);
            r.live.activity_at_ms = Some(now);
            r.live.last_interaction_at_ms = Some(now);
            let changed = (r.phase() != phase).then(|| r.durable.delegation.parent_client.clone());
            r.live.phase = phase;
            changed
        })?;
        self.notify_phase_change(
            key,
            phase,
            super::session_state::PhaseChange {
                own: changed.is_some(),
                parent: changed.flatten(),
            },
        );
        Ok(())
    }
}

fn insert_boundary(boundaries: &mut Vec<TurnBoundary>, boundary: TurnBoundary) {
    let position = boundaries.partition_point(|entry| entry.turn < boundary.turn);
    if let Some(previous) = boundaries
        .get_mut(position)
        .filter(|entry| entry.turn == boundary.turn)
    {
        *previous = boundary;
    } else {
        boundaries.insert(position, boundary);
    }
}

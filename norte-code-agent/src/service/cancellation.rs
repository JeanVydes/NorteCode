//! One of the service's domains, as `impl Service` blocks.
//!
//! The parent's imports are in scope through `super`, so the domain
//! names types the same way the service does.

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    /// Cancels the turn for `session`, if one is running. Returns whether a
    /// token was found and signalled.
    ///
    pub fn cancel_turn(&self, session: &SessionKey) -> bool {
        self.turns.cancel(session).is_some()
    }
    /// Cancels a turn and closes it if the engine does not.
    pub fn cancel_turn_and_watch(self: &Arc<Self>, session: &SessionKey) -> bool {
        let Some(cancelled) = self.turns.cancel(session) else {
            return false;
        };
        self.watch_cancellation(session, cancelled);
        true
    }

    /// Cancels only the named execution; a late protocol request cannot stop its successor.
    pub fn cancel_active_turn(self: &Arc<Self>, session: &SessionKey, turn: u64) -> bool {
        let Some(cancelled) = self.turns.cancel_active(session, turn) else {
            return false;
        };
        self.watch_cancellation(session, cancelled);
        true
    }

    /// Whether a turn owns admission, including preflight and terminal publication.
    #[must_use]
    pub fn turn_busy(&self, session: &SessionKey) -> bool {
        self.turns.busy(session)
    }

    /// Waits for an admission opportunity without reserving it. Queue consumers still
    /// submit through normal admission; shutdown wakes waiters with a closed gate.
    ///
    /// # Errors
    /// Returns the closed-gate error if the runtime or session is retiring.
    pub async fn wait_turn_slot(&self, session: &SessionKey) -> Result<(), ServiceError> {
        self.turns.wait_slot(session).await
    }

    /// Stops admission, signals all turns, and drains admitted work before returning.
    pub async fn shutdown_turns(&self) {
        self.turns.shutdown().await;
    }

    fn watch_cancellation(
        self: &Arc<Self>,
        session: &SessionKey,
        cancelled: turn_coordinator::Cancelled,
    ) {
        let service = Arc::downgrade(self);
        let key = session.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(CANCEL_CLOSE_GRACE)).await;
            if let Some(service) = service.upgrade()
                && let Some((turn, publication)) = cancelled.claim()
            {
                service.publish_cancelled(&key, turn, publication).await;
            }
        });
    }

    async fn publish_cancelled(
        &self,
        key: &SessionKey,
        turn: u64,
        _publication: turn_coordinator::Publication,
    ) {
        self.set_phase(key, norte_code_wire::Phase::Idle).await;
        self.emit_delegation(ServerEvent::new(
            0,
            Some(key.clone()),
            ServerEventKind::TurnStopped(norte_code_wire::TurnStopped {
                turn: Some(turn),
                reason: norte_code_wire::TURN_CANCELLED_REASON.to_owned(),
            }),
        ));
        self.emit_delegation(ServerEvent::new(
            0,
            Some(key.clone()),
            ServerEventKind::TurnFinished(norte_code_wire::TurnFinished {
                turn,
                phase: norte_code_wire::Phase::Idle,
                committed: false,
                output_schema_valid: None,
            }),
        ));
    }
    pub(crate) fn active_turn(&self, key: &SessionKey) -> Option<u64> {
        self.turns.active(key)
    }
}

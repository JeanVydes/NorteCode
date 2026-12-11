//! Terminal publication owns the single transition from execution to a client-visible result.
use super::context::TurnContext;
use crate::service::{Service, mapping::emit, turn_coordinator::Publication};
use norte_code_wire::{ErrorCode, ServerEvent, ServerEventKind, SessionKey, TurnFinished};
use tokio::sync::mpsc;

/// Only a checkpointed execution may turn a decision into a public terminal.
pub(super) struct Completion {
    pub(super) committed: bool,
    pub(super) policy_stop: Option<String>,
    error: Option<ErrorCode>,
}

impl From<Result<bool, ErrorCode>> for Completion {
    fn from(result: Result<bool, ErrorCode>) -> Self {
        Self {
            committed: result.unwrap_or(false),
            policy_stop: None,
            error: result.err(),
        }
    }
}

impl Completion {
    pub(super) fn after_inference(committed: bool, policy_stop: Option<String>) -> Self {
        Self {
            committed,
            policy_stop,
            error: None,
        }
    }
}

/// Keep an input or provider failure's public category on the terminal fallback.
pub(super) fn runner_error_code(error: &crate::service::ServiceError) -> ErrorCode {
    match error {
        crate::service::ServiceError::Norte(error) => crate::service::mapping::error_code(error),
        _ => ErrorCode::Internal,
    }
}

impl Service {
    pub(super) async fn finish_turn(
        &self,
        ctx: &mut TurnContext<'_>,
        phase: norte_code_wire::Phase,
        result: impl Into<Completion>,
    ) -> bool {
        let result = result.into();
        let Some(publication) = self.turns.publish(ctx.key, ctx.stats.turn) else {
            return false;
        };
        // Accounting is auxiliary: even a detached reader must not skip the
        // durable terminal write. The response graph was committed by the engine.
        let _ = self.settle(ctx).await;
        self.update_turn_counters(ctx.key, ctx.stats);
        self.publish_terminal(
            ctx.request_id,
            ctx.key,
            ctx.tx,
            publication,
            TurnFinished {
                cancelled: false,
                turn: ctx.stats.turn,
                phase,
                committed: result.committed,
                error: result.error,
                policy_stop: result.policy_stop,
                output_schema_valid: ctx.output_schema_valid,
            },
        )
        .await
    }

    /// The publication token is held through the write and the send, so a late
    /// cancellation cannot replace the result and a fallback cannot send a duplicate.
    pub(super) async fn publish_terminal(
        &self,
        request: u64,
        key: &SessionKey,
        tx: &mpsc::Sender<ServerEvent>,
        publication: Publication,
        terminal: TurnFinished,
    ) -> bool {
        let (failure, event) = self
            .checkpoint_report(request, key, &publication, terminal)
            .await;
        if let Some(error) = failure {
            let _ = emit(tx, error).await;
            let _ = emit(tx, event).await;
            return false;
        }
        publication.after_release(tx, event).await
    }
    pub(super) async fn checkpoint_report(
        &self,
        request: u64,
        key: &SessionKey,
        publication: &Publication,
        mut terminal: TurnFinished,
    ) -> (Option<ServerEvent>, ServerEvent) {
        terminal.cancelled = publication.cancelled;
        if terminal.cancelled {
            terminal.error = None;
            terminal.policy_stop = None;
        }
        match self
            .save_terminal_boundary(key, terminal.turn, terminal.phase)
            .await
        {
            Ok(()) => (
                None,
                ServerEvent::new(
                    request,
                    Some(key.clone()),
                    ServerEventKind::TurnFinished(terminal),
                ),
            ),
            Err(error) => {
                tracing::error!(session = %key, turn = terminal.turn, %error, "terminal checkpoint failed");
                let reason = "Turn checkpoint failed. Output may already exist; do not resend the prompt. Restore storage and reopen the service to reconcile history.";
                (
                    Some(ServerEvent::error(
                        request,
                        Some(key.clone()),
                        ErrorCode::Internal,
                        reason.to_owned(),
                    )),
                    ServerEvent::new(
                        request,
                        Some(key.clone()),
                        ServerEventKind::TurnStopped(norte_code_wire::events::TurnStopped {
                            turn: Some(terminal.turn),
                            reason: reason.to_owned(),
                        }),
                    ),
                )
            }
        }
    }
}

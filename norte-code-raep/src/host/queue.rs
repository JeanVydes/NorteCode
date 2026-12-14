//! Queued turn reservation and execution.

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

use super::NorteCodeRaepHost;
use super::turn_book::{DispatchLease, DispatchStage};
use norte_code_wire::ClientRequest;

pub(super) struct QueuedDispatch(QueuedTurn, Arc<DispatchLease>);

pub(super) enum InterruptTarget {
    Dispatch(raep_types::TurnId),
    Execution(u64),
}

impl NorteCodeRaepHost {
    pub(super) async fn interrupt_predecessor(
        &self,
        session: &SessionKey,
        interrupt_target: Option<InterruptTarget>,
    ) {
        let service = &self.runtime.service;
        match interrupt_target {
            Some(InterruptTarget::Execution(turn)) => {
                service.cancel_active_turn(session, turn);
            }
            Some(InterruptTarget::Dispatch(id)) => {
                let state = self.state.lock().await;
                if !state.turns.defer_cancel(session.as_str(), &id)
                    && let Some(turn) = service.session_active_turn_id(session)
                    && service.public_turn_id(session, turn).as_ref() == Some(&id)
                {
                    service.cancel_active_turn(session, turn);
                }
            }
            None => {}
        }
    }

    /// Even a local execution has a coordinator slot. Its terminal event need not
    /// travel through RAEP, so a queued input also waits on that slot directly.
    pub(super) async fn wake_queued(&self, session: &str) {
        let state = self.state.lock().await;
        if state.turns.queue_len(session) == 0 {
            return;
        }
        let Ok(wake) = state.queue_wakes.claim(session.to_owned()) else {
            return;
        };
        drop(state);
        let host = self.clone();
        let session = SessionKey::new(session);
        self.spawn_http_turn(async move {
            loop {
                let waiting = host.state.lock().await.turns.waiter(session.as_str());
                if let Some(mut waiting) = waiting {
                    let _ = waiting
                        .wait_for(|stage| *stage == DispatchStage::Started)
                        .await;
                    continue;
                }
                // A missing session is handled by submit below, which publishes a
                // failure for the exact queued input rather than abandoning it.
                let _ = host.runtime.service.wait_turn_slot(&session).await;
                host.runtime
                    .service
                    .wait_autonomous_publication(&session)
                    .await;
                let mut state = host.state.lock().await;
                if let Some(mut terminal) = state.turns.pending_publication(session.as_str()) {
                    drop(state);
                    let _ = terminal.changed().await;
                    continue;
                }
                if state.turns.reserved(session.as_str()).is_some() {
                    continue;
                }
                let Some(next) = Self::reserve_next(&mut state.turns, session.as_str()) else {
                    // Drop the claim while holding the queue lock: a concurrent
                    // enqueue must either observe this wake or start a successor.
                    drop(wake);
                    return;
                };
                drop(state);
                if let Err(error) = host.start_queued_turn(session.as_str(), next).await {
                    tracing::warn!(%error, session = %session, "queued turn stream failed");
                }
            }
        });
    }

    fn reserve_next(
        turns: &mut super::turn_book::TurnBook,
        session_id: &str,
    ) -> Option<QueuedDispatch> {
        if turns.reserved(session_id).is_some() {
            return None;
        }
        let next = turns.dequeue(session_id)?;
        let lease = turns.reserve(session_id, next.turn_id.clone())?;
        Some(QueuedDispatch(next, lease))
    }
    pub(super) async fn start_queued_turn(
        &self,
        session_id: &str,
        dispatch: QueuedDispatch,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let QueuedDispatch(turn, _lease) = dispatch;
        // `replaces_turn_id` is a one-step rewind-and-re-run: the rewind has
        // already happened when the input was accepted (see
        // `NorteCodeRaepHost::user_input`), so by the time a queued turn runs
        // there is nothing left to rewind. The queued turn simply carries the
        // response format the client asked for.
        let stream = self
            .runtime
            .service
            .submit_named_input(
                ClientRequest {
                    request_id: 0,
                    kind: ClientRequestKind::SendMessage {
                        session: Some(SessionKey::new(session_id)),
                        text: turn.text,
                        attachments: turn.attachments,
                        reasoning: turn.reasoning,
                        output: Vec::new(),
                        response_format: turn.response_format,
                        metadata: turn.metadata,
                        replay: false,
                    },
                },
                turn.turn_id.clone(),
            )
            .await;
        match stream {
            Ok(stream) => {
                Box::pin(self.collect_turn_events(
                    session_id,
                    stream,
                    Some(turn.turn_id),
                    &turn.output,
                ))
                .await
            }
            Err(error) => {
                let message = error.to_string();
                {
                    let mut state = self.state.lock().await;
                    state.turns.release(session_id, &turn.turn_id);
                }
                let terminal = self
                    .emit_with_turn_id(
                        session_id,
                        StandardFrameType::TurnStateChanged,
                        payload(raep_types::TurnStateChanged {
                            state: raep_types::TurnState::Failed,
                            stop_reason: Some(raep_types::StopReason::Error),
                            usage: None,
                            error: Some(raep_types::ErrorPayload {
                                code: "UNAVAILABLE".to_owned(),
                                message,
                                retryable: Some(true),
                                details: None,
                            }),
                        }),
                        turn.turn_id,
                    )
                    .await?;
                Ok(vec![terminal])
            }
        }
    }
}

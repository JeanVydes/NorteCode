//! Mapping agent events into RAEP frames.

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

use super::NorteCodeRaepHost;
use norte_code_wire::{Delta, ServerEventKind};
use raep_types::TurnId;

impl NorteCodeRaepHost {
    /// Spawns the drain from the service's delegation events into this
    /// host's frame broadcast (RFC 8.2.10).
    ///
    /// The service emits `ChildSessionStarted/Updated` and
    /// `DelegatorStateChanged` on its own broadcast when a child is spawned
    /// or its delegator is suspended; the host turns each one into the
    /// standard frame on the parent's stream, with the same `seq` ordering
    /// as every other frame of that session. Without this drain the events
    /// would sit in the service's channel with no reader.
    ///
    /// # Errors
    ///
    /// Returns an error when the delegation receiver has already been taken:
    /// the host takes it exactly once, at startup.
    pub fn spawn_delegation_drain(
        self: &Arc<Self>,
    ) -> Result<tokio::task::JoinHandle<()>, HostError> {
        let receiver = self.runtime.service.delegation_rx_take().ok_or_else(|| {
            HostError::InvalidFrame("delegation receiver already taken".to_owned())
        })?;
        let host = Arc::clone(self);
        Ok(tokio::spawn(async move {
            let mut receiver = receiver;
            loop {
                match receiver.recv().await {
                    Ok(event) => {
                        let session_id = event
                            .session
                            .as_ref()
                            .map_or_else(String::new, |key| key.as_str().to_owned());
                        if session_id.is_empty() {
                            continue;
                        }
                        let turn_ended = host.track_detached_turn_event(&session_id, &event).await;
                        if let Err(error) = host.emit_event(&session_id, event).await {
                            tracing::warn!(%error, session = %session_id, "delegation event could not be emitted");
                        }
                        if turn_ended
                            && let Some(next) = host.reserve_next_queued_turn(&session_id).await
                            && let Err(error) = host.start_queued_turn(&session_id, next).await
                        {
                            tracing::warn!(%error, session = %session_id, "queued turn could not start after detached turn");
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(lost)) => {
                        tracing::warn!(lost, "delegation event stream lagged; frames were dropped");
                    }
                }
            }
        }))
    }

    /// Projects turns originating outside a protocol request onto the session stream.
    pub(super) async fn track_detached_turn_event(
        &self,
        session_id: &str,
        event: &norte_code_wire::ServerEvent,
    ) -> bool {
        match &event.kind {
            ServerEventKind::TurnStarted(started) => {
                if let Ok(turn_id) = TurnId::new(started.turn.to_string()) {
                    let mut state = self.state.lock().await;
                    state.turns.set_alias(
                        session_id,
                        started.turn,
                        turn_id.clone(),
                        self.config.idempotency_capacity,
                    );
                }
                false
            }
            ServerEventKind::TurnFinished(_) | ServerEventKind::TurnStopped(_) => true,
            _ => false,
        }
    }

    pub(crate) async fn collect_service_events(
        &self,
        session_id: &str,
        stream: norte_code_agent::EventStream,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.collect_turn_events(session_id, stream, None, &[])
            .await
    }

    pub(super) async fn collect_turn_events(
        &self,
        session_id: &str,
        mut stream: norte_code_agent::EventStream,
        mut client_turn: Option<TurnId>,
        requested_output: &[raep_types::Modality],
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        use futures_util::StreamExt;
        let mut output = Vec::new();
        let mut stream_turn = None;
        while let Some(event) = stream.next().await {
            let event_session = event
                .session
                .as_ref()
                .map_or_else(|| session_id.to_owned(), |key| key.as_str().to_owned());
            if let ServerEventKind::TurnStarted(started) = &event.kind {
                let turn = started.turn;
                let mut state = self.state.lock().await;
                let client_turn_id = match client_turn.take() {
                    Some(id) => id,
                    None => TurnId::new(turn.to_string())
                        .map_err(|error| HostError::InvalidFrame(error.to_string()))?,
                };
                state.turns.set_alias(
                    &event_session,
                    turn,
                    client_turn_id.clone(),
                    self.config.idempotency_capacity,
                );
                let cancel = state.turns.started(&event_session, &client_turn_id);
                stream_turn = Some((turn, client_turn_id));
                drop(state);
                if cancel {
                    self.runtime
                        .service
                        .cancel_active_turn(&SessionKey::new(&event_session), turn);
                }
            }
            if let ServerEventKind::Delta(delta) = &event.kind
                && matches!(delta.delta, Delta::Media { .. })
            {
                continue;
            }
            if let ServerEventKind::MediaPartCompleted(completed) = &event.kind {
                let (turn, index, media) = (completed.turn, completed.index, &completed.media);
                if stream_turn
                    .as_ref()
                    .is_some_and(|(current, _)| *current == turn)
                    && requested_output.iter().any(|modality| {
                        to_norte_modality(modality) == norte::Modality::from(media.kind)
                    })
                {
                    output.extend(
                        self.emit_media_output(&event_session, turn, index, media)
                            .await?,
                    );
                }
                continue;
            }
            let current = |number: u64| {
                stream_turn
                    .as_ref()
                    .filter(|(turn, _)| *turn == number)
                    .map(|(_, id)| id.clone())
            };
            if let ServerEventKind::ToolStarted(started) = &event.kind
                && let Some(id) = current(started.turn)
            {
                output.push(
                    self.tool_phase(&event_session, id, raep_types::TurnState::ExecutingTool)
                        .await?,
                );
            }
            let tool_finished = match &event.kind {
                ServerEventKind::ToolFinished(finished) => current(finished.turn),
                _ => None,
            };
            let (finished_turn, stopped_turn_id) = match &event.kind {
                ServerEventKind::TurnFinished(finished) => (Some(finished.turn), None),
                ServerEventKind::TurnStopped { .. } => stream_turn
                    .as_ref()
                    .map_or((None, None), |(turn, id)| (Some(*turn), Some(id.clone()))),
                _ => (None, None),
            };
            output.push(
                self.emit_event_with_turn_id(session_id, event, stopped_turn_id.clone())
                    .await?,
            );
            if let Some(id) = tool_finished {
                output.push(
                    self.tool_phase(&event_session, id, raep_types::TurnState::CallingProvider)
                        .await?,
                );
            }
            if finished_turn.is_some() || stopped_turn_id.is_some() {
                stream_turn = None;
                if let Some(next) = self.reserve_next_queued_turn(&event_session).await {
                    output.extend(self.start_queued_turn(&event_session, next).await?);
                }
            }
        }
        Ok(output)
    }

    async fn tool_phase(
        &self,
        session: &str,
        id: TurnId,
        state: raep_types::TurnState,
    ) -> Result<Envelope<Value>, HostError> {
        self.emit_with_turn_id(
            session,
            StandardFrameType::TurnStateChanged,
            payload(raep_types::TurnStateChanged {
                state,
                stop_reason: None,
                usage: None,
                error: None,
            }),
            id,
        )
        .await
    }
}

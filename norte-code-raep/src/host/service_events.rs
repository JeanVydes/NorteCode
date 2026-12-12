//! Mapping agent events into RAEP frames.

use super::{
    Arc, Envelope, HostError, NorteCodeRaepHost, SessionKey, StandardFrameType, Value, payload,
    standard, to_norte_modality,
};
use norte_code_wire::{Delta, ServerEventKind};
use raep_types::TurnId;

mod registration;

impl NorteCodeRaepHost {
    /// Installs the host's unique consumer of autonomous lifecycle and status events.
    /// Auxiliary-status overflow requires snapshot recovery; a turn's stream uses backpressure.
    ///
    /// # Errors
    /// Returns an error if another consumer already owns this ingress.
    pub fn spawn_delegation_drain(
        self: &Arc<Self>,
    ) -> Result<tokio::task::JoinHandle<()>, HostError> {
        let receiver = self.runtime.service.delegation_rx_take().ok_or_else(|| {
            HostError::InvalidFrame("delegation receiver already taken".to_owned())
        })?;
        let host = Arc::clone(self);
        Ok(tokio::spawn(async move {
            let mut receiver = receiver;
            let mut publications = std::collections::HashMap::<String, Publication>::new();
            loop {
                match receiver.recv().await {
                    Ok(event) => {
                        let Some(session_id) = event.session.as_ref().map(ToString::to_string)
                        else {
                            continue;
                        };
                        let mut publication = publications.remove(&session_id).unwrap_or_default();
                        let terminal = matches!(
                            event.kind,
                            ServerEventKind::TurnFinished(_) | ServerEventKind::TurnStopped(_)
                        );
                        let result = host
                            .publish_turn_event(&session_id, event, &mut publication, &[])
                            .await;
                        if result.is_err() && terminal {
                            publication.current = None;
                        }
                        if publication.current.is_some() {
                            publications.insert(session_id.clone(), publication);
                        }
                        if let Err(error) = result {
                            tracing::error!(%error, session = %session_id, "delegation publication failed; session needs recovery");
                            host.mark_publication_gap(&session_id).await;
                        }
                    }
                    Err(norte_code_agent::service::DelegationError::Closed) => break,
                    Err(norte_code_agent::service::DelegationError::Lagged {
                        count,
                        mut sessions,
                        lifecycle_lost,
                    }) => {
                        if sessions.is_empty() {
                            sessions.extend(
                                host.runtime
                                    .service
                                    .sessions()
                                    .into_iter()
                                    .map(|info| info.session),
                            );
                        }
                        for key in sessions {
                            forget_lost_turn(&mut publications, key.as_str(), lifecycle_lost);
                            let event = norte_code_wire::ServerEvent::error(
                                0,
                                Some(key.clone()),
                                norte_code_wire::ErrorCode::ReplayUnavailable,
                                format!(
                                    "{count} notifications were lost before publication; refresh the session snapshot and history."
                                ),
                            );
                            if let Err(error) = host.emit_event(key.as_str(), event).await {
                                tracing::error!(%error, session = %key, "could not publish status recovery barrier");
                                host.mark_publication_gap(key.as_str()).await;
                            }
                        }
                    }
                }
            }
        }))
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
        client_turn: Option<TurnId>,
        requested_output: &[raep_types::Modality],
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        use futures_util::StreamExt;
        let mut output = Vec::new();
        let mut publication = Publication {
            requested: client_turn,
            current: None,
        };
        let mut first_error = None;
        while let Some(event) = stream.next().await {
            match self
                .publish_turn_event(session_id, event, &mut publication, requested_output)
                .await
            {
                Ok(frames) => output.extend(frames),
                Err(error) => {
                    self.mark_publication_gap(session_id).await;
                    first_error.get_or_insert(error);
                }
            }
        }
        if let Some(ref current) = publication.current
            && self.state.lock().await.turns.awaiting(session_id, current)
        {
            self.mark_publication_gap(session_id).await;
            first_error.get_or_insert_with(|| {
                HostError::InvalidFrame(
                    "turn stream ended without a published terminal; refresh session history"
                        .into(),
                )
            });
        }
        first_error.map_or(Ok(output), Err)
    }

    async fn mark_publication_gap(&self, session: &str) {
        super::emission::signal_gap(session, &self.state, &self.events).await;
    }

    /// Applies request-independent publication semantics to exactly one service event.
    async fn publish_turn_event(
        &self,
        session_id: &str,
        event: norte_code_wire::ServerEvent,
        publication: &mut Publication,
        requested_output: &[raep_types::Modality],
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let mut output = Vec::new();
        let event_session = event
            .session
            .as_ref()
            .map_or_else(|| session_id.to_owned(), |key| key.as_str().to_owned());
        if let ServerEventKind::TurnStarted(started) = &event.kind {
            self.register_publication(&event_session, started.turn, publication)
                .await?;
        }
        if let ServerEventKind::Delta(delta) = &event.kind
            && matches!(delta.delta, Delta::Media { .. })
        {
            return Ok(output);
        }
        if let ServerEventKind::MediaPartCompleted(completed) = &event.kind {
            let (turn, index, media) = (completed.turn, completed.index, &completed.media);
            if publication
                .current
                .as_ref()
                .is_some_and(|current| current.number == turn)
                && requested_output.iter().any(|modality| {
                    to_norte_modality(modality) == norte::Modality::from(media.kind)
                })
            {
                output.extend(
                    self.emit_media_output(&event_session, turn, index, media)
                        .await?,
                );
            }
            return Ok(output);
        }
        let number = match &event.kind {
            ServerEventKind::TurnStopped(stopped) => stopped
                .turn
                .or_else(|| publication.current.as_ref().map(|current| current.number)),
            _ => super::turn_id_for_event(&event.kind),
        };
        let tool_finished = matches!(&event.kind, ServerEventKind::ToolFinished(_));
        let terminal = matches!(
            &event.kind,
            ServerEventKind::TurnFinished(_) | ServerEventKind::TurnStopped(_)
        );
        if matches!(&event.kind, ServerEventKind::ToolStarted(_))
            && let Some(turn) = number
        {
            output.push(
                self.tool_phase(&event_session, turn, raep_types::TurnState::ExecutingTool)
                    .await?,
            );
        }
        let mut event = event;
        if let ServerEventKind::TurnStopped(stopped) = &mut event.kind {
            stopped.turn = number;
        }
        output.push(self.emit_event(session_id, event).await?);
        if tool_finished && let Some(turn) = number {
            output.push(
                self.tool_phase(&event_session, turn, raep_types::TurnState::CallingProvider)
                    .await?,
            );
        }
        if terminal && let Some(turn) = number {
            if publication
                .current
                .as_ref()
                .is_some_and(|current| current.number == turn)
            {
                publication.current = None;
            }
            self.state
                .lock()
                .await
                .turns
                .published(&event_session, turn);
        }
        Ok(output)
    }

    async fn tool_phase(
        &self,
        session: &str,
        turn: u64,
        state: raep_types::TurnState,
    ) -> Result<Envelope<Value>, HostError> {
        self.emit_with_turn(
            session,
            standard(StandardFrameType::TurnStateChanged),
            payload(raep_types::TurnStateChanged {
                state,
                stop_reason: None,
                usage: None,
                error: None,
            }),
            Some(turn),
            None,
            None,
        )
        .await
    }
}

/// Correlates a client reservation (when present) to its runtime stream.
#[derive(Default)]
struct Publication {
    requested: Option<TurnId>,
    current: Option<Arc<super::turn_book::LiveTurn>>,
}

/// A missing status update does not transfer the active publication receipt.
fn forget_lost_turn(
    publications: &mut std::collections::HashMap<String, Publication>,
    session: &str,
    lifecycle_lost: bool,
) {
    if lifecycle_lost {
        publications.remove(session);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host/publication_gap.rs"]
mod publication_gap;

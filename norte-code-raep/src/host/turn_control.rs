//! Turn cancellation, detachment, closing, and acknowledgement.

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    pub(crate) async fn cancel(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let requested_turn = frame.turn_id.as_ref().ok_or_else(|| {
            HostError::InvalidFrame("CANCEL_TURN requires envelope.turn_id".to_owned())
        })?;
        let service = self.service_for_session(&frame.session_id)?;
        let session = SessionKey::new(&frame.session_id);
        let mut state = self.state.lock().await;
        if state.turns.defer_cancel(&frame.session_id, requested_turn) {
            return Ok(Vec::new());
        }
        if state.turns.remove_queued(&frame.session_id, requested_turn) {
            drop(state);
            return self
                .emit_with_turn_id(
                    &frame.session_id,
                    StandardFrameType::TurnStateChanged,
                    payload(raep_types::TurnStateChanged {
                        state: raep_types::TurnState::Cancelled,
                        stop_reason: Some(raep_types::StopReason::Cancelled),
                        usage: None,
                        error: None,
                    }),
                    requested_turn.clone(),
                )
                .await
                .map(|frame| vec![frame]);
        }
        let turn = service
            .session_active_turn_id(&session)
            .filter(|turn| {
                state.turns.alias(&frame.session_id, *turn).map_or_else(
                    || requested_turn.as_str() == turn.to_string(),
                    |id| id == *requested_turn,
                )
            })
            .ok_or(HostError::TurnNotActive)?;
        drop(state);
        if !service.cancel_active_turn(&session, turn) {
            return Err(HostError::TurnNotActive);
        }
        // The execution's stream publishes the terminal result after cancellation actually completes.
        Ok(Vec::new())
    }
    pub(crate) async fn detach(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let mut state = self.state.lock().await;
        state.attachments.remove(&frame.session_id);
        Ok(Vec::new())
    }
    pub(crate) async fn close(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let request: CloseSessionRequest = serde_json::from_value(frame.payload)
            .map_err(|error| HostError::InvalidFrame(format!("SESSION_CLOSE: {error}")))?;
        let purge = request.purge;
        let events = self
            .submit_service(
                &frame.session_id,
                ClientRequestKind::DeleteSession {
                    session: SessionKey::new(frame.session_id.clone()),
                },
            )
            .await?;
        let mut output = events;
        output.push(
            self.emit(
                &frame.session_id,
                StandardFrameType::SessionClosed,
                payload(SessionClosedPayload {
                    reason: if purge {
                        SessionClosedReason::Purged
                    } else {
                        SessionClosedReason::Client
                    },
                }),
            )
            .await?,
        );
        {
            let mut state = self.state.lock().await;
            state.attachments.remove(&frame.session_id);
        }
        self.remove_replay(&frame.session_id).await?;
        Ok(output)
    }
    pub(crate) async fn ack(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let request: AckRequest = serde_json::from_value(frame.payload)
            .map_err(|error| HostError::InvalidFrame(format!("ACK: {error}")))?;
        let last_seq = request.last_seq;
        let state = self.state.lock().await;
        if last_seq
            > state
                .sequences
                .get(&frame.session_id)
                .copied()
                .unwrap_or_default()
        {
            return Err(HostError::InvalidFrame(
                "ACK.last_seq exceeds the last emitted sequence".to_owned(),
            ));
        }
        Ok(Vec::new())
    }
}

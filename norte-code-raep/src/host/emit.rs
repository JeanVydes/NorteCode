//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use crate::payloads::{canonical_event_payload, standard_event_payload};
use norte_code_wire::ServerEvent;
use raep_types::{Envelope, FrameType, StandardFrameType, TurnId};
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    pub(crate) async fn emit_event(
        &self,
        session_id: &str,
        event: ServerEvent,
    ) -> Result<Envelope<Value>, HostError> {
        self.emit_event_with_turn_id(session_id, event, None).await
    }
    pub(crate) async fn emit_event_with_turn_id(
        &self,
        session_id: &str,
        event: ServerEvent,
        turn_id_override: Option<TurnId>,
    ) -> Result<Envelope<Value>, HostError> {
        let mut event = event;
        super::public_projection::event(&mut event.kind);
        let kind = frame_type_for_event(&event.kind);
        let session_id = event
            .session
            .as_ref()
            .map_or_else(|| session_id.to_owned(), |key| key.as_str().to_owned());
        let job_id = job_id_for_event(&event.kind);
        let event_payload = standard_event_payload(&event.kind)
            .unwrap_or_else(|| canonical_event_payload(&event.kind));
        self.emit_with_turn(
            &session_id,
            kind,
            event_payload,
            turn_id_for_event(&event.kind),
            job_id.as_deref(),
            turn_id_override,
        )
        .await
    }
    pub(crate) async fn emit(
        &self,
        session_id: &str,
        kind: StandardFrameType,
        payload: Value,
    ) -> Result<Envelope<Value>, HostError> {
        self.emit_with_turn(session_id, standard(kind), payload, None, None, None)
            .await
    }
    pub(crate) async fn emit_with_turn_id(
        &self,
        session_id: &str,
        kind: StandardFrameType,
        payload: Value,
        turn_id: TurnId,
    ) -> Result<Envelope<Value>, HostError> {
        let mut frame = Envelope::new(standard(kind), payload, now_millis());
        frame.session_id = session_id.to_owned();
        frame.turn_id = Some(turn_id);
        self.emit_frame(session_id, frame).await
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn emit_with_turn(
        &self,
        session_id: &str,
        kind: FrameType,
        payload: Value,
        turn_id: Option<u64>,
        job_id: Option<&str>,
        turn_id_override: Option<TurnId>,
    ) -> Result<Envelope<Value>, HostError> {
        let mut frame = Envelope::new(kind, payload, now_millis());
        frame.session_id = session_id.to_owned();
        if let Some(job) = job_id {
            frame.job_id = Some(
                raep_types::JobId::new(job.to_owned())
                    .map_err(|error| HostError::InvalidFrame(error.to_string()))?,
            );
        }
        if let Some(turn) = turn_id {
            let numeric_turn_id = TurnId::new(turn.to_string())
                .map_err(|error| HostError::InvalidFrame(error.to_string()))?;
            let state = self.state.lock().await;
            frame.turn_id = state
                .turns
                .alias(session_id, turn)
                .or(Some(numeric_turn_id));
        }
        if let Some(turn_id) = turn_id_override {
            frame.turn_id = Some(turn_id);
        }
        self.emit_frame(session_id, frame).await
    }
    /// Numbers, writes and publishes one frame.
    ///
    /// The write happens in the session's own writer task: this only hands the
    /// frame over and waits for its receipt, so an emitter never holds a lock
    /// while a journal is written.
    pub(crate) async fn emit_frame(
        &self,
        session_id: &str,
        frame: Envelope<Value>,
    ) -> Result<Envelope<Value>, HostError> {
        let writer = super::emission::Writer::of(&self.writers, session_id, |queue, closing| {
            emission::start_writer(
                session_id.to_owned(),
                queue,
                closing,
                Arc::clone(&self.state),
                Arc::clone(&self.replay),
                self.events.clone(),
            )
        })
        .map_err(HostError::InvalidFrame)?;
        writer.emit(frame).await.map_err(HostError::InvalidFrame)
    }
    pub(crate) fn require_attached(&self, session_id: &str) -> Result<(), HostError> {
        if self.leases.contains(session_id) {
            Ok(())
        } else {
            Err(HostError::InvalidFrame(
                "session is not attached".to_owned(),
            ))
        }
    }
    pub(crate) async fn remove_turn_request(&self, session_id: &str, turn_id: &TurnId) {
        let mut state = self.state.lock().await;
        let key = (session_id.to_owned(), turn_id.clone());
        state.turn_request_fingerprints.remove(&key);
        state.turn_request_frames.remove(&key);
        state
            .turn_request_order
            .retain(|candidate| candidate != &key);
        state.turns.release(session_id, turn_id);
        state.turns.remove_queued(session_id, turn_id);
    }
}

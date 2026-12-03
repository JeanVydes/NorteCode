//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use crate::payloads::{canonical_event_payload, standard_event_payload};
use norte_code_wire::ServerEvent;
use raep_types::{Envelope, FrameType, StandardFrameType, TurnId};
use serde_json::Value;

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::capabilities::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::payloads::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::stores::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    fn emission_lock(&self, session_id: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .emission_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(session_id).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(session_id.to_owned(), std::sync::Arc::downgrade(&lock));
        lock
    }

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
    pub(crate) async fn emit_frame(
        &self,
        session_id: &str,
        mut frame: Envelope<Value>,
    ) -> Result<Envelope<Value>, HostError> {
        let emission_lock = self.emission_lock(session_id);
        let _guard = emission_lock.lock().await;
        let current =
            if let Some(current) = self.state.lock().await.sequences.get(session_id).copied() {
                current
            } else {
                self.replay_last_seq(session_id).await?.unwrap_or(0)
            };
        frame.seq = Some(current.saturating_add(1));
        self.append_replay(frame.clone()).await?;
        {
            let mut state = self.state.lock().await;
            state
                .sequences
                .insert(session_id.to_owned(), frame.seq.unwrap_or(current));
            if let Some(turn_id) = &frame.turn_id {
                let key = (session_id.to_owned(), turn_id.clone());
                if state.turn_request_fingerprints.contains_key(&key) {
                    state.turn_request_frames.insert(key, frame.clone());
                }
            }
        }
        let _ = self.events.send(frame.clone());
        Ok(frame)
    }
    pub(crate) async fn require_attached(&self, session_id: &str) -> Result<(), HostError> {
        if self.state.lock().await.attachments.contains_key(session_id) {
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

//! Pull a bounded, content-free projection of the existing durable publication journal.
use super::{ExtensionError, NorteCodeRaepHost, SessionObservation};
use norte_code_plugin_api::ObservationKind;
use norte_code_wire::SessionKey;
use raep_types::{FrameType, StandardFrameType, TurnState, TurnStateChanged};
use std::num::NonZeroUsize;

const SCAN: NonZeroUsize = NonZeroUsize::new(16).unwrap();

impl NorteCodeRaepHost {
    pub(in crate::host) async fn lifecycle_observation(
        &self,
        session: &SessionKey,
        after: Option<u64>,
    ) -> Result<SessionObservation, ExtensionError> {
        let key = session.as_str();
        let service = self
            .service_for_session(key)
            .map_err(|_| ExtensionError::Unavailable)?;
        let tip = self
            .replay_last_seq(key)
            .await
            .map_err(|_| ExtensionError::Unavailable)?
            .unwrap_or_default();
        let journal = self.state.lock().await;
        let published = journal.sequences.get(key).copied().unwrap_or_default();
        let has_gap = journal.publication_gaps.contains(key) || (tip == 0 && published > 0);
        drop(journal);
        let status = |kind, sequence, turn_id| SessionObservation {
            kind,
            sequence,
            turn_id,
        };
        if after.is_some_and(|seq| seq > tip) || has_gap {
            return Ok(status(ObservationKind::Gap, tip, None));
        }
        let Some(after) = after else {
            let id = service
                .session_active_turn_id(session)
                .and_then(|n| service.public_turn_id(session, n));
            return Ok(status(
                if id.is_some() {
                    ObservationKind::Active
                } else {
                    ObservationKind::Idle
                },
                tip,
                id,
            ));
        };
        let chunk = self
            .replay
            .after_bounded(key, after, SCAN)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let mut last = after;
        if chunk.meta.truncated || (chunk.frames.is_empty() && tip > after) {
            return Ok(status(ObservationKind::Gap, tip, None));
        }
        for frame in chunk.frames {
            let Some(seq) = frame.seq().filter(|n| last.checked_add(1) == Some(*n)) else {
                return Ok(status(ObservationKind::Gap, tip, None));
            };
            last = seq;
            if frame.envelope.kind == FrameType::Standard(StandardFrameType::Error) {
                let error: raep_types::ErrorPayload =
                    serde_json::from_value(frame.envelope.payload)
                        .map_err(|_| ExtensionError::Unavailable)?;
                if error.code.eq_ignore_ascii_case("replay_unavailable")
                    || error.code.eq_ignore_ascii_case("replay_truncated")
                {
                    return Ok(status(ObservationKind::Gap, seq, None));
                }
            } else if frame.envelope.kind
                == FrameType::Standard(StandardFrameType::TurnStateChanged)
            {
                let state: TurnStateChanged = serde_json::from_value(frame.envelope.payload)
                    .map_err(|_| ExtensionError::Unavailable)?;
                let kind = match state.state {
                    TurnState::Completed => ObservationKind::Completed,
                    TurnState::Cancelled | TurnState::Failed => ObservationKind::Stopped,
                    _ => continue,
                };
                return Ok(status(kind, seq, frame.envelope.turn_id));
            }
        }
        Ok(status(ObservationKind::Unchanged, last, None))
    }
}

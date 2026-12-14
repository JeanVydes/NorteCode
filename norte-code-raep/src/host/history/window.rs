//! Opted-in item history is a correlated private reply, not a stream notification.
use crate::host::{HistoryGetRequest, HostError, NorteCodeRaepHost, ServiceFailure, now_millis};
use norte_code_wire::{HISTORY_WINDOW_FRAME, HistoryWindowRequest, SessionKey};
use raep_types::{Envelope, FrameType};
use serde_json::Value;

#[derive(serde::Deserialize)]
#[serde(untagged)]
pub(super) enum Get {
    Turn(HistoryGetRequest),
    Items(HistoryWindowRequest),
}

impl NorteCodeRaepHost {
    pub(super) async fn item_history_reply(
        &self,
        frame: Envelope<Value>,
        request: HistoryWindowRequest,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        super::history_limit(Some(request.limit))?;
        let service = self.service_for_session(&frame.session_id)?;
        let page = service
            .transcript_window(&SessionKey::new(&frame.session_id), request)
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        let mut reply = Envelope::new(
            FrameType::Extension(HISTORY_WINDOW_FRAME.into()),
            serde_json::to_value(page)?,
            now_millis(),
        );
        reply.session_id = frame.session_id;
        reply.reference = Some(frame.id);
        Ok(vec![reply])
    }
}

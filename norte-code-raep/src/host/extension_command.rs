//! Admission and routing for the host's generic command frame.
use super::{
    Envelope, HostError, NorteCodeRaepHost, ServiceFailure, Value,
    event_mapping::{is_plugin_request, is_read_only_request, session_for_request},
    turn_admission::TurnAdmission,
};
use norte_code_wire::ClientRequest;
use std::sync::Arc;

impl NorteCodeRaepHost {
    pub(crate) async fn extension_command(
        &self,
        frame: Envelope<Value>,
        admission: &mut TurnAdmission,
        controller: Option<(&str, uuid::Uuid)>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let request: ClientRequest = serde_json::from_value(frame.payload)?;
        if is_plugin_request(&request.kind) {
            return self
                .plugin_command(&frame.session_id, &frame.id, request, controller)
                .await;
        }
        // Connection-scoped commands deliberately ignore the route's
        // placeholder session id. The HTTP adapter has a session-shaped URL
        // for every command, but listing sessions, creating one, and querying
        // host-wide catalogues must work before any session is attached.
        let session_id = session_for_request(&request.kind)
            .map(std::string::ToString::to_string)
            .unwrap_or_default();
        // Reads that only look at what already happened (telemetry, cost,
        // jobs, history) do not need a live attachment: the session exists or
        // it does not, and a dashboard opening a session to read its usage
        // would otherwise have to attach — and displace the stream a
        // conversation page is already holding.
        if !session_id.is_empty() && !is_read_only_request(&request.kind) {
            self.require_attached(&session_id)?;
        }
        let service = if session_id.is_empty() {
            Arc::clone(&self.runtime.service)
        } else {
            self.service_for_session(&session_id)?
        };
        let events = service
            .submit(request)
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        admission.accept();
        self.collect_service_events(&session_id, events).await
    }
}

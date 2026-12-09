//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use crate::NorteCodeExtension;
use crate::payloads::payload;
use norte_code_wire::{ClientRequest, ClientRequestKind};
use raep_types::{AttachMode, Envelope, FrameType, StandardFrameType, WIRE_VERSION};
use serde_json::Value;
use std::sync::Arc;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;
use payloads::{
    DelegatorActor, DelegatorControlAction, DelegatorControlRequest, DelegatorStateChangedPayload,
};

/// Largest response body the host keeps for a duplicate frame.
///
/// Larger successful mutations keep only the fingerprint, never running twice
/// while the completion remains in the bounded journal.
const MAX_CACHED_RESPONSE_BYTES: usize = 1024 * 1024;

use super::NorteCodeRaepHost;
use super::ServiceFailure;
use super::attachments::AttachmentLifetime;
use super::turn_admission::TurnAdmission;

impl NorteCodeRaepHost {
    /// Handles one decoded RAEP frame.
    ///
    /// Service events are published as soon as they arrive, while the
    /// returned vector provides the same frames to a request/response
    /// transport. This keeps transports independent from the agent loop.
    ///
    /// # Errors
    ///
    /// Returns an error when the frame is malformed, unsupported, unauthenticated
    /// for the current attachment, or rejected by the Norte Code service.
    ///
    pub async fn handle(&self, frame: Envelope<Value>) -> Result<Vec<Envelope<Value>>, HostError> {
        self.handle_as(frame, None).await
    }
    /// Handles one frame while enforcing ownership for `principal`.
    ///
    /// `None` is reserved for in-process callers and keeps the existing local
    /// behavior. HTTP and WebSocket adapters pass the authenticated principal.
    ///
    /// # Errors
    ///
    /// Returns an error when the frame is invalid or the principal does not
    /// own the requested session.
    pub async fn handle_as(
        &self,
        frame: Envelope<Value>,
        principal: Option<&str>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.dispatch(
            frame,
            principal,
            AttachmentLifetime::Standalone,
            &mut TurnAdmission::default(),
        )
        .await
    }

    pub(crate) async fn handle_stream(
        &self,
        frame: Envelope<Value>,
        principal: &str,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.dispatch(
            frame,
            Some(principal),
            AttachmentLifetime::Stream,
            &mut TurnAdmission::default(),
        )
        .await
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) async fn dispatch(
        &self,
        frame: Envelope<Value>,
        principal: Option<&str>,
        lifetime: AttachmentLifetime,
        admission: &mut TurnAdmission,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        if frame.version != WIRE_VERSION {
            return Err(HostError::UnsupportedVersion);
        }
        if frame.seq.is_some() {
            return Err(HostError::InvalidFrame(
                "client frames must not include seq".to_owned(),
            ));
        }
        let frame_fingerprint = crate::bundle::sha256(&serde_json::to_vec(&frame)?);
        let idempotency_key = (
            principal.map(str::to_owned),
            frame.session_id.clone(),
            frame.id.clone(),
        );
        // A read is safe to run again, and its answer is often the largest
        // thing the host ever produces: the catalogue and the telemetry report
        // are single frames of megabytes, and caching each request's copy
        // filled the journal with hundreds of megabytes nobody reads.
        let read_only = match &frame.kind {
            FrameType::Extension(name) if name == NorteCodeExtension::Command.as_str() => {
                let request: ClientRequest = serde_json::from_value(frame.payload.clone())?;
                if requires_admin(&request.kind)
                    && principal.is_some_and(|owner| !self.is_administrator(owner))
                {
                    return Err(HostError::Forbidden);
                }
                if let Some(session) = session_for_request(&request.kind)
                    && session.as_str() != frame.session_id
                {
                    return Err(HostError::InvalidFrame(
                        "command session must match its envelope".to_owned(),
                    ));
                }
                is_read_only_request(&request.kind)
            }
            _ => false,
        };
        if let Some(principal) = principal
            && !frame.session_id.is_empty()
        {
            self.claim_session(&frame.session_id, principal).await?;
        }
        let requires_controller = !matches!(
            &frame.kind,
            FrameType::Standard(
                StandardFrameType::SessionAttach | StandardFrameType::SessionDetach,
            )
        ) && !observer_read_only_frame(&frame.kind)
            && !read_only;
        let client_id = super::client_id_from_frame(&frame);
        let lacks_control = if requires_controller {
            let state = self.state.lock().await;
            // A session with no attachment is not this check's business: the
            // paths that need one say so themselves (`require_attached`).
            state
                .attachments
                .get(&frame.session_id)
                .is_some_and(|attachments| {
                    let controller = attachments.controller();
                    let attachment = match client_id.as_deref() {
                        Some(id) => attachments.for_client(id),
                        None => attachments.current(),
                    };
                    // An attachment that is not the controller is an observer,
                    // and an unnamed one cannot prove it is the controller.
                    attachment.is_none_or(|attachment| {
                        attachment.mode == AttachMode::Observer
                            || controller.is_none_or(|controller| controller.id != attachment.id)
                    })
                })
        } else {
            false
        };
        if lacks_control {
            return Err(HostError::InvalidFrame(
                "FORBIDDEN: observer attachments are read-only".to_owned(),
            ));
        }
        // Claiming the key and checking it is one step: two copies of the same
        // request that both found it absent would both run. A key already
        // running is waited for, then read as it would have been.
        let _claim = loop {
            let in_flight = {
                let state = self.state.lock().await;
                match state.requests.get(&idempotency_key) {
                    Some(previous) if previous.fingerprint != frame_fingerprint => {
                        return Err(HostError::IdempotencyConflict(
                            "frame id was reused with a different request".to_owned(),
                        ));
                    }
                    Some(previous) => {
                        if matches!(
                            &frame.kind,
                            FrameType::Standard(StandardFrameType::UserInput)
                        ) && let Some(turn_id) = &frame.turn_id
                            && let Some(latest) = state
                                .turn_request_frames
                                .get(&(frame.session_id.clone(), turn_id.clone()))
                        {
                            return Ok(vec![latest.clone()]);
                        }
                        return previous
                            .response
                            .clone()
                            .ok_or(HostError::ResponseNotRetained);
                    }
                    None => state.requests.running.claim(idempotency_key.clone()),
                }
            };
            match in_flight {
                Err(mut pending) => {
                    let _ = pending.changed().await;
                }
                Ok(claim) => break claim,
            }
        };
        let is_attach = matches!(
            &frame.kind,
            FrameType::Standard(StandardFrameType::SessionAttach)
        );
        let outcome = match frame.kind {
            FrameType::Standard(StandardFrameType::SessionAttach) => {
                self.attach(frame, lifetime).await
            }
            FrameType::Standard(StandardFrameType::UserInput) => {
                self.user_input(frame, principal, admission).await
            }
            FrameType::Standard(StandardFrameType::CancelTurn) => self.cancel(frame).await,
            FrameType::Standard(StandardFrameType::SessionDetach) => self.detach(frame).await,
            FrameType::Standard(StandardFrameType::SessionClose) => self.close(frame).await,
            FrameType::Standard(StandardFrameType::Ack) => self.ack(frame).await,
            FrameType::Standard(StandardFrameType::SessionConfigure) => {
                self.agent_command(frame).await
            }
            FrameType::Standard(StandardFrameType::HistoryGet) => self.history_get(frame).await,
            FrameType::Standard(StandardFrameType::CancelJob) => self.cancel_job(frame).await,
            FrameType::Standard(StandardFrameType::JobList) => self.job_list(frame).await,
            FrameType::Standard(StandardFrameType::JobGet) => self.job_get(frame).await,
            FrameType::Standard(StandardFrameType::SessionFork) => self.fork(frame).await,
            FrameType::Standard(StandardFrameType::SessionCompact) => self.compact(frame).await,
            FrameType::Standard(StandardFrameType::ContextPin) => self.context_pin(frame).await,
            FrameType::Standard(StandardFrameType::SessionExport) => {
                self.export(frame, principal).await
            }
            FrameType::Standard(StandardFrameType::SessionImport) => Self::import(),
            FrameType::Standard(StandardFrameType::SessionRewind) => self.rewind(frame).await,
            FrameType::Standard(StandardFrameType::InputStreamStart) => {
                Self::input_stream(&frame, "start")
            }
            FrameType::Standard(StandardFrameType::InputStreamData) => {
                Self::input_stream(&frame, "data")
            }
            FrameType::Standard(StandardFrameType::InputStreamEnd) => {
                Self::input_stream(&frame, "end")
            }
            FrameType::Standard(StandardFrameType::ClientToolResult) => {
                Self::client_tool_result(&frame)
            }
            FrameType::Standard(StandardFrameType::PresenceUpdate) => Self::presence_update(&frame),
            FrameType::Standard(StandardFrameType::DelegatorControl) => {
                self.delegator_control(frame).await
            }
            FrameType::Standard(StandardFrameType::Handoff) => Self::handoff(&frame),
            FrameType::Standard(StandardFrameType::AuthRefresh) => Self::auth_refresh(&frame),
            FrameType::Extension(ref name) if name == NorteCodeExtension::Command.as_str() => {
                self.extension_command(frame, admission).await
            }
            kind => Err(HostError::UnknownType(format!("{kind:?}"))),
        };
        let result = outcome?;
        if is_attach && let Some(principal) = principal {
            for attached in &result {
                if !attached.session_id.is_empty() {
                    self.claim_session(&attached.session_id, principal).await?;
                }
            }
        }
        if !read_only {
            let response = serde_json::to_vec(&result)
                .ok()
                .filter(|bytes| bytes.len() <= MAX_CACHED_RESPONSE_BYTES)
                .map(|_| result.clone());
            let mut state = self.state.lock().await;
            state.requests.remember(
                idempotency_key.clone(),
                CachedRequest {
                    fingerprint: frame_fingerprint,
                    response,
                },
                self.config.idempotency_capacity,
            );
        }
        Ok(result)
    }
    /// Handles a standard `SESSION_CONFIGURE` frame (RFC 8.1).
    ///
    /// The payload is the standard one — `agent_id`, `agent_override`,
    /// `options`, `apply` — not a serialised [`AgentCommand`]. Known
    /// override fields are translated onto service requests; anything the
    /// host cannot express fails with `AGENT_OVERRIDE_DENIED` instead of
    /// being silently dropped.
    #[allow(clippy::too_many_lines)]
    pub(crate) async fn submit_service(
        &self,
        session_id: &str,
        kind: ClientRequestKind,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let service = if session_id.is_empty() {
            Arc::clone(&self.runtime.service)
        } else {
            self.service_for_session(session_id)?
        };
        let stream = service
            .submit(ClientRequest {
                request_id: 0,
                kind,
            })
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        self.collect_service_events(session_id, stream).await
    }
    pub(crate) async fn delegator_control(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let request: DelegatorControlRequest = serde_json::from_value(frame.payload)
            .map_err(|error| HostError::InvalidFrame(format!("DELEGATOR_CONTROL: {error}")))?;
        let (suspended, queued) = match request.action {
            DelegatorControlAction::Suspend => self
                .runtime
                .service
                .set_delegator_suspended(&request.child_session_id, true)
                .await
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?,
            DelegatorControlAction::Release => self
                .runtime
                .service
                .set_delegator_suspended(&request.child_session_id, false)
                .await
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?,
        };
        Ok(vec![
            self.emit(
                &frame.session_id,
                StandardFrameType::DelegatorStateChanged,
                payload(DelegatorStateChangedPayload {
                    child_session_id: request.child_session_id.as_str(),
                    suspended,
                    by: DelegatorActor::Client,
                    queued_messages: queued,
                }),
            )
            .await?,
        ])
    }
    pub(crate) async fn extension_command(
        &self,
        frame: Envelope<Value>,
        admission: &mut TurnAdmission,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let request: ClientRequest = serde_json::from_value(frame.payload)?;
        if is_plugin_request(&request.kind) {
            return self.plugin_command(&frame.session_id, request).await;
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
            self.require_attached(&session_id).await?;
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

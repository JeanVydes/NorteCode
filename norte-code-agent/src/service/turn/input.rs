//! Single-owner input admission. The directory stores uncertainty before
//! preflight and binds the winning execution to the ordinary terminal intent.
//! Observation retention belongs to the embedding host, not to the receipt.

use super::{TurnRequest, observations::ObservedTurn};
use crate::service::{Service, ServiceError, turn_names::TurnOrigin};
use norte_code_core::session_stats::input_receipts::{
    InputAdmission, InputError, InputReservation,
};
use norte_code_wire::SessionKey;
use std::sync::Arc;
use uuid::Uuid;

/// A trusted adapter's authenticated identity, scoped to one logical session.
/// The fingerprint must cover the entire canonical input, not its framing.
pub struct InputIdentity {
    /// Exact authenticated issuer, never a credential.
    pub issuer: String,
    /// Opaque invocation, stable across retries.
    pub invocation: String,
    /// Canonical semantic digest supplied by the admitting adapter.
    pub fingerprint: [u8; 32],
}

/// Rejection or uncertainty at the host admission boundary.
#[derive(Debug, thiserror::Error)]
pub enum SubmitError {
    /// The receipt table rejected this identity or its fingerprint.
    #[error(transparent)]
    Receipt(#[from] InputError),
    /// An effect may have happened. Reconcile; do not replay the input.
    #[error("input outcome unknown")]
    OutcomeUnknown,
    /// Another admission owns this session. No new work was queued.
    #[error("session busy")]
    Busy,
    /// The exact session, configuration or admission is unavailable.
    #[error("input unavailable")]
    Denied,
    /// No observation slot remains. No new work was admitted.
    #[error("observation capacity exhausted")]
    Capacity,
}

pub(super) struct Scope {
    engine: norte::SessionId,
    revision: u64,
    identity: InputIdentity,
}

impl Scope {
    fn matches(&self, service: &Service, key: &SessionKey) -> bool {
        let state = service.configuration.active();
        state.revision() == self.revision
            && service.sessions.read(key, |record| {
                record.id() == self.engine
                    && record.durable.agent_profile.as_deref()
                        == Some(state.default_profile().id.as_str())
                    && record.durable.agent_binding.is_none()
                    && record.durable.delegation.parent_client.is_none()
                    && !record.live.fixed_text
                    && !record.durable.imported_suspended
                    && record.durable.imported_from.is_none()
            }) == Some(true)
    }

    // This embedding is restricted to a stationary, tool-free profile. No
    // pending action, title generation, retry or compaction may cross it.
    fn ready(&self, service: &Service, key: &SessionKey) -> bool {
        self.stationary(service, key, None)
    }

    fn stationary(&self, service: &Service, key: &SessionKey, pending: Option<u64>) -> bool {
        let state = service.configuration.active();
        let profile = state.default_profile();
        self.matches(service, key)
            && !profile.compaction.enabled
            && profile.retry.max_attempts == 0
            && !profile.skills.enabled
            && service.interceptors.is_empty()
            && service.plugin_configuration.get().is_none()
            && state.plugin_tools().is_empty()
            && profile.plugins.is_empty()
            && profile.delegates.is_empty()
            && profile.mcp_servers.is_empty()
            && profile.extensions.is_empty()
            && service.sessions.read(key, |record| {
                record.phase().is_idle()
                    && !record.live.compacting
                    && record.durable.pending_terminal_turn == pending
                    && record.durable.pending_model.is_none()
                    && record.durable.pending_reasoning.is_none()
                    && record.durable.title.is_some()
                    && record.live.pending_steers.is_empty()
                    && !record.live.delegator_suspended
                    && record.live.pending_delegator_messages.is_empty()
                    && record.live.pending_delegator_question_id.is_none()
                    && record.live.delegator_queue.is_empty()
            }) == Some(true)
            && !service.has_running_jobs(key)
            && service.tools(Some(key)).is_ok_and(|tools| tools.is_empty())
            && service.configuration_revision() == self.revision
    }

    // The running owner must still see its own accepted receipt. Never publish
    // or dispatch a reservation produced by a failed lookup on this copy.
    pub(super) fn accepted_revision(
        &self,
        service: &Service,
        key: &SessionKey,
        turn: u64,
        execution: Uuid,
    ) -> Result<u64, ServiceError> {
        if service.turns.active(key) != Some(turn) || !self.stationary(service, key, Some(turn)) {
            return Err(ServiceError::TurnGateClosed);
        }
        let mut receipts = service
            .sessions
            .read(key, |r| r.durable.input_receipts.clone())
            .ok_or(ServiceError::TurnGateClosed)?;
        match receipts.reserve(
            &self.identity.issuer,
            &self.identity.invocation,
            self.identity.fingerprint,
        ) {
            Ok(InputAdmission::Accepted {
                execution: id,
                turn: ordinal,
            }) if id == execution && ordinal.get() == turn => Ok(self.revision),
            _ => Err(ServiceError::TurnGateClosed),
        }
    }
}

pub(in crate::service) type Retain = Box<dyn FnOnce(Uuid) + Send>;

pub(in crate::service) struct ReservedInput {
    pub(super) scope: Arc<Scope>,
    token: InputReservation,
    retain: Retain,
}

impl ReservedInput {
    pub(in crate::service) fn validate(
        self,
        service: &Service,
        key: &SessionKey,
    ) -> Result<(InputReservation, Retain), ServiceError> {
        if self.scope.ready(service, key) {
            Ok((self.token, self.retain))
        } else {
            Err(ServiceError::TurnGateClosed)
        }
    }
}

impl Service {
    /// Submit one authenticated text input for an exact, existing root session.
    ///
    /// Only for a trusted, exclusive service with an immutable, tool-free profile.
    /// The caller must check its authoritative binding and ownership immediately
    /// before calling, and supply the authenticated identity and canonical digest.
    /// No identity here grants control, interaction rights or access to a plugin.
    /// The nonblocking `retain` callback receives the new execution's volatile
    /// reader once, even if the waiter disconnects. An exact retry returns the
    /// same ID, never a replacement reader or a claim about terminal success.
    ///
    /// # Errors
    /// Returns a refusal before admission, a conflicting receipt or an unknown
    /// outcome. A single service owns all writes; there is no cross-process fence.
    pub async fn submit_text_input(
        self: &Arc<Self>,
        session: SessionKey,
        input: String,
        identity: InputIdentity,
        retain: impl FnOnce(Uuid, ObservedTurn) + Send + 'static,
    ) -> Result<Uuid, SubmitError> {
        let scope = Scope {
            engine: self
                .require_record(&session)
                .map_err(|_| SubmitError::Denied)?
                .0,
            revision: self.configuration_revision(),
            identity,
        };
        // Never queue a stale authorization. A busy caller may inspect an
        // existing receipt under the writer but cannot start a second runner.
        let admission = self.turns.try_admit(&session);
        let writer = self
            .sessions
            .writer(&session)
            .await
            .map_err(|_| SubmitError::Denied)?;
        if !scope.matches(self, &session) {
            return Err(SubmitError::Denied);
        }
        let mut row = self
            .terminal_snapshot(&session)
            .map_err(|_| SubmitError::Denied)?;
        let stats = row.stats.as_mut().ok_or(SubmitError::Denied)?;
        let token = match stats.input_receipts.reserve(
            &scope.identity.issuer,
            &scope.identity.invocation,
            scope.identity.fingerprint,
        )? {
            InputAdmission::Accepted { execution, turn } => {
                // The writer is released before the first reader is handed off.
                // A concurrent waiter in that narrow interval must not race the
                // reader: Running is published only after retention completes.
                if stats.pending_terminal_turn == Some(turn.get())
                    && self.turns.active(&session) != Some(turn.get())
                {
                    return Err(SubmitError::OutcomeUnknown);
                }
                return Ok(execution);
            }
            InputAdmission::OutcomeUnknown => return Err(SubmitError::OutcomeUnknown),
            InputAdmission::Reserved(token) => token,
        };
        let admission = admission.map_err(|e| match e {
            ServiceError::SessionBusy => SubmitError::Busy,
            _ => SubmitError::Denied,
        })?;
        if admission.cancellation().is_cancelled() || !scope.ready(self, &session) {
            return Err(SubmitError::Denied);
        }
        let window = self
            .turns
            .windows
            .reserve()
            .map_err(|_| SubmitError::Capacity)?;
        let service = self.clone();
        // The admission already owns a tracker token. Transfer both guards
        // before the first write; losing the JoinHandle only drops the wait.
        tokio::spawn(async move {
            let saved = service.directory.save_session(&row).await;
            let receipts = row.stats.ok_or(SubmitError::OutcomeUnknown)?.input_receipts;
            // Even an ambiguous directory failure leaves this live owner
            // fenced. Never issue a second winner on an uncertain write.
            service
                .sessions
                .require_mut(&session, |r| r.durable.input_receipts = receipts)
                .map_err(|_| SubmitError::OutcomeUnknown)?;
            drop(writer);
            if saved.is_err()
                || admission.cancellation().is_cancelled()
                || !scope.ready(&service, &session)
            {
                return Err(SubmitError::OutcomeUnknown);
            }
            let mut origin = TurnOrigin::from(service.next_auto_request_id());
            origin.window = Some(Arc::clone(&window));
            let request = TurnRequest {
                origin,
                input: Some(input),
                attachments: Vec::new(),
                reasoning: None,
                replay: false,
            };
            let reserved = ReservedInput {
                scope: Arc::new(scope),
                token,
                retain: Box::new(move |execution| retain(execution, ObservedTurn(window))),
            };
            let started = service
                .prepare_turn(session, admission, request, Some(reserved))
                .await
                .map_err(|_| SubmitError::OutcomeUnknown)?;
            started.execution.ok_or(SubmitError::OutcomeUnknown)
        })
        .await
        .map_err(|_| SubmitError::OutcomeUnknown)?
    }
}

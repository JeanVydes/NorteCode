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

mod managed;
mod scope;
pub(super) use scope::Scope;

enum AdmissionScope {
    Stationary(Arc<Scope>),
    Managed(managed::Managed),
}

impl AdmissionScope {
    fn identity(&self) -> &InputIdentity {
        match self {
            Self::Stationary(scope) => &scope.identity,
            Self::Managed(scope) => &scope.identity,
        }
    }

    fn matches(&self, service: &Service, key: &SessionKey) -> bool {
        match self {
            Self::Stationary(scope) => scope.matches(service, key),
            Self::Managed(scope) => scope.matches(service, key),
        }
    }

    fn ready(&self, service: &Service, key: &SessionKey) -> bool {
        match self {
            Self::Stationary(scope) => scope.ready(service, key),
            Self::Managed(scope) => scope.ready(service, key),
        }
    }
}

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

pub(in crate::service) type Retain = Box<dyn FnOnce(Uuid) + Send>;

pub(in crate::service) struct ReservedInput {
    scope: AdmissionScope,
    token: InputReservation,
    retain: Retain,
}

impl ReservedInput {
    pub(super) fn stationary(&self) -> Option<Arc<Scope>> {
        match &self.scope {
            AdmissionScope::Stationary(scope) => Some(Arc::clone(scope)),
            AdmissionScope::Managed(_) => None,
        }
    }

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
        let scope = Scope::capture(self, &session, identity).ok_or(SubmitError::Denied)?;
        self.submit_reserved(
            session,
            input,
            AdmissionScope::Stationary(Arc::new(scope)),
            retain,
        )
        .await
    }

    /// Admit an input to an existing registered root with ordinary engine policy.
    /// The trusted host must check ownership and controller authority immediately
    /// before calling. The reader grants neither authority nor approval rights.
    ///
    /// # Errors
    /// As for [`Self::submit_text_input`]. Pending mutations, custom bindings,
    /// child sessions and changes of graph or configuration fail closed.
    pub async fn submit_session_input(
        self: &Arc<Self>,
        session: SessionKey,
        input: String,
        identity: InputIdentity,
        retain: impl FnOnce(Uuid, ObservedTurn) + Send + 'static,
    ) -> Result<Uuid, SubmitError> {
        let scope =
            managed::Managed::capture(self, &session, identity).ok_or(SubmitError::Denied)?;
        self.submit_reserved(session, input, AdmissionScope::Managed(scope), retain)
            .await
    }

    async fn submit_reserved(
        self: &Arc<Self>,
        session: SessionKey,
        input: String,
        scope: AdmissionScope,
        retain: impl FnOnce(Uuid, ObservedTurn) + Send + 'static,
    ) -> Result<Uuid, SubmitError> {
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
        let identity = scope.identity();
        let token = match stats.input_receipts.reserve(
            &identity.issuer,
            &identity.invocation,
            identity.fingerprint,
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
            .reserve_for(matches!(&scope, AdmissionScope::Managed(_)))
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
                scope,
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

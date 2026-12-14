//! The exact registered session and already materialized route. No discovery
//! or credential resolution is permitted to prove a stationary input scope.
use super::{Arc, InputAdmission, InputIdentity, Service, ServiceError, SessionKey, Uuid};
use crate::{
    ModelSpec,
    service::configuration::{ConfigReservation, RuntimeConfiguration},
};
use norte_code_core::session_stats::ModelSelection;

pub(in crate::service::turn) struct Scope {
    engine: norte::SessionId,
    state: Arc<RuntimeConfiguration>,
    selection: ModelSelection,
    pub(super) identity: InputIdentity,
}

impl Scope {
    pub(super) fn capture(
        service: &Service,
        key: &SessionKey,
        identity: InputIdentity,
    ) -> Option<Self> {
        let state = service.configuration.active();
        let (engine, selection) = service
            .sessions
            .read(key, |r| (r.id(), r.durable.model_selection))?;
        Some(Self {
            engine,
            state,
            selection,
            identity,
        })
    }

    // Restrict this embedding to one already materialized default route.
    // A different pinned route or a stale recorded spec cannot be certified.
    pub(in crate::service::turn) fn reference(
        &self,
    ) -> Result<(norte::SessionId, &ModelSpec), ServiceError> {
        let profile = self.state.default_profile();
        let spec = self
            .state
            .default_spec
            .as_ref()
            .ok_or(ServiceError::TurnGateClosed)?;
        if spec.provider.trim().is_empty()
            || spec.model.trim().is_empty()
            || (self.state.routes_validated
                && self.selection == ModelSelection::Profile
                && (profile.default_provider.as_ref() != Some(&spec.provider)
                    || profile.default_model.as_ref() != Some(&spec.model)))
        {
            return Err(ServiceError::TurnGateClosed);
        }
        Ok((self.engine, spec))
    }

    pub(super) fn matches(&self, service: &Service, key: &SessionKey) -> bool {
        let state = service.configuration.active();
        Arc::ptr_eq(&state, &self.state)
            && state.revision() == self.state.revision()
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
    pub(super) fn ready(&self, service: &Service, key: &SessionKey) -> bool {
        self.stationary(service, key, None)
    }

    fn stationary(&self, service: &Service, key: &SessionKey, pending: Option<u64>) -> bool {
        let Ok((_, route)) = self.reference() else {
            return false;
        };
        let profile = self.state.default_profile();
        self.matches(service, key)
            && !profile.compaction.enabled
            && profile.retry.max_attempts == 0
            && !profile.skills.enabled
            && service.interceptors.is_empty()
            && service.plugin_configuration.get().is_none()
            && self.state.plugin_tools().is_empty()
            && profile.plugins.is_empty()
            && profile.delegates.is_empty()
            && profile.mcp_servers.is_empty()
            && profile.extensions.is_empty()
            && service.sessions.read(key, |record| {
                let mut ceiling = record.durable.tool_selection.clone();
                ceiling.restrict(&profile.tools.enabled, &profile.tools.disabled);
                ceiling.denies_all()
                    && record.durable.model_selection == self.selection
                    && record
                        .durable
                        .spec
                        .as_ref()
                        .is_some_and(|spec| spec.same_fixed_route(route))
                    && record.phase().is_idle()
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
            && Arc::ptr_eq(&self.state, &service.configuration.active())
    }

    // Only synchronous engine preparation, not stream opening.
    pub(in crate::service::turn) fn reserve_build(
        &self,
        service: &Service,
        key: &SessionKey,
        turn: u64,
        execution: Uuid,
    ) -> Result<(ConfigReservation, (u64, &ModelSpec)), ServiceError> {
        let reservation = service.configuration.reserve(&self.state)?;
        let route = self.accepted_route(service, key, turn, execution)?;
        Ok((reservation, route))
    }

    // The running owner must still see its own accepted receipt. Never publish
    // or dispatch a reservation produced by a failed lookup on this copy.
    pub(in crate::service::turn) fn accepted_route(
        &self,
        service: &Service,
        key: &SessionKey,
        turn: u64,
        execution: Uuid,
    ) -> Result<(u64, &ModelSpec), ServiceError> {
        if service.turns.active_lease(key, turn).is_none()
            || !self.stationary(service, key, Some(turn))
        {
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
            }) if id == execution && ordinal.get() == turn => {
                Ok((self.state.revision(), self.reference()?.1))
            }
            _ => Err(ServiceError::TurnGateClosed),
        }
    }
}

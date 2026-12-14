//! Scope for the ordinary registered root. No graph rebinding or alias
//! resolution: changes between admission and acceptance require reconciliation.
use super::{Arc, InputIdentity, Service, SessionKey};
use crate::service::configuration::RuntimeConfiguration;

pub(super) struct Managed {
    engine: norte::SessionId,
    profile: String,
    state: Arc<RuntimeConfiguration>,
    pub(super) identity: InputIdentity,
}

impl Managed {
    pub(super) fn capture(
        service: &Service,
        key: &SessionKey,
        identity: InputIdentity,
    ) -> Option<Self> {
        let state = service.configuration.active();
        let (engine, profile) = service.sessions.read(key, |record| {
            (record.id(), record.durable.agent_profile.clone())
        })?;
        let profile = profile?;
        state.profile(&profile)?;
        Some(Self {
            engine,
            profile,
            state,
            identity,
        })
    }

    pub(super) fn matches(&self, service: &Service, key: &SessionKey) -> bool {
        Arc::ptr_eq(&self.state, &service.configuration.active())
            && service.sessions.read(key, |record| {
                record.id() == self.engine
                    && record.durable.agent_profile.as_ref() == Some(&self.profile)
                    && record.durable.agent_binding.is_none()
                    && record.durable.delegation.parent_client.is_none()
                    && !record.live.fixed_text
                    && !record.durable.imported_suspended
                    && record.durable.imported_from.is_none()
            }) == Some(true)
    }

    pub(super) fn ready(&self, service: &Service, key: &SessionKey) -> bool {
        self.matches(service, key)
            && service.sessions.read(key, |record| {
                record.phase().is_idle()
                    && !record.live.compacting
                    && record.durable.pending_terminal_turn.is_none()
                    && record.durable.pending_model.is_none()
                    && record.durable.pending_reasoning.is_none()
                    && record.live.pending_steers.is_empty()
                    && !record.live.delegator_suspended
            }) == Some(true)
    }
}

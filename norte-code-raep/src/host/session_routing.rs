//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use norte_code_agent::Service;
use std::sync::Arc;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    pub(crate) fn service_for_session(&self, session_id: &str) -> Result<Arc<Service>, HostError> {
        let agent_id = self.agent_for_session(session_id);
        self.service_for_agent(&agent_id)
    }
    pub(crate) fn agent_for_session(&self, session_id: &str) -> String {
        self.session_owner(session_id)
    }
    /// The agent that created the session, when the services know.
    ///
    /// A service whose own record says it made the session wins. Otherwise the
    /// store is the tie-breaker: in a multi-agent host every service sees the
    /// shared records, so a stored profile is only trusted when it names the
    /// service's key; an in-memory service with its own store remaining unique
    /// is also honoured.
    pub(crate) fn session_owner(&self, session_id: &str) -> String {
        let key = norte_code_wire::SessionKey::new(session_id);
        let stored = |service: &Arc<Service>| service.stored_agent_profile(&key);
        if let Some(agent_id) = self.services.iter().find_map(|(agent_id, service)| {
            stored(service)
                .flatten()
                .filter(|profile| profile == agent_id)
                .map(|_| agent_id.clone())
        }) {
            return agent_id;
        }
        let holders = self
            .services
            .iter()
            .filter(|(_, service)| stored(service).is_some())
            .map(|(agent_id, _)| agent_id.to_owned())
            .collect::<Vec<_>>();
        if let [agent_id] = holders.as_slice() {
            return agent_id.clone();
        }
        self.services
            .iter()
            .find_map(|(_, service)| stored(service))
            .flatten()
            .unwrap_or_else(|| self.config.agent_id.clone())
    }
}

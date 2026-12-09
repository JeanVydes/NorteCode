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
    /// The agent that created the session.
    ///
    /// The session's own stored profile is the answer; a session that has none
    /// (or is not known) belongs to the host's default agent.
    pub(crate) fn session_owner(&self, session_id: &str) -> String {
        let key = norte_code_wire::SessionKey::new(session_id);
        self.runtime
            .service
            .stored_agent_profile(&key)
            .flatten()
            .unwrap_or_else(|| self.runtime.default_agent().to_owned())
    }
}

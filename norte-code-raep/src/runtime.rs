//! The runtime one host serves: one service, and the agent profiles it may
//! run sessions as.
//!
//! A profile is configuration with a name - the model, tools, prompts and
//! delegation policy an agent runs with - not a second runtime. Keeping one
//! service per agent meant several copies of the same session table, the same
//! turn book and the same job registry, restored from the same files, and a
//! routing step that had to guess which copy owned a session. The session says
//! which profile it was created under; the runtime resolves that profile when
//! it admits a turn.

use std::collections::BTreeMap;

use norte_code_config::Agent;

/// One runtime and the profiles it serves.
pub struct AgentRuntime {
    /// The service every session of every profile runs through.
    pub service: std::sync::Arc<norte_code_agent::Service>,
    /// The id a request that names no agent gets.
    default: String,
    pub(crate) reads: std::sync::Arc<[norte_code_plugin_host::PreparedAction]>,
}

impl AgentRuntime {
    /// Builds a runtime from the profiles and the service that serves them.
    ///
    /// # Errors
    ///
    /// Returns an error when the default agent is not one of `profiles`.
    pub fn new(
        service: std::sync::Arc<norte_code_agent::Service>,
        profiles: BTreeMap<String, Agent>,
        default: impl Into<String>,
    ) -> Result<Self, String> {
        Self::from_service(service.with_agent_profiles(profiles), default.into())
    }

    pub(crate) fn from_service(
        service: std::sync::Arc<norte_code_agent::Service>,
        default: String,
    ) -> Result<Self, String> {
        if service.configured_profile(&default).is_none() {
            return Err(format!("no service configured for agent `{default}`"));
        }
        Ok(Self {
            service,
            default,
            reads: Default::default(),
        })
    }

    /// The id a request that names no agent gets.
    #[must_use]
    pub fn default_agent(&self) -> &str {
        &self.default
    }

    /// The profile an agent id names, empty meaning the default.
    ///
    /// # Errors
    ///
    /// Returns the id that is not configured.
    pub fn profile(&self, agent_id: &str) -> Result<Agent, String> {
        let requested = if agent_id.is_empty() {
            &self.default
        } else {
            agent_id
        };
        self.service
            .configured_profile(requested)
            .ok_or_else(|| format!("unknown agent `{requested}`"))
    }

    /// Every configured profile id, sorted.
    #[must_use]
    pub fn agent_ids(&self) -> Vec<String> {
        self.service.configured_profile_ids()
    }
}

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
    /// The profiles by id, the default first.
    profiles: BTreeMap<String, Agent>,
    /// The id a request that names no agent gets.
    default: String,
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
        let default = default.into();
        if !profiles.contains_key(&default) {
            return Err(format!("no service configured for agent `{default}`"));
        }
        // The service is the one that resolves a profile when it admits a turn,
        // so it holds the same map this runtime serves: one source, installed
        // once, instead of two copies that can disagree.
        let service = service.with_agent_profiles(profiles.clone());
        Ok(Self {
            service,
            profiles,
            default,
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
    pub fn profile(&self, agent_id: &str) -> Result<&Agent, String> {
        let requested = if agent_id.is_empty() {
            &self.default
        } else {
            agent_id
        };
        self.profiles
            .get(requested)
            .ok_or_else(|| format!("unknown agent `{requested}`"))
    }

    /// Every configured profile id, sorted.
    #[must_use]
    pub fn agent_ids(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }

    /// The profiles themselves.
    #[must_use]
    pub fn profiles(&self) -> &BTreeMap<String, Agent> {
        &self.profiles
    }
}

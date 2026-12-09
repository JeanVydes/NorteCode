//! The service file: its agents and their defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::loading::{invalid, merge, read_value};
use super::{Agent, CONFIG_VERSION, ConfigError, RaepLimitsConfig};

/// Server configuration containing the available agents.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
#[schemars(rename = "ServiceConfig")]
pub struct ServiceConfig {
    /// Schema revision. Must be [`CONFIG_VERSION`].
    pub version: u32,
    /// Agent selected for new RAEP attachments.
    pub default_agent: String,
    /// Agents exposed by the service.
    pub agents: Vec<Agent>,
    /// Capacity and retention limits owned by the RAEP host.
    pub raep_limits: RaepLimitsConfig,
    /// Mandatory host and workspace tool policy with separate origins.
    pub tool_policy: super::ScopedToolPolicy,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            default_agent: "norte-code".to_owned(),
            agents: vec![Agent::default()],
            raep_limits: RaepLimitsConfig::default(),
            tool_policy: super::ScopedToolPolicy::default(),
        }
    }
}

impl ServiceConfig {
    /// Returns the configured default agent.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the service has no valid default agent.
    pub fn default_agent(&self) -> Result<Agent, ConfigError> {
        self.agents
            .iter()
            .find(|agent| agent.id == self.default_agent)
            .cloned()
            .ok_or_else(|| {
                invalid(
                    "default_agent",
                    format!("does not name an agent: {}", self.default_agent),
                )
            })
    }

    /// Reads a service file as it is written, without merging or validating it.
    ///
    /// A tool that edits `service.json` in place needs the file's own text, not
    /// the merged view the server runs with, so this parses it as the typed
    /// configuration and returns both that and the raw value to write back.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the file is unreadable or malformed.
    pub fn read(path: &Path) -> Result<(Self, Value), ConfigError> {
        let value = read_value(path)?;
        let service: Self =
            serde_json::from_value(value.clone()).map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
        Ok((service, value))
    }

    /// Loads and validates a server configuration from user and project files.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when a file is unreadable, malformed or invalid.
    pub fn load(user: Option<&Path>, project: Option<&Path>) -> Result<Self, ConfigError> {
        let mut value = Value::Object(serde_json::Map::new());
        if let Some(path) = user
            && path.exists()
        {
            let raw = read_value(path)?;
            if raw
                .get("tool_policy")
                .and_then(|p| p.get("workspace"))
                .is_some()
            {
                return Err(invalid(
                    "tool_policy.workspace",
                    "workspace policy belongs to the bound project's service file; use tool_policy.host for host restrictions",
                ));
            }
            merge(&mut value, raw);
        }
        if let Some(path) = project
            && path.exists()
        {
            let raw = read_value(path)?;
            if let Some(policy) = raw.get("tool_policy")
                && (!policy.is_object() || policy.get("host").is_some())
            {
                return Err(invalid(
                    "tool_policy.host",
                    "the project may restrict its workspace, not replace the host policy",
                ));
            }
            merge(&mut value, raw);
        }
        let service: ServiceConfig = if value.get("agents").is_none() {
            let raep_limits = value
                .get("raep_limits")
                .map(|raw| {
                    serde_json::from_value(raw.clone()).map_err(|source| ConfigError::Parse {
                        path: PathBuf::from("<service.json>"),
                        source,
                    })
                })
                .transpose()?
                .unwrap_or_default();
            let tool_policy = value
                .get("tool_policy")
                .map(|raw| {
                    serde_json::from_value(raw.clone()).map_err(|source| ConfigError::Parse {
                        path: PathBuf::from("<service.json>"),
                        source,
                    })
                })
                .transpose()?
                .unwrap_or_default();
            let mut agent_value = value;
            if let Some(object) = agent_value.as_object_mut() {
                object.remove("raep_limits");
                object.remove("tool_policy");
            }
            let agent: Agent =
                serde_json::from_value(agent_value).map_err(|source| ConfigError::Parse {
                    path: PathBuf::from("<service.json>"),
                    source,
                })?;
            Self {
                version: agent.version,
                default_agent: agent.id.clone(),
                agents: vec![agent],
                raep_limits,
                tool_policy,
            }
        } else {
            serde_json::from_value(value).map_err(|source| ConfigError::Parse {
                path: PathBuf::from("<service.json>"),
                source,
            })?
        };
        service.validate()?;
        Ok(service)
    }

    /// Validates the service envelope and every agent.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming the first invalid field.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.version != CONFIG_VERSION {
            return Err(invalid(
                "version",
                format!(
                    "expected {CONFIG_VERSION}, found {}; migrate the file",
                    self.version
                ),
            ));
        }
        if self.agents.is_empty() {
            return Err(invalid("agents", "must contain at least one agent"));
        }
        self.raep_limits.validate()?;
        let mut ids = std::collections::BTreeSet::new();
        for agent in &self.agents {
            agent.validate()?;
            if !ids.insert(agent.id.clone()) {
                return Err(invalid(
                    "agents.id",
                    format!("duplicate agent id `{}`", agent.id),
                ));
            }
        }
        for agent in &self.agents {
            let mut delegates = std::collections::BTreeSet::new();
            for delegate in &agent.delegates {
                if !ids.contains(delegate) {
                    return Err(invalid(
                        format!("agents.{}.delegates", agent.id),
                        format!("does not name a configured agent: {delegate}"),
                    ));
                }
                if !delegates.insert(delegate) {
                    return Err(invalid(
                        format!("agents.{}.delegates", agent.id),
                        format!("duplicate delegate `{delegate}`"),
                    ));
                }
            }
            if let Some(subagent) = &agent.default_subagent_delegation
                && !ids.contains(subagent)
            {
                return Err(invalid(
                    format!("agents.{}.default_subagent_delegation", agent.id),
                    format!("does not name a configured agent: {subagent}"),
                ));
            }
            if let Some(subagent) = &agent.default_subagent_delegation
                && !delegates.contains(subagent)
            {
                return Err(invalid(
                    format!("agents.{}.default_subagent_delegation", agent.id),
                    format!("default subagent `{subagent}` must also appear in delegates"),
                ));
            }
        }
        self.default_agent()?;
        Ok(())
    }
}

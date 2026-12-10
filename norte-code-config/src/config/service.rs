//! The service file: its agents and their defaults.

use std::path::Path;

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
    #[schemars(extend("const" = CONFIG_VERSION))]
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
        Self::from_document(Self::merge_sources(user, project)?)
    }

    /// Checks the effective startup document and also diagnoses ignored keys.
    ///
    /// # Errors
    ///
    /// Returns source, type, policy and validation errors without writing any files.
    pub fn check_sources(user: Option<&Path>, project: Option<&Path>) -> Result<Self, ConfigError> {
        Self::inspect_document(Self::merge_sources(user, project)?)
    }

    fn merge_sources(user: Option<&Path>, project: Option<&Path>) -> Result<Value, ConfigError> {
        let mut value = Value::Object(serde_json::Map::new());
        if let Some(path) = user {
            let raw = match read_value(path) {
                Err(ConfigError::Read { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    super::loading::read_text(super::paths::DEFAULT_SERVICE_JSON)?
                }
                result => result?,
            };
            Self::check_user_source(&raw)?;
            merge(&mut value, raw);
        }
        if let Some(path) = project
            && path.exists()
        {
            let raw = read_value(path)?;
            if let Some(limits) = raw.get("raep_limits")
                && (!limits.is_object() || limits.get("max_concurrent_subagents_global").is_some())
            {
                return Err(invalid(
                    "raep_limits.max_concurrent_subagents_global",
                    "the global child budget belongs to the host configuration, not the workspace",
                ));
            }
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
        Ok(value)
    }

    fn check_user_source(raw: &Value) -> Result<(), ConfigError> {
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
        Ok(())
    }

    /// Validates a proposed host service file without writing the proposal to disk.
    ///
    /// # Errors
    ///
    /// Returns the same source-policy, shape and configuration errors as startup.
    pub fn from_user_document(value: Value) -> Result<Self, ConfigError> {
        Self::check_user_source(&value)?;
        Self::inspect_document(value)
    }

    /// Checks a standalone host document with the same size bound as startup.
    ///
    /// # Errors
    ///
    /// Returns an error when the named document cannot be read or validated.
    pub fn check_user_file(file: &Path) -> Result<Self, ConfigError> {
        Self::from_user_document(read_value(file)?)
    }

    fn inspect_document(value: Value) -> Result<Self, ConfigError> {
        let config = Self::from_document(value.clone())?;
        super::diagnostic::check_keys(value)?;
        Ok(config)
    }

    /// Decodes the effective service; reports incompatible shapes without values.
    fn from_document(value: Value) -> Result<Self, ConfigError> {
        fn decode<T: serde::de::DeserializeOwned + schemars::JsonSchema>(
            value: Value,
            prefix: &str,
        ) -> Result<T, ConfigError> {
            serde_path_to_error::deserialize(value).map_err(|error| {
                let suffix = norte_code_wire::document::field_path::<T>(error.path());
                let field = match (prefix.is_empty(), suffix.as_str()) {
                    (true, ".") => "service".to_owned(),
                    (true, _) => suffix,
                    (false, ".") => prefix.to_owned(),
                    _ => format!("{prefix}.{suffix}"),
                };
                invalid(
                    field,
                    "value does not match the service configuration schema",
                )
            })
        }
        let service: ServiceConfig = if value.get("agents").is_none() {
            let raep_limits = value
                .get("raep_limits")
                .map(|raw| decode(raw.clone(), "raep_limits"))
                .transpose()?
                .unwrap_or_default();
            let tool_policy = value
                .get("tool_policy")
                .map(|raw| decode(raw.clone(), "tool_policy"))
                .transpose()?
                .unwrap_or_default();
            let mut agent_value = value;
            if let Some(object) = agent_value.as_object_mut() {
                object.remove("raep_limits");
                object.remove("tool_policy");
            }
            Agent::default_flat_identity(&mut agent_value);
            let agent: Agent = decode(agent_value, "")?;
            Self {
                version: agent.version,
                default_agent: agent.id.clone(),
                agents: vec![agent],
                raep_limits,
                tool_policy,
            }
        } else {
            decode(value, "")?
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
        for (index, agent) in self.agents.iter().enumerate() {
            agent.validate().map_err(|error| match error {
                ConfigError::Invalid { path, message } => {
                    invalid(format!("agents[{index}].{path}"), message)
                }
                other => other,
            })?;
            if !ids.insert(agent.id.clone()) {
                return Err(invalid(
                    format!("agents[{index}].id"),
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

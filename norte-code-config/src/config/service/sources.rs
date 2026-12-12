//! Merge the trusted service document and its named workspace, preserving their separate authority.
use super::{ConfigError, ServiceConfig, invalid};
use crate::config::{
    PluginPolicyConfig,
    loading::{merge, read_text, read_value},
    paths::DEFAULT_SERVICE_JSON,
};
use serde_json::Value;
use std::path::Path;

impl ServiceConfig {
    pub(super) fn merge_sources(
        user: Option<&Path>,
        project: Option<&Path>,
    ) -> Result<Value, ConfigError> {
        let mut value = Value::Object(serde_json::Map::new());
        if let Some(path) = user {
            let raw = match read_value(path) {
                Err(ConfigError::Read { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    read_text(DEFAULT_SERVICE_JSON)?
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
            value = Self::merge_workspace(value, raw)?;
        }
        Ok(value)
    }

    /// A workspace may narrow a profile's plugin grants, never copy them to another identity.
    pub(in crate::config) fn merge_workspace(
        host: Value,
        overlay: Value,
    ) -> Result<Value, ConfigError> {
        if overlay.get("fixed_recipes").is_some() {
            return Err(invalid(
                "fixed_recipes",
                "fixed recipes belong to the operator",
            ));
        }
        if overlay.get("plugin_composition").is_some() {
            return Err(invalid(
                "plugin_composition",
                "plugin composition belongs to the trusted host configuration",
            ));
        }
        let mut effective = host.clone();
        merge(&mut effective, overlay);
        if declares_plugins(&effective) {
            let proposed = Self::from_document(effective.clone())?;
            if proposed
                .agents
                .iter()
                .any(|a| a.plugins.values().any(PluginPolicyConfig::grants_any))
            {
                let trusted = Self::from_document(host)?;
                for agent in &proposed.agents {
                    let base = trusted.agents.iter().find(|a| a.id == agent.id);
                    if agent.plugins.iter().any(|(id, policy)| {
                        policy.grants_any()
                            && !base
                                .and_then(|a| a.plugins.get(id))
                                .is_some_and(|ceiling| policy.within(ceiling))
                    }) {
                        return Err(invalid(
                            "plugins",
                            "workspace permissions cannot exceed those of the same agent and plugin in the trusted host profile",
                        ));
                    }
                }
            }
        }
        Ok(effective)
    }

    pub(super) fn check_user_source(raw: &Value) -> Result<(), ConfigError> {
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
}

fn declares_plugins(document: &Value) -> bool {
    document.get("plugins").is_some()
        || document
            .get("agents")
            .and_then(Value::as_array)
            .is_some_and(|agents| agents.iter().any(|a| a.get("plugins").is_some()))
}

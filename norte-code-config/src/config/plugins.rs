//! Per-plugin permissions stored in the agent configuration.

use norte_code_wire::plugin_manifest::PluginCapability;
use std::collections::{BTreeMap, BTreeSet};

use norte_code_wire::PluginId;
use serde::{Deserialize, Serialize};

/// What one plugin is allowed to ask the host to do.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PluginPolicyConfig {
    /// Whether this plugin may request user-role messages.
    pub allow_user_messages: bool,
    /// Host-mediated operations allowed for this plugin in the current agent profile.
    /// Empty by default. A manifest declaration is also required at invocation.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub capabilities: BTreeSet<PluginCapability>,
}

/// Plugin permissions, keyed by the name the plugin reports.
pub type PluginPolicies = BTreeMap<PluginId, PluginPolicyConfig>;

/// Whether a named plugin may request user-role messages.
#[must_use]
pub fn allows_user_messages(policies: &PluginPolicies, plugin: &PluginId) -> bool {
    policies
        .get(plugin)
        .is_some_and(|policy| policy.allow_user_messages)
}

/// Checks only the operation ceiling of the effective profile, not invocation authority.
#[must_use]
pub fn allows_capability(
    policies: &PluginPolicies,
    plugin: &PluginId,
    capability: PluginCapability,
) -> bool {
    policies
        .get(plugin)
        .is_some_and(|p| p.capabilities.contains(&capability))
}
impl PluginPolicyConfig {
    pub(super) fn within(&self, host: &Self) -> bool {
        (!self.allow_user_messages || host.allow_user_messages)
            && self.capabilities.is_subset(&host.capabilities)
    }
    pub(super) fn narrow(&mut self, host: &Self) {
        self.allow_user_messages &= host.allow_user_messages;
        self.capabilities.retain(|c| host.capabilities.contains(c));
    }
    pub(super) fn grants_any(&self) -> bool {
        self.allow_user_messages || !self.capabilities.is_empty()
    }
}

/// Reads one declarative manifest without installing or loading native code.
///
/// # Errors
/// Returns the location of a malformed field without echoing its value.
pub fn read_plugin_manifest(
    path: &std::path::Path,
) -> Result<norte_code_wire::plugin_manifest::PluginManifest, super::ConfigError> {
    use norte_code_wire::plugin_manifest::PluginManifest;
    let raw = super::loading::read_limited(path, 64 * 1024).map_err(|source| {
        super::ConfigError::Read {
            path: path.to_owned(),
            source,
        }
    })?;
    let mut decoder = serde_json::Deserializer::from_str(&raw);
    let manifest = serde_path_to_error::deserialize(&mut decoder).map_err(|e| {
        super::loading::invalid(
            norte_code_wire::document::field_path::<PluginManifest>(e.path()),
            "invalid plugin manifest; check field types and the supported vocabulary",
        )
    })?;
    decoder
        .end()
        .map_err(|_| super::loading::invalid("manifest", "unexpected trailing content"))?;
    Ok(manifest)
}

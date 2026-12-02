//! The tool selection frozen for a session, independent of tool availability.

use std::collections::BTreeSet;

use norte_code_protocol::config::ToolsConfig;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct ToolSelection {
    // None allows any available tool. Some(empty) allows none (e.g. after
    // intersecting a child's list with a disjoint parent list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enabled_tools: Option<BTreeSet<String>>,
    // Preserve the existing stored-stats key for older sessions.
    #[serde(default)]
    disabled_tools: BTreeSet<String>,
}

impl ToolSelection {
    pub(super) fn allows(&self, name: &str) -> bool {
        self.enabled_tools
            .as_ref()
            .is_none_or(|enabled| enabled.contains(name))
            && !self.disabled_tools.contains(name)
    }

    pub(super) fn restrict(&mut self, config: &ToolsConfig) {
        if !config.enabled.is_empty() {
            if let Some(enabled) = &mut self.enabled_tools {
                enabled.retain(|name| config.enabled.contains(name));
            } else {
                self.enabled_tools = Some(config.enabled.iter().cloned().collect());
            }
        }
        self.disabled_tools.extend(config.disabled.iter().cloned());
    }

    pub(super) fn disable(&mut self, name: &str) {
        self.disabled_tools.insert(name.to_owned());
    }
}

impl From<&ToolsConfig> for ToolSelection {
    fn from(config: &ToolsConfig) -> Self {
        let mut selection = Self::default();
        selection.restrict(config);
        selection
    }
}

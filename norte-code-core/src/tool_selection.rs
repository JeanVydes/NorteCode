//! The tool selection frozen for a session, independent of tool availability.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Frozen allowlist and denylist, preserved independently of installed tools.
#[derive(Clone, Debug, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct ToolSelection {
    // None allows any available tool. Some(empty) allows none (e.g. after
    // intersecting a child's list with a disjoint parent list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enabled_tools: Option<BTreeSet<String>>,
    // Preserve the existing stored-stats key for older sessions.
    #[serde(default)]
    disabled_tools: BTreeSet<String>,
}

impl ToolSelection {
    /// No registered tool is eligible, independent of future inventory.
    #[must_use]
    pub fn none() -> Self {
        Self {
            enabled_tools: Some(BTreeSet::new()),
            ..Self::default()
        }
    }

    /// An explicit empty allowlist, distinct from an unrestricted selection.
    #[must_use]
    pub fn has_empty_allowlist(&self) -> bool {
        self.enabled_tools.as_ref().is_some_and(BTreeSet::is_empty)
    }

    /// A finite allowlist with no eligible name, independent of installed tools.
    /// A denylist alone cannot rule out future tools.
    #[must_use]
    pub fn denies_all(&self) -> bool {
        self.enabled_tools
            .as_ref()
            .is_some_and(|enabled| enabled.is_subset(&self.disabled_tools))
    }

    /// Whether both lists permit this name.
    #[must_use]
    pub fn allows(&self, name: &str) -> bool {
        self.enabled_tools
            .as_ref()
            .is_none_or(|enabled| enabled.contains(name))
            && !self.disabled_tools.contains(name)
    }

    /// Intersects the allowlist and extends the denylist.
    pub fn restrict(&mut self, permitted: &[String], denied: &[String]) {
        if !permitted.is_empty() {
            if let Some(enabled) = &mut self.enabled_tools {
                enabled.retain(|name| permitted.contains(name));
            } else {
                self.enabled_tools = Some(permitted.iter().cloned().collect());
            }
        }
        self.disabled_tools.extend(denied.iter().cloned());
    }

    /// Denies a single tool in this session.
    pub fn disable(&mut self, name: &str) {
        self.disabled_tools.insert(name.to_owned());
    }
}

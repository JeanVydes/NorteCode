//! Tool rules that outlive one session.

use serde::{Deserialize, Serialize};

/// Approval rules that outlive one session.
///
/// A tool named in `deny` is refused, while a tool named in `allow` runs.
/// Denial wins when a tool is in both lists. These are deliberately tool-wide:
/// use `/allow` and `/deny` for session-scoped rules.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ApprovalsConfig {
    /// Tool names always allowed across sessions.
    pub allow: Vec<String>,
    /// Require a fresh, invocation-bound decision from a trusted responder.
    pub ask: Vec<String>,
    /// Tool names always denied across sessions.
    pub deny: Vec<String>,
}

/// A mandatory boundary, not a grant. An absent allowlist adds no restriction;
/// an explicit empty list disables every tool. Deny and fresh-ask always win.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ToolCeiling {
    /// Only these registered tool identities may be offered or admitted.
    pub only: Option<Vec<String>>,
    /// Tools that always require invocation-specific confirmation.
    pub ask: Vec<String>,
    /// Tools this authority prohibits.
    pub deny: Vec<String>,
}

impl ToolCeiling {
    fn empty(&self) -> bool {
        self.only.is_none() && self.ask.is_empty() && self.deny.is_empty()
    }
}

/// Distinct authorities activated with the host configuration. Project files
/// may supply only the workspace boundary; they cannot replace the host one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ScopedToolPolicy {
    /// Trusted user/host file only, across all agent profiles.
    #[serde(skip_serializing_if = "ToolCeiling::empty")]
    pub host: ToolCeiling,
    /// The policy attached to this service's workspace, not a caller-selected path.
    #[serde(skip_serializing_if = "ToolCeiling::empty")]
    pub workspace: ToolCeiling,
}

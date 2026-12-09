//! Named profile rules written at the configuration boundary.
use super::{ConfigError, edit_agent, invalid};
use crate::ApprovalsConfig;
use std::path::Path;

/// One edit of a tool rule that applies to a named profile.
#[derive(Clone, Copy)]
pub enum ApprovalEdit {
    /// Allow calls to the tool.
    Allow,
    /// Deny calls to the tool.
    Deny,
    /// Use the implicit default for the tool.
    Forget,
}

impl From<bool> for ApprovalEdit {
    fn from(allow: bool) -> Self {
        if allow { Self::Allow } else { Self::Deny }
    }
}

/// Writes the named profile's rules without changing any other profile.
///
/// # Errors
///
/// Returns a configuration error if the profile, rule, or file is invalid.
pub fn edit_agent_approval(
    path: &Path,
    agent: &str,
    tool: &str,
    edit: ApprovalEdit,
) -> Result<ApprovalsConfig, ConfigError> {
    let tool = tool.trim();
    if tool.is_empty() {
        return Err(invalid("approvals", "the tool name is empty"));
    }
    edit_agent(path, agent, |entry| {
        let mut rules: ApprovalsConfig = entry
            .get("approvals")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .map_err(|error| invalid("approvals", error.to_string()))?
            .unwrap_or_default();
        rules.allow.retain(|name| name != tool);
        rules.ask.retain(|name| name != tool);
        rules.deny.retain(|name| name != tool);
        match edit {
            ApprovalEdit::Allow => rules.allow.push(tool.to_owned()),
            ApprovalEdit::Deny => rules.deny.push(tool.to_owned()),
            ApprovalEdit::Forget => {}
        }
        entry.insert(
            "approvals".to_owned(),
            serde_json::to_value(&rules)
                .map_err(|error| invalid("approvals", error.to_string()))?,
        );
        Ok(rules)
    })
}

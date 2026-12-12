//! Agent configuration and policy edits.

use super::*;

/// One edit to an agent's settings.
///
/// Each variant names the field it owns, so an edit is a subset of the agent
/// and never a whole document written back: a client that changes the
/// compaction threshold cannot drop an MCP server it never read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentEdit {
    /// Allow or deny one tool.
    Approval {
        /// The tool.
        tool: String,
        /// Whether it is allowed.
        allow: bool,
        /// Where the rule applies.
        scope: RuleScope,
        /// The session a session rule belongs to; ignored for a global one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionKey>,
    },
    /// Forget a tool's rule.
    ForgetApproval {
        /// The tool.
        tool: String,
        /// Which rule to forget.
        scope: RuleScope,
        /// The session a session rule belongs to; ignored for a global one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionKey>,
    },
    /// Add, remove, enable or disable one MCP server.
    Mcp {
        /// What to do with it.
        action: McpAction,
    },
    /// Change one compaction setting.
    Compaction {
        /// The setting.
        setting: CompactionSetting,
    },
    /// Change one confinement setting.
    Confinement {
        /// The setting.
        setting: ConfinementSetting,
    },
}

/// One confinement setting and its new value.
///
/// Confinement is what bounds a tool: the workspace gate on its paths and the
/// sandbox around a shell command. Each is a separate switch because each
/// answers a different question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "setting", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConfinementSetting {
    /// Whether tool paths are confined to the workspace.
    WorkspaceOnly {
        /// The new value.
        workspace_only: bool,
    },
    /// Whether shell commands run in the platform sandbox.
    Sandbox {
        /// The new value.
        sandbox: bool,
    },
    /// Whether the sandboxed command may use the network.
    SandboxNetwork {
        /// The new value.
        network: bool,
    },
}

/// One change to an agent's MCP servers.
///
/// The same closed set the config holds: a server is a command with arguments
/// and environment, or a remote URL, and it is on or off. An edit names one
/// server and what to do with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpAction {
    /// Configure a server, replacing any entry of the same name.
    Add {
        /// The server's name.
        server: String,
        /// How it is reached.
        target: McpTarget,
        /// Whether it starts enabled.
        enabled: bool,
    },
    /// Forget a server.
    Remove {
        /// The server's name.
        server: String,
    },
    /// Start or stop using a configured server.
    SetEnabled {
        /// The server's name.
        server: String,
        /// Whether it is on.
        enabled: bool,
    },
}

/// How an MCP server is reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpTarget {
    /// A program speaking the protocol over its standard streams.
    Stdio {
        /// The program.
        command: String,
        /// Its arguments.
        #[serde(default)]
        args: Vec<String>,
        /// Extra environment for the child.
        #[serde(default)]
        env: std::collections::BTreeMap<String, String>,
    },
    /// A Streamable HTTP endpoint.
    Remote {
        /// The endpoint.
        url: String,
    },
}

/// When automatic compaction may run.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CompactionWhen {
    /// Only at an idle turn boundary.
    #[default]
    Idle,
    /// At the first safe request boundary inside a turn.
    Eager,
}

/// Where an approval rule applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleScope {
    /// This session only, kept with the session.
    Session,
    /// This agent, in its config file.
    Global,
    /// Nobody wrote a rule: the tool runs.
    Default,
}

/// One compaction setting and its new value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "setting", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompactionSetting {
    /// Whether compaction may run.
    Enabled {
        /// The new value.
        enabled: bool,
    },
    /// The used-context fraction that triggers it.
    Threshold {
        /// A fraction in `(0, 1]`.
        threshold: f64,
    },
    /// When it may run.
    Trigger {
        /// The trigger.
        trigger: CompactionWhen,
    },
    /// How many recent messages stay verbatim.
    KeepRecent {
        /// At least one.
        keep_recent: usize,
    },
}

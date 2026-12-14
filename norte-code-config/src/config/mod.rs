//! Norte Code configuration.
//!
//! Loads, validates and merges `service.json`: a user file plus an optional
//! per-project overlay, where the project wins. Every key has a documented
//! default, and a validation error names the field that is wrong.
//!
//! Secrets are not stored in `service.json`. A provider names the environment
//! variables it accepts (the catalogue's `environment_keys`); a host may install
//! a [`KeyStore`](crate::keys::KeyStore) to add the OS keyring and the 0600
//! `secrets.json` fallback. The key is resolved on demand into an [`ApiKey`],
//! whose `Debug` output is redacted.

#![forbid(unsafe_code)]

mod agent;
mod agent_binding;
#[cfg(test)]
mod agent_binding_tests;
mod agent_ceiling;
mod agent_edit;
mod agent_fields;
mod agent_identity;
mod approvals;
mod delegation;
mod diagnostic;
mod engine;
mod error;
mod interface;
mod key;
mod loading;
mod mcp;
mod mcp_limits;
mod paths;
mod plugins;
mod provider_http;
mod raep;
mod read_limits;
mod schema;
mod service;
mod skill_limits;
mod summary;
mod tools;

pub use agent::{Agent, AgentPatch};
pub use agent_binding::{AgentSelection, SessionAgentBinding};
pub use agent_edit::{
    ApprovalEdit, ConfinementEdit, McpEdit, agent_config_path, edit_agent_approval, edit_agent_mcp,
    set_agent_compaction, set_agent_confinement,
};
pub use approvals::{ApprovalsConfig, ScopedToolPolicy, ToolCeiling};
pub use delegation::{
    DEFAULT_CHILD_IDLE_TTL_S, DEFAULT_MAX_CONCURRENT_DELEGATES, DEFAULT_MAX_DELEGATION_DEPTH,
    DEFAULT_MAX_HELD_DELEGATOR_MESSAGES, DelegationConfig,
};
pub use engine::{CompactionConfig, ReasoningConfig, RetryConfig};
pub use error::{ConfigError, Loaded};
pub use interface::{
    ChartConfig, ChartDotSize, CliConfig, DiffStyle, LoadedCli, PromptProtocol, ServiceType,
};
pub use key::ApiKey;
pub use mcp::McpServerConfig;
pub use mcp_limits::{DEFAULT_MCP_REQUEST_TIMEOUT_MS, McpLimitsConfig};
pub use paths::atomic_write_with;
pub use paths::{
    add_user_mcp_server, ensure_user_cli_config, ensure_user_service_config, forget_user_approval,
    project_cli_path, project_config_path, remove_user_mcp_server, resolve_user_config_path,
    set_user_mcp_enabled, update_user_approval, update_user_default, user_cli_path,
    user_config_path,
};
pub use plugins::{
    PluginPolicies, PluginPolicyConfig, allows_capability, allows_user_messages,
    read_plugin_manifest,
};
pub use provider_http::{
    DEFAULT_CONNECT_MAX_RETRIES, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_REQUEST_TIMEOUT_MS,
    DEFAULT_STREAM_IDLE_TIMEOUT_MS, ProviderHttpConfig,
};
pub use raep::RaepLimitsConfig;
pub use read_limits::ReadLimitsConfig;
pub use schema::{config_schema, schema_json};
pub use service::{FixedRecipeConfig, ServiceConfig};
pub use skill_limits::SkillLimitsConfig;
pub use tools::{
    ConfinementConfig, DEFAULT_COMMAND_MAX_MODEL_BYTES, DEFAULT_PLUGIN_MESSAGE_MAX_BYTES,
    DEFAULT_PLUGIN_MESSAGES_PER_TURN, DEFAULT_SHELL_DEFAULT_TIMEOUT_MS,
    DEFAULT_SHELL_MAX_TIMEOUT_MS, DEFAULT_VERBOSE_TOOL_OUTPUT_CHARS, MAX_SHELL_TIMEOUT_MS,
    PluginMessagesConfig, SandboxConfig, ShellLimitsConfig, SkillsConfig, ToolsConfig,
};

/// The only config schema revision this build understands.
pub const CONFIG_VERSION: u32 = 1;

/// Largest config file accepted.
const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// The selected agent configuration used by the engine.
pub type Config = Agent;

#[cfg(test)]
#[path = "../../tests/unit/config/config.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/config/ui.rs"]
mod ui_tests;

#[cfg(test)]
#[path = "../../tests/unit/config/subagent.rs"]
mod subagent_tests;

//! Editing one agent in `service.json` from a client request.
//!
//! Every edit of an agent goes through here: an approval rule, an MCP server's
//! on/off state, or one compaction setting. The document is read, the named
//! agent is found by name, only the requested field is replaced, and the whole
//! file is written back atomically. Nothing else in the file is touched, so an
//! edit is a subset of the agent and never a rewrite of it.
//!
//! The agent is addressed by name, never by position: the same file holds
//! several, and an index would change meaning as soon as one is added.

mod approval;
pub use approval::{ApprovalEdit, edit_agent_approval};

use std::path::Path;

use serde_json::Value;

use super::ConfigError;
use super::loading::{invalid, read_value};
use super::mcp::McpServerConfig;

/// The file a change to an agent is written to.
///
/// The path the process was started with wins, so `--config FILE` is the file
/// that is edited; the platform user path is the fallback.
#[must_use]
pub fn agent_config_path(explicit: Option<&Path>) -> Option<std::path::PathBuf> {
    explicit
        .map(Path::to_path_buf)
        .or_else(super::user_config_path)
}

/// One change to an agent's MCP servers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpEdit {
    /// Configure a server, replacing any entry of the same name.
    Add {
        /// The server's name.
        server: String,
        /// How it is reached.
        target: norte_code_wire::McpTarget,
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

/// Applies one MCP change to `agent`.
///
/// Only the named server is touched: adding one replaces just that entry,
/// removing one deletes just it, and the rest of the map, and of the file,
/// stays as it was.
///
/// # Errors
///
/// Returns [`ConfigError`] when the file cannot be read or written, when no
/// agent has that name, when a server to change is not configured, or when the
/// stored `mcpServers` is not an object.
pub fn edit_agent_mcp(path: &Path, agent: &str, edit: &McpEdit) -> Result<(), ConfigError> {
    edit_agent(path, agent, |entry| {
        let servers = entry
            .entry("mcpServers")
            .or_insert_with(|| Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .ok_or_else(|| invalid("mcpServers", "must be a JSON object"))?;
        match edit {
            McpEdit::Add {
                server,
                target,
                enabled,
            } => {
                let mut configured = McpServerConfig {
                    enabled: *enabled,
                    ..McpServerConfig::default()
                };
                match target {
                    norte_code_wire::McpTarget::Stdio { command, args, env } => {
                        configured.command.clone_from(command);
                        configured.args.clone_from(args);
                        configured.env.clone_from(env);
                    }
                    norte_code_wire::McpTarget::Remote { url } => {
                        configured.url = Some(url.clone());
                    }
                }
                servers.insert(
                    server.clone(),
                    serde_json::to_value(configured)
                        .map_err(|error| invalid("mcpServers", error.to_string()))?,
                );
            }
            McpEdit::Remove { server } => {
                if servers.remove(server).is_none() {
                    return Err(invalid("mcpServers", format!("no server named `{server}`")));
                }
            }
            McpEdit::SetEnabled { server, enabled } => {
                let target = servers
                    .get_mut(server)
                    .ok_or_else(|| invalid("mcpServers", format!("no server named `{server}`")))?
                    .as_object_mut()
                    .ok_or_else(|| invalid("mcpServers", format!("`{server}` is not an object")))?;
                target.insert("enabled".to_owned(), Value::Bool(*enabled));
            }
        }
        Ok(())
    })
}

/// The confinement settings a client may edit, already validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfinementEdit {
    /// Whether tool paths are confined to the workspace.
    WorkspaceOnly(bool),
    /// Whether shell commands run in the platform sandbox.
    Sandbox(bool),
    /// Whether the sandbox may use the network.
    SandboxNetwork(bool),
}

/// Applies one confinement setting to `agent`.
///
/// `sandbox_network` only means anything with the sandbox on, but it is stored
/// either way: turning the sandbox off and on again should not lose the answer
/// the person gave about the network.
///
/// # Errors
///
/// Returns [`ConfigError`] when no agent has that name or the file cannot be
/// read or written.
pub fn set_agent_confinement(
    path: &Path,
    agent: &str,
    edit: ConfinementEdit,
) -> Result<(), ConfigError> {
    edit_agent(path, agent, |entry| {
        let tools = entry
            .entry("tools")
            .or_insert_with(|| Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .ok_or_else(|| invalid("tools", "must be a JSON object"))?;
        let confinement = tools
            .entry("confinement")
            .or_insert_with(|| Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .ok_or_else(|| invalid("tools.confinement", "must be a JSON object"))?;
        match edit {
            ConfinementEdit::WorkspaceOnly(workspace_only) => {
                confinement.insert("workspace_only".to_owned(), Value::Bool(workspace_only));
            }
            ConfinementEdit::Sandbox(sandbox) | ConfinementEdit::SandboxNetwork(sandbox) => {
                let key = if edit == ConfinementEdit::Sandbox(sandbox) {
                    "enabled"
                } else {
                    "network"
                };
                confinement
                    .entry("sandbox")
                    .or_insert_with(|| Value::Object(serde_json::Map::new()))
                    .as_object_mut()
                    .ok_or_else(|| invalid("tools.confinement.sandbox", "must be a JSON object"))?
                    .insert(key.to_owned(), Value::Bool(sandbox));
            }
        }
        Ok(())
    })
}

/// Applies one compaction setting to `agent`.
///
/// # Errors
///
/// Returns [`ConfigError`] when a value is out of range, when no agent has
/// that name, or when the file cannot be read or written.
pub fn set_agent_compaction(
    path: &Path,
    agent: &str,
    edit: norte_code_wire::CompactionSetting,
) -> Result<(), ConfigError> {
    if let norte_code_wire::CompactionSetting::Threshold { threshold } = edit
        && !(threshold > 0.0 && threshold <= 1.0)
    {
        return Err(invalid(
            "compaction.threshold",
            "must be a fraction in (0, 1]",
        ));
    }
    if let norte_code_wire::CompactionSetting::KeepRecent { keep_recent: keep } = edit
        && keep == 0
    {
        return Err(invalid("compaction.keep_recent", "must be at least 1"));
    }
    edit_agent(path, agent, |entry| {
        let compaction = entry
            .entry("compaction")
            .or_insert_with(|| Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .ok_or_else(|| invalid("compaction", "must be a JSON object"))?;
        let (key, value) = match edit {
            norte_code_wire::CompactionSetting::Enabled { enabled } => {
                ("enabled", Value::Bool(enabled))
            }
            norte_code_wire::CompactionSetting::Threshold { threshold } => (
                "threshold",
                serde_json::to_value(threshold)
                    .map_err(|error| invalid("compaction.threshold", error.to_string()))?,
            ),
            norte_code_wire::CompactionSetting::Trigger { trigger } => (
                "trigger",
                serde_json::to_value(trigger)
                    .map_err(|error| invalid("compaction.trigger", error.to_string()))?,
            ),
            norte_code_wire::CompactionSetting::KeepRecent { keep_recent } => (
                "keep_recent",
                serde_json::to_value(keep_recent)
                    .map_err(|error| invalid("compaction.keep_recent", error.to_string()))?,
            ),
        };
        compaction.insert(key.to_owned(), value);
        Ok(())
    })
}

/// Reads the file, edits one agent, and writes it back atomically.
///
/// The service file holds either an `agents` list or one agent at the root,
/// the same two shapes [`ServiceConfig::load`](super::ServiceConfig::load)
/// accepts; both are edited in place.
fn edit_agent<T>(
    path: &Path,
    agent: &str,
    edit: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    let mut root = if path.exists() {
        read_value(path)?
    } else {
        Value::Object(serde_json::Map::new())
    };
    let root = root
        .as_object_mut()
        .ok_or_else(|| invalid("config", "the config root must be a JSON object"))?;
    let result = {
        if let Some(agents) = root.get_mut("agents").and_then(Value::as_array_mut) {
            let entry = agents
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(agent))
                .ok_or_else(|| invalid("agents", format!("no agent with id `{agent}`")))?;
            edit(entry)?
        } else {
            // One agent at the root: only the one it names can be edited.
            let default_id = super::Agent::default().id;
            let named = root
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&default_id);
            if !agent.is_empty() && named != agent {
                return Err(invalid(
                    "id",
                    format!("the file describes `{named}`, not `{agent}`"),
                ));
            }
            edit(&mut *root)?
        }
    };
    let mut body = serde_json::to_string_pretty(&root).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    body.push('\n');
    super::atomic_write_with(path, body.as_bytes(), false)?;
    Ok(result)
}

#[cfg(test)]
#[path = "../../tests/unit/config/agent_edit.rs"]
mod tests;

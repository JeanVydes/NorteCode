#![allow(clippy::all, clippy::pedantic)]

//! MCP server subcommands: `norte service mcps …`.

use std::collections::BTreeMap;
use std::fs;

use clap::Subcommand;

use norte_code_protocol::config::{ServiceConfig, ensure_user_service_config, user_config_path};

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Show configured MCP servers.
    List {
        /// Filter to one agent.
        #[arg(long)]
        agent: Option<String>,
    },
    /// Add an MCP server.
    Add {
        /// Server name.
        name: String,
        /// Local command to run.
        #[arg(long)]
        command: Option<String>,
        /// Argument for the command (repeatable).
        #[arg(long = "arg")]
        args: Vec<String>,
        /// Environment variable K=V (repeatable).
        #[arg(long = "env")]
        env: Vec<String>,
        /// Remote URL.
        #[arg(long)]
        url: Option<String>,
        /// Header K=V (repeatable).
        #[arg(long = "header")]
        headers: Vec<String>,
        /// Allowed tool (repeatable).
        #[arg(long = "allow")]
        allow: Vec<String>,
        /// Denied tool (repeatable).
        #[arg(long = "deny")]
        deny: Vec<String>,
        /// Agent to add it to.
        #[arg(long)]
        agent: Option<String>,
        /// Add it disabled.
        #[arg(long)]
        disabled: bool,
    },
    /// Remove an MCP server.
    Remove {
        /// Server name.
        name: String,
        /// Agent it belongs to.
        #[arg(long)]
        agent: Option<String>,
    },
}

pub(crate) fn run(command: Option<Command>) -> Result<(), String> {
    match command.unwrap_or(Command::List { agent: None }) {
        Command::List { agent } => list(agent.as_deref()),
        Command::Add {
            name,
            command,
            args,
            env,
            url,
            headers,
            allow,
            deny,
            agent,
            disabled,
        } => add(AddArgs {
            name,
            command,
            args,
            env,
            url,
            headers,
            allow,
            deny,
            agent,
            disabled,
        }),
        Command::Remove { name, agent } => remove(&name, agent.as_deref()),
    }
}

struct AddArgs {
    name: String,
    command: Option<String>,
    args: Vec<String>,
    env: Vec<String>,
    url: Option<String>,
    headers: Vec<String>,
    allow: Vec<String>,
    deny: Vec<String>,
    agent: Option<String>,
    disabled: bool,
}

fn sane_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("__")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn default_agent_id(service: &ServiceConfig) -> Option<String> {
    if !service.default_agent.is_empty() {
        return Some(service.default_agent.clone());
    }
    match service.agents.as_slice() {
        [only] => Some(only.id.clone()),
        _ => None,
    }
}

fn agent_at_mut<'a>(
    root: &'a mut serde_json::Value,
    index: usize,
) -> Result<&'a mut serde_json::Value, String> {
    root.get_mut("agents")
        .and_then(|agents| agents.get_mut(index))
        .ok_or_else(|| format!("agent index {index} is invalid"))
}

fn find_agent_index(service: &ServiceConfig, agent: Option<&str>) -> Result<usize, String> {
    let names = || {
        service
            .agents
            .iter()
            .map(|agent| agent.id.clone())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let target = match agent {
        Some(name) => name.to_owned(),
        None => default_agent_id(service).ok_or_else(|| {
            format!(
                "could not pick an agent; name one with --agent. Available: {}",
                names()
            )
        })?,
    };
    service
        .agents
        .iter()
        .position(|entry| entry.id == target)
        .ok_or_else(|| format!("agent `{target}` not found; available: {}", names()))
}

/// The service file, read both as its typed configuration and as the value to
/// write back.
fn load_service_json() -> Result<(std::path::PathBuf, ServiceConfig, serde_json::Value), String> {
    ensure_user_service_config().map_err(|e| format!("{e}"))?;
    let path = user_config_path().ok_or("could not resolve service.json path".to_owned())?;
    let (service, value) = ServiceConfig::read(&path)
        .map_err(|error| format!("could not read service.json: {error}"))?;
    Ok((path, service, value))
}

fn atomic_write(path: &std::path::Path, body: &str) -> Result<(), String> {
    norte_code_protocol::config::atomic_write_with(path, body.as_bytes(), false)
        .map_err(|error| error.to_string())
}

fn parse_kv_list(items: &[String], what: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for item in items {
        let (key, value) = item
            .split_once('=')
            .ok_or_else(|| format!("{what} must be `KEY=VALUE`, got `{item}`"))?;
        if key.is_empty() {
            return Err(format!("{what} key must not be empty"));
        }
        map.insert(key.to_owned(), value.to_owned());
    }
    Ok(map)
}

fn add(args: AddArgs) -> Result<(), String> {
    if !sane_name(&args.name) {
        return Err(format!(
            "a server name may hold letters, digits, `-` and `_`, and not `__`"
        ));
    }
    let is_remote = args.url.is_some();
    let is_local = args.command.is_some();
    if is_remote && is_local {
        return Err("`command` and `url` cannot both be set".to_owned());
    }
    if !is_remote && !is_local {
        return Err("either `command` or `url` is required".to_owned());
    }

    let env = parse_kv_list(&args.env, "--env")?;
    let headers = parse_kv_list(&args.headers, "--header")?;

    let mut entry = serde_json::Map::new();
    if let Some(command) = args.command {
        entry.insert("command".to_owned(), serde_json::json!(command));
        entry.insert("args".to_owned(), serde_json::json!(args.args));
        if !env.is_empty() {
            entry.insert("env".to_owned(), serde_json::json!(env));
        }
    }
    if let Some(url) = args.url {
        entry.insert("url".to_owned(), serde_json::json!(url));
        if !headers.is_empty() {
            entry.insert("headers".to_owned(), serde_json::json!(headers));
        }
    }
    entry.insert("enabled".to_owned(), serde_json::json!(!args.disabled));
    entry.insert("allow".to_owned(), serde_json::json!(args.allow));
    entry.insert("deny".to_owned(), serde_json::json!(args.deny));

    let (path, service, mut root) = load_service_json()?;
    let index = find_agent_index(&service, args.agent.as_deref())?;
    let agent = agent_at_mut(&mut root, index)?;
    let agent_id = service
        .agents
        .get(index)
        .map_or_else(String::new, |a| a.id.clone());
    let servers = agent
        .as_object_mut()
        .ok_or("agent entry is not an object".to_owned())?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("mcpServers is not an object".to_owned())?;
    servers.insert(args.name.clone(), serde_json::Value::Object(entry));

    let body = serde_json::to_string_pretty(&root).map_err(|e| format!("{e}"))?;
    atomic_write(&path, &body)?;

    println!(
        "  {} added MCP server {} to agent {}",
        crate::output::ok("✓"),
        crate::output::accent(&args.name),
        crate::output::accent(&agent_id)
    );
    println!(
        "  {} restart the service to load it: `norte service restart`",
        crate::output::muted("→")
    );
    Ok(())
}

fn remove(name: &str, agent: Option<&str>) -> Result<(), String> {
    let (path, service, mut root) = load_service_json()?;
    let index = find_agent_index(&service, agent)?;
    let agent = agent_at_mut(&mut root, index)?;
    let agent_id = service
        .agents
        .get(index)
        .map_or_else(String::new, |a| a.id.clone());
    let servers = agent.get_mut("mcpServers").and_then(|v| v.as_object_mut());
    let Some(servers) = servers else {
        return Err(format!("agent `{agent_id}` has no MCP servers"));
    };
    if servers.remove(name).is_none() {
        return Err(format!(
            "MCP server `{name}` not found under agent `{agent_id}`"
        ));
    }
    let body = serde_json::to_string_pretty(&root).map_err(|e| format!("{e}"))?;
    atomic_write(&path, &body)?;
    println!(
        "  {} removed MCP server {} from agent {}",
        crate::output::ok("✓"),
        crate::output::accent(name),
        crate::output::accent(&agent_id)
    );
    println!(
        "  {} restart the service: `norte service restart`",
        crate::output::muted("→")
    );
    Ok(())
}

fn list(agent: Option<&str>) -> Result<(), String> {
    let (_path, service, _root) = load_service_json()?;
    for agent_entry in &service.agents {
        let agent_id = if agent_entry.id.is_empty() {
            "(unnamed)".to_owned()
        } else {
            agent_entry.id.clone()
        };
        if let Some(filter) = agent
            && filter != &agent_id
        {
            continue;
        }
        let servers = &agent_entry.mcp_servers;
        println!(
            "  {}  {}",
            crate::output::bold(&agent_id),
            crate::output::muted(&format!("({} servers)", servers.len()))
        );
        if servers.is_empty() {
            println!("  {}", crate::output::muted("  (none)"));
            continue;
        }
        for (name, cfg) in servers {
            let target = cfg.url.clone().unwrap_or_else(|| cfg.command.clone());
            let target = if target.is_empty() {
                "(no command)".to_owned()
            } else {
                target
            };
            let enabled = cfg.enabled;
            let marker = if enabled {
                crate::output::ok("●")
            } else {
                crate::output::muted("○")
            };
            let state = if enabled {
                crate::output::ok("enabled")
            } else {
                crate::output::muted("disabled")
            };
            println!(
                "  {}  {}  {}  {}",
                marker,
                crate::output::accent(name),
                state,
                crate::output::muted(&target)
            );
        }
    }

    let url = crate::service::service_url();
    if crate::service::probe(&url) {
        let token = cli_token();
        if let Ok(client) = norte_code_client::RestClient::new(&url, &token) {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(rt) = rt
                && let Ok(catalog) = rt.block_on(client.mcp_catalog())
            {
                println!();
                println!(
                    "  {}  {}",
                    crate::output::bold("live"),
                    crate::output::muted("(running service)")
                );
                for server in &catalog.servers {
                    let state = if server.active {
                        crate::output::ok("active")
                    } else {
                        crate::output::muted("disabled")
                    };
                    println!(
                        "  {}  {}  {}",
                        crate::output::accent(&server.name),
                        state,
                        crate::output::muted(&server.command)
                    );
                }
                if !catalog.failures.is_empty() {
                    println!("  {}", crate::output::warn("failures:"));
                    for failure in &catalog.failures {
                        println!(
                            "    {}  {}",
                            crate::output::red(&failure.name),
                            crate::output::muted(&failure.reason)
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn cli_token() -> String {
    let path = norte_code_protocol::config::user_cli_path();
    let Some(path) = path else {
        return String::new();
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return String::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return String::new();
    };
    value
        .get("service_auth")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
#[path = "../tests/unit/mcps.rs"]
mod tests;

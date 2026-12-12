//! Connected MCP instances belong to a profile, exact config and timeout.
//! A reconcile keeps matching processes; captured handles cannot start new
//! calls after their generation is deactivated or its config is removed.
mod lease;
use super::configuration::ConfigAuthority;
use lease::{Binding, Lease};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use norte::AnyFunction;
use norte_code_config::McpServerConfig;
use norte_mcp::{
    ClientCapabilities, ClientOptions, Implementation, McpClient, RemoteTool, StdioTransport,
};

/// One connected server, with the tools it published.
pub(super) struct McpServer {
    retired: bool,
    binding: Arc<Binding>,
    lease: Arc<Lease>,
    owned: Vec<Arc<dyn AnyFunction>>,
    /// The name the configuration gave it, which every tool name carries.
    pub(super) name: String,
    /// The program that was started, for the startup line.
    pub(super) command: String,
    /// The tools the server exposed and the filter kept, as host tools.
    pub(super) tools: Vec<Arc<dyn AnyFunction>>,
    /// Names the configuration asked for that the server does not publish.
    pub(super) filtered: Vec<String>,
    /// Whether its tools reach the model right now.
    pub(super) active: bool,
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.lease.retire();
    }
}

impl McpServer {
    pub(super) fn connected(
        authority: &Arc<ConfigAuthority>,
        profile: &str,
        name: &str,
        config: &McpServerConfig,
        timeout: Duration,
        tools: Vec<Arc<dyn AnyFunction>>,
        filtered: Vec<String>,
    ) -> Self {
        let binding = Arc::new(Binding::new(authority, profile, name, config, timeout));
        let lease = Lease::new(Arc::clone(&binding), true);
        let exposed = tools.iter().map(|tool| lease.expose(tool)).collect();
        Self {
            retired: false,
            binding,
            lease,
            owned: tools,
            name: name.to_owned(),
            command: config.target(),
            tools: exposed,
            filtered,
            active: true,
        }
    }

    pub(super) fn retire(&mut self) {
        tracing::debug!(server=%self.name,generation=%self.generation(),"retiring MCP instance");
        self.retired = true;
        self.lease.retire();
        self.tools.clear();
        self.owned.clear();
    }
    pub(super) fn generation(&self) -> uuid::Uuid {
        self.lease.id
    }
    pub(super) fn matches(&self, config: &McpServerConfig, timeout: Duration) -> bool {
        !self.retired && self.binding.matches(config, timeout)
    }
    pub(super) fn set_active(&mut self, active: bool) {
        if self.retired || self.active == active {
            return;
        }
        self.lease.retire();
        self.lease = Lease::new(Arc::clone(&self.binding), active);
        self.tools = self
            .owned
            .iter()
            .map(|tool| self.lease.expose(tool))
            .collect();
        self.active = active;
    }
    /// Whether the server is on.
    pub(super) fn is_active(&self) -> bool {
        self.active && !self.retired
    }

    /// The program that was started, as the startup line names it.
    pub(super) fn label(&self) -> String {
        self.command.clone()
    }

    /// The names of the tools this server published, as the model sees them.
    pub(super) fn tool_names(&self) -> Vec<String> {
        self.tools
            .iter()
            .map(|tool| tool.name().to_string())
            .collect()
    }
}

/// Every server that connected, and the ones that did not.
#[derive(Default)]
pub(super) struct McpServers {
    /// The servers that are up, in configuration order.
    pub(super) servers: Vec<McpServer>,
    /// A server that could not be reached, with the reason.
    pub(super) failures: Vec<(String, String)>,
}

impl McpServers {
    pub(super) async fn connect_one(
        authority: &Arc<ConfigAuthority>,
        profile: &str,
        name: &str,
        config: &McpServerConfig,
        root: &Path,
        request_timeout: Duration,
    ) -> Result<McpServer, String> {
        let transport = transport_for(config, root)?;
        let client = Arc::new(
            McpClient::connect(
                transport,
                ClientOptions {
                    client_info: Implementation {
                        name: "norte-code".to_owned(),
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                        title: Some("Norte Code".to_owned()),
                        extra: BTreeMap::new(),
                    },
                    capabilities: ClientCapabilities::default(),
                    request_timeout: Some(request_timeout),
                    ..ClientOptions::default()
                },
            )
            .await
            .map_err(|error| format!("handshake failed: {error}"))?,
        );

        let published = client
            .list_tools()
            .await
            .map_err(|error| format!("could not list its tools: {error}"))?;
        let names: Vec<&str> = published.iter().map(|tool| tool.name.as_str()).collect();
        let kept: Vec<&str> = config.select(names.iter()).into_iter().copied().collect();
        // A name in `allow` the server does not publish is a typo, and a silent
        // one: the tool the host asked for is simply absent.
        let mut filtered = Vec::new();
        for wanted in &config.allow {
            if !names.iter().any(|name| name == wanted) {
                filtered.push(format!("`{wanted}` is not a tool of this server"));
            }
        }
        let tools = published
            .iter()
            .filter(|tool| kept.contains(&tool.name.as_str()))
            .map(|definition| {
                RemoteTool::new(Arc::clone(&client), name, definition.clone())
                    .map(|tool| Arc::new(tool) as Arc<dyn AnyFunction>)
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("could not wrap its tools: {error}"))?;

        Ok(McpServer::connected(
            authority,
            profile,
            name,
            config,
            request_timeout,
            tools,
            filtered,
        ))
    }

    /// Turns one server off or on.
    ///
    /// Returns the state it is in afterwards, or `None` when no such server
    /// connected: a name that was never up is a mistake worth reporting, and
    /// `Some` for a server already in the asked state keeps the command
    /// idempotent.
    pub(super) fn set_active(&mut self, name: &str, active: bool) -> Option<bool> {
        let server = self
            .servers
            .iter_mut()
            .find(|server| !server.retired && server.name == name)?;
        server.set_active(active);
        Some(active)
    }

    /// The values every configured server names, for redaction.
    ///
    /// A server's `env` is where its token lives, so the values are registered
    /// like any other secret before the child is started.
    pub(super) fn secrets(configured: &BTreeMap<String, McpServerConfig>) -> Vec<String> {
        configured
            .values()
            .flat_map(|server| server.env.values().chain(server.headers.values()).cloned())
            .filter(|value| !value.is_empty())
            .collect()
    }
}

/// The transport an entry names: a remote endpoint, or a program to run.
///
/// Only configured stdio is supported; do not echo a possibly credentialed URL.
fn transport_for(config: &McpServerConfig, root: &Path) -> Result<StdioTransport, String> {
    if config
        .url
        .as_ref()
        .is_some_and(|url| !url.trim().is_empty())
    {
        return Err("remote MCP transport is not supported by this host".to_owned());
    }
    StdioTransport::from_command(command_for(config, root))
        .map_err(|error| format!("could not start `{}`: {error}", config.command))
}

/// The child command for one server.
///
/// The child gets the configured variables and the `PATH`, and nothing else the
/// host holds: a server is a program from elsewhere, and the ambient
/// environment is where a key would leak from.
fn command_for(config: &McpServerConfig, root: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(&config.command);
    command.args(&config.args).current_dir(root).env_clear();
    for (key, value) in &config.env {
        command.env(key, value);
    }
    if let Ok(path) = std::env::var("PATH") {
        command.env("PATH", path);
    }
    command
}

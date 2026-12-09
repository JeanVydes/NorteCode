//! One of the service's domains, as `impl Service` blocks.
//!
//! Child modules see the service's private fields, so a domain owns its
//! behaviour here while the state stays in one place.

use std::time::Duration;

use mcp::McpServers;

#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    pub(crate) fn mcp_list_event(&self, request_id: u64, agent: &str) -> EventStream {
        let servers = self
            .profile_mcp_status(agent)
            .into_iter()
            .map(|server| norte_code_wire::McpInfo {
                name: server.name,
                command: server.command,
                tools: server.tools,
                filtered: server.filtered,
                active: server.active,
            })
            .collect();
        let failures = self
            .profile_mcp_failures(agent)
            .into_iter()
            .map(|(name, reason)| norte_code_wire::McpFailure { name, reason })
            .collect();
        single(
            request_id,
            None,
            ServerEventKind::McpList(norte_code_wire::McpList { servers, failures }),
        )
    }
    /// The MCP servers that connected, for the startup line.
    ///
    /// Each one carries the names of the tools it published, because a count
    /// says the server is up and the names are what a person needs to ask the
    /// model for one.
    pub fn mcp_status(&self) -> Vec<McpServerStatus> {
        self.profile_mcp_status(&self.profiles.default(|p| p.id.clone()))
    }
    fn profile_mcp_status(&self, id: &str) -> Vec<McpServerStatus> {
        self.mcp_servers
            .read()
            .ok()
            .and_then(|pool| {
                pool.get(id).map(|servers| {
                    servers
                        .servers
                        .iter()
                        .map(|server| McpServerStatus {
                            name: server.name.clone(),
                            command: server.label(),
                            tools: server.tool_names(),
                            active: server.is_active(),
                            filtered: server.filtered.clone(),
                        })
                        .collect()
                })
            })
            .unwrap_or_default()
    }
    /// Turns one MCP server off or on for the rest of the process.
    ///
    /// The process stays up, so turning it back on is instant; what changes is
    /// whether its tools are put in front of the model.
    ///
    /// Returns the state the server is in afterwards, or `None` when no server
    /// by that name connected.
    pub fn set_mcp_active(&self, name: &str, active: bool) -> Option<bool> {
        let id = self.profiles.default(|p| p.id.clone());
        self.mcp_servers
            .write()
            .ok()?
            .get_mut(&id)?
            .set_active(name, active)
    }
    /// The MCP servers that could not be started, for the startup line.
    pub fn mcp_failures(&self) -> Vec<(String, String)> {
        self.profile_mcp_failures(&self.profiles.default(|p| p.id.clone()))
    }
    fn profile_mcp_failures(&self, id: &str) -> Vec<(String, String)> {
        self.mcp_servers
            .read()
            .ok()
            .and_then(|pool| pool.get(id).map(|servers| servers.failures.clone()))
            .unwrap_or_default()
    }
    /// Retries the MCP servers that failed, returning how many answered.
    ///
    /// The ones that are connected are left alone: they keep their process and
    /// their session.
    pub async fn retry_mcp(&self) -> usize {
        let root = self.workspace_root.clone();
        // A `std` lock must not be held across an await, so the config is read
        // and the retry runs without one; the lock is taken only to install the
        // result.
        let _refresh = self.mcp_refresh.lock().await;
        let config = self.config();
        let configured = &config.mcp_servers;
        let pending = match self.mcp_servers.read() {
            Ok(pool) => pool
                .get(&config.id)
                .map(|servers| servers.failed_to_retry(configured))
                .unwrap_or_default(),
            Err(_) => return 0,
        };
        let request_timeout = Duration::from_millis(config.mcp_limits.request_timeout_ms);
        let mut recovered = Vec::new();
        let mut still_failed = Vec::new();
        for (name, config) in pending {
            match McpServers::connect_configured(&name, &config, &root, request_timeout).await {
                Ok(server) => recovered.push(server),
                Err(reason) => still_failed.push((name, reason)),
            }
        }
        let count = recovered.len();
        if let Ok(mut pool) = self.mcp_servers.write()
            && let Some(servers) = pool.get_mut(&config.id)
        {
            servers.install(recovered, still_failed);
        }
        count
    }
    /// Rebuilds the MCP connections from the current configuration.
    ///
    /// A server added, removed or disabled in the config takes effect here: the
    /// connections are made from the configuration in force, not the one the
    /// process started with. The on/off state a person set in the panel is
    /// carried across by name, so a server they turned off is not turned back on
    /// by a refresh, and a process that is no longer configured is dropped with
    /// its children.
    ///
    /// Returns how many servers are up afterwards.
    pub async fn reload_mcp(&self) -> usize {
        let _refresh = self.mcp_refresh.lock().await;
        let profiles = self.profiles.snapshot();
        let mut connected = BTreeMap::new();
        for (id, config) in profiles {
            let timeout = Duration::from_millis(config.mcp_limits.request_timeout_ms);
            let servers =
                McpServers::connect(&config.mcp_servers, &self.workspace_root, timeout).await;
            for (name, reason) in &servers.failures {
                tracing::warn!(profile = %id, server = %name, %reason, "an MCP server could not be started");
            }
            connected.insert(id, servers);
        }
        let default = self.profiles.default(|p| p.id.clone());
        let up = connected
            .get(&default)
            .map_or(0, |servers| servers.servers.len());
        let mut pool = self
            .mcp_servers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for (id, next) in &mut connected {
            if let Some(previous) = pool.get(id) {
                let active = previous.active_by_name();
                for server in &mut next.servers {
                    if let Some(state) = active.get(&server.name) {
                        server.active = *state;
                    }
                }
            }
        }
        *pool = connected;
        up
    }
}

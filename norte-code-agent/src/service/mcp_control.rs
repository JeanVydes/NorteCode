//! One of the service's domains, as `impl Service` blocks.
//!
//! Child modules see the service's private fields, so a domain owns its
//! behaviour here while the state stays in one place.

use std::{sync::Arc, time::Duration};

use mcp::McpServers;

#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    pub(super) fn default_mcp_list(&self, request_id: u64) -> super::EventStream {
        self.mcp_list_event(
            request_id,
            &self.configuration.active().default_profile().id,
        )
    }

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
        self.profile_mcp_status(&self.configuration.active().default_profile().id)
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
        let mut pool = self.mcp_servers.write().ok()?;
        let base = self.configuration.active();
        let profile = base.default_profile();
        let config = profile.mcp_servers.get(name)?;
        let group = pool.get_mut(&profile.id)?;
        let server = group.servers.iter().find(|s| {
            s.name == name
                && s.matches(
                    config,
                    Duration::from_millis(profile.mcp_limits.request_timeout_ms),
                )
        })?;
        if server.is_active() == active {
            return Some(active);
        }
        // The next inference observes this resource generation, even though the
        // file configuration has not changed. Readers acquire this pool after the epoch.
        self.configuration
            .publish(&base, base.as_ref().clone())
            .ok()?;
        group.set_active(name, active)
    }
    /// The MCP servers that could not be started, for the startup line.
    pub fn mcp_failures(&self) -> Vec<(String, String)> {
        self.profile_mcp_failures(&self.configuration.active().default_profile().id)
    }
    fn profile_mcp_failures(&self, id: &str) -> Vec<(String, String)> {
        self.mcp_servers
            .read()
            .ok()
            .and_then(|pool| pool.get(id).map(|servers| servers.failures.clone()))
            .unwrap_or_default()
    }
    /// Revoke stale executable generations as a configuration is published.
    pub(super) fn retire_changed_mcp(&self, state: &super::configuration::RuntimeConfiguration) {
        let mut pool = self
            .mcp_servers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for (id, group) in pool.iter_mut() {
            for server in &mut group.servers {
                if !state.profile(id).is_some_and(|p| {
                    p.mcp_servers.get(&server.name).is_some_and(|c| {
                        server.matches(c, Duration::from_millis(p.mcp_limits.request_timeout_ms))
                    })
                }) {
                    server.retire();
                }
            }
        }
    }
    /// Retries the MCP servers that failed, returning how many answered.
    ///
    /// The ones that are connected are left alone: they keep their process and
    /// their session.
    pub async fn retry_mcp(&self) -> usize {
        self.reconcile_mcp().await.1
    }

    /// Reload the full service configuration and then prepare its MCP connections.
    /// Removed/replaced instances cannot accept new calls as soon as the configuration
    /// is published. A connection-specific failure is recorded in the MCP status,
    /// not treated as success or as permission to keep using the retired instance.
    ///
    /// # Errors
    /// Invalid configuration leaves the previously active configuration in place.
    pub async fn reload_config_and_resources(&self) -> Result<ReloadedConfig, ServiceError> {
        let reloaded = self.reload_config()?;
        self.reload_mcp().await;
        Ok(reloaded)
    }

    /// Reconcile configured servers without restarting an unchanged connection.
    /// Disabled, removed and unsuccessfully replaced endpoints are not executable.
    pub async fn reload_mcp(&self) -> usize {
        self.reconcile_mcp().await.0
    }

    async fn reconcile_mcp(&self) -> (usize, usize) {
        let _refresh = self.mcp_refresh.lock().await;
        let base = self.configuration.active();
        let profiles = base.named_profiles();
        let pending = {
            let pool = self
                .mcp_servers
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            let mut pending = Vec::new();
            for (id, profile) in &profiles {
                let limit = Duration::from_millis(profile.mcp_limits.request_timeout_ms);
                for (name, config) in &profile.mcp_servers {
                    let existing = pool
                        .get(id)
                        .and_then(|g| g.servers.iter().find(|s| s.name == *name));
                    if config.enabled && !existing.is_some_and(|s| s.matches(config, limit)) {
                        pending.push((id, name, config, limit));
                    }
                }
            }
            pending
        };
        let mut replacement = BTreeMap::new();
        for (id, name, config, limit) in pending {
            if !Arc::ptr_eq(&base, &self.configuration.active()) {
                return (0, 0);
            }
            let result = McpServers::connect_one(
                &self.configuration,
                id,
                name,
                config,
                &self.workspace_root,
                limit,
            )
            .await;
            replacement.insert((id.clone(), name.clone()), result);
        }
        let mut pool = self
            .mcp_servers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if !Arc::ptr_eq(&base, &self.configuration.active()) {
            return (0, 0);
        }
        if replacement.values().any(Result::is_ok)
            && self
                .configuration
                .publish(&base, base.as_ref().clone())
                .is_err()
        {
            return (0, 0);
        }
        let mut previous = std::mem::take(&mut *pool);
        let mut recovered: usize = 0;
        let default = &base.default_profile().id;
        for (id, profile) in profiles {
            let old = previous.remove(&id).unwrap_or_default();
            let failed: std::collections::BTreeSet<_> =
                old.failures.into_iter().map(|(name, _)| name).collect();
            let mut existing: BTreeMap<_, _> = old
                .servers
                .into_iter()
                .map(|s| (s.name.clone(), s))
                .collect();
            let mut next = McpServers::default();
            for (name, config) in profile.mcp_servers {
                if !config.enabled {
                    continue;
                }
                let previous = existing.remove(&name);
                if let Some(result) = replacement.remove(&(id.clone(), name.clone())) {
                    match result {
                        Ok(mut server) => {
                            if let Some(old) = previous {
                                server.set_active(old.active);
                            }
                            if &id == default && failed.contains(&name) {
                                recovered = recovered.saturating_add(1);
                            }
                            next.servers.push(server);
                        }
                        Err(why) => next.failures.push((name, why)),
                    }
                } else if let Some(kept) = previous {
                    next.servers.push(kept);
                }
            }
            pool.insert(id, next);
        }
        (pool.get(default).map_or(0, |p| p.servers.len()), recovered)
    }
}

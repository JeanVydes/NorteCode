//! Cloned declarations do not own the remote program or authorize later calls.
use super::super::configuration::ConfigAuthority;
use norte::{AnyFunction, ToolContext, ToolOutput};
use norte_code_config::McpServerConfig;
use std::fmt;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

pub(super) struct Binding {
    authority: Weak<ConfigAuthority>,
    profile: String,
    name: String,
    settings: McpServerConfig,
    timeout: Duration,
}
impl Binding {
    pub(super) fn new(
        authority: &Arc<ConfigAuthority>,
        profile: &str,
        name: &str,
        settings: &McpServerConfig,
        timeout: Duration,
    ) -> Self {
        Self {
            authority: Arc::downgrade(authority),
            profile: profile.to_owned(),
            name: name.to_owned(),
            settings: settings.clone(),
            timeout,
        }
    }
    pub(super) fn matches(&self, settings: &McpServerConfig, timeout: Duration) -> bool {
        settings.enabled && self.settings == *settings && self.timeout == timeout
    }
    fn current(&self) -> bool {
        self.authority.upgrade().is_some_and(|a| {
            a.active().profile(&self.profile).is_some_and(|p| {
                p.mcp_servers.get(&self.name).is_some_and(|s| {
                    self.matches(s, Duration::from_millis(p.mcp_limits.request_timeout_ms))
                })
            })
        })
    }
}

pub(super) struct Lease {
    pub(super) id: uuid::Uuid,
    binding: Arc<Binding>,
    active: AtomicBool,
}
impl Lease {
    pub(super) fn new(binding: Arc<Binding>, active: bool) -> Arc<Self> {
        Arc::new(Self {
            id: uuid::Uuid::new_v4(),
            binding,
            active: AtomicBool::new(active),
        })
    }
    pub(super) fn retire(&self) {
        self.active.store(false, Ordering::Release);
    }
    pub(super) fn expose(self: &Arc<Self>, tool: &Arc<dyn AnyFunction>) -> Arc<dyn AnyFunction> {
        Arc::new(Function {
            lease: Arc::downgrade(self),
            target: Arc::downgrade(tool),
            name: tool.name().to_owned(),
            description: tool.description().to_owned(),
            schema: tool.parameters_schema().clone(),
        })
    }
}

// MCP RemoteTool is always a host-executable function, never a provider builtin.
struct Function {
    lease: Weak<Lease>,
    target: Weak<dyn AnyFunction>,
    name: String,
    description: String,
    // RemoteTool exposes the normalized, open MCP input schema at this SDK boundary.
    schema: serde_json::Value,
}
impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpFunction")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
#[async_trait::async_trait]
impl AnyFunction for Function {
    fn name(&self) -> &str {
        &self.name
    }
    fn description(&self) -> &str {
        &self.description
    }
    fn parameters_schema(&self) -> &serde_json::Value {
        &self.schema
    }
    async fn execute(
        &self,
        context: &ToolContext,
        args: &serde_json::Value,
    ) -> norte::Result<ToolOutput> {
        let refused = || {
            norte::Error::InvalidInput("MCP tool is no longer active for this configuration".into())
        };
        let target = self.target.upgrade().ok_or_else(refused)?;
        let lease = self.lease.upgrade().ok_or_else(refused)?;
        if !lease.binding.current() || !lease.active.load(Ordering::Acquire) {
            return Err(refused());
        }
        drop(lease);
        target.execute(context, args).await
    }
}

//! A non-registered declaration or a patch creates a session binding, not a global profile.
use super::{Agent, AgentPatch, ApprovalsConfig, ConfigError, loading::invalid};
use serde::{Deserialize, Serialize};

/// Source of a session-local configuration. Both clients and the runtime use the real config types.
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "settings",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AgentSelection {
    /// A complete definition using the schema for one agent in service.json.
    Definition(Box<Agent>),
    /// Typed top-level changes to an explicitly named registered agent.
    Override(Box<AgentPatch>),
}

/// How this instance came into existence, without conflating it with a registered agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Definition,
    Override,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum BindingVersion {
    #[serde(rename = "1")]
    V1,
}

/// Versioned, nonsecret session-local declaration; the registered profile remains the authority.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAgentBinding {
    version: BindingVersion,
    source: Source,
    anchor: String,
    identity: String,
    revision: u64,
    patch: Box<AgentPatch>,
}

impl std::fmt::Debug for SessionAgentBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionAgentBinding")
            .field("source", &self.source)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

impl SessionAgentBinding {
    /// Prepare a source against a registered host ceiling, then apply explicit CLI model fields.
    ///
    /// # Errors
    /// Invalid settings, a renamed base, inline credentials, or authority escalation are rejected.
    pub fn new(
        selection: AgentSelection,
        host: &Agent,
        revision: u64,
        provider: Option<String>,
        model: Option<String>,
    ) -> Result<Self, ConfigError> {
        let (source, identity, mut patch) = match selection {
            AgentSelection::Definition(agent) => (
                Source::Definition,
                agent.id.clone(),
                AgentPatch::complete(*agent),
            ),
            AgentSelection::Override(patch) => {
                if patch.id.as_ref().is_some_and(|id| id != &host.id) {
                    return Err(invalid(
                        "id",
                        "an override cannot rename its registered base",
                    ));
                }
                (Source::Override, host.id.clone(), *patch)
            }
        };
        if source == Source::Definition
            && patch.default_provider == Some(None)
            && patch.default_model == Some(None)
        {
            // With no model selected the new definition uses the host default, including when
            // an explicit CLI flag later replaces just one side of that pair.
            patch.default_provider = None;
            patch.default_model = None;
        }
        if let Some(value) = provider {
            patch.default_provider = Some(Some(value));
        }
        if let Some(value) = model {
            patch.default_model = Some(Some(value));
        }
        if let Some(servers) = patch.mcp_servers.as_mut() {
            for (name, server) in servers {
                let registered = host
                    .mcp_servers
                    .get(name)
                    .ok_or_else(|| invalid("mcpServers", "server is not registered by the host"))?;
                if !server.headers.is_empty()
                    || !server.env.is_empty()
                    || !server.args.is_empty()
                    || (!server.command.is_empty() && server.command != registered.command)
                    || (server.url.is_some() && server.url != registered.url)
                {
                    return Err(invalid(
                        "mcpServers",
                        "use a registered server reference, not executable arguments, credentials, or a different endpoint",
                    ));
                }
                // Transport, arguments, headers, and env are looked up at use time; never store them here.
                server.command.clear();
                server.url = None;
            }
        }
        // Provider-specific request extras can carry arbitrary private values. They can
        // be inherited from the approved profile, or cleared, but are not copied to storage.
        if let Some(extras) = &patch.extensions
            && !extras.is_empty()
        {
            if extras != &host.extensions {
                return Err(invalid(
                    "extensions",
                    "unregistered extension values cannot be persisted in a session definition",
                ));
            }
            patch.extensions = None;
        }
        let binding = Self {
            version: BindingVersion::V1,
            source,
            anchor: host.id.clone(),
            identity,
            revision,
            patch: Box::new(patch),
        };
        super::agent_ceiling::check(host, &binding.patch.applied(host))?;
        binding.resolve(host)?;
        Ok(binding)
    }

    /// Registered resource/authority profile, not the public identity of a custom instance.
    #[must_use]
    pub fn anchor(&self) -> &str {
        &self.anchor
    }
    /// Agent identity returned on reattach, even if absent from the global registry.
    #[must_use]
    pub fn identity(&self) -> &str {
        &self.identity
    }
    /// Revision from which this instance originated. Later security constraints are not pinned.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Restrictions originally requested for this session. These never manufacture grants.
    #[must_use]
    pub fn approval_overlay(&self) -> Option<ApprovalsConfig> {
        self.patch.approvals.as_ref().map(|a| ApprovalsConfig {
            allow: vec![],
            deny: a.deny.clone(),
            ask: a.ask.clone(),
        })
    }
    /// Resolve against the active registered profile; never fall back to a different identity.
    ///
    /// # Errors
    /// Rejects an invalid or expired authority boundary before use.
    pub fn resolve(&self, host: &Agent) -> Result<Agent, ConfigError> {
        if host.id != self.anchor {
            return Err(invalid("agent", "the authority profile no longer matches"));
        }
        let mut agent = self.patch.applied(host);
        if agent.id != self.identity {
            return Err(invalid("id", "the bound identity changed"));
        }
        super::agent_ceiling::refresh(host, &mut agent);
        super::agent_ceiling::check(host, &agent)?;
        for (name, ref_only) in &mut agent.mcp_servers {
            let source = host.mcp_servers.get(name).ok_or_else(|| {
                invalid("mcpServers", "registered resource is no longer available")
            })?;
            ref_only.command.clone_from(&source.command);
            ref_only.url.clone_from(&source.url);
            ref_only.args.clone_from(&source.args);
            ref_only.env.clone_from(&source.env);
            ref_only.headers.clone_from(&source.headers);
        }
        agent.validate()?;
        agent.id.clone_from(&host.id);
        Ok(agent)
    }
}

//! Resolving delegated agent settings and building bounded parent context.

use norte_code_config::Config;
use norte_code_wire::SessionKey;

use crate::ServiceError;
use crate::provider::ModelSpec;
use crate::service::subagent_views::{DelegateMcp, DelegateProfile, DelegateTools};

use super::Service;

/// How much of a delegate's system prompt the listing shows.
const DELEGATE_PROMPT_CHARS: usize = 32;
/// What replaces a secret in a listing: the value is never shown.
const REDACTED: &str = "[redacted]";

pub(super) struct SubagentSettings {
    pub(super) agent_id: String,
    pub(super) model: ModelSpec,
    pub(super) tool_selection: super::ToolSelection,
    pub(super) system_prompt: String,
}

impl Service {
    /// Resolves the model and tool policy for a child session.
    pub(super) fn subagent_settings(
        &self,
        parent: &SessionKey,
        requested_agent: Option<&str>,
    ) -> Result<SubagentSettings, ServiceError> {
        let (_, parent_spec, _) = self.require_record(parent)?;
        let parent_spec =
            parent_spec.ok_or_else(|| ServiceError::UnknownSession(parent.to_string()))?;
        let state = self.configuration.active();
        let parent_config = self.profile_for_session_in(parent, &state)?;
        let parent_profile = &parent_config.id;
        let (agent_id, target_config) =
            self.delegation_profile(&parent_config, requested_agent, &state)?;
        if &agent_id != parent_profile
            && self
                .sessions
                .read(parent, |record| record.durable.agent_binding.is_some())
                .unwrap_or(false)
        {
            // An independently reloadable profile could later widen a sandbox or approve an
            // operation this definition forbids. Do not hand it the session's authority.
            return Err(ServiceError::Delegation("an unregistered agent cannot delegate across independently changing policy profiles".into()));
        }
        let spec = match (
            target_config.default_provider.as_deref(),
            target_config.default_model.as_deref(),
        ) {
            (Some(provider), Some(model)) if &agent_id != parent_profile => {
                self.default_spec_for(&target_config, &state.catalog(), provider, model)?
            }
            _ if &agent_id == parent_profile => parent_spec,
            (None, None) => self.default_spec_for(
                &target_config,
                &state.catalog(),
                &parent_spec.provider,
                &parent_spec.model,
            )?,
            _ => return Err(ServiceError::NoModelConfigured),
        };
        let tool_selection = self.child_tool_selection(parent, &parent_config, &target_config);
        let system_prompt = target_config
            .system_prompt
            .unwrap_or_else(|| self.subagent_system_prompt.clone());
        Ok(SubagentSettings {
            agent_id,
            model: spec,
            tool_selection,
            system_prompt,
        })
    }

    fn delegation_profile(
        &self,
        parent_config: &Config,
        requested_agent: Option<&str>,
        state: &super::configuration::RuntimeConfiguration,
    ) -> Result<(String, Config), ServiceError> {
        let parent_profile = parent_config.id.clone();
        let agent_id = requested_agent
            .or(parent_config.default_subagent_delegation.as_deref())
            .unwrap_or(&parent_profile)
            .to_owned();
        if !parent_config
            .delegates
            .iter()
            .any(|delegate| delegate == &agent_id)
        {
            let allowed = if parent_config.delegates.is_empty() {
                "none (delegation is disabled for this profile; `delegates` in the agent profile enables it)".to_owned()
            } else {
                format!("[{}]", parent_config.delegates.join(", "))
            };
            return Err(ServiceError::Delegation(format!(
                "DELEGATE_NOT_ALLOWED: agent `{agent_id}` is not in `{parent_profile}`'s delegates; allowed: {allowed}"
            )));
        }
        let target_config = if agent_id == parent_profile {
            parent_config.clone()
        } else {
            state.profile(&agent_id).cloned().ok_or_else(|| {
                ServiceError::Delegation(format!(
                    "AGENT_NOT_FOUND: configured child agent `{agent_id}` does not exist"
                ))
            })?
        };
        Ok((agent_id, target_config))
    }

    fn child_tool_selection(
        &self,
        parent: &SessionKey,
        parent_config: &Config,
        target_config: &Config,
    ) -> super::ToolSelection {
        let mut selection = self.tool_selection_for(Some(parent));
        selection.restrict(&parent_config.tools.enabled, &parent_config.tools.disabled);
        selection.restrict(&target_config.tools.enabled, &target_config.tools.disabled);
        // A child can never recover a tool forbidden by its parent’s approval policy.
        selection.restrict(&[], &parent_config.approvals.deny);
        // A child never sees the internal `subagent` name. `spawn_agent`
        // checks delegation depth itself; keep the existing registry limit too.
        selection.disable("subagent");
        let max_depth = u32::try_from(
            target_config
                .delegation
                .max_depth
                .min(self.delegation_limits().max_depth),
        )
        .unwrap_or(u32::MAX);
        if self.depth_of(parent) >= max_depth {
            selection.disable("spawn_agent");
        }
        selection
    }

    /// The parent profile's delegates, as the profiles they name.
    ///
    /// Each one is the profile read as [`DelegateProfile`]: its system prompt
    /// cut to [`DELEGATE_PROMPT_CHARS`], and `tools.enabled` written out when
    /// it was left empty. An empty `enabled` means "every tool", not "none".
    pub(super) fn delegates_for(&self, parent: &SessionKey) -> Vec<DelegateProfile> {
        let Ok(parent_config) = self.profile_for_session(parent) else {
            return Vec::new();
        };
        let custom = self
            .sessions
            .read(parent, |record| record.durable.agent_binding.is_some())
            .unwrap_or(false);
        let delegates: Vec<_> = parent_config
            .delegates
            .iter()
            .filter_map(|name| {
                if name == &parent_config.id {
                    Some(parent_config.clone())
                } else if custom {
                    None
                } else {
                    self.configured_profile(name)
                }
            })
            .collect();
        delegates
            .into_iter()
            .map(|profile| self.delegate_profile(profile))
            .collect()
    }

    /// One delegate profile, read for the listing.
    fn delegate_profile(&self, profile: Config) -> DelegateProfile {
        // An empty `enabled` means every tool, so the listing writes out what
        // the profile reaches: the registry's own answer, which already leaves
        // out `disabled`. `disabled` itself is reported unchanged.
        let enabled = if profile.tools.enabled.is_empty() {
            let selection = super::tool_selection::configured(&profile.tools);
            self.tools_with(&selection, None, &profile).map_or_else(
                |_| Vec::new(),
                |tools| {
                    tools
                        .specs()
                        .into_iter()
                        .map(|spec| spec.name.to_string())
                        .collect()
                },
            )
        } else {
            profile.tools.enabled.clone()
        };
        DelegateProfile {
            name: profile.id.clone(),
            description: profile.description.clone(),
            author: profile.author.clone(),
            default_provider: profile.default_provider.clone(),
            default_model: profile.default_model.clone(),
            delegates: profile.delegates.clone(),
            default_subagent_delegation: profile.default_subagent_delegation.clone(),
            system_prompt: profile
                .system_prompt
                .as_ref()
                .map(|prompt| prompt.chars().take(DELEGATE_PROMPT_CHARS).collect()),
            delegation: profile.delegation,
            reasoning: profile.reasoning.clone(),
            approvals: profile.approvals.clone(),
            max_iterations: profile.max_iterations,
            extensions: profile.extensions.clone(),
            tools: DelegateTools {
                enabled,
                disabled: profile.tools.disabled.clone(),
                auto_turn_on_job_end: profile.tools.auto_turn_on_job_end,
                confinement: profile.tools.confinement.clone(),
            },
            skills: profile.skills.clone(),
            mcp_servers: profile
                .mcp_servers
                .into_iter()
                .map(|(name, server)| {
                    let redacted = |values: std::collections::BTreeMap<String, String>| {
                        values
                            .into_keys()
                            .map(|key| (key, REDACTED.to_owned()))
                            .collect::<std::collections::BTreeMap<_, _>>()
                    };
                    (
                        name,
                        DelegateMcp {
                            command: server.command,
                            url: server.url,
                            args: server.args,
                            env: redacted(server.env),
                            headers: redacted(server.headers),
                            enabled: server.enabled,
                            allow: server.allow,
                            deny: server.deny,
                        },
                    )
                })
                .collect(),
        }
    }

    pub(super) async fn delegation_context_summary(
        &self,
        parent: &SessionKey,
    ) -> Result<String, ServiceError> {
        let (nid, spec, _) = self.require_record(parent)?;
        let spec = spec.ok_or_else(|| ServiceError::UnknownSession(parent.to_string()))?;
        let history = self.engine(&spec, Some(parent))?.history(nid).await?;
        let secrets = self.redactions();
        let mut lines = Vec::new();
        let mut chars = 0usize;
        for message in history.iter().rev() {
            if !matches!(message.role, norte::Role::User | norte::Role::Assistant) {
                continue;
            }
            let role = match message.role {
                norte::Role::User => "user",
                norte::Role::Assistant => "assistant",
                _ => continue,
            };
            let mut text = norte::Message::text(message);
            for secret in &secrets {
                if !secret.is_empty() {
                    text = text.replace(secret, "[redacted]");
                }
            }
            let line = format!("{role}: {}", text.trim());
            let remaining = 4096usize.saturating_sub(chars);
            if remaining == 0 {
                break;
            }
            let line: String = line.chars().take(remaining).collect();
            chars = chars.saturating_add(line.chars().count());
            lines.push(line);
        }
        lines.reverse();
        Ok(lines.join("\n"))
    }
}

//! Resolving delegated agent settings and building bounded parent context.

use std::sync::PoisonError;

use norte_code_protocol::config::Config;
use norte_code_wire::SessionKey;

use crate::ServiceError;
use crate::provider::ModelSpec;

use super::Service;

/// How much of a delegate's system prompt the listing shows.
const DELEGATE_PROMPT_CHARS: usize = 32;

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
        let (parent_profile, agent_id, target_config) =
            self.delegation_profile(parent, requested_agent)?;
        let spec = match (
            target_config.default_provider.as_deref(),
            target_config.default_model.as_deref(),
        ) {
            (Some(provider), Some(model)) if agent_id != parent_profile => {
                self.default_spec_for(&target_config, &self.lock_catalog(), provider, model)?
            }
            _ => parent_spec,
        };
        let tool_selection = self.child_tool_selection(parent, &target_config);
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
        parent: &SessionKey,
        requested_agent: Option<&str>,
    ) -> Result<(String, String, Config), ServiceError> {
        let root_config = self.config();
        let profiles = self
            .agent_profiles
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let parent_profile = self
            .lock_sessions()
            .get(parent)
            .and_then(|record| record.agent_profile.clone())
            .unwrap_or_else(|| root_config.name.clone());
        let parent_config = profiles
            .get(&parent_profile)
            .cloned()
            .unwrap_or(root_config);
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
        let target_config = profiles.get(&agent_id).cloned().ok_or_else(|| {
            ServiceError::Delegation(format!(
                "AGENT_NOT_FOUND: configured child agent `{agent_id}` does not exist"
            ))
        })?;
        Ok((parent_profile, agent_id, target_config))
    }

    fn child_tool_selection(
        &self,
        parent: &SessionKey,
        target_config: &Config,
    ) -> super::ToolSelection {
        let mut selection = self.tool_selection_for(Some(parent));
        selection.restrict(&target_config.tools);
        // A child never sees the internal `subagent` name. `spawn_agent`
        // checks delegation depth itself; keep the existing registry limit too.
        selection.disable("subagent");
        let max_depth = u32::try_from(self.delegation_limits().max_depth).unwrap_or(u32::MAX);
        if self.depth_of(parent) >= max_depth {
            selection.disable("spawn_agent");
        }
        selection
    }

    /// The parent profile's delegates, as the profiles they name.
    ///
    /// Each one is the profile as `service.json` declares it, with two
    /// adjustments so the model reads it the way the interface would show it:
    /// the system prompt is cut to [`DELEGATE_PROMPT_CHARS`], and `tools.enabled`
    /// is written out when it was left empty. An empty `enabled` means "every
    /// tool", not "none", so it is replaced by every tool the profile reaches,
    /// which is the registry's own answer minus `tools.disabled`. `disabled` is
    /// never touched: it wins over both.
    pub(super) fn delegates_for(&self, parent: &SessionKey) -> Vec<Config> {
        let root_config = self.config();
        let profiles = self
            .agent_profiles
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let parent_profile = self
            .lock_sessions()
            .get(parent)
            .and_then(|record| record.agent_profile.clone())
            .unwrap_or_else(|| root_config.name.clone());
        let names = profiles.get(&parent_profile).map_or_else(
            || root_config.delegates.clone(),
            |config| config.delegates.clone(),
        );
        drop(profiles);
        names
            .iter()
            .filter_map(|name| self.delegate_profile(name))
            .collect()
    }

    /// One delegate profile, adjusted for the listing.
    fn delegate_profile(&self, name: &str) -> Option<Config> {
        let profiles = self
            .agent_profiles
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let mut profile = profiles.get(name)?.clone();
        drop(profiles);
        if let Some(prompt) = &profile.system_prompt {
            profile.system_prompt = Some(prompt.chars().take(DELEGATE_PROMPT_CHARS).collect());
        }
        if profile.tools.enabled.is_empty() {
            // The same selection a session of this profile would get: every
            // tool, minus what the profile disables.
            let selection = super::ToolSelection::from(&profile.tools);
            if let Ok(tools) = self.tools_with(&selection, None) {
                profile.tools.enabled = tools
                    .specs()
                    .into_iter()
                    .map(|spec| spec.name.to_string())
                    .collect();
            }
        }
        Some(profile)
    }

    pub(super) async fn delegation_context_summary(
        &self,
        parent: &SessionKey,
    ) -> Result<String, ServiceError> {
        let (nid, spec, _) = self.require_record(parent)?;
        let spec = spec.ok_or_else(|| ServiceError::UnknownSession(parent.to_string()))?;
        let history = self.engine(&spec, Some(parent))?.history(nid).await?;
        let secrets = self
            .secrets
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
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
            chars += line.chars().count();
            lines.push(line);
        }
        lines.reverse();
        Ok(lines.join("\n"))
    }
}

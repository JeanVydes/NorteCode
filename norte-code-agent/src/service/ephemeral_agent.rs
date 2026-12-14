//! Session-bound configuration reuses the host’s canonical resolver and normal session store.
use super::{Service, ServiceError};
use norte_code_wire::SessionKey;

impl Service {
    /// Create a session with a full or patched non-global definition, under the named authority profile.
    ///
    /// # Errors
    /// Rejects an unknown profile, model, invalid definition, or a configuration beyond host policy before creating a session.
    pub async fn start_defined_session(
        &self,
        anchor: &str,
        mut selection: norte_code_config::AgentSelection,
        provider: Option<String>,
        model: Option<String>,
        title: Option<String>,
    ) -> Result<SessionKey, ServiceError> {
        // The config loader accepts legacy reasoning syntax. Persist its canonical
        // equivalent rather than an open object which could contain unrelated values.
        let reasoning = match &mut selection {
            norte_code_config::AgentSelection::Definition(a) => Some(&mut a.reasoning),
            norte_code_config::AgentSelection::Override(p) => p.reasoning.as_mut(),
        };
        if let Some(setting) = reasoning {
            let canonical =
                crate::runtime::reasoning::parse_configured_reasoning(&setting.default)?;
            setting.default = serde_json::to_value(canonical)
                .map_err(|_| ServiceError::History("unencodable reasoning setting".into()))?;
        }
        let state = self.configuration.active();
        if let norte_code_config::AgentSelection::Definition(agent) = &selection
            && state.profile(&agent.id).is_some()
        {
            return Err(ServiceError::Config(norte_code_config::ConfigError::Invalid{path:"id".into(),message:"a custom definition must not impersonate a registered agent; select it with -a and use a patch".into()}));
        }
        let host = state
            .profile(anchor)
            .ok_or_else(|| ServiceError::UnknownProfile(anchor.to_owned()))?;
        let binding = norte_code_config::SessionAgentBinding::new(
            selection,
            host,
            state.revision(),
            provider,
            model,
        )?;
        self.start_bound_session(&state, host, Some(binding), title)
            .await
    }

    pub(super) async fn start_bound_session(
        &self,
        state: &super::configuration::RuntimeConfiguration,
        host: &norte_code_config::Config,
        binding: Option<norte_code_config::SessionAgentBinding>,
        title: Option<String>,
    ) -> Result<SessionKey, ServiceError> {
        let config = match &binding {
            Some(b) => b.resolve(host)?,
            None => host.clone(),
        };
        let (spec, system) = self.initial_settings(state, host, &config)?;
        let selection = super::ToolSelection::default();
        self.create_session_with_settings(
            title,
            system,
            spec,
            selection,
            Some(host.id.clone()),
            binding,
        )
        .await
    }

    pub(super) fn initial_settings<'a>(
        &'a self,
        state: &super::configuration::RuntimeConfiguration,
        host: &norte_code_config::Config,
        config: &'a norte_code_config::Config,
    ) -> Result<(Option<crate::ModelSpec>, &'a str), ServiceError> {
        let spec = match (&config.default_provider, &config.default_model) {
            (Some(p), Some(m)) => Some(self.default_spec_for(config, &state.catalog(), p, m)?),
            (None, None) if host.id == state.default_profile().id => state.default_spec.clone(),
            (None, None) => None,
            _ => return Err(ServiceError::NoModelConfigured),
        };
        if let Some(spec) = spec.as_ref() {
            super::models::effective_reasoning(
                None,
                &config.reasoning.default,
                spec.capabilities.reasoning(),
            )?;
        }
        let system = config.system_prompt.as_deref().unwrap_or_else(|| {
            if host.id == state.default_profile().id {
                &self.system_prompt
            } else {
                crate::DEFAULT_SYSTEM_PROMPT
            }
        });
        Ok((spec, system))
    }

    /// Safe, nonsecret projection of the effective agent for an existing session (including a custom binding).
    #[must_use]
    pub fn session_profile_summary(
        &self,
        key: &SessionKey,
    ) -> Option<norte_code_wire::AgentProfileSummary> {
        self.profile_for_session(key).ok().map(Into::into)
    }

    /// Whether the portable text-only bundle would discard restrictions or a custom identity.
    #[must_use]
    pub fn has_bound_agent_definition(&self, key: &SessionKey) -> bool {
        self.sessions
            .read(key, |record| record.durable.agent_binding.is_some())
            .unwrap_or(false)
    }

    /// The public declared identity; it does not grant access to a globally registered agent of the same name.
    #[must_use]
    pub fn session_agent_identity(&self, key: &SessionKey) -> Option<String> {
        self.sessions
            .read(key, |r| {
                r.durable
                    .agent_binding
                    .as_ref()
                    .map(|b| b.identity().to_owned())
                    .or_else(|| r.durable.agent_profile.clone())
            })
            .flatten()
    }
}

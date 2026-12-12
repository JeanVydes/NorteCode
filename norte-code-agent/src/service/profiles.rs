//! Authoritative configured profiles shared by sessions, delegation and discovery.

use super::Service;
use crate::{ModelSpec, ServiceError};
use norte_code_config::Config;

use std::collections::BTreeMap;
use std::sync::Arc;

/// Profiles available when resolving persisted sessions during startup.
#[derive(Clone)]
pub struct ServiceProfiles {
    pub(super) default: Config,
    pub(super) policy: Arc<norte_code_config::ScopedToolPolicy>,
    pub(super) others: BTreeMap<String, Config>,
}

impl From<Config> for ServiceProfiles {
    fn from(default: Config) -> Self {
        Self {
            default,
            policy: Arc::default(),
            others: BTreeMap::new(),
        }
    }
}

impl From<(Config, BTreeMap<String, Config>)> for ServiceProfiles {
    fn from((default, others): (Config, BTreeMap<String, Config>)) -> Self {
        Self {
            default,
            others,
            policy: Arc::default(),
        }
    }
}

impl
    From<(
        Config,
        BTreeMap<String, Config>,
        norte_code_config::ScopedToolPolicy,
    )> for ServiceProfiles
{
    fn from(
        (default, others, policy): (
            Config,
            BTreeMap<String, Config>,
            norte_code_config::ScopedToolPolicy,
        ),
    ) -> Self {
        Self {
            default,
            others,
            policy: Arc::new(policy),
        }
    }
}

impl Service {
    #[cfg(test)]
    pub(super) fn replace_test_profile(&self, profile: Config) {
        self.configuration
            .edit(|candidate| {
                candidate.set_profiles(profile, candidate.named_profiles());
                Ok(())
            })
            .expect("fixture configuration");
    }
    /// Revalidate the actual session-bound profile for a plugin operation. A reload
    /// or scope change during an invocation never broadens an old handle.
    #[must_use]
    pub fn permits_extension_operation(
        &self,
        session: &norte_code_wire::SessionKey,
        plugin: &norte_code_wire::PluginId,
        capability: norte_code_wire::plugin_manifest::PluginCapability,
        revision: u64,
    ) -> bool {
        let state = self.configuration.active();
        !(capability == norte_code_wire::plugin_manifest::PluginCapability::RequestBudgetedSummary
            && self.sessions.read(session, |r| r.live.fixed_text) == Some(true))
            && state.revision() == revision
            && self
                .profile_for_session_in(session, &state)
                .is_ok_and(|profile| {
                    norte_code_config::allows_capability(&profile.plugins, plugin, capability)
                })
    }

    /// Supplies the service-owned agent definitions used by delegated turns.
    ///
    /// The active service still owns its own sessions; the additional
    /// definitions only select the child model and policy when an agent names
    /// one in `subagent`.
    pub fn with_agent_profiles(self: Arc<Self>, profiles: BTreeMap<String, Config>) -> Arc<Self> {
        self.install_profiles(profiles);
        self
    }

    pub(super) fn install_profiles(&self, profiles: BTreeMap<String, Config>) {
        if let Err(error) = self.configuration.edit(|candidate| {
            let default = profiles
                .get(&candidate.default_profile().id)
                .cloned()
                .unwrap_or_else(|| candidate.default_profile().clone());
            candidate.set_profiles(default, profiles);
            candidate.refresh_redactions();
            Ok(())
        }) {
            tracing::error!(%error,"profile installation declined");
        }
    }

    /// Resolves a profile's configured model without borrowing credentials from another profile.
    ///
    /// # Errors
    ///
    /// Returns the model resolution error when the profile names an unavailable model.
    pub fn configured_profile_spec(
        &self,
        config: &Config,
    ) -> Result<Option<ModelSpec>, ServiceError> {
        let state = self.configuration.active();
        let default_profile = config.id == state.default_profile().id;
        Ok(match (&config.default_provider, &config.default_model) {
            (Some(provider), Some(model)) => {
                Some(self.default_spec_for(config, &state.catalog(), provider, model)?)
            }
            (None, None) if default_profile => state.default_spec.clone(),
            (None, None) => None,
            _ => return Err(ServiceError::NoModelConfigured),
        })
    }

    /// The currently configured profile, including changes applied by reload.
    #[must_use]
    pub fn configured_profile(&self, id: &str) -> Option<Config> {
        self.configuration.active().profile(id).cloned()
    }

    /// Identifiers of currently configured profiles, in sorted order.
    #[must_use]
    pub fn configured_profile_ids(&self) -> Vec<String> {
        self.configuration
            .active()
            .named_profiles()
            .into_keys()
            .collect()
    }

    pub(super) async fn edit_profile_approval(
        &self,
        id: &str,
        tool: &str,
        edit: norte_code_config::ApprovalEdit,
    ) -> Result<(), ServiceError> {
        let path = norte_code_config::agent_config_path(self.config_path().as_deref()).ok_or_else(
            || ServiceError::Approval("no user config path for approval rules".to_owned()),
        )?;
        let _edit = self.profile_edit.lock().await;
        let profile = self
            .configured_profile(id)
            .ok_or_else(|| ServiceError::UnknownProfile(id.to_owned()))?;
        let tool = self.approval_key_for(&profile, None, tool)?;
        let agent = id.to_owned();
        let rules = tokio::task::spawn_blocking(move || {
            norte_code_config::edit_agent_approval(&path, &agent, &tool, edit)
        })
        .await
        .map_err(|error| ServiceError::Approval(format!("profile edit failed: {error}")))??;
        self.configuration.edit(|candidate| {
            let mut profiles = candidate.named_profiles();
            profiles
                .get_mut(id)
                .ok_or_else(|| ServiceError::UnknownProfile(id.to_owned()))?
                .approvals = rules;
            let default = profiles
                .remove(&candidate.default_profile().id)
                .ok_or_else(|| ServiceError::UnknownProfile(id.to_owned()))?;
            candidate.set_profiles(default, profiles);
            Ok(())
        })?;
        Ok(())
    }
}

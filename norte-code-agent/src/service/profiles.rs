//! Authoritative configured profiles shared by sessions, delegation and discovery.

use super::{Service, skills::collect_secrets};
use crate::{ModelSpec, ServiceError};
use norte_code_config::Config;
use norte_code_core::catalog::Catalog;
use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

/// Profiles available when resolving persisted sessions during startup.
pub struct ServiceProfiles {
    pub(super) default: Config,
    pub(super) others: BTreeMap<String, Config>,
}

impl From<Config> for ServiceProfiles {
    fn from(default: Config) -> Self {
        Self {
            default,
            others: BTreeMap::new(),
        }
    }
}

impl From<(Config, BTreeMap<String, Config>)> for ServiceProfiles {
    fn from((default, others): (Config, BTreeMap<String, Config>)) -> Self {
        Self { default, others }
    }
}

/// The default and named profiles are published as a single configuration snapshot.
pub(super) struct ProfileRegistry(RwLock<ServiceProfiles>);

impl ProfileRegistry {
    pub(super) fn new(default: Config) -> Self {
        Self(RwLock::new(default.into()))
    }

    pub(super) fn replace(&self, default: Config, mut named: BTreeMap<String, Config>) {
        named.remove(&default.id);
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = ServiceProfiles {
            default,
            others: named,
        };
    }

    pub(super) fn default<T>(&self, read: impl FnOnce(&Config) -> T) -> T {
        read(
            &self
                .0
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .default,
        )
    }

    pub(super) fn named(&self, id: &str) -> Option<Config> {
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        if id == state.default.id {
            Some(state.default.clone())
        } else {
            state.others.get(id).cloned()
        }
    }

    pub(super) fn snapshot(&self) -> BTreeMap<String, Config> {
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let mut profiles = state.others.clone();
        profiles.insert(state.default.id.clone(), state.default.clone());
        profiles
    }

    fn update_approvals(
        &self,
        id: &str,
        rules: norte_code_config::ApprovalsConfig,
    ) -> Result<(), ServiceError> {
        let mut state = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let profile = if id == state.default.id {
            &mut state.default
        } else {
            state
                .others
                .get_mut(id)
                .ok_or_else(|| ServiceError::UnknownProfile(id.to_owned()))?
        };
        profile.approvals = rules;
        Ok(())
    }
}

impl Service {
    pub(super) fn collect_profile_secrets(
        profiles: &BTreeMap<String, Config>,
        catalog: &Catalog,
    ) -> Vec<String> {
        let mut secrets: Vec<_> = profiles
            .values()
            .flat_map(|profile| collect_secrets(profile, catalog))
            .collect();
        secrets.sort();
        secrets.dedup();
        secrets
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
        let default = self.config();
        let default = profiles.get(&default.id).cloned().unwrap_or(default);
        self.profiles.replace(default.clone(), profiles);
        let available = self.profiles.snapshot();
        *self.secrets.write().unwrap_or_else(PoisonError::into_inner) =
            Self::collect_profile_secrets(&available, &self.catalog());
        self.approval_rules.replace_profiles(&default, &available);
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
        let default_profile = config.id == self.profiles.default(|profile| profile.id.clone());
        Ok(match (&config.default_provider, &config.default_model) {
            (Some(provider), Some(model)) => {
                Some(self.default_spec_for(config, &self.catalog(), provider, model)?)
            }
            (None, None) if default_profile => self.default_spec(),
            (None, None) => None,
            _ => return Err(ServiceError::NoModelConfigured),
        })
    }

    /// The currently configured profile, including changes applied by reload.
    #[must_use]
    pub fn configured_profile(&self, id: &str) -> Option<Config> {
        self.profiles.named(id)
    }

    /// Identifiers of currently configured profiles, in sorted order.
    #[must_use]
    pub fn configured_profile_ids(&self) -> Vec<String> {
        self.profiles.snapshot().into_keys().collect()
    }

    pub(super) fn approval_profile(&self, config: &Config) -> Option<String> {
        (config.id != self.profiles.default(|profile| profile.id.clone()))
            .then(|| config.id.clone())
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
        if self.configured_profile(id).is_none() {
            return Err(ServiceError::UnknownProfile(id.to_owned()));
        }
        let agent = id.to_owned();
        let tool = tool.to_owned();
        let rules = tokio::task::spawn_blocking(move || {
            norte_code_config::edit_agent_approval(&path, &agent, &tool, edit)
        })
        .await
        .map_err(|error| ServiceError::Approval(format!("profile edit failed: {error}")))??;
        self.profiles.update_approvals(id, rules)?;
        self.approval_rules
            .replace_profiles(&self.config(), &self.profiles.snapshot());
        Ok(())
    }
}

//! Immutable effective configuration. A reader retains one generation across its
//! operation; publication never waits for it to finish using that generation.
use super::{ServiceProfiles, plugin_resources::PluginConfigurationHost, skills::collect_secrets};
use crate::{ModelSpec, ServiceError, skills::SkillRegistry};
use norte_code_config::Config;
use norte_code_core::catalog::Catalog;
use norte_code_wire::catalog::{Models, Providers};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

#[derive(Clone)]
pub(crate) struct RuntimeConfiguration {
    revision: u64,
    pub(super) fixed_text_composition: Option<(u64, std::collections::BTreeSet<String>)>,
    profiles: Arc<ServiceProfiles>,
    pub(super) routes_validated: bool,
    pub(super) file_backed: bool,
    pub(super) fixed_recipes: Arc<BTreeMap<String, norte_code_config::FixedRecipeConfig>>,
    pub(super) file_catalog: Arc<Catalog>,
    plugins: Arc<(Providers, Models)>,
    pub(super) plugin_functions: Arc<Vec<Arc<dyn norte::AnyFunction>>>,
    pub(super) plugin_tool_sources: Arc<BTreeMap<String, String>>,
    effective_catalog: Arc<Catalog>,
    pub(super) default_spec: Option<ModelSpec>,
    pub(super) skills: Arc<SkillRegistry>,
    redactions: Arc<Vec<String>>,
}

impl RuntimeConfiguration {
    pub(super) fn initial(
        config: Config,
        catalog: Arc<Catalog>,
        spec: Option<ModelSpec>,
        skills: Arc<SkillRegistry>,
    ) -> Self {
        let redactions = Arc::new(collect_secrets(&config, &catalog));
        Self {
            revision: 1,
            fixed_text_composition: None,
            fixed_recipes: Arc::default(),
            routes_validated: false,
            file_backed: false,
            profiles: Arc::new(config.into()),
            file_catalog: catalog.clone(),
            plugins: Arc::new((Providers::default(), Models::default())),
            plugin_functions: Arc::default(),
            plugin_tool_sources: Arc::default(),
            effective_catalog: catalog,
            default_spec: spec,
            skills,
            redactions,
        }
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn default_profile(&self) -> &Config {
        &self.profiles.default
    }
    pub(crate) fn profile(&self, id: &str) -> Option<&Config> {
        if self.default_profile().id == id {
            Some(self.default_profile())
        } else {
            self.profiles.others.get(id)
        }
    }
    pub(crate) fn plugin_tools(&self) -> &[Arc<dyn norte::AnyFunction>] {
        &self.plugin_functions
    }
    pub(crate) fn plugin_origins(&self) -> &BTreeMap<String, String> {
        &self.plugin_tool_sources
    }
    pub(crate) fn catalog(&self) -> Arc<Catalog> {
        self.effective_catalog.clone()
    }
    pub(super) fn named_profiles(&self) -> BTreeMap<String, Config> {
        let mut all = self.profiles.others.clone();
        let default = self.default_profile();
        all.insert(default.id.clone(), default.clone());
        all
    }
    pub(super) fn tool_policy(&self) -> &norte_code_config::ScopedToolPolicy {
        &self.profiles.policy
    }
    pub(super) fn set_tool_policy(&mut self, policy: Arc<norte_code_config::ScopedToolPolicy>) {
        Arc::make_mut(&mut self.profiles).policy = policy;
    }
    pub(super) fn set_profiles(&mut self, default: Config, mut others: BTreeMap<String, Config>) {
        others.remove(&default.id);
        self.profiles = Arc::new(ServiceProfiles {
            default,
            others,
            policy: self.profiles.policy.clone(),
        });
    }
    pub(super) fn set_plugin_catalog(&mut self, providers: Providers, models: Models) {
        self.plugins = Arc::new((providers, models));
        self.merge_catalog();
    }
    pub(super) fn set_file_catalog(&mut self, catalog: Arc<Catalog>) {
        self.file_catalog = catalog;
        self.merge_catalog();
    }
    fn merge_catalog(&mut self) {
        let (providers, models) = self.plugins.as_ref();
        if providers.providers.is_empty() && models.models.is_empty() {
            self.effective_catalog = self.file_catalog.clone();
        } else {
            let mut catalog = self.file_catalog.as_ref().clone();
            for skipped in catalog.extend(providers.providers.clone(), models.models.clone()) {
                tracing::debug!("plugin catalogue entry not applied: {skipped}");
            }
            self.effective_catalog = Arc::new(catalog);
        }
    }
    pub(super) fn refresh_redactions(&mut self) {
        // Previously admitted work can still produce an old credential in its output.
        let mut redactions = self.redactions.as_ref().clone();
        for profile in self
            .profiles
            .others
            .values()
            .chain(std::iter::once(self.default_profile()))
        {
            redactions.extend(collect_secrets(profile, &self.effective_catalog));
        }
        redactions.sort();
        redactions.dedup();
        self.redactions = Arc::new(redactions);
    }
    pub(super) fn redactions(&self) -> &[String] {
        &self.redactions
    }
}

/// Compare-and-publish: a delayed file read or resource preparation cannot
/// overwrite a newer edit. All potentially failing preparation runs off-lock.
pub(crate) struct ConfigAuthority {
    slot: RwLock<Arc<RuntimeConfiguration>>,
    // The slot cannot change until the last reservation releases it. Ordinary
    // readers retain their snapshots without contributing to this count.
    reservations: AtomicUsize,
}

/// Pins publication during a bounded operation, without retaining a lock.
#[must_use]
pub(super) struct ConfigReservation(Arc<ConfigAuthority>);

impl Drop for ConfigReservation {
    fn drop(&mut self) {
        self.0.reservations.fetch_sub(1, Ordering::Release);
    }
}

impl ConfigAuthority {
    pub(super) fn new(state: RuntimeConfiguration) -> Self {
        Self {
            slot: RwLock::new(Arc::new(state)),
            reservations: AtomicUsize::new(0),
        }
    }
    pub(crate) fn active(&self) -> Arc<RuntimeConfiguration> {
        self.slot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    pub(super) fn reserve(
        self: &Arc<Self>,
        base: &Arc<RuntimeConfiguration>,
    ) -> Result<ConfigReservation, ServiceError> {
        let slot = self.slot.read().unwrap_or_else(PoisonError::into_inner);
        if !Arc::ptr_eq(&slot, base) {
            return Err(ServiceError::TurnGateClosed);
        }
        let mut count = self.reservations.load(Ordering::Relaxed);
        loop {
            let next = count.checked_add(1).ok_or(ServiceError::TurnGateClosed)?;
            match self.reservations.compare_exchange_weak(
                count,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(ConfigReservation(self.clone())),
                Err(actual) => count = actual,
            }
        }
    }

    // Both publication and first binding exclude entrants under the slot writer.
    fn ensure_unreserved(&self) -> Result<(), ServiceError> {
        if self.reservations.load(Ordering::Acquire) != 0 {
            return Err(ServiceError::Config(
                norte_code_config::ConfigError::Invalid {
                    path: "revision".to_owned(),
                    message: "configuration reserved during engine preparation; retry".to_owned(),
                },
            ));
        }
        Ok(())
    }

    pub(super) fn bind_publisher(
        &self,
        publisher: &OnceLock<Arc<dyn PluginConfigurationHost>>,
        host: Arc<dyn PluginConfigurationHost>,
    ) -> Result<(), ServiceError> {
        let result = {
            let _slot = self.slot.write().unwrap_or_else(PoisonError::into_inner);
            if publisher.get().is_none() {
                self.ensure_unreserved()?;
            }
            publisher.set(host)
        };
        // The rejected publisher may run arbitrary destructors.
        result.map_err(|_| {
            ServiceError::History("plugin configuration publisher already installed".into())
        })
    }

    pub(super) fn publish(
        &self,
        base: &Arc<RuntimeConfiguration>,
        mut next: RuntimeConfiguration,
    ) -> Result<Arc<RuntimeConfiguration>, ServiceError> {
        let mut slot = self.slot.write().unwrap_or_else(PoisonError::into_inner);
        if !Arc::ptr_eq(base, &slot) {
            return Err(ServiceError::Config(
                norte_code_config::ConfigError::Invalid {
                    path: "revision".to_owned(),
                    message: "configuration changed while preparing this edit; retry".to_owned(),
                },
            ));
        }
        self.ensure_unreserved()?;
        next.revision = base
            .revision
            .checked_add(1)
            .ok_or_else(|| ServiceError::History("configuration revision exhausted".to_owned()))?;
        let next = Arc::new(next);
        *slot = next.clone();
        Ok(next)
    }
    pub(super) fn edit(
        &self,
        apply: impl FnOnce(&mut RuntimeConfiguration) -> Result<(), ServiceError>,
    ) -> Result<Arc<RuntimeConfiguration>, ServiceError> {
        let base = self.active();
        let mut candidate = base.as_ref().clone();
        apply(&mut candidate)?;
        self.publish(&base, candidate)
    }
}

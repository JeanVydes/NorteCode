//! Preparing and publishing service configuration without modifying live readers.
use super::configuration::RuntimeConfiguration;
use super::skills::discover_skills;
use super::{ReloadedConfig, Service};
use crate::{ModelSpec, ServiceError};
use norte_code_config::{ApiKey, Config, ServiceConfig, keys::KeyStore};
use norte_code_core::catalog::{
    Catalog, CatalogError, load_catalog_files, models_path, providers_path,
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, PoisonError},
};

impl Service {
    /// Select the service configuration file for host-initiated edits.
    pub fn set_config_path(&self, path: Option<PathBuf>) {
        *self
            .config_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = path;
    }
    /// The explicitly selected service configuration path, if any.
    #[must_use]
    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    /// The effective default profile from one published configuration revision.
    #[must_use]
    pub fn config(&self) -> Config {
        self.configuration.active().default_profile().clone()
    }
    /// The currently published revision, local to this service instance.
    #[must_use]
    pub fn configuration_revision(&self) -> u64 {
        self.configuration.active().revision()
    }
    /// The key source installed by the host. Credentials are not config declarations.
    #[must_use]
    pub fn key_store(&self) -> Option<Arc<dyn KeyStore>> {
        self.configuration.active().default_profile().keys.clone()
    }

    pub(super) fn remember_secret(&self, key: &ApiKey) {
        let value = key.expose().trim();
        if !value.is_empty() {
            let mut secrets = self
                .observed_secrets
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            if !secrets.iter().any(|s| s == value) {
                secrets.push(value.to_owned());
            }
        }
    }
    pub(super) fn redactions(&self) -> Vec<String> {
        let mut out = self.configuration.active().redactions().to_vec();
        out.extend(
            self.observed_secrets
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .cloned(),
        );
        out.sort();
        out.dedup();
        out
    }

    /// Prepare profiles, catalogue, default routes, skills and redactions, then
    /// publish them together. Open readers finish on their original revision.
    ///
    /// # Errors
    /// Invalid files, unavailable configured routes or a concurrent edit leave
    /// the previously active revision untouched.
    pub fn reload_config(&self) -> Result<ReloadedConfig, ServiceError> {
        let base = self.configuration.active();
        let path = self.config_path();
        let project = self
            .workspace_root
            .ancestors()
            .map(|dir| dir.join(".norte-code").join("service.json"))
            .find(|candidate| candidate.exists());
        let service = ServiceConfig::load(path.as_deref(), project.as_deref())?;
        let catalog = Self::read_catalog_candidate(&base)?;
        self.activate_config(&base, service, catalog)
    }
    fn read_catalog_candidate(base: &RuntimeConfiguration) -> Result<Arc<Catalog>, ServiceError> {
        match load_catalog_files() {
            Ok(catalog) => Ok(Arc::new(catalog)),
            Err(CatalogError::Read { ref source, .. })
                if source.kind() == std::io::ErrorKind::NotFound
                    && [providers_path(), models_path()]
                        .iter()
                        .all(|p| p.as_ref().is_ok_and(|p| p.try_exists().ok() == Some(false)))
                    && !base.file_backed =>
            {
                Ok(base.file_catalog.clone())
            }
            Err(error) => Err(error.into()),
        }
    }
    /// Before accepting clients, publish operator recipes with their actual current plugin composition.
    ///
    /// # Errors
    /// Refuses invalid definitions or a stale prospective composition; never assumes missing proof.
    pub fn publish_startup_recipe_config(&self, config: ServiceConfig) -> Result<(), ServiceError> {
        let base = self.configuration.active();
        self.activate_config(&base, config, base.file_catalog.clone())
            .map(|_| ())
    }
    pub(super) fn activate_config(
        &self,
        base: &Arc<RuntimeConfiguration>,
        service: ServiceConfig,
        catalog: Arc<Catalog>,
    ) -> Result<ReloadedConfig, ServiceError> {
        let default_id = service.default_agent.clone();
        let mut profiles: BTreeMap<_, _> = service
            .agents
            .into_iter()
            .map(|mut profile| {
                profile.keys.clone_from(&base.default_profile().keys);
                (profile.id.clone(), profile)
            })
            .collect();
        let default = profiles
            .remove(&default_id)
            .ok_or(ServiceError::UnknownProfile(default_id))?;
        let mut candidate = base.as_ref().clone();
        if !Arc::ptr_eq(&catalog, &base.file_catalog) {
            candidate.file_backed = true;
        }
        candidate.fixed_recipes = Arc::new(service.fixed_recipes);
        candidate.set_tool_policy(Arc::new(service.tool_policy));
        candidate.set_file_catalog(catalog);
        candidate.set_profiles(default.clone(), profiles);
        candidate.skills = Arc::new(discover_skills(&default, &self.workspace_root));
        let active = self.publish_composed_config(base, candidate, &service.plugin_composition)?;
        let warnings = active.catalog().warnings().to_vec();
        self.retire_changed_mcp(&active);
        Ok(ReloadedConfig {
            config: default,
            revision: active.revision(),
            warnings,
        })
    }
    pub(super) fn prepare_routes(
        &self,
        state: &mut RuntimeConfiguration,
    ) -> Result<(), ServiceError> {
        let catalog = state.catalog();
        let mut default = None;
        for profile in state.named_profiles().values() {
            let spec = match (&profile.default_provider, &profile.default_model) {
                (Some(p), Some(m)) => Some(ModelSpec::from_catalog(profile, &catalog, p, m, None)?),
                (None, None) => None,
                _ => return Err(ServiceError::NoModelConfigured),
            };
            if let Some(spec) = &spec {
                self.factory.build(spec, &spec.capabilities)?;
            }
            if profile.id == state.default_profile().id {
                default = spec;
            }
        }
        state.routes_validated = true;
        state.default_spec = default;
        Ok(())
    }
    pub(super) fn missing_model_error_for_session(
        &self,
        key: &norte_code_wire::SessionKey,
    ) -> ServiceError {
        let config = match self.profile_for_session(key) {
            Ok(config) => config,
            Err(error) => return error,
        };
        match (
            config.default_provider.as_deref(),
            config.default_model.as_deref(),
        ) {
            (Some(p), Some(m)) => self
                .default_spec_for(&config, &self.catalog(), p, m)
                .err()
                .unwrap_or(ServiceError::NoModelConfigured),
            _ => ServiceError::NoModelConfigured,
        }
    }
    pub(super) fn default_spec_for(
        &self,
        config: &Config,
        catalog: &Catalog,
        provider: &str,
        model: &str,
    ) -> Result<ModelSpec, ServiceError> {
        if provider.trim().is_empty() || model.trim().is_empty() {
            return Err(ServiceError::NoModelConfigured);
        }
        let spec = ModelSpec::from_catalog(config, catalog, provider, model, None)?;
        self.remember_secret(&spec.api_key);
        Ok(spec)
    }
    /// Resolved default model in the active revision.
    #[must_use]
    pub fn default_spec(&self) -> Option<ModelSpec> {
        self.configuration.active().default_spec.clone()
    }
    /// Effective file and plugin catalogue in the active revision.
    #[must_use]
    pub fn catalog(&self) -> Arc<Catalog> {
        self.configuration.active().catalog()
    }
}

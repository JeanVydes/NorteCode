//! Plugin tools, their producers and plugin-owned catalogue rows form one contribution.
pub use crate::runtime::request_projection::PromptGuidance;
mod automatic_context;
mod summary_recipe;
pub use automatic_context::AutomaticContextRegistration;
pub use summary_recipe::{RetentionAdmission, SummaryRecipe};
mod reload;
use super::Service;
use crate::{ModelSpec, ServiceError};
use norte::AnyFunction;
use norte_code_core::catalog::Catalog;
use norte_code_wire::catalog::{Models, Providers};
pub use reload::{CommitPluginConfig, PluginConfigurationHost, PreparePluginConfig};
use std::{collections::BTreeMap, sync::Arc};

impl Service {
    /// Supplies catalogue entries contributed by server-loaded plugins.
    ///
    /// Plugin code belongs to the host process, so the service keeps only its
    /// catalogue offer. A later catalogue refresh can then rebuild the same
    /// merged view instead of silently dropping plugin providers and models.
    pub fn set_plugin_catalogue(&self, providers: Providers, models: Models) {
        if let Err(error) = self.configuration.edit(|candidate| {
            candidate.set_plugin_catalog(providers, models);
            candidate.refresh_redactions();
            Ok(())
        }) {
            tracing::error!(%error, "plugin catalogue activation rejected");
        }
    }

    /// Supplies tools contributed by server-loaded plugins.
    ///
    /// The host builds and owns the plugin objects; the service only holds the
    /// erased functions so each engine can register them beside the built-ins.
    pub fn set_plugin_tools(&self, tools: Vec<Arc<dyn norte::AnyFunction>>) {
        if let Err(error) = self.configuration.edit(|next| {
            next.plugin_functions = Arc::new(tools);
            Ok(())
        }) {
            tracing::error!(%error, "plugin tool activation rejected");
        }
    }

    /// Supplies which plugin declared each plugin tool, by tool name.
    ///
    /// The agent uses this to label a tool call with its origin, so a reader can
    /// tell a plugin tool from a built-in one in the transcript.
    pub fn set_plugin_tool_origins(&self, origins: BTreeMap<String, String>) {
        if let Err(error) = self.configuration.edit(|next| {
            next.plugin_tool_sources = Arc::new(origins);
            Ok(())
        }) {
            tracing::error!(%error, "plugin origins activation rejected");
        }
    }

    /// The plugin that declared a tool, when it was a plugin tool.
    pub(crate) fn plugin_tool_origin(&self, tool: &str) -> Option<String> {
        self.configuration
            .active()
            .plugin_origins()
            .get(tool)
            .cloned()
    }

    /// Publish the full active plugin contribution without modifying the file catalogue.
    ///
    /// # Errors
    /// A concurrent configuration edit prevents stale publication.
    pub fn publish_plugin_resources(
        &self,
        tools: Vec<Arc<dyn AnyFunction>>,
        origins: BTreeMap<String, String>,
        providers: Providers,
        models: Models,
    ) -> Result<(), ServiceError> {
        self.replace_plugin_resources(None, tools, origins, providers, models)
    }
    /// Install the genuine file-only base after restoring sessions from their effective catalogue.
    ///
    /// # Errors
    /// A concurrent configuration edit prevents stale publication.
    pub fn initialize_plugin_resources(
        &self,
        file_base: Arc<Catalog>,
        tools: Vec<Arc<dyn AnyFunction>>,
        origins: BTreeMap<String, String>,
        providers: Providers,
        models: Models,
    ) -> Result<(), ServiceError> {
        self.replace_plugin_resources(Some(file_base), tools, origins, providers, models)
    }
    fn replace_plugin_resources(
        &self,
        file_base: Option<Arc<Catalog>>,
        tools: Vec<Arc<dyn AnyFunction>>,
        origins: BTreeMap<String, String>,
        providers: Providers,
        models: Models,
    ) -> Result<(), ServiceError> {
        self.configuration
            .edit(|next| {
                if let Some(base) = file_base {
                    next.routes_validated = true;
                    next.file_catalog = base;
                }
                next.plugin_functions = Arc::new(tools);
                next.plugin_tool_sources = Arc::new(origins);
                next.set_plugin_catalog(providers, models);
                let profile = next.default_profile();
                if let (Some(provider), Some(model)) =
                    (&profile.default_provider, &profile.default_model)
                {
                    // Withdrawing a plugin must still succeed when it supplied the previous default.
                    next.default_spec =
                        ModelSpec::from_catalog(profile, &next.catalog(), provider, model, None)
                            .ok();
                }
                next.refresh_redactions();
                Ok(())
            })
            .map(|_| ())
    }
}

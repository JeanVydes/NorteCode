//! Trusted, synchronous adapter between the configuration publisher and the native registry.
//! Neither an extension nor its invocation context receives this authority.
use super::{AnyFunction, Arc, BTreeMap, Models, Providers, Service, ServiceError};
use crate::service::configuration::RuntimeConfiguration;
use norte_code_wire::plugin_manifest::CompositionPolicy;
use std::cell::{OnceCell, RefCell};

/// Single infallible-preparation, fallible compare-and-publish step; no plugin callback.
pub type CommitPluginConfig<'a> = Box<dyn FnOnce() -> Result<(), String> + 'a>;
/// Complete a candidate from the registry's *prospective* resources, before locking publication.
pub type PreparePluginConfig<'a> = Box<
    dyn FnOnce(
            Vec<Arc<dyn AnyFunction>>,
            BTreeMap<String, String>,
            Providers,
            Models,
            Option<std::collections::BTreeSet<String>>,
        ) -> Result<CommitPluginConfig<'a>, String>
        + 'a,
>;

/// Composition authority supplied by the executable, never by an installed plugin.
pub trait PluginConfigurationHost: Send + Sync {
    /// Whether a published operator selection reserves automatic context, even if
    /// the current profile cannot invoke it. Does not grant access to context.
    fn has_context_strategy_selection(&self) -> bool {
        false
    }
    /// Reserve the bounded native summary dispatch. A host exposing replaceable
    /// strategies must linearize this reservation with publication.
    /// # Errors
    /// An explicit owner must never be replaced by a native request.
    fn admit_native_threshold(
        &self,
    ) -> Result<Box<dyn Send + Sync>, norte_code_plugin_api::ExtensionError> {
        if self.has_context_strategy_selection() {
            Err(norte_code_plugin_api::ExtensionError::Denied)
        } else {
            Ok(Box::new(()))
        }
    }
    /// Selected data-only context strategy, its identity stamp and nontransferable generation reservation.
    fn context_strategy(
        &self,
        _grants: &norte_code_config::PluginPolicies,
    ) -> Option<crate::service::plugin_resources::AutomaticContextRegistration> {
        None
    }
    /// A narrowly admitted recipe for synchronous summary only. Absence preserves legacy.
    ///
    /// # Errors
    /// A refused explicit selection must abort rather than silently invoke a different policy.
    fn admit_summary_recipe(
        &self,
        _grants: &norte_code_config::PluginPolicies,
    ) -> Result<Option<super::SummaryRecipe>, norte_code_plugin_api::ExtensionError> {
        Ok(None)
    }
    /// Metadata-only selection of extra retained context. Absence means legacy.
    /// # Errors
    /// A denied named strategy aborts the compaction without altering the original.
    fn admit_retention(
        &self,
        _grants: &norte_code_config::PluginPolicies,
    ) -> Result<Option<super::RetentionAdmission>, norte_code_plugin_api::ExtensionError> {
        Ok(None)
    }
    /// Ordered declarative guidance from the effective session profile, not a model layer grant.
    fn prompt_guidance(
        &self,
        _grants: &norte_code_config::PluginPolicies,
        _current: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Option<super::PromptGuidance> {
        None
    }
    /// Restrictions over registered tool names and origin, never positive grants.
    fn tool_gates(
        &self,
        _surface: norte_code_plugin_api::tool_gate::GateSurface,
        _grants: &norte_code_config::PluginPolicies,
    ) -> Vec<Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>> {
        Vec::new()
    }
    /// Ordered SDK layers for an explicitly granted full-request scope. Existing host
    /// implementations provide none. The closure checks whether the selecting profile revision
    /// still owns the request; a registry adapter must also admit its own resident generation.
    fn inference_layers(
        &self,
        _grants: &norte_code_config::PluginPolicies,
        _current: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Vec<Arc<dyn norte::Layer>> {
        Vec::new()
    }

    /// Profile/provider-specific candidates and separately granted selection policies.
    fn route_policies(
        &self,
        _profile: &str,
        _provider: &str,
        _grants: &norte_code_config::PluginPolicies,
    ) -> (
        Vec<String>,
        Vec<Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>>,
    ) {
        (Vec::new(), Vec::new())
    }

    /// Ordered, metadata-only proposal contributors. No handles to a session or model.
    fn inference_policies(
        &self,
        _grants: &norte_code_config::PluginPolicies,
    ) -> Vec<Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>> {
        Vec::new()
    }

    /// Model tools offered by the current registry and bound to registered generations.
    fn session_tools(&self) -> Vec<crate::service::model_tools::ModelToolRegistration> {
        Vec::new()
    }

    /// Prepare once, then invoke its commit only if the registry can atomically publish.
    ///
    /// # Errors
    /// Busy, invalid and conflicting candidates leave both previous generations active.
    fn reconcile(
        &self,
        policy: &CompositionPolicy,
        prepare: PreparePluginConfig<'_>,
    ) -> Result<(), String>;
}

impl Service {
    /// Legacy automatic compaction may operate only when no owner was selected.
    pub(in crate::service) fn legacy_automatic_context_available(&self) -> bool {
        !self
            .plugin_configuration
            .get()
            .is_some_and(|host| host.has_context_strategy_selection())
    }

    /// Bind the trusted host publisher once during startup. It cannot replace a live owner.
    ///
    /// # Errors
    /// Returns an error if another publisher was already installed or a
    /// submitted input reserves the configuration for engine or stream opening.
    pub fn bind_plugin_configuration(
        &self,
        host: Arc<dyn PluginConfigurationHost>,
    ) -> Result<(), ServiceError> {
        self.configuration
            .bind_publisher(&self.plugin_configuration, host)
    }

    pub(in crate::service) fn publish_composed_config(
        &self,
        base: &Arc<RuntimeConfiguration>,
        mut candidate: RuntimeConfiguration,
        policy: &CompositionPolicy,
    ) -> Result<Arc<RuntimeConfiguration>, ServiceError> {
        let validate = |next: &mut RuntimeConfiguration| {
            self.prepare_routes(next)?;
            next.refresh_redactions();
            Ok::<_, ServiceError>(())
        };
        let Some(host) = self.plugin_configuration.get() else {
            validate(&mut candidate)?;
            return self.configuration.publish(base, candidate);
        };
        let active = OnceCell::new();
        let error = RefCell::new(None);
        let capture = |failure| {
            error.replace(Some(failure));
            "runtime configuration candidate rejected".to_owned()
        };
        let activated = &active;
        host.reconcile(policy,Box::new(move |tools, origins, providers, models, excluded| {
            candidate.fixed_text_composition = base.revision().checked_add(1).zip(excluded);
            candidate.plugin_functions = Arc::new(tools);
            candidate.plugin_tool_sources = Arc::new(origins);
            candidate.set_plugin_catalog(providers,models);
            validate(&mut candidate).map_err(capture)?;
            Ok(Box::new(move || {
                let next=self.configuration.publish(base,candidate).map_err(capture)?;
                activated.set(next).map_err(|_| "configuration already published".to_owned())
            }))
        })).map_err(|_| error.into_inner().unwrap_or_else(|| ServiceError::Config(norte_code_config::ConfigError::Invalid {
                path:"plugin_composition".into(),
                message:"plugin generation rejected or a final effect is still committing; the old configuration remains active".into(),
            })))?;
        active.into_inner().ok_or_else(|| {
            ServiceError::History("plugin configuration publisher did not commit".into())
        })
    }
}

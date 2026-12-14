//! Bind the executable's registry and the service's configuration at a single publication.
use norte_code_agent::service::plugin_resources::{PluginConfigurationHost, PreparePluginConfig};
use norte_code_plugin_host::PluginHostAdapter;
use norte_code_wire::{
    catalog::{Models, Providers},
    plugin_manifest::CompositionPolicy,
};
use std::sync::Arc;
mod layer;
mod policy;

pub(super) struct RegistryConfig(
    pub(super) Arc<PluginHostAdapter>,
    pub(super) std::sync::Weak<norte_code_agent::Service>,
);

impl PluginConfigurationHost for RegistryConfig {
    fn has_context_strategy_selection(&self) -> bool {
        self.0.has_context_strategy_selection()
    }
    fn admit_native_threshold(
        &self,
    ) -> Result<Box<dyn Send + Sync>, norte_code_plugin_api::ExtensionError> {
        Ok(Box::new(self.0.admit_native_threshold()?))
    }
    fn context_strategy(
        &self,
        grants: &norte_code_config::PluginPolicies,
    ) -> Option<norte_code_agent::service::plugin_resources::AutomaticContextRegistration> {
        let (owner, lease, strategy) = self
            .0
            .context_strategy(|id, cap| norte_code_config::allows_capability(grants, id, cap))?;
        let epoch = lease.epoch()?;
        Some(
            norte_code_agent::service::plugin_resources::AutomaticContextRegistration::new(
                owner,
                epoch,
                strategy,
                move || Some(Box::new(lease.admit().ok()?) as Box<dyn Send + Sync>),
            ),
        )
    }

    fn admit_summary_recipe(
        &self,
        grants: &norte_code_config::PluginPolicies,
    ) -> Result<
        Option<norte_code_agent::service::plugin_resources::SummaryRecipe>,
        norte_code_plugin_api::ExtensionError,
    > {
        Ok(self
            .0
            .admit_summary_recipe(|id, cap| norte_code_config::allows_capability(grants, id, cap))?
            .map(|(instruction, permit)| {
                norte_code_agent::service::plugin_resources::SummaryRecipe::new(instruction, permit)
            }))
    }

    fn admit_retention(
        &self,
        grants: &norte_code_config::PluginPolicies,
    ) -> Result<
        Option<norte_code_agent::service::plugin_resources::RetentionAdmission>,
        norte_code_plugin_api::ExtensionError,
    > {
        Ok(self
            .0
            .admit_retention(|id, cap| norte_code_config::allows_capability(grants, id, cap))?
            .map(|(policy, permit)| {
                norte_code_agent::service::plugin_resources::RetentionAdmission::new(policy, permit)
            }))
    }
    fn prompt_guidance(
        &self,
        grants: &norte_code_config::PluginPolicies,
        current: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Option<norte_code_agent::service::plugin_resources::PromptGuidance> {
        let (leases, parts): (Vec<_>, Vec<_>) = self
            .0
            .prompt_fragments(|id, cap| norte_code_config::allows_capability(grants, id, cap))
            .into_iter()
            .unzip();
        if parts.is_empty() {
            return None;
        }
        Some(
            norte_code_agent::service::plugin_resources::PromptGuidance::new(parts, move || {
                let permits = leases
                    .iter()
                    .map(|lease| lease.admit().ok())
                    .collect::<Option<Vec<_>>>()?;
                current().then_some(permits)
            }),
        )
    }

    fn tool_gates(
        &self,
        surface: norte_code_plugin_api::tool_gate::GateSurface,
        grants: &norte_code_config::PluginPolicies,
    ) -> Vec<Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>> {
        self.0
            .tool_gates(surface, |id, cap| {
                norte_code_config::allows_capability(grants, id, cap)
            })
            .into_iter()
            .map(|(generation, gate)| {
                Arc::new(GrantedToolGate { generation, gate })
                    as Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>
            })
            .collect()
    }

    fn session_tools(&self) -> Vec<norte_code_agent::service::model_tools::ModelToolRegistration> {
        self.0
            .scoped_model_tools()
            .into_iter()
            .map(|entry| {
                let generation = entry.generation;
                norte_code_agent::service::model_tools::ModelToolRegistration::new(
                    self.1.clone(),
                    entry.manifest,
                    entry.tool,
                    move || Ok(Box::new(generation.admit()?)),
                )
            })
            .collect()
    }

    fn inference_layers(
        &self,
        grants: &norte_code_config::PluginPolicies,
        current: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Vec<Arc<dyn norte::Layer>> {
        self.0
            .inference_layers(|id, capability| {
                norte_code_config::allows_capability(grants, id, capability)
            })
            .into_iter()
            .map(|(generation, inner)| {
                Arc::new(layer::GrantedLayer {
                    inner,
                    generation,
                    current: current.clone(),
                }) as Arc<dyn norte::Layer>
            })
            .collect()
    }

    fn route_policies(
        &self,
        profile: &str,
        provider: &str,
        grants: &norte_code_config::PluginPolicies,
    ) -> (
        Vec<String>,
        Vec<Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>>,
    ) {
        let (models, policies) = self.0.route_policies(profile, provider, |id, cap| {
            norte_code_config::allows_capability(grants, id, cap)
        });
        (
            models,
            policies
                .into_iter()
                .map(|(generation, inner)| {
                    Arc::new(policy::GrantedPolicy { generation, inner })
                        as Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>
                })
                .collect(),
        )
    }
    fn inference_policies(
        &self,
        grants: &norte_code_config::PluginPolicies,
    ) -> Vec<Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>> {
        self.0
            .inference_policies(|id, capability| {
                norte_code_config::allows_capability(grants, id, capability)
            })
            .into_iter()
            .map(|(generation, inner)| {
                Arc::new(policy::GrantedPolicy { generation, inner })
                    as Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>
            })
            .collect()
    }

    fn reconcile(
        &self,
        policy: &CompositionPolicy,
        prepare: PreparePluginConfig<'_>,
    ) -> Result<(), String> {
        self.0
            .prepare_distribution(policy, policy.bundled.as_ref(), |next| {
                prepare(
                    next.tools.functions.clone(),
                    next.tools.origins.clone(),
                    Providers {
                        providers: next.catalogue.providers.clone(),
                    },
                    Models {
                        models: next.catalogue.models.clone(),
                    },
                    next.fixed_text_exclusions(),
                )
            })
            .map(|_| ())
    }
}

struct GrantedToolGate {
    generation: norte_code_plugin_host::GenerationLease,
    gate: Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>,
}
impl norte_code_plugin_api::tool_gate::ToolChoiceGate for GrantedToolGate {
    fn retain(&self, offer: norte_code_plugin_api::tool_gate::ToolOffer<'_>) -> bool {
        self.generation
            .admit()
            .is_ok_and(|_permit| self.gate.retain(offer))
    }

    fn retain_skill(&self, declared_tools: &[String]) -> bool {
        self.generation
            .admit()
            .is_ok_and(|_permit| self.gate.retain_skill(declared_tools))
    }
}

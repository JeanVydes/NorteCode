//! Manifest and host policy are both required before an inference contribution can run.
use super::PluginHostAdapter;
use crate::{GenerationLease, Plugin};
use norte_code_plugin_api::{PluginCapability, PluginId, inference_policy::InferencePolicy};
use std::sync::Arc;

/// Profile-authorized candidate models and the policy owners from the same revision.
pub type RoutePolicies = (
    Vec<String>,
    Vec<(GenerationLease, Arc<dyn InferencePolicy>)>,
);

/// Explicit registry owner, revocable generation and its public data-only strategy.
pub type ContextRegistration = (
    PluginId,
    GenerationLease,
    Arc<dyn norte_code_plugin_api::context_projection::ContextStrategy>,
);

impl PluginHostAdapter {
    fn granted_contributions<T: ?Sized>(
        &self,
        cap: PluginCapability,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
        get: impl Fn(&dyn Plugin) -> Option<Arc<T>>,
    ) -> Vec<(GenerationLease, Arc<T>)> {
        let Some(registry) = self.registry.get() else {
            return Vec::new();
        };
        let active = registry.current();
        active
            .resolved
            .order
            .iter()
            .filter_map(|id| {
                let name = id.as_str();
                let manifest = registry.inventory.manifests.get(name)?;
                if !manifest.capabilities.contains(&cap) || !allow(id, cap) {
                    return None;
                }
                let lease = GenerationLease::new(active.permits.get(name)?);
                let resident = active.plugins.resident(name)?;
                get(&**resident.read()).map(|object| (lease, object))
            })
            .collect()
    }
    /// Whether the published operator policy names an automatic-context owner.
    /// No grant, generation permit or executable callback is implied by a selection.
    #[must_use]
    pub fn has_context_strategy_selection(&self) -> bool {
        use norte_code_plugin_api::context_projection::AUTOMATIC_CONTEXT;
        self.registry.get().is_some_and(|registry| {
            registry
                .current()
                .policy
                .strategies
                .contains_key(AUTOMATIC_CONTEXT)
        })
    }
    /// Admit one native threshold summary against selection publication. No lock
    /// survives this call; the permit merely makes a conflicting activation busy.
    /// # Errors
    /// Rejects an uninitialized registry or any explicitly selected automatic owner.
    pub fn admit_native_threshold(
        &self,
    ) -> Result<crate::EffectPermit, norte_code_plugin_api::ExtensionError> {
        use norte_code_plugin_api::{ExtensionError, context_projection::AUTOMATIC_CONTEXT};
        let registry = self.registry.get().ok_or(ExtensionError::Revoked)?;
        let active = registry
            .active
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active.policy.strategies.contains_key(AUTOMATIC_CONTEXT) {
            return Err(ExtensionError::Denied);
        }
        // Same lock order as publication: active, then transition.
        GenerationLease::new(&self.native_threshold).admit()
    }

    /// Return the explicitly selected context strategy and the generation needed
    /// to reserve its callbacks. A sole installed contributor is not an opt-in.
    pub fn context_strategy(
        &self,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Option<ContextRegistration> {
        use norte_code_plugin_api::context_projection::AUTOMATIC_CONTEXT;
        let registry = self.registry.get()?;
        let active = registry.current();
        let owner = active.policy.strategies.get(AUTOMATIC_CONTEXT)?;
        if active.resolved.strategies.get(AUTOMATIC_CONTEXT) != Some(owner) {
            return None;
        }
        let name = owner.as_str();
        let manifest = registry.inventory.manifests.get(name)?;
        let caps = [
            PluginCapability::ReadHistory,
            PluginCapability::ReadContext,
            PluginCapability::TransformContext,
        ];
        if !caps
            .into_iter()
            .all(|cap| manifest.capabilities.contains(&cap) && allow(owner, cap))
        {
            return None;
        }
        let lease = GenerationLease::new(active.permits.get(name)?);
        // A grant check can overlap publication. Reserve the generation for the
        // plugin getter only; consumers must still admit each actual effect.
        let _lookup = lease.admit().ok()?;
        let resident = active.plugins.resident(name)?;
        let strategy = resident.read().context_strategy()?;
        Some((owner.clone(), lease, strategy))
    }
    /// Granted static and conditional rules in resolved dependency/priority/ID order.
    pub fn prompt_fragments(
        &self,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Vec<(
        GenerationLease,
        (PluginId, norte_code_plugin_api::AnchoredPrompt),
    )> {
        use PluginCapability::{ComposeTurnPrompt, ContributePrompt};
        use norte_code_plugin_api::{AnchoredPrompt, PromptAnchor};
        let Some(registry) = self.registry.get() else {
            return Vec::new();
        };
        let active = registry.current();
        let mut out = Vec::new();
        for id in &active.resolved.order {
            let Some(m) = registry.inventory.manifests.get(id.as_str()) else {
                continue;
            };
            let Some(permit) = active.permits.get(id.as_str()) else {
                continue;
            };
            let rules = m
                .prompt
                .iter()
                .map(|f| (ContributePrompt, PromptAnchor::InitialTask, f))
                .chain(
                    m.turn_prompts
                        .iter()
                        .map(|(a, f)| (ComposeTurnPrompt, *a, f)),
                );
            for (cap, anchor, fragment) in rules {
                if m.capabilities.contains(&cap) && allow(id, cap) {
                    out.push((
                        GenerationLease::new(permit),
                        (
                            id.clone(),
                            AnchoredPrompt {
                                anchor,
                                fragment: fragment.clone(),
                            },
                        ),
                    ));
                }
            }
        }
        out
    }

    /// Metadata-only restrictions from the active graph in resolved order.
    pub fn tool_gates(
        &self,
        surface: norte_code_plugin_api::tool_gate::GateSurface,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Vec<(
        GenerationLease,
        Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>,
    )> {
        self.granted_contributions(surface.capability(), allow, |p| p.tool_gate())
    }

    /// Obtain real SDK layers in resolved order with recheckable generation ownership.
    pub fn inference_layers(
        &self,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Vec<(GenerationLease, Arc<dyn norte::Layer>)> {
        self.granted_contributions(PluginCapability::ApplyInferenceLayer, allow, |p| {
            p.inference_layer()
        })
    }
    /// Obtain metadata-only policies independently of full inference access.
    pub fn inference_policies(
        &self,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Vec<(GenerationLease, Arc<dyn InferencePolicy>)> {
        self.granted_contributions(PluginCapability::EvaluateInference, allow, |p| {
            p.inference_policy()
        })
    }

    /// Return declared fallback candidates and granted policies from one registry generation.
    pub fn route_policies(
        &self,
        profile: &str,
        provider: &str,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> RoutePolicies {
        let Some(registry) = self.registry.get() else {
            return (Vec::new(), Vec::new());
        };
        let active = registry.current();
        let models = active
            .policy
            .fallback_models
            .get(profile)
            .and_then(|p| p.get(provider))
            .cloned()
            .unwrap_or_default();
        if models.is_empty() {
            return (models, Vec::new());
        }
        let selected = active
            .resolved
            .order
            .iter()
            .filter_map(|id| {
                let name = id.as_str();
                let cap = PluginCapability::SelectInferenceRoute;
                if !allow(id, cap)
                    || !registry
                        .inventory
                        .manifests
                        .get(name)?
                        .capabilities
                        .contains(&cap)
                {
                    return None;
                }
                let lease = GenerationLease::new(active.permits.get(name)?);
                let resident = active.plugins.resident(name)?;
                resident
                    .read()
                    .inference_policy()
                    .map(|policy| (lease, policy))
            })
            .collect();
        (models, selected)
    }
}

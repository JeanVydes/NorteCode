//! Manifest and host policy are both required before an inference contribution can run.
use super::PluginHostAdapter;
use crate::{GenerationLease, Plugin};
use norte_code_plugin_api::{PluginCapability, PluginId, inference_policy::InferencePolicy};
use std::sync::Arc;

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
    ) -> (
        Vec<String>,
        Vec<(GenerationLease, Arc<dyn InferencePolicy>)>,
    ) {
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

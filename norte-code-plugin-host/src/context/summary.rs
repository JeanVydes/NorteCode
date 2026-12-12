//! Selection admits one synchronous summary instruction, never a compaction trigger.
use super::PluginHostAdapter;
use crate::{EffectPermit, GenerationLease};
use norte_code_plugin_api::{
    ExtensionError, PluginCapability, PluginId, PromptFragment, SUMMARY_STRATEGY,
};

impl PluginHostAdapter {
    /// Explicitly selected owner, bounded instruction and a reservation through effect commit.
    /// Absence means legacy; a selected but ungranted/retired owner never means legacy.
    ///
    /// # Errors
    /// Returns a denial, invalid configuration or revocation before any recipe can be used.
    pub fn admit_summary_recipe(
        &self,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Result<Option<(PromptFragment, EffectPermit)>, ExtensionError> {
        let Some(registry) = self.registry.get() else {
            return Ok(None);
        };
        let view = registry.current();
        let Some(owner) = view.policy.strategies.get(SUMMARY_STRATEGY) else {
            return Ok(None);
        };
        if view.resolved.strategies.get(SUMMARY_STRATEGY) != Some(owner) {
            return Err(ExtensionError::Invalid);
        }
        let name = owner.as_str();
        let manifest = registry
            .inventory
            .manifests
            .get(name)
            .ok_or(ExtensionError::Invalid)?;
        let cap = PluginCapability::GuideCompactionSummary;
        if !manifest.capabilities.contains(&cap) || !allow(owner, cap) {
            return Err(ExtensionError::Denied);
        }
        let instruction = manifest
            .summary_request
            .clone()
            .ok_or(ExtensionError::Invalid)?;
        let permit =
            GenerationLease::new(view.permits.get(name).ok_or(ExtensionError::Revoked)?).admit()?;
        Ok(Some((instruction, permit)))
    }
}

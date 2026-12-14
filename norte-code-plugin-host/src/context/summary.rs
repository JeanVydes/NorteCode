//! Selection admits one synchronous summary instruction, never a compaction trigger.
use super::PluginHostAdapter;
use crate::{EffectPermit, GenerationLease};
use norte_code_plugin_api::{
    ExtensionError, PluginCapability, PluginId, PromptFragment, SUMMARY_STRATEGY,
};

/// A scope-limited policy together with the effect reservation covering its use.
pub type RetentionAdmission = (
    std::sync::Arc<dyn norte_code_plugin_api::retention::RetentionPolicy>,
    EffectPermit,
);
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
        let Some(name) = admitted_owner(&view, SUMMARY_STRATEGY)? else {
            return Ok(None);
        };
        let manifest = registry
            .inventory
            .manifests
            .get(name)
            .ok_or(ExtensionError::Invalid)?;
        let cap = PluginCapability::GuideCompactionSummary;
        if !manifest.capabilities.contains(&cap) || !allow(&manifest.plugin, cap) {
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

    /// Admit the one selected metadata-only retention policy, or use legacy when no owner is named.
    /// # Errors
    /// Rejects unauthorized, missing or retired selections.
    pub fn admit_retention(
        &self,
        allow: impl Fn(&PluginId, PluginCapability) -> bool,
    ) -> Result<Option<RetentionAdmission>, ExtensionError> {
        let Some(registry) = self.registry.get() else {
            return Ok(None);
        };
        let view = registry.current();
        let Some(name) = admitted_owner(&view, norte_code_plugin_api::retention::STRATEGY)? else {
            return Ok(None);
        };
        let m = registry
            .inventory
            .manifests
            .get(name)
            .ok_or(ExtensionError::Invalid)?;
        let cap = PluginCapability::SelectCompactionRetention;
        if !m.capabilities.contains(&cap) || !allow(&m.plugin, cap) {
            return Err(ExtensionError::Denied);
        }
        let permit =
            GenerationLease::new(view.permits.get(name).ok_or(ExtensionError::Revoked)?).admit()?;
        let resident = view.plugins.resident(name).ok_or(ExtensionError::Revoked)?;
        let policy = resident
            .read()
            .retention_policy()
            .ok_or(ExtensionError::Invalid)?;
        Ok(Some((policy, permit)))
    }
}
fn admitted_owner<'a>(
    view: &'a crate::lifecycle::View,
    point: &str,
) -> Result<Option<&'a str>, ExtensionError> {
    let Some(owner) = view.policy.strategies.get(point) else {
        return Ok(None);
    };
    if view.resolved.strategies.get(point) != Some(owner) {
        return Err(ExtensionError::Invalid);
    }
    Ok(Some(owner.as_str()))
}

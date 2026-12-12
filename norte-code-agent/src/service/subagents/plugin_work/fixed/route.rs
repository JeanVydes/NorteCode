//! Operator-pinned profile and transport resolution before first admission.
use super::{ExtensionError, FixedRecipe, Service, SessionKey};
impl Service {
    pub(super) fn fixed_profile_model(
        &self,
        parent: &SessionKey,
        recipe: &FixedRecipe<'_>,
    ) -> Result<crate::ModelSpec, ExtensionError> {
        let profile = self.configuration.active();
        let target = profile
            .profile(recipe.profile)
            .ok_or(ExtensionError::Denied)?;
        if !self.fixed_composition_closed(target)
            || target.compaction.enabled
            || target.system_prompt.as_deref() != Some(recipe.system)
        {
            return Err(ExtensionError::Denied);
        }
        // Recipe route comes from the operator definition and base file catalog, not
        // the workspace's effective default provider/model or contributed catalog.
        let route_config = norte_code_config::Config {
            keys: profile.default_profile().keys.clone(),
            ..Default::default()
        };
        let operator_model = crate::ModelSpec::from_catalog(
            &route_config,
            &profile.file_catalog,
            recipe.provider,
            recipe.model,
            None,
        )
        .map_err(|_| ExtensionError::Denied)?;
        let settings = self
            .subagent_settings(parent, Some(recipe.profile))
            .map_err(|_| ExtensionError::Denied)?;
        if settings.system_prompt != recipe.system
            || !operator_model.same_fixed_route(&settings.model)
        {
            return Err(ExtensionError::Denied);
        }
        Ok(operator_model)
    }
}

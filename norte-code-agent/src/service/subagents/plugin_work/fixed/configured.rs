//! Host binding for an already authenticated controller invocation.
use super::{
    Arc, CompletionAuthority, ExtensionError, FixedCancellation, FixedRecipe, FixedResult,
    PluginId, Service, SessionKey, WorkKey,
};
use norte_code_plugin_api::supervision::RecipeId;

impl Service {
    /// Resolve an operator recipe at one revision. No untrusted text or route crosses this port.
    ///
    /// # Errors
    /// A missing, mismatched, withdrawn or stale binding is refused before admission.
    pub async fn submit_configured_recipe(
        self: &Arc<Self>,
        parent: &SessionKey,
        owner: PluginId,
        recipe: &RecipeId,
        key: WorkKey,
        authorize: CompletionAuthority,
        withdrawn: impl Future<Output = ()> + Send + 'static,
    ) -> Result<FixedResult, ExtensionError> {
        let state = self.configuration.active();
        let revision = state.revision();
        let definition = state
            .fixed_recipes
            .get(recipe.as_str())
            .ok_or(ExtensionError::Denied)?;
        if definition.owner != owner
            || self
                .profile_for_session_in(parent, &state)
                .map_err(|_| ExtensionError::Denied)?
                .id
                != definition.parent
        {
            return Err(ExtensionError::Denied);
        }
        let service = Arc::downgrade(self);
        let guarded: CompletionAuthority = Arc::new(move || {
            let permit = authorize()?;
            if service
                .upgrade()
                .is_none_or(|s| s.configuration_revision() != revision)
            {
                return Err(ExtensionError::Revoked);
            }
            Ok(permit)
        });
        self.queue_fixed_recipe(
            parent,
            owner,
            key,
            &FixedRecipe {
                id: recipe.as_str(),
                profile: &definition.profile,
                provider: &definition.provider,
                model: &definition.model,
                task: &definition.task,
                system: &definition.system,
            },
            guarded,
            FixedCancellation::new(Arc::new(norte::Cancellation::new()), withdrawn),
        )
        .await
    }
}

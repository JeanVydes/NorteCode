//! Additional selectable production policies; neither one is implicitly granted.
use norte::layer::Continuation;
use norte::{Layer, LayerContext, ModelRequest, ModelStream};
use norte_code_plugin_api::{
    ActionContribution, PluginCapability, PluginId, PluginManifest, SessionExtension,
    inference_policy::InferencePolicy,
};
use std::sync::Arc;

/// Narrows a known completed-request output allowance without inventing a model limit.
pub struct ConserveOutput;
#[async_trait::async_trait]
impl Layer for ConserveOutput {
    fn name(&self) -> &'static str {
        "conserve-output"
    }
    async fn wrap(
        &self,
        ctx: &LayerContext,
        mut request: ModelRequest,
        next: &dyn Continuation,
    ) -> norte::Result<ModelStream> {
        request.params.max_output_tokens = request
            .params
            .max_output_tokens
            .map(|limit| if limit == 0 { 0 } else { limit.div_ceil(2) });
        next.call(ctx, request).await
    }
}
impl SessionExtension for ConserveOutput {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new(self.name()));
        manifest
            .capabilities
            .insert(PluginCapability::ApplyInferenceLayer);
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        vec![]
    }
    fn inference_layer(&self) -> Option<Arc<dyn Layer>> {
        Some(Arc::new(Self))
    }
}
/// Requires at least one public text character on a successful final result. Not appropriate for media-only profiles.
pub struct RequirePublicText;
impl SessionExtension for RequirePublicText {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("require-public-text"));
        manifest
            .capabilities
            .insert(PluginCapability::EvaluateInference);
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        vec![]
    }
    fn inference_policy(&self) -> Option<Arc<dyn InferencePolicy>> {
        Some(Arc::new(super::InferenceDefaults {
            min_public_characters: 1,
            ..Default::default()
        }))
    }
}

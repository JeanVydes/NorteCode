//! Optional output-style guidance. No model, state, workspace or tool access.
#![forbid(unsafe_code)]
use norte_code_plugin_api::{
    ActionContribution, PluginCapability, PluginId, PluginManifest, PromptFragment,
    SessionExtension,
};

/// Ask for transparent evidence and uncertainty without prescribing an execution strategy.
pub struct PromptGuidance;
impl SessionExtension for PromptGuidance {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("prompt-guidance"));
        manifest
            .capabilities
            .insert(PluginCapability::ContributePrompt);
        manifest.prompt = Some(PromptFragment {
            text: "Separate verified findings from assumptions, and say what remains unverified."
                .into(),
        });
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        Vec::new()
    }
}

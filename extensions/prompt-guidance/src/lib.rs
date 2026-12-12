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

/// A milestone-based review policy; receives no transcript or tool handles.
pub struct TurnGuidance;
impl SessionExtension for TurnGuidance {
    fn manifest(&self) -> PluginManifest {
        use norte_code_plugin_api::PromptAnchor::{FirstFollowUp, FirstToolFollowUp, InitialTask};
        let mut manifest = PluginManifest::new(PluginId::new("turn-guidance"));
        manifest
            .capabilities
            .insert(PluginCapability::ComposeTurnPrompt);
        for (anchor, text) in [
            (
                InitialTask,
                "Identify the requested outcome before choosing an action.",
            ),
            (
                FirstFollowUp,
                "Treat the follow-up as a revision of the task; retain constraints that still apply.",
            ),
            (
                FirstToolFollowUp,
                "Distinguish what the earlier tool work established from what the follow-up still requires.",
            ),
        ] {
            manifest
                .turn_prompts
                .insert(anchor, PromptFragment { text: text.into() });
        }
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        Vec::new()
    }
}

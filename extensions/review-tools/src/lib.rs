//! Review workspace text and read skills without writing files, running scripts or delegating.
#![forbid(unsafe_code)]

use norte_code_plugin_api::{
    ActionContribution, PluginCapability, PluginId, PluginManifest, SessionExtension,
    tool_gate::{ToolChoiceGate, ToolOffer},
};
use std::sync::Arc;

/// Selectable review-only tool surface. Unrecognized and externally provided tools are hidden.
pub struct ReviewTools;

impl ToolChoiceGate for ReviewTools {
    fn retain(&self, offer: ToolOffer<'_>) -> bool {
        matches!(offer, ToolOffer::Builtin(name) if review_operation(name.as_str()))
    }

    fn retain_skill(&self, declared_tools: &[String]) -> bool {
        declared_tools.iter().all(|tool| review_operation(tool))
    }
}

fn review_operation(name: &str) -> bool {
    matches!(name, "read" | "grep" | "skill" | "skill_resource")
}

impl SessionExtension for ReviewTools {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("review-tools"));
        manifest.capabilities.extend([
            PluginCapability::RestrictTools,
            PluginCapability::RestrictSkills,
        ]);
        manifest
    }

    fn actions(&self) -> Vec<ActionContribution> {
        Vec::new()
    }

    fn tool_gate(&self) -> Option<Arc<dyn ToolChoiceGate>> {
        Some(Arc::new(ReviewTools))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use norte_code_plugin_api::tool_gate::ToolName;

    #[test]
    fn review_distinguishes_real_readers_from_same_named_external_tools() {
        for name in [
            "read",
            "grep",
            "skill",
            "skill_resource",
            "skill_script",
            "shell",
            "write",
            "edit",
            "child_work",
        ] {
            let tool = ToolName::new(name).expect("valid fixture name");
            assert_eq!(
                ReviewTools.retain(ToolOffer::Builtin(&tool)),
                matches!(name, "read" | "grep" | "skill" | "skill_resource")
            );
            assert!(!ReviewTools.retain(ToolOffer::External(&tool)));
        }
    }
}

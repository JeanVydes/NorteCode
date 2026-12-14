//! Executable packaging only. Policy implementations know only the public extension contract.
use norte_code_plugin_api::SessionExtension;
use norte_code_plugin_host::{BundledInventory, ExtensionPlugin, Plugins};

pub(crate) fn register(plugins: &mut Plugins) -> BundledInventory {
    let mut inventory = BundledInventory::default();
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_context_compaction::ContextCompaction,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_session_orchestration::SessionOrchestration,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_lifecycle_observations::LifecycleObservations,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_inference_policy::InferenceDefaults::default(),
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_review_tools::ReviewTools,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_context_recall::ContextRecall,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_inference_policy::ConserveOutput,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_inference_policy::RequirePublicText,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_prompt_guidance::PromptGuidance,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_prompt_guidance::TurnGuidance,
    );
    install(
        plugins,
        &mut inventory,
        &norte_code_extension_inference_policy::RequireBalancedReceipt,
    );
    inventory
}

fn install(
    plugins: &mut Plugins,
    inventory: &mut BundledInventory,
    extension: &impl SessionExtension,
) {
    inventory.available.insert(extension.manifest().plugin);
    plugins.add(Box::new(ExtensionPlugin::new(extension)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use norte_code_plugin_host::PluginHostAdapter;
    use norte_code_wire::{PluginId, plugin_manifest::CompositionPolicy};
    use std::sync::Arc;

    #[test]
    fn packaged_selection_lists_tools_and_retirement_revokes_the_generation() {
        let host = PluginHostAdapter::new();
        let mut plugins = Plugins::new();
        let inventory = register(&mut plugins);
        assert!(
            !inventory
                .available
                .contains(&PluginId::new("task-planning"))
        );
        let owner = PluginId::new("session-orchestration");
        let policy = CompositionPolicy {
            bundled: Some([owner.clone()].into()),
            ..Default::default()
        };
        host.try_install_distribution(
            Arc::new(plugins),
            &[],
            &policy,
            &inventory,
            policy.bundled.as_ref(),
        )
        .expect("valid packaged distribution");
        let list = host.plugin_info();
        let row = list
            .iter()
            .find(|entry| entry.name == owner.as_str())
            .expect("packaged row");
        assert!(row.enabled && row.loaded);
        assert_eq!(row.tools, ["child_work"]);
        let offered = host.scoped_model_tools();
        let tool = offered.first().expect("work tool");
        assert!(tool.generation.active());

        let empty = CompositionPolicy {
            bundled: Some(Default::default()),
            ..Default::default()
        };
        host.prepare_distribution(&empty, empty.bundled.as_ref(), |_| Ok(|| Ok(())))
            .expect("disable packaged distribution");
        assert!(host.scoped_model_tools().is_empty());
        assert!(!tool.generation.active());
        let disabled = host
            .plugin_info()
            .into_iter()
            .find(|row| row.name == owner.as_str())
            .expect("available but inactive");
        assert!(!disabled.enabled && disabled.tools.is_empty());
    }
}

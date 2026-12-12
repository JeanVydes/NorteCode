//! Acceptance-only strategy with its own owner and a visibly different reduction.
use norte_code_plugin_api::{
    ActionContribution, ContributionKind, HistoryContentPayload, PluginCapability, PluginId,
    PluginManifest, SessionExtension,
    context_projection::{
        AUTOMATIC_CONTEXT, ContextEdit, ContextPressure, ContextStrategy, ProjectionEdits,
        ScopedContextSnapshot,
    },
};
use std::sync::Arc;

struct CountObservations;

impl ContextStrategy for CountObservations {
    fn needed(&self, p: ContextPressure) -> bool {
        matches!((p.reported_tokens, p.max_context), (Some(used), Some(max)) if max > 0 && used >= max / 2)
    }

    fn project(&self, _: ContextPressure, snap: &ScopedContextSnapshot) -> Option<ProjectionEdits> {
        let edits: Vec<_> = snap
            .items
            .iter()
            .filter_map(|item| {
                let target = *snap.editable.get(item.id.as_ref()?)?;
                let text = match &item.content {
                    HistoryContentPayload::Text(s) => s,
                    HistoryContentPayload::Structured(s) => &s.content,
                };
                let count = text
                    .lines()
                    .filter(|line| line.contains("SWAP_PAYLOAD_"))
                    .count();
                (count > 0).then(|| ContextEdit {
                    target,
                    replacement: format!("[counted observations: {count}]"),
                })
            })
            .collect();
        edits.try_into().ok()
    }
}

impl SessionExtension for CountObservations {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("count-observations"));
        manifest.capabilities.extend([
            PluginCapability::ReadHistory,
            PluginCapability::ReadContext,
            PluginCapability::TransformContext,
        ]);
        manifest
            .contributions
            .insert(AUTOMATIC_CONTEXT.into(), ContributionKind::Strategy);
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        vec![]
    }
    fn context_strategy(&self) -> Option<Arc<dyn ContextStrategy>> {
        Some(Arc::new(Self))
    }
}

norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(
    &CountObservations
));

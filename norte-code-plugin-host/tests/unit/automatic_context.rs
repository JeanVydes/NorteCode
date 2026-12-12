use crate::{Plugin, PluginHostAdapter, Plugins};
use norte_code_plugin_api::{
    ContributionKind, PluginCapability, PluginId, PluginManifest,
    context_projection::{
        AUTOMATIC_CONTEXT, ContextPressure, ContextStrategy, ProjectionEdits, ScopedContextSnapshot,
    },
};
use norte_code_wire::plugin_manifest::CompositionPolicy;
use std::sync::Arc;

struct Strategy;
impl ContextStrategy for Strategy {
    fn needed(&self, _: ContextPressure) -> bool {
        true
    }
    fn project(&self, _: ContextPressure, _: &ScopedContextSnapshot) -> Option<ProjectionEdits> {
        None
    }
}
impl Plugin for Strategy {
    fn name(&self) -> &'static str {
        "selector"
    }
    fn context_strategy(&self) -> Option<Arc<dyn ContextStrategy>> {
        Some(Arc::new(Self))
    }
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new(self.name()));
        m.contributions
            .insert(AUTOMATIC_CONTEXT.into(), ContributionKind::Strategy);
        m.capabilities.extend([
            PluginCapability::ReadHistory,
            PluginCapability::ReadContext,
            PluginCapability::TransformContext,
        ]);
        m
    }
}
#[test]
fn only_named_context_owner_with_all_three_independent_grants_can_run() {
    let host = PluginHostAdapter::new();
    let mut plugins = Plugins::new();
    plugins.add(Box::new(Strategy));
    host.try_install_plugins(Arc::new(plugins), &[], &CompositionPolicy::default())
        .unwrap();
    // Resolving a sole strategy succeeds, but is not explicit selection.
    assert!(host.context_strategy(|_, _| true).is_none());
    let owner = PluginId::new("selector");
    let policy = CompositionPolicy {
        strategies: [(AUTOMATIC_CONTEXT.into(), owner.clone())].into(),
        ..Default::default()
    };
    host.reconcile_with(&[], &policy, |_| Ok(())).unwrap();
    for denied in [
        PluginCapability::ReadHistory,
        PluginCapability::ReadContext,
        PluginCapability::TransformContext,
    ] {
        assert!(host.context_strategy(|_, cap| cap != denied).is_none());
    }
    let (actual, lease, _) = host.context_strategy(|id, _| id == &owner).unwrap();
    assert_eq!(actual, owner);
    assert!(lease.active());
    host.reconcile_with(&[], &CompositionPolicy::default(), |_| Ok(()))
        .unwrap();
    assert!(host.context_strategy(|_, _| true).is_none());
}

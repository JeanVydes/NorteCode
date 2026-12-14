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

#[test]
fn native_threshold_and_selection_have_one_admission_order() {
    let host = PluginHostAdapter::new();
    let mut plugins = Plugins::new();
    plugins.add(Box::new(Strategy));
    host.try_install_plugins(Arc::new(plugins), &[], &CompositionPolicy::default())
        .unwrap();
    let target = CompositionPolicy {
        strategies: [(AUTOMATIC_CONTEXT.into(), PluginId::new("selector"))].into(),
        ..CompositionPolicy::default()
    };
    let in_flight = host
        .admit_native_threshold()
        .expect("start before publication");
    assert!(host.reconcile_with(&[], &target, |_| Ok(())).is_err());
    assert!(!host.has_context_strategy_selection());
    drop(in_flight);
    host.reconcile_with(&[], &target, |_| Ok(()))
        .expect("retry publishes");
    assert!(host.has_context_strategy_selection());
    assert!(host.admit_native_threshold().is_err());
    host.reconcile_with(&[], &CompositionPolicy::default(), |_| Ok(()))
        .unwrap();
    assert!(host.admit_native_threshold().is_ok());
}

#[test]
fn withdrawal_during_grant_resolution_cannot_return_a_retired_strategy() {
    let host = PluginHostAdapter::new();
    let mut plugins = Plugins::new();
    plugins.add(Box::new(Strategy));
    let policy = CompositionPolicy {
        strategies: [(AUTOMATIC_CONTEXT.into(), PluginId::new("selector"))].into(),
        ..Default::default()
    };
    host.try_install_plugins(Arc::new(plugins), &[], &policy)
        .unwrap();
    let previous = host.context_strategy(|_, _| true).unwrap().1;
    let selected = host.context_strategy(|_, capability| {
        if capability == PluginCapability::ReadContext {
            host.reconcile_with(&[], &CompositionPolicy::default(), |_| Ok(()))
                .unwrap();
        }
        true
    });
    assert!(!previous.active());
    assert!(selected.is_none());
}

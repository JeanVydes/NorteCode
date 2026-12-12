//! Public-candidate composition before a host can exchange its active view.
use super::*;
fn manifest(id: &str) -> PluginManifest {
    PluginManifest::new(PluginId::new(id))
}
#[test]
fn input_order_does_not_affect_dependency_order_or_operator_strategy() {
    let mut dependent = manifest("consumer");
    let mut base = manifest("base");
    let mut other = manifest("other");
    dependent.requires.insert(base.plugin.clone(), 1);
    dependent.optional.insert(PluginId::new("absent"), 2);
    for m in [&mut base, &mut other] {
        m.contributions
            .insert("context".into(), ContributionKind::Strategy);
    }
    let policy = CompositionPolicy {
        priorities: [(other.plugin.clone(), -10)].into(),
        strategies: [("context".into(), base.plugin.clone())].into(),
        ..Default::default()
    };
    let result = resolve([&dependent, &base, &other], &policy).expect("complete candidate");
    assert_eq!(
        result.order,
        [
            other.plugin.clone(),
            base.plugin.clone(),
            dependent.plugin.clone()
        ]
    );
    assert_eq!(
        result,
        resolve([&base, &other, &dependent], &policy).expect("reverse input")
    );
    assert_eq!(result.strategies, policy.strategies);
    assert!(resolve([&base, &other], &CompositionPolicy::default()).is_err());
}
#[test]
fn missing_incompatible_cyclic_duplicate_or_conflicting_candidates_do_not_resolve() {
    let mut a = manifest("a");
    let mut b = manifest("b");
    let policy = CompositionPolicy::default();
    a.requires.insert(b.plugin.clone(), 1);
    assert!(resolve([&a], &policy).is_err());
    b.optional.insert(a.plugin.clone(), 1);
    assert!(resolve([&a, &b], &policy).is_err());
    b.optional.clear();
    a.requires.clear();
    a.optional.insert(b.plugin.clone(), 2);
    assert!(resolve([&a, &b], &policy).is_err());
    a.optional.clear();
    a.conflicts.insert(b.plugin.clone());
    assert!(resolve([&a, &b], &policy).is_err());
    assert!(resolve([&a, &a], &policy).is_err());
    a.api_version += 1;
    assert!(resolve([&a], &policy).is_err());
}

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

#[test]
fn rejects_oversized_or_undeclared_prompt_before_publication() {
    let mut item = manifest("a");
    item.prompt = Some(PromptFragment {
        text: "x".repeat(2048),
    });
    let policy = CompositionPolicy::default();
    assert!(resolve([&item], &policy).is_err());
    item.capabilities.insert(PluginCapability::ContributePrompt);
    let mut set = vec![item; 5];
    for (n, m) in set.iter_mut().enumerate() {
        m.plugin = PluginId::new(format!("p{n}"));
    }
    assert!(resolve(set.iter().take(4), &policy).is_ok());
    assert!(resolve(&set, &policy).is_err());
    for invalid in ["😀".repeat(513), "  ".into(), "hello\0".into()] {
        let mut candidate = manifest("bad");
        candidate
            .capabilities
            .insert(PluginCapability::ContributePrompt);
        candidate.prompt = Some(PromptFragment { text: invalid });
        assert!(resolve([&candidate], &policy).is_err());
    }
}

#[test]
fn conditional_prompt_needs_its_own_capability_and_shares_the_registry_budget() {
    let mut plugin = manifest("turn-policy");
    plugin
        .capabilities
        .insert(PluginCapability::ContributePrompt);
    let fragment = PromptFragment {
        text: "x".repeat(2048),
    };
    plugin
        .turn_prompts
        .insert(PromptAnchor::FirstToolFollowUp, fragment.clone());
    let policy = CompositionPolicy::default();
    assert!(resolve([&plugin], &policy).is_err());
    plugin
        .capabilities
        .insert(PluginCapability::ComposeTurnPrompt);
    plugin.prompt = Some(fragment.clone());
    plugin
        .turn_prompts
        .insert(PromptAnchor::InitialTask, fragment.clone());
    plugin
        .turn_prompts
        .insert(PromptAnchor::FirstFollowUp, fragment);
    assert!(resolve([&plugin], &policy).is_ok());
    let mut extra = manifest("extra");
    extra
        .capabilities
        .insert(PluginCapability::ContributePrompt);
    extra.prompt = Some(PromptFragment { text: "x".into() });
    assert!(resolve([&plugin, &extra], &policy).is_err());
}

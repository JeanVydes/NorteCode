use crate::{Plugin, PluginHostAdapter, Plugins};
use norte_code_plugin_api::{PluginCapability, PluginId, PluginManifest, PromptFragment};
use norte_code_wire::plugin_manifest::CompositionPolicy;
use std::sync::Arc;

struct Guidance(&'static str, &'static str, Option<&'static str>);
impl Plugin for Guidance {
    fn name(&self) -> &str {
        self.0
    }
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new(self.0));
        m.capabilities.insert(PluginCapability::ContributePrompt);
        m.prompt = Some(PromptFragment {
            text: self.1.into(),
        });
        if let Some(dep) = self.2 {
            m.requires.insert(PluginId::new(dep), 1);
        }
        m
    }
}

#[test]
fn prompt_fragments_follow_dependencies_grants_and_generation_revocation() -> Result<(), String> {
    let host = PluginHostAdapter::new();
    let mut plugins = Plugins::new();
    plugins.add(Box::new(Guidance("alpha", "second", Some("zulu"))));
    plugins.add(Box::new(Guidance("zulu", "first", None)));
    let policy = CompositionPolicy::default();
    host.try_install_plugins(Arc::new(plugins), &[], &policy)?;
    let both = host.prompt_fragments(|_, cap| cap == PluginCapability::ContributePrompt);
    let rows: Vec<_> = both
        .iter()
        .map(|(_, (id, f))| (id.as_str(), f.fragment.text.as_str()))
        .collect();
    assert_eq!(rows, [("zulu", "first"), ("alpha", "second")]);
    assert!(host.prompt_fragments(|_, _| false).is_empty());
    let one = host.prompt_fragments(|id, _| id.as_str() == "alpha");
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].1.0.as_str(), "alpha");
    assert!(one[0].0.active());
    let new_policy = CompositionPolicy {
        priorities: [(PluginId::new("alpha"), -9)].into(),
        ..policy
    };
    host.reconcile_with(&[], &new_policy, |_| Ok(()))?;
    assert!(both.iter().all(|(lease, _)| lease.admit().is_err()));
    Ok(())
}

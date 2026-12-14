use super::*;
use crate::{CommandName, CommandRegistry, CommandSpec, Plugin, Plugins};
use norte_code_plugin_api::{ExtensionError, PluginManifest, SessionAction, SessionOperations};
use norte_code_wire::{
    PluginId,
    plugin_manifest::{CompositionPolicy, PluginCapability},
};

struct TestPlugin(&'static str);
#[async_trait::async_trait]
impl SessionAction for TestPlugin {
    async fn run(&self, _: &[String], _: &dyn SessionOperations) -> Result<String, ExtensionError> {
        Ok(self.0.to_owned())
    }
}
impl Plugin for TestPlugin {
    fn name(&self) -> &str {
        self.0
    }
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new(self.0));
        m.capabilities.insert(PluginCapability::ReadHistory);
        m
    }
    fn register_commands(&self, registry: &mut CommandRegistry) {
        registry
            .register(
                self.0,
                CommandSpec {
                    name: CommandName::new(self.0).unwrap(),
                    description: "fixture".into(),
                    arguments: vec![],
                },
            )
            .unwrap();
    }
    fn session_action(&self, _: &CommandName) -> Option<Arc<dyn SessionAction>> {
        Some(Arc::new(Self(self.0)))
    }
}

#[test]
fn a_busy_effect_rejects_the_whole_transition_and_a_successful_reorder_revokes_old_handles() {
    let host = PluginHostAdapter::new();
    let mut residents = Plugins::new();
    residents.add(Box::new(TestPlugin("zulu")));
    residents.add(Box::new(TestPlugin("alpha")));
    host.try_install_plugins(Arc::new(residents), &[], &CompositionPolicy::default())
        .unwrap();
    let first = host.prepare_action("zulu", &[]).unwrap().unwrap();
    assert_eq!(first.owner().as_str(), "zulu");
    assert!(first.allows(PluginCapability::ReadHistory));
    assert!(!first.allows(PluginCapability::WriteState));
    let lease = first.generation();
    let effect = lease.admit().unwrap();
    let mut policy = CompositionPolicy::default();
    policy.priorities.insert(PluginId::new("zulu"), -1);
    let apply = || host.reconcile_with(&[], &policy, |_| Ok(()));
    assert!(apply().is_err());
    assert!(lease.active());
    assert_eq!(host.composition().unwrap().order[0].as_str(), "alpha");
    drop(effect);
    apply().unwrap();
    assert_eq!(host.composition().unwrap().order[0].as_str(), "zulu");
    assert!(matches!(lease.admit(), Err(ExtensionError::Revoked)));
    assert!(
        host.prepare_action("zulu", &[])
            .unwrap()
            .unwrap()
            .generation()
            .active()
    );
}

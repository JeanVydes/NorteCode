//! Real registry retirement while the existing supervisor slot remains occupied.
use super::*;
use crate::service::subagents::plugin_work::FixedCancellation;
use norte_code_plugin_api::{PluginManifest, SessionAction, SessionOperations};
use norte_code_plugin_host::{
    CommandName, CommandRegistry, CommandSpec, Plugin, PluginHostAdapter, Plugins,
};
use norte_code_wire::plugin_manifest::CompositionPolicy;

pub(super) struct Operator;
impl Plugin for Operator {
    fn name(&self) -> &'static str {
        "operator-fixed"
    }
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new(self.name()));
        m.capabilities.insert(PluginCapability::SuperviseJobs);
        m
    }
    fn register_commands(&self, registry: &mut CommandRegistry) {
        registry
            .register(
                self.name(),
                CommandSpec {
                    name: CommandName::new(self.name()).unwrap(),
                    description: "Loopback verification".into(),
                    arguments: vec![],
                },
            )
            .unwrap();
    }
    fn session_action(&self, _: &CommandName) -> Option<Arc<dyn SessionAction>> {
        Some(Arc::new(Self))
    }
}
#[async_trait::async_trait]
impl SessionAction for Operator {
    async fn run(&self, _: &[String], _: &dyn SessionOperations) -> Result<String, ExtensionError> {
        Ok(String::new())
    }
}
#[tokio::test]
async fn fixed_operator_generation_retirement_wakes_while_full() {
    tokio::time::timeout(Duration::from_secs(5), retire_occupied())
        .await
        .unwrap();
}
async fn retire_occupied() {
    let host = PluginHostAdapter::new();
    let mut inventory = Plugins::new();
    inventory.add(Box::new(Operator));
    host.try_install_plugins(Arc::new(inventory), &[], &CompositionPolicy::default())
        .unwrap();
    let action = host.prepare_action("operator-fixed", &[]).unwrap().unwrap();
    assert!(action.allows(PluginCapability::SuperviseJobs));
    let owner = action.owner().clone();
    let lease = action.generation();
    let http = Server::start(vec![]);
    let (cfg, spec) = setup(&http.base, &owner);
    let svc = Arc::new(
        Service::new(
            cfg,
            route_catalog(&http.base),
            Some(spec),
            Arc::new(crate::VendorModels),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            HOST_RECIPE.system,
        )
        .unwrap(),
    );
    let parent = svc.start_session(Some("withdrawal".into())).await.unwrap();
    let slot = svc.subagent_gate.acquire(&parent, 1).unwrap();
    let key = WorkKey::new("one").unwrap();
    let stop = Arc::new(norte::Cancellation::new());
    let parked = Arc::new(tokio::sync::Notify::new());
    let grant: CompletionAuthority = {
        let lease = lease.clone();
        let parked = parked.clone();
        let n = AtomicUsize::new(0);
        Arc::new(move || {
            let permit = lease.admit()?;
            if n.fetch_add(1, Ordering::Relaxed) == 1 {
                parked.notify_one();
            }
            Ok(Box::new(permit))
        })
    };
    let weak = Arc::downgrade(&grant);
    let read = || {
        svc.sessions
            .read(&parent, |r| {
                r.durable.supervised_work.get(&owner, key.as_str()).cloned()
            })
            .flatten()
            .unwrap()
    };
    assert!(matches!(
        svc.queue_fixed_recipe(
            &parent,
            owner.clone(),
            key.clone(),
            &HOST_RECIPE,
            grant,
            FixedCancellation::new(stop.clone(), lease.withdrawn())
        )
        .await
        .unwrap(),
        FixedResult::Queued
    ));
    parked.notified().await;
    assert!(read().waiting_recipe);
    let busy = lease.admit().unwrap();
    assert!(
        host.reconcile_configuration(&CompositionPolicy::default(), |_| Ok(()))
            .is_err()
    );
    assert!(lease.active());
    assert!(!stop.is_cancelled());
    drop(busy);
    host.reconcile_configuration(&CompositionPolicy::default(), |_| Ok(()))
        .unwrap();
    assert!(!lease.active());
    stop.cancelled().await;
    while weak.upgrade().is_some() {
        tokio::task::yield_now().await;
    }
    assert_eq!(read().terminal.unwrap().0, JobState::Killed);
    assert!(http.recorded().is_empty());
    assert!(svc.subagent_gate.acquire(&parent, 1).is_err());
    drop(slot);
}

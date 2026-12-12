//! Real registry publisher, model, child session and local HTTP. No controller or public producer.
use super::*;
use crate::service::plugin_resources::{PluginConfigurationHost, PreparePluginConfig};
use norte_code_plugin_host::{PluginHostAdapter, Plugins};
use norte_code_wire::{
    catalog::{AuthKind, Models, Providers},
    plugin_manifest::CompositionPolicy,
};

struct Publisher(Arc<PluginHostAdapter>);
impl PluginConfigurationHost for Publisher {
    fn reconcile(
        &self,
        policy: &CompositionPolicy,
        prepare: PreparePluginConfig<'_>,
    ) -> Result<(), String> {
        self.0
            .prepare_configuration(policy, |p| {
                prepare(
                    p.tools.functions.clone(),
                    p.tools.origins.clone(),
                    Providers {
                        providers: p.catalogue.providers.clone(),
                    },
                    Models {
                        models: p.catalogue.models.clone(),
                    },
                    p.fixed_text_exclusions(),
                )
            })
            .map(|_| ())
    }
}
const RECIPE: FixedRecipe<'static> = FixedRecipe {
    id: "fixed",
    profile: "fixed-child",
    provider: "test",
    model: "scripted",
    system: "fixed child only",
    task: "return receipt",
};
#[tokio::test]
async fn fixed_operator_composed_parent_and_closed_child() {
    for change in [false, true] {
        tokio::time::timeout(Duration::from_secs(6), one(change))
            .await
            .unwrap();
    }
}
struct Resident {
    http: Server,
    catalog: Arc<Catalog>,
    owner: PluginId,
    child: Config,
    svc: Arc<Service>,
    host: Arc<PluginHostAdapter>,
    config: norte_code_config::ServiceConfig,
    parent: SessionKey,
}
async fn resident() -> Resident {
    let mut answer = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    answer.body=b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec();
    let http = Server::start(vec![answer]);
    let orig = catalog();
    let mut providers = orig.providers().clone();
    let vendor = providers.get_mut("test").unwrap();
    vendor.environment_keys.clear();
    vendor.wires[0].api = http.base.clone();
    vendor.wires[0].auth = Some(AuthKind::Disabled);
    let catalog = Arc::new(
        Catalog::new(
            Providers { providers },
            Models {
                models: orig.all_models().to_vec(),
            },
        )
        .unwrap(),
    );
    let owner = PluginId::new("operator-fixed");
    let (mut parent, spec) = setup(&http.base, &owner);
    parent.delegates = vec![RECIPE.profile.into()];
    parent.default_provider = Some("test".into());
    parent.default_model = Some("scripted".into());
    let mut child = parent.clone();
    child.id = RECIPE.profile.into();
    child.system_prompt = Some(RECIPE.system.into());
    child.plugins.clear();
    child.delegates.clear();
    child.skills.enabled = false;
    let svc = Arc::new(
        Service::new(
            parent.clone(),
            catalog.clone(),
            Some(spec),
            Arc::new(crate::VendorModels),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "operator",
        )
        .unwrap(),
    );
    let host = PluginHostAdapter::new();
    let mut residents = Plugins::new();
    residents.add(Box::new(super::withdrawal::Operator));
    host.try_install_plugins(Arc::new(residents), &[], &CompositionPolicy::default())
        .unwrap();
    svc.bind_plugin_configuration(Arc::new(Publisher(host.clone())))
        .unwrap();
    assert!(
        !svc.fixed_composition_closed(&child),
        "mere presence of the registry proves nothing"
    );
    let mut config = super::super::candidate(parent);
    config.agents.push(child.clone());
    svc.activate_config(&svc.configuration.active(), config.clone(), catalog.clone())
        .unwrap();
    assert!(svc.fixed_composition_closed(&child));
    assert!(!svc.fixed_composition_closed(&config.agents[0]));
    let parent = svc
        .start_session(Some("extended parent".into()))
        .await
        .unwrap();
    Resident {
        http,
        catalog,
        owner,
        child,
        svc,
        host,
        config,
        parent,
    }
}
async fn one(change: bool) {
    let Resident {
        http,
        catalog,
        owner,
        child,
        svc,
        host,
        mut config,
        parent,
    } = resident().await;
    let action = host.prepare_action("operator-fixed", &[]).unwrap().unwrap();
    assert_eq!(action.owner(), &owner);
    let grant = action.generation();
    let key = WorkKey::new("restricted").unwrap();
    let read = reader(&svc, &parent, &owner, &key);
    let check = read.clone();
    let weak = Arc::downgrade(&svc);
    let changed = Arc::new(AtomicBool::new(false));
    let done = changed.clone();
    config
        .plugin_composition
        .fallback_models
        .entry(child.id.clone())
        .or_default()
        .insert("test".into(), vec!["other".into()]);
    let changed_config = config.clone();
    let local_catalog = catalog.clone();
    let modified = config.clone();
    let authority: CompletionAuthority = Arc::new(move || {
        if change
            && check().is_some_and(|r| !r.waiting_recipe && r.terminal.is_none())
            && !done.swap(true, Ordering::SeqCst)
        {
            let service = weak.upgrade().unwrap();
            service
                .activate_config(
                    &service.configuration.active(),
                    changed_config.clone(),
                    catalog.clone(),
                )
                .unwrap();
        }
        grant
            .admit()
            .map(|p| Box::new(p) as crate::service::model_tools::HeldEffect)
    });
    let slot = svc.subagent_gate.acquire(&parent, 1).unwrap();
    assert!(matches!(
        svc.queue_fixed_recipe(
            &parent,
            owner.clone(),
            key,
            &RECIPE,
            authority,
            Arc::new(norte::Cancellation::new())
        )
        .await
        .unwrap(),
        FixedResult::Queued
    ));
    assert!(read().unwrap().waiting_recipe);
    drop(slot);
    let terminal = loop {
        if let Some(t) = read().and_then(|r| r.terminal) {
            break t.0;
        }
        tokio::task::yield_now().await;
    };
    assert_eq!(changed.load(Ordering::SeqCst), change);
    assert_eq!(http.recorded().len(), usize::from(!change));
    if change {
        assert_ne!(terminal, JobState::Completed);
        assert!(!svc.fixed_composition_closed(&child));
        assert!(matches!(
            svc.queue_fixed_recipe(
                &parent,
                owner,
                WorkKey::new("after-change").unwrap(),
                &RECIPE,
                current_grant(&host),
                Arc::new(norte::Cancellation::new())
            )
            .await,
            Err(ExtensionError::Denied)
        ));
        assert!(http.recorded().is_empty());
    } else {
        assert_eq!(terminal, JobState::Completed);
        assert_fixed_body(&http, &RECIPE);
        workspace_cannot_redirect(&svc, &host, &parent, modified, local_catalog).await;
        assert_eq!(http.recorded().len(), 1);
    }
}

fn current_grant(host: &PluginHostAdapter) -> CompletionAuthority {
    let current = host
        .prepare_action("operator-fixed", &[])
        .unwrap()
        .unwrap()
        .generation();
    Arc::new(move || {
        current
            .admit()
            .map(|p| Box::new(p) as crate::service::model_tools::HeldEffect)
    })
}
fn reader(
    svc: &Arc<Service>,
    parent: &SessionKey,
    owner: &PluginId,
    key: &WorkKey,
) -> impl Fn() -> Option<norte_code_core::supervised_work::WorkRecord> + Clone + use<> {
    {
        let p = parent.clone();
        let o = owner.clone();
        let k = key.clone();
        let svc = svc.clone();
        move || {
            svc.sessions
                .read(&p, |s| {
                    s.durable.supervised_work.get(&o, k.as_str()).cloned()
                })
                .flatten()
        }
    }
}
async fn workspace_cannot_redirect(
    svc: &Arc<Service>,
    host: &Arc<PluginHostAdapter>,
    parent: &SessionKey,
    mut trusted: norte_code_config::ServiceConfig,
    catalog: Arc<Catalog>,
) {
    trusted.plugin_composition = CompositionPolicy::default();
    let mut altered = trusted.agents.clone();
    altered
        .iter_mut()
        .find(|p| p.id == RECIPE.profile)
        .unwrap()
        .default_model = Some("other".into());
    let tmp = std::env::temp_dir().join(format!("nc-fixed-config-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&tmp).unwrap();
    let base = tmp.join("operator.json");
    let workspace = tmp.join("workspace.json");
    std::fs::write(&base, serde_json::to_vec(&trusted).unwrap()).unwrap();
    std::fs::write(
        &workspace,
        serde_json::to_vec(&serde_json::json!({"agents":altered})).unwrap(),
    )
    .unwrap();
    let effective = norte_code_config::ServiceConfig::load(Some(&base), Some(&workspace)).unwrap();
    std::fs::remove_dir_all(tmp).unwrap();
    svc.activate_config(&svc.configuration.active(), effective, catalog)
        .unwrap();
    let child = svc.configured_profile(RECIPE.profile).unwrap();
    assert_eq!(
        svc.configured_profile_spec(&child).unwrap().unwrap().model,
        "other"
    );
    let action = host.prepare_action("operator-fixed", &[]).unwrap().unwrap();
    let grant = action.generation();
    let key = WorkKey::new("workspace-override").unwrap();
    let owner = action.owner().clone();
    assert!(matches!(
        svc.queue_fixed_recipe(
            parent,
            owner.clone(),
            key.clone(),
            &RECIPE,
            Arc::new(move || grant
                .admit()
                .map(|p| Box::new(p) as crate::service::model_tools::HeldEffect)),
            Arc::new(norte::Cancellation::new())
        )
        .await,
        Err(ExtensionError::Denied)
    ));
    assert_eq!(
        svc.sessions.read(parent, |r| r
            .durable
            .supervised_work
            .get(&owner, key.as_str())
            .is_none()),
        Some(true)
    );
}

//! Real host worker, existing permit, protected ledger and local vendor transport; no extra submit.
use super::*;
use crate::service::subagents::plugin_work::{CompletionAuthority, FixedRecipe, FixedResult};
use norte_code_plugin_api::{ExtensionError, PluginCapability, supervision::WorkKey};
use norte_code_wire::{JobState, PluginId};
use norte_testing::files_server::{Answer, Server};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
const HOST_RECIPE: FixedRecipe<'static> = FixedRecipe {
    id: "fixed",
    profile: "norte-code",
    provider: "test",
    model: "scripted",
    task: "operator receipt check",
    system: "fixed local worker",
};
#[derive(Clone, Copy)]
enum Case {
    Allow,
    CancelWaiting,
    RevokeWire,
    CancelWire,
    ChangedParentRoute,
}
#[tokio::test]
async fn fixed_operator_capacity_dispatch() {
    for case in [
        Case::Allow,
        Case::CancelWaiting,
        Case::RevokeWire,
        Case::CancelWire,
        Case::ChangedParentRoute,
    ] {
        tokio::time::timeout(Duration::from_secs(10), scenario(case))
            .await
            .unwrap();
    }
}
struct Admitted {
    http: Server,
    other_endpoint: Server,
    owner: PluginId,
    svc: Arc<Service>,
    parent: SessionKey,
    slot: crate::service::subagents::Permit,
    key: WorkKey,
    cancel: Arc<norte::Cancellation>,
    permits: Arc<AtomicUsize>,
    authorize: CompletionAuthority,
}
async fn admit(case: Case) -> Admitted {
    let mut answer = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    answer.body=b"data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec();
    let http = Server::start(vec![answer]);
    let other_endpoint = Server::start(vec![]);
    let owner = PluginId::new("operator-fixed");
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
    let parent = svc.start_session(Some("fixed queue".into())).await.unwrap();
    let slot = svc.subagent_gate.acquire(&parent, 1).unwrap();
    let key = WorkKey::new("one").unwrap();
    let cancel = Arc::new(norte::Cancellation::new());
    let permits = Arc::new(AtomicUsize::new(0));
    let can = Arc::new(AtomicBool::new(true));
    let checks = permits.clone();
    let allowed = can.clone();
    let stop = cancel.clone();
    let weak = Arc::downgrade(&svc);
    let k = parent.clone();
    let o = owner.clone();
    let wk = key.clone();
    let authorize: CompletionAuthority = Arc::new(move || {
        checks.fetch_add(1, Ordering::SeqCst);
        // Detect the completed durable claim, not invocation count or timing. Revoke/cancel
        // at the entry to the actual wire permit after the worker is running.
        let claimed = weak
            .upgrade()
            .and_then(|s| {
                s.sessions.read(&k, |r| {
                    r.durable
                        .supervised_work
                        .get(&o, wk.as_str())
                        .is_some_and(|r| !r.waiting_recipe && r.terminal.is_none())
                })
            })
            .unwrap_or(false);
        if claimed && matches!(case, Case::RevokeWire) {
            allowed.store(false, Ordering::SeqCst);
        }
        if claimed && matches!(case, Case::CancelWire) {
            stop.cancel();
        }
        allowed
            .load(Ordering::SeqCst)
            .then(|| Box::new(()) as crate::service::model_tools::HeldEffect)
            .ok_or(ExtensionError::Denied)
    });
    assert!(matches!(
        svc.queue_fixed_recipe(
            &parent,
            owner.clone(),
            key.clone(),
            &HOST_RECIPE,
            authorize.clone(),
            cancel.clone()
        )
        .await
        .unwrap(),
        FixedResult::Queued
    ));
    Admitted {
        http,
        other_endpoint,
        owner,
        svc,
        parent,
        slot,
        key,
        cancel,
        permits,
        authorize,
    }
}
async fn scenario(case: Case) {
    let Admitted {
        http,
        other_endpoint,
        owner,
        svc,
        parent,
        slot,
        key,
        cancel,
        permits,
        authorize,
    } = admit(case).await;
    let lifetime = Arc::downgrade(&authorize);
    if matches!(case, Case::ChangedParentRoute) {
        svc.sessions
            .require_mut(&parent, |r| {
                r.durable
                    .spec
                    .as_mut()
                    .unwrap()
                    .endpoint
                    .clone_from(&other_endpoint.base);
            })
            .unwrap();
    }
    drop(authorize);
    let read = || {
        svc.sessions
            .read(&parent, |r| {
                r.durable
                    .supervised_work
                    .get(&owner, key.as_str())
                    .unwrap()
                    .clone()
            })
            .unwrap()
    };
    assert!(read().waiting_recipe);
    assert!(http.recorded().is_empty());
    let mut held = Some(slot);
    if matches!(case, Case::CancelWaiting) {
        while permits.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
        assert!(
            svc.access_plugin_work(&parent, &owner, &key, true, || Err(ExtensionError::Denied))
                .await
                .is_err()
        );
        assert!(read().waiting_recipe);
        let killed = svc
            .access_plugin_work(&parent, &owner, &key, true, || Ok(Box::new(())))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(killed.state, JobState::Killed);
        assert!(!cancel.is_cancelled());
    } else {
        drop(held.take());
    }
    loop {
        if read().terminal.is_some() && lifetime.upgrade().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
    assert_eq!(
        http.recorded().len(),
        usize::from(matches!(case, Case::Allow))
    );
    assert!(other_endpoint.recorded().is_empty());
    if matches!(case, Case::Allow) {
        assert_fixed_body(&http, &HOST_RECIPE);
        let (state, child) = read().terminal.unwrap();
        assert_eq!(state, JobState::Completed);
        assert_fork_closed(&svc, &child.unwrap()).await;
    }
    if matches!(case, Case::CancelWaiting) {
        assert!(held.is_some());
        assert!(svc.subagent_gate.acquire(&parent, 1).is_err());
    }

    let new: CompletionAuthority = Arc::new(|| Ok(Box::new(())));
    assert!(matches!(
        svc.queue_fixed_recipe(
            &parent,
            owner.clone(),
            key.clone(),
            &HOST_RECIPE,
            new,
            Arc::new(norte::Cancellation::new())
        )
        .await
        .unwrap(),
        FixedResult::Settled(state) if state == read().terminal.unwrap().0
    ));
}

fn assert_fixed_body(http: &Server, r: &FixedRecipe<'_>) {
    let body: serde_json::Value = serde_json::from_slice(&http.recorded()[0].body).unwrap();
    assert!(body.get("tools").is_none());
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"], r.system);
    assert_eq!(messages[1]["content"], r.task);
}
async fn assert_fork_closed(svc: &Service, child: &SessionKey) {
    let fork = svc
        .fork_session(child, None, None, true, false)
        .await
        .unwrap_err();
    assert!(
        fork.to_string()
            .contains("fixed operator sessions cannot be forked")
    );
}
fn setup(base: &str, owner: &PluginId) -> (Config, ModelSpec) {
    let mut cfg = config();
    cfg.id = HOST_RECIPE.profile.into();
    cfg.system_prompt = Some(HOST_RECIPE.system.into());
    cfg.compaction.enabled = false;
    cfg.delegates = vec![cfg.id.clone()];
    cfg.delegation.max_concurrent = 1;
    cfg.plugins
        .entry(owner.clone())
        .or_default()
        .capabilities
        .insert(PluginCapability::SuperviseJobs);
    let mut spec = spec("scripted");
    spec.endpoint = base.to_owned();
    spec.api_key = ApiKey::new("");
    spec.auth = Some(norte_code_wire::catalog::AuthKind::Disabled);
    (cfg, spec)
}

fn route_catalog(base: &str) -> Arc<Catalog> {
    use norte_code_wire::catalog::{AuthKind, Models, Providers};
    let original = catalog();
    let mut providers = original.providers().clone();
    let source = providers.get_mut("test").unwrap();
    source.environment_keys.clear();
    source.wires[0].api = base.into();
    source.wires[0].auth = Some(AuthKind::Disabled);
    Arc::new(
        Catalog::new(
            Providers { providers },
            Models {
                models: original.all_models().to_vec(),
            },
        )
        .unwrap(),
    )
}
async fn reopen(dbpath: &std::path::Path, endpoint: &str, owner: &PluginId) -> Arc<Service> {
    let db = Arc::new(SqliteStore::open(dbpath).await.unwrap());
    let (cfg, spec) = setup(endpoint, owner);
    Arc::new(
        Service::with_directory(
            cfg,
            route_catalog(endpoint),
            Some(spec),
            Arc::new(crate::VendorModels),
            db.clone(),
            db.clone(),
            db,
            HOST_RECIPE.system,
        )
        .await
        .unwrap(),
    )
}
#[tokio::test]
async fn fixed_operator_restart_never_reclaims() {
    let http = Server::start(vec![]);
    for boundary in ["waiting", "claimed"] {
        let dir = std::env::temp_dir().join(format!("norte-fixed-reopen-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let dbpath = dir.join("session.db");
        let marker = dir.join("parent.txt");
        let rc = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("service::tests::flows::activation::fixed_queue::fixed_operator_crash_fixture")
            .env("NORTE_QUEUE_TEST_DB", &dbpath)
            .env("NORTE_QUEUE_TEST_MARKER", &marker)
            .env("NORTE_QUEUE_TEST_URL", &http.base)
            .env("NORTE_QUEUE_TEST_BOUNDARY", boundary)
            .status()
            .unwrap();
        assert_eq!(rc.code(), Some(74));
        let owner = PluginId::new("operator-fixed");
        let key = WorkKey::new("restart-key").unwrap();
        let parent = SessionKey::new(std::fs::read_to_string(marker).unwrap());
        let svc = reopen(&dbpath, &http.base, &owner).await;
        let record = || {
            svc.sessions
                .read(&parent, |r| {
                    r.durable.supervised_work.get(&owner, key.as_str()).cloned()
                })
                .flatten()
                .unwrap()
        };
        let before = record();
        assert_eq!(before.waiting_recipe, boundary == "waiting");
        assert!(before.terminal.is_none());
        let result = svc
            .queue_fixed_recipe(
                &parent,
                owner.clone(),
                key.clone(),
                &HOST_RECIPE,
                Arc::new(|| Ok(Box::new(()))),
                Arc::new(norte::Cancellation::new()),
            )
            .await
            .unwrap();
        assert!(matches!(
            (boundary, result),
            ("waiting", FixedResult::RecordedWaiting) | ("claimed", FixedResult::ClaimedUnsettled)
        ));
        assert_eq!(record(), before);
        assert!(http.recorded().is_empty());
        drop(svc);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
#[tokio::test]
async fn fixed_operator_crash_fixture() {
    let Some(path) = std::env::var_os("NORTE_QUEUE_TEST_DB") else {
        return;
    };
    let owner = PluginId::new("operator-fixed");
    let url = std::env::var("NORTE_QUEUE_TEST_URL").unwrap();
    let svc = reopen(std::path::Path::new(&path), &url, &owner).await;
    let parent = svc.start_session(Some("fixed".into())).await.unwrap();
    std::fs::write(
        std::env::var_os("NORTE_QUEUE_TEST_MARKER").unwrap(),
        parent.as_str(),
    )
    .unwrap();
    let key = WorkKey::new("restart-key").unwrap();
    let waiting = std::env::var("NORTE_QUEUE_TEST_BOUNDARY").unwrap() == "waiting";
    let _held = waiting.then(|| svc.subagent_gate.acquire(&parent, 1).unwrap());
    let weak = Arc::downgrade(&svc);
    let k = parent.clone();
    let o = owner.clone();
    let w = key.clone();
    let grant: CompletionAuthority = Arc::new(move || {
        if weak
            .upgrade()
            .and_then(|s| {
                s.sessions.read(&k, |r| {
                    r.durable
                        .supervised_work
                        .get(&o, w.as_str())
                        .is_some_and(|row| !row.waiting_recipe)
                })
            })
            .unwrap_or(false)
        {
            std::process::exit(74);
        }
        Ok(Box::new(()))
    });
    assert!(matches!(
        svc.queue_fixed_recipe(
            &parent,
            owner,
            key,
            &HOST_RECIPE,
            grant,
            Arc::new(norte::Cancellation::new())
        )
        .await
        .unwrap(),
        FixedResult::Queued
    ));
    if waiting {
        std::process::exit(74)
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    panic!("claimed child never reached its final admission")
}
mod withdrawal;

mod composition;

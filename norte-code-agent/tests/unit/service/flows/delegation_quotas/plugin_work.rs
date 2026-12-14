//! A scoped worker's claim outlives the process, but never grants another plugin access.
use super::*;
mod messages;
use norte_code_plugin_api::{
    ExtensionError,
    supervision::{ChildWork, CompletionDelivery, WorkKey},
};
use norte_code_wire::PluginId;

async fn read_result(
    host: &Arc<Service>,
    parent: &SessionKey,
    owner: &PluginId,
    key: &WorkKey,
    allow: bool,
) -> Result<Option<norte_code_plugin_api::supervision::WorkOutput>, ExtensionError> {
    use crate::service::model_tools::BoundSessionOperations;
    use norte_code_plugin_api::{PluginCapability, supervision::SupervisedJobs};
    BoundSessionOperations::new(
        host.clone(),
        parent.clone(),
        owner.clone(),
        Box::new(move |requested| {
            if allow && requested == Some(PluginCapability::ReadWorkResult) {
                Ok(Box::new(()))
            } else {
                Err(ExtensionError::Denied)
            }
        }),
        None,
    )
    .result(key)
    .await
}

async fn assert_claim_listing(
    reopened: &Arc<Service>,
    parent: &SessionKey,
    plugin: &PluginId,
    foreign: &PluginId,
    key: &WorkKey,
) {
    use crate::service::model_tools::BoundSessionOperations;
    use norte_code_plugin_api::{PluginCapability, supervision::SupervisedJobs};
    let list_port = |owner: &PluginId| {
        BoundSessionOperations::new(
            reopened.clone(),
            parent.clone(),
            owner.clone(),
            Box::new(|cap| {
                if cap == Some(PluginCapability::SuperviseJobs) {
                    Ok(Box::new(()))
                } else {
                    Err(ExtensionError::Denied)
                }
            }),
            None,
        )
    };
    assert_eq!(
        list_port(plugin).keys(None).await.unwrap(),
        vec![key.clone()]
    );
    assert_eq!(
        list_port(plugin).keys(Some(key)).await.unwrap(),
        Vec::<WorkKey>::new()
    );
    assert_eq!(
        list_port(foreign).keys(None).await.unwrap(),
        Vec::<WorkKey>::new()
    );
}

async fn assert_immutable_result(
    reopened: &Arc<Service>,
    parent: &SessionKey,
    plugin: &PluginId,
    foreign: &PluginId,
    key: &WorkKey,
    child: &SessionKey,
) {
    messages::retry_after_restart(reopened, parent, plugin, key, child).await;
    assert_eq!(
        read_result(reopened, parent, plugin, key, true)
            .await
            .unwrap()
            .unwrap()
            .text(),
        "done"
    );
    assert!(matches!(
        read_result(reopened, parent, plugin, key, false).await,
        Err(ExtensionError::Denied)
    ));
    assert!(
        read_result(reopened, parent, foreign, key, true)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn plugin_work_survives_sqlite_restart_without_second_child_or_cross_namespace_authority() {
    let tmp = std::env::temp_dir().join(format!("norte-supervision-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&tmp).expect("directory");
    let db = tmp.join("graph.db");
    let host = open(&db).await;
    let parent = host.start_session(None).await.expect("parent");
    // A fork requires a terminal boundary of its own; a child terminal is not the parent's turn.
    send(&host, &parent, "establish a parent fork point").await;
    let plugin = PluginId::new("orchestration-fixture");
    let key = WorkKey::new("first").expect("key");
    let spec = ChildWork::new(
        key.clone(),
        host.config().id,
        "a first task".into(),
        CompletionDelivery::Collect,
    )
    .expect("work");
    let submit =
        || host.submit_plugin_work(&parent, &plugin, spec.clone(), None, || Ok(Box::new(())));
    let (a, b) = tokio::join!(submit(), submit());
    a.expect("first receipt");
    b.expect("retry receipt");
    let terminal = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            if let Ok(Some(work)) = host.inspect_plugin_work(&parent, &plugin, &key, false)
                && work.state == JobState::Completed
            {
                return work;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("durable child outcome");
    assert!(terminal.child.is_some(), "a real child was created");
    assert_eq!(host.jobs.list(None).len(), 1);
    let foreign = PluginId::new("unrelated");
    assert!(
        host.inspect_plugin_work(&parent, &foreign, &key, true)
            .unwrap()
            .is_none()
    );
    let other = ChildWork::new(
        key.clone(),
        host.config().id,
        "different".into(),
        CompletionDelivery::Collect,
    )
    .unwrap();
    assert!(matches!(
        host.submit_plugin_work(&parent, &plugin, other, None, || Ok(Box::new(())))
            .await,
        Err(ExtensionError::Invalid)
    ));
    let fork = host
        .fork_session(&parent, None, None, true, false)
        .await
        .expect("fork")
        .0;
    assert!(
        host.inspect_plugin_work(&fork, &plugin, &key, false)
            .unwrap()
            .is_none()
    );
    messages::one_followup(
        &host,
        &parent,
        &plugin,
        &key,
        terminal.child.as_ref().expect("child"),
        &fork,
    )
    .await;
    host.shutdown().await.expect("shutdown");
    drop(host);
    let reopened = open(&db).await;
    let repeated = reopened
        .submit_plugin_work(&parent, &plugin, spec, None, || Ok(Box::new(())))
        .await
        .expect("persisted result");
    assert_claim_listing(&reopened, &parent, &plugin, &foreign, &key).await;
    assert_immutable_result(
        &reopened,
        &parent,
        &plugin,
        &foreign,
        &key,
        terminal.child.as_ref().expect("linked"),
    )
    .await;
    assert_eq!(repeated.child, terminal.child);
    assert_eq!(repeated.state, JobState::Completed);
    assert!(
        reopened.jobs.list(None).is_empty(),
        "repeated work did not launch again"
    );
    reopened.shutdown().await.expect("shutdown");
    drop(reopened);
    std::fs::remove_dir_all(tmp).expect("temporary fixture");
}

#[test]
fn supervised_lookup_requires_the_original_logical_parent_and_call() {
    use crate::service::jobs::JobRegistry;
    use norte::{CallId, Cancellation, SessionId};

    let jobs = JobRegistry::default();
    let call = CallId::new();
    let parent = SessionKey::new("parent");
    let other = SessionKey::new("other");
    let engine = SessionId::new();
    let cancel = || Arc::new(Cancellation::new());
    let id = jobs
        .try_start_supervised(&parent, engine, call, "first", cancel())
        .unwrap();
    assert_eq!(jobs.active_supervised_job(&other, call), None);
    let second = SessionId::new();
    let next = jobs
        .try_start_supervised(&other, second, call, "second", cancel())
        .unwrap();
    assert_eq!(
        jobs.active_supervised_job(&other, call),
        Some((second, next))
    );
    assert_eq!(
        jobs.active_supervised_job(&parent, call),
        Some((engine, id.clone()))
    );
    jobs.finish(&id, Some(0));
    assert_eq!(jobs.active_supervised_job(&parent, call), None);
}

//! Selecting an unavailable automatic strategy is not permission to run the legacy summarizer.
use super::*;
use crate::service::plugin_resources::{PluginConfigurationHost, PreparePluginConfig};
use norte_code_wire::plugin_manifest::CompositionPolicy;

struct DeniedOwner;
impl PluginConfigurationHost for DeniedOwner {
    fn has_context_strategy_selection(&self) -> bool {
        true
    }

    fn reconcile(&self, _: &CompositionPolicy, _: PreparePluginConfig<'_>) -> Result<(), String> {
        Err("fixture has no configuration publisher".into())
    }
}

#[tokio::test]
async fn denied_automatic_owner_reserves_both_native_compaction_boundaries() {
    let service = service();
    let key = service.start_session(None).await.expect("session");
    let spec = spec("scripted");
    let (nid, _, _) = service.require_record(&key).expect("record");
    let mut events = service
        .start_turn(
            1,
            Some(key.clone()),
            Some("ordinary input".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("turn");
    while events.next().await.is_some() {}

    let mut profile = service.config();
    profile.compaction.enabled = true;
    profile.compaction.trigger = CompactionWhen::Eager;
    profile.compaction.threshold = 0.01;
    profile.compaction.keep_recent = 0;
    service.replace_test_profile(profile.clone());

    assert!(service.compaction_gate(&spec, &profile).is_some());
    assert!(
        service
            .compaction_due(&key, &spec, nid)
            .await
            .expect("threshold")
    );
    service
        .bind_plugin_configuration(Arc::new(DeniedOwner))
        .expect("bind denial");
    assert!(service.selected_context_strategy(&profile).is_none());
    assert!(service.compaction_gate(&spec, &profile).is_none());
    assert!(
        !service
            .compaction_due(&key, &spec, nid)
            .await
            .expect("no fallback")
    );
}

struct DuringPreparation {
    reached: tokio::sync::Notify,
    resume: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    selected: std::sync::atomic::AtomicBool,
}
impl PluginConfigurationHost for DuringPreparation {
    fn has_context_strategy_selection(&self) -> bool {
        self.selected.load(std::sync::atomic::Ordering::Acquire)
    }

    fn admit_native_threshold(
        &self,
    ) -> Result<Box<dyn Send + Sync>, norte_code_plugin_api::ExtensionError> {
        self.reached.notify_one();
        self.resume
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        if self.has_context_strategy_selection() {
            return Err(norte_code_plugin_api::ExtensionError::Denied);
        }
        Ok(Box::new(()))
    }

    fn reconcile(&self, _: &CompositionPolicy, _: PreparePluginConfig<'_>) -> Result<(), String> {
        Err("fixture uses a controllable selection edge".into())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selector_changes_after_preparation_before_summary_dispatch() {
    let (service, model) = scripted_service(spec("scripted"), &["normal", "manual summary"]);
    let key = service.start_session(None).await.expect("session");
    let mut events = service
        .start_turn(
            1,
            Some(key.clone()),
            Some("ordinary input".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("turn");
    while events.next().await.is_some() {}
    let (resume, wait) = std::sync::mpsc::sync_channel(1);
    let probe = Arc::new(DuringPreparation {
        reached: tokio::sync::Notify::new(),
        resume: std::sync::Mutex::new(wait),
        selected: std::sync::atomic::AtomicBool::new(false),
    });
    service.bind_plugin_configuration(probe.clone()).unwrap();
    let admission = service.turns.try_admit(&key).expect("threshold tick");
    let prior = model.requests().len();
    let task = {
        let service = service.clone();
        let key = key.clone();
        tokio::spawn(async move {
            service
                .compact_core(&key, CompactionReason::Threshold)
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), probe.reached.notified())
        .await
        .expect("native preparation reached final admission");
    probe
        .selected
        .store(true, std::sync::atomic::Ordering::Release);
    resume.send(()).unwrap();
    let rejected = task
        .await
        .unwrap()
        .expect_err("a stale tick must not dispatch");
    assert!(
        rejected
            .to_string()
            .contains("native threshold summary superseded")
    );
    assert_eq!(model.requests().len(), prior, "no native model dispatch");
    let manual = service
        .compact_core(&key, CompactionReason::Manual)
        .await
        .expect("explicit manual request");
    assert_eq!(manual.summary, "manual summary");
    assert_eq!(model.requests().len(), prior + 1);
    drop(admission);
}

struct GraphAtRelease {
    service: std::sync::Weak<Service>,
    session: SessionKey,
    seen: Arc<std::sync::Mutex<Option<SessionId>>>,
}
impl PluginConfigurationHost for GraphAtRelease {
    fn admit_native_threshold(
        &self,
    ) -> Result<Box<dyn Send + Sync>, norte_code_plugin_api::ExtensionError> {
        struct Record(Box<dyn Fn() + Send + Sync>);
        impl Drop for Record {
            fn drop(&mut self) {
                (self.0)();
            }
        }
        let service = self.service.clone();
        let session = self.session.clone();
        let seen = self.seen.clone();
        Ok(Box::new(Record(Box::new(move || {
            let graph = service
                .upgrade()
                .and_then(|host| host.require_record(&session).ok())
                .map(|r| r.0);
            *seen.lock().unwrap() = graph;
        }))))
    }
    fn reconcile(&self, _: &CompositionPolicy, _: PreparePluginConfig<'_>) -> Result<(), String> {
        Err("fixture does not publish".into())
    }
}

#[tokio::test]
async fn native_reservation_only_releases_after_durable_graph_publication() {
    let (service, model) = scripted_service(spec("scripted"), &["normal", "threshold summary"]);
    let key = service.start_session(None).await.expect("session");
    let mut events = service
        .start_turn(
            1,
            Some(key.clone()),
            Some("ordinary input".into()),
            vec![],
            None,
            false,
        )
        .await
        .unwrap();
    while events.next().await.is_some() {}
    let seen = Arc::new(std::sync::Mutex::new(None));
    service
        .bind_plugin_configuration(Arc::new(GraphAtRelease {
            service: Arc::downgrade(&service),
            session: key.clone(),
            seen: seen.clone(),
        }))
        .unwrap();
    let original = service.require_record(&key).unwrap().0;
    let admission = service.turns.try_admit(&key).unwrap();
    let summary = service
        .compact_core(&key, CompactionReason::Threshold)
        .await
        .unwrap();
    assert_ne!(summary.fresh, original);
    assert_eq!(
        *seen.lock().unwrap(),
        Some(summary.fresh),
        "release after directory save and live graph swap"
    );
    assert_eq!(model.requests().len(), 2);
    drop(admission);
}

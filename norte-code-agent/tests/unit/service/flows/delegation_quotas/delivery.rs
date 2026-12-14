//! A failed durable delivery may neither consume a later message nor start a child.
use super::*;
use crate::service::delegator::{Child, RunEnd};
use norte_code_core::directory::StoredSession;
use tokio::sync::Notify;

#[derive(Default)]
struct FailFirst {
    inner: InMemoryDirectory,
    entered: Notify,
    release: Notify,
    fail: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl SessionDirectory for FailFirst {
    async fn sessions(&self) -> norte::Result<Vec<StoredSession>> {
        self.inner.sessions().await
    }
    async fn save_session(&self, row: &StoredSession) -> norte::Result<()> {
        if row.stats.as_ref().is_some_and(|s| {
            s.pending_delegator_messages
                .iter()
                .any(|v| v.text().ends_with("first delivery"))
        }) && self.fail.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            self.entered.notify_one();
            self.release.notified().await;
            return Err(norte::Error::Other(
                "deliberate first delivery save failure".into(),
            ));
        }
        self.inner.save_session(row).await
    }
    async fn delete_session(&self, key: &str) -> norte::Result<()> {
        self.inner.delete_session(key).await
    }
    async fn clear_data(&self) -> norte::Result<()> {
        self.inner.clear_data().await
    }
    async fn repair_interrupted(&self) -> norte::Result<usize> {
        self.inner.repair_interrupted().await
    }
}

#[tokio::test]
async fn subagent_concurrent_delivery_failure_never_consumes_the_next_message_or_slot() {
    let (service, faults) = fault_service().await;
    let parent = service.start_session(None).await.expect("parent");
    let child = service.start_session(None).await.expect("child");
    service.children.register(
        parent.clone(),
        Child::new(child.clone(), "registration".into()),
    );
    service
        .children
        .finish_and_take_message(&parent, &child, RunEnd::Idle, false);
    let parent_id = service.require_record(&parent).expect("parent record").0;
    let send = |text: &'static str| {
        let (service, parent, child) = (service.clone(), parent.clone(), child.clone());
        async move {
            service.tools(Some(&parent)).expect("tools").execute(
                &ToolContext::new().with_session(parent_id).with_call(CallId::new()),
                &ToolName::new("message_agent").expect("name"),
                serde_json::json!({"child_session_id":child,"content":text, "delivery":"queue"}),
            ).await.expect("tool")
        }
    };
    faults.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let first = tokio::spawn(send("first delivery"));
    faults.entered.notified().await;
    let second = send("second delivery");
    tokio::pin!(second);
    assert!(futures_util::poll!(&mut second).is_pending());
    assert!(
        service.reserve(parent_id, None).is_err(),
        "the provisional worker is counted"
    );
    assert!(
        service
            .children
            .pending_messages(&parent, &child)
            .is_empty(),
        "uncommitted work is invisible"
    );
    faults.release.notify_one();
    let (failed, accepted) = tokio::join!(first, second);
    assert!(failed.expect("first delivery").is_error);
    assert!(!accepted.is_error, "{accepted:?}");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if service.children.state(&parent, &child) == Some(norte_code_wire::ChildState::Idle)
                && service.reserve(parent_id, None).is_ok()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("only the successful delivery ran and released capacity");
    let history = service
        .session_history(&child)
        .await
        .expect("child transcript");
    let seen: Vec<_> = history
        .iter()
        .filter(|(_, _, t)| t.contains("delivery"))
        .map(|(_, _, t)| t.as_str())
        .collect();
    assert_eq!(seen, ["Message from delegator:\nsecond delivery"]);
    assert_eq!(
        service.children.pending_messages(&parent, &child),
        Vec::<norte_code_core::supervised_work::QueuedMessage>::new()
    );
    service.persist(&child).await.expect("flush");
    let persisted = faults
        .sessions()
        .await
        .expect("rows")
        .into_iter()
        .find(|row| row.key == child.as_str())
        .expect("saved child");
    assert_eq!(
        persisted.stats.expect("stats").pending_delegator_messages,
        Vec::<norte_code_core::supervised_work::QueuedMessage>::new()
    );
}

async fn fault_service() -> (Arc<Service>, Arc<FailFirst>) {
    let mut config = subagent_config();
    config.delegation.max_concurrent = 1;
    config.tools.auto_turn_on_job_end = false;
    let mut service = Service::with_directory(
        config,
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory {
            model: scripted_model(),
        }),
        Arc::new(InMemoryStore::new()),
        Arc::new(InMemoryBlobStore::new()),
        Arc::new(InMemoryDirectory::new()),
        "system",
    )
    .await
    .expect("host");
    let faults = Arc::new(FailFirst::default());
    service.directory = faults.clone();
    let service = Arc::new(service);
    service.install_subagent_runner();
    (service, faults)
}

//! Cross-session admission, shutdown, and persistent child reactivation.
use super::super::*;
use crate::service::subagents::{SpawnControl, SubagentTool};
mod delivery;
mod fixture;
mod history;
mod plugin_work;
use fixture::{WaitForStop, open, spawn, stop};
#[tokio::test]
async fn subagent_admission_is_per_logical_parent_with_an_optional_service_ceiling() {
    let mut config = subagent_config();
    config.delegation.max_concurrent = 6;
    let (service, _) = scripted_service_with_config(config, spec("scripted"), &[]);
    let a = service.start_session(None).await.expect("parent A");
    let b = service.start_session(None).await.expect("parent B");
    let a_id = service.sessions.read(&a, SessionRecord::id).expect("A");
    let b_id = service.sessions.read(&b, SessionRecord::id).expect("B");
    let a_runs: Vec<_> = (0..4)
        .map(|_| service.reserve(a_id, None).expect("A allowed"))
        .collect();
    let mut b_runs: Vec<_> = (0..6)
        .map(|_| service.reserve(b_id, None).expect("B independent of A"))
        .collect();
    let err = service.reserve(b_id, None).expect_err("B has six");
    assert!(err.contains("PARENT_SUBAGENT_LIMIT_EXCEEDED") && err.contains(b.as_str()));
    service.configure_subagent_limit(std::num::NonZeroUsize::new(10));
    let err = service
        .reserve(a_id, None)
        .expect_err("global full; A still below six");
    assert!(err.contains("GLOBAL_SUBAGENT_LIMIT_EXCEEDED") && err.contains("10/10"));
    drop(b_runs.pop());
    let last = service.reserve(a_id, None).expect("freed global capacity");
    drop((a_runs, b_runs, last));
    service.configure_subagent_limit(std::num::NonZeroUsize::new(1));
    let claim = service.reserve(b_id, None).expect("back to zero");
    service.restore_child_registry();
    assert!(
        service
            .reserve(a_id, None)
            .expect_err("restoration cannot erase live execution")
            .contains("GLOBAL_SUBAGENT_LIMIT_EXCEEDED")
    );
    drop(claim);
    assert!(service.reserve(a_id, None).is_ok());

    // Hold every successful reservation until all contenders have returned.
    // Atomic per-parent and global checks must both hold whichever side wins.
    service.configure_subagent_limit(std::num::NonZeroUsize::new(9));
    let barrier = std::sync::Barrier::new(16);
    let permits = std::thread::scope(|scope| {
        let attempts: Vec<_> = [a_id, b_id]
            .into_iter()
            .cycle()
            .take(16)
            .map(|id| {
                let barrier = &barrier;
                let service = &service;
                scope.spawn(move || {
                    barrier.wait();
                    service.reserve(id, None).ok()
                })
            })
            .collect();
        attempts
            .into_iter()
            .filter_map(|attempt| attempt.join().expect("contender"))
            .collect::<Vec<_>>()
    });
    assert_eq!(permits.len(), 9);
    for key in [&a, &b] {
        assert!(permits.iter().filter(|p| p.parent() == key).count() <= 6);
    }
}

#[tokio::test]
async fn subagent_spawn_and_cancel_return_capacity_even_when_job_registration_fails() {
    let mut config = subagent_config();
    config.delegation.max_concurrent = 1;
    config.tools.auto_turn_on_job_end = false;
    let (service, _) = scripted_service_with_config(config, spec("scripted"), &[]);
    let a = service.start_session(None).await.expect("first parent");
    let b = service.start_session(None).await.expect("second parent");
    let aid = service.require_record(&a).expect("first session").0;
    let bid = service.require_record(&b).expect("second session").0;
    let tool = SubagentTool::new(
        Arc::new(WaitForStop),
        Arc::clone(&service.jobs),
        Arc::clone(&service.detaches),
        Arc::clone(&service.delegation_ports.spawn),
    );

    // Fill the ordinary per-session job budget with a non-child job: spawn
    // reserves a child slot first, then job admission must unwind it.
    service.configure_job_limits(1, 60);
    let other = service
        .jobs
        .start(aid, CallId::new(), "non-child", Arc::default());
    assert!(spawn(&tool, aid).await.is_error);
    service.jobs.finish(&other, None);
    assert!(!spawn(&tool, aid).await.is_error);
    assert!(!spawn(&tool, bid).await.is_error);
    let rejection = spawn(&tool, aid).await;
    assert!(rejection.is_error);
    assert!(
        rejection
            .parts
            .iter()
            .filter_map(|p| p.as_text())
            .any(|t| t.contains("PARENT_SUBAGENT_LIMIT_EXCEEDED"))
    );

    let running_id = |id| {
        service
            .jobs
            .list(Some(id))
            .into_iter()
            .find(|j| j.state == JobState::Running)
            .expect("running child")
            .id
    };
    assert_eq!(stop(&service, &a, running_id(aid)).await, JobState::Killed);
    assert!(
        !spawn(&tool, aid).await.is_error,
        "a terminal receipt frees its permit"
    );
    let mut receipt = service
        .jobs
        .terminal_for_session(aid, &running_id(aid))
        .expect("replacement job");
    service.delete_session_tree(&a).await.expect("close parent");
    tokio::time::timeout(Duration::from_secs(2), receipt.wait_for(|done| *done))
        .await
        .expect("parent close cancelled and drained child job")
        .expect("terminal");
    service.configure_subagent_limit(std::num::NonZeroUsize::new(2));
    let c = service.start_session(None).await.expect("new parent");
    let cid = service.require_record(&c).expect("new parent id").0;
    assert!(
        !spawn(&tool, cid).await.is_error,
        "no occupancy from a deleted parent"
    );
    assert_eq!(stop(&service, &c, running_id(cid)).await, JobState::Killed);
    assert_eq!(stop(&service, &b, running_id(bid)).await, JobState::Killed);
}

#[tokio::test]
async fn subagent_quota_after_sqlite_restart_reactivates_idle_child_without_ghost_slots() {
    reopened_child_delivery(1, false).await;
}

#[tokio::test]
async fn subagent_full_restored_fifo_rejects_new_message_and_resumes_only_old_work() {
    reopened_child_delivery(64, false).await;
}

#[tokio::test]
async fn multigraph_public_item_pages_preserve_every_accepted_delivery_after_sqlite_reopen() {
    reopened_child_delivery(16, true).await;
}

async fn reopened_child_delivery(count: usize, check_public_pages: bool) {
    let (root, path, parent, id, mut backlog) = prepare_saved_queue(count).await;
    let svc = open(&path).await;
    let parent_id = svc.require_record(&parent).expect("restored parent").0;
    let mut events = svc.delegation_rx_take().expect("real host event boundary");
    let child = svc.children.get(&parent, &id).expect("restored child");
    assert_eq!(child.state, norte_code_wire::ChildState::Idle);
    let other = svc
        .reserve(parent_id, None)
        .expect("persisted idle child doesn't count");
    let send = || async {
        svc.tools(Some(&parent))
            .expect("registry")
            .execute(
                &ToolContext::new()
                    .with_session(parent_id)
                    .with_call(CallId::new()),
                &norte::ToolName::new("message_agent").expect("tool"),
                serde_json::json!({"child_session_id":id,"content":"continue"}),
            )
            .await
            .expect("message")
    };
    let refused = send().await;
    assert!(
        refused.is_error
            && refused
                .parts
                .iter()
                .filter_map(norte::Part::as_text)
                .any(|text| text.contains("PARENT_SUBAGENT_LIMIT_EXCEEDED"))
    );
    assert_eq!(
        svc.children
            .pending_messages(&parent, &id)
            .iter()
            .map(norte_code_core::supervised_work::QueuedMessage::text)
            .collect::<Vec<_>>(),
        backlog,
        "rejection must preserve the accepted backlog without consuming quota"
    );
    drop(other);
    let started = send().await;
    if count == 64 {
        assert!(
            started.is_error
                && started
                    .parts
                    .iter()
                    .filter_map(norte::Part::as_text)
                    .any(|s| s.contains("CHILD_MESSAGE_QUEUE_FULL")
                        && s.contains("previously queued work is resuming")),
            "{started:?}"
        );
    } else {
        assert!(!started.is_error, "{started:?}");
        backlog.push("Message from delegator:\ncontinue".into());
    }
    expect_queue_completions(&mut events, &parent, &id, &backlog).await;
    assert_eq!(
        svc.children.state(&parent, &id),
        Some(norte_code_wire::ChildState::Idle)
    );
    assert!(
        svc.reserve(parent_id, None).is_ok(),
        "idle publication returns capacity"
    );
    let expected = history::durable_deliveries(&svc, &id, &backlog).await;
    svc.shutdown().await.expect("reopened host shut down");
    drop(svc);
    if check_public_pages {
        let reopened = open(&path).await;
        history::assert_public_deliveries(&reopened, &id, expected).await;
        reopened
            .shutdown()
            .await
            .expect("shutdown after public replay");
    }
    std::fs::remove_dir_all(root).expect("remove fixture");
}

async fn prepare_saved_queue(
    count: usize,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    SessionKey,
    SessionKey,
    Vec<String>,
) {
    let root = std::env::temp_dir().join(format!("norte-subagent-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("isolated fixture");
    let path = root.join("sessions.sqlite");
    let svc = open(&path).await;
    let parent = svc.start_session(None).await.expect("parent");
    let parent_id = svc.require_record(&parent).expect("parent").0;
    let spawn = svc
        .tools(Some(&parent))
        .expect("registry")
        .execute(
            &ToolContext::new()
                .with_session(parent_id)
                .with_call(CallId::new()),
            &norte::ToolName::new("spawn_agent").expect("tool"),
            serde_json::json!({"task":"say done","lifetime":"session"}),
        )
        .await
        .expect("spawn");
    assert!(!spawn.is_error, "{spawn:?}");
    let job_id = svc.jobs.list(Some(parent_id))[0].id.clone();
    let mut receipt = svc
        .jobs
        .terminal_for_session(parent_id, &job_id)
        .expect("child job");
    tokio::time::timeout(Duration::from_secs(5), receipt.wait_for(|done| *done))
        .await
        .expect("child completed")
        .expect("terminal");
    let id = svc.children.of(&parent)[0].child.clone();
    assert!(
        svc.reserve(parent_id, None).is_ok(),
        "successful child released its slot"
    );
    // Simulate previously accepted work present in the last durable row.
    let backlog: Vec<_> = (0..count)
        .map(|i| format!("Message from delegator:\naccepted before restart {i}"))
        .collect();
    svc.sessions
        .require_mut(&id, |r| {
            r.live.pending_delegator_messages = backlog.iter().cloned().map(Into::into).collect();
        })
        .expect("child");
    svc.persist(&id).await.expect("checkpoint waiting input");
    svc.shutdown().await.expect("first host shut down");
    drop(svc);

    (root, path, parent, id, backlog)
}
async fn expect_queue_completions(
    events: &mut crate::service::DelegationReceiver,
    parent: &SessionKey,
    id: &SessionKey,
    backlog: &[String],
) {
    let settlements = tokio::time::timeout(Duration::from_secs(60), async {
        let mut settled = 0usize;
        loop {
            let event = events.recv().await.expect("ordered delegation event");
            if let ServerEventKind::ChildSessionUpdated(update) = event.kind
                && event.session.as_ref() == Some(parent)
                && update.child_session_id == id.as_str()
            {
                assert_ne!(
                    update.state,
                    norte_code_wire::ChildState::Failed,
                    "the fixture model must successfully answer every real child turn: {update:?}"
                );
                // A phase-only idle hint precedes settlement, even when the
                // next queued turn already owns the worker. Count actual results.
                if update.reason == norte_code_wire::ChildStateReason::TurnFinished
                    && update.result.is_some()
                {
                    let expected = backlog[settled]
                        .strip_prefix("Message from delegator:\n")
                        .expect("fixture input");
                    assert_eq!(
                        update.result.as_ref().and_then(|v| v["summary"].as_str()),
                        Some(expected),
                        "each report must name its own canonical turn, even across compaction"
                    );
                    settled = settled.checked_add(1).expect("bounded fixture");
                    if update.state == norte_code_wire::ChildState::Idle {
                        break settled;
                    }
                }
            }
        }
    })
    .await
    .expect("received the child's final idle publication");
    assert_eq!(
        settlements,
        backlog.len(),
        "one settled result per accepted message"
    );
}

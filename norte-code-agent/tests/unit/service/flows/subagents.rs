use super::super::*;

#[tokio::test]

async fn a_parent_delegates_one_turn_and_gets_the_child_answer() {
    // The basic shape: the parent model calls `spawn_agent` once, the child
    // runs one turn and answers, and the parent receives the child's text.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            // Turn 1 (parent): call spawn_agent.
            .turn(vec![
                norte::StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: call,
                    name: "spawn_agent".to_owned(),
                },
                norte::StreamEvent::ToolCallDelta {
                    index: 0,
                    call_id: call,
                    name: None,
                    arguments: serde_json::json!({
                        "task": "What is 2 + 2?",
                        "title": "Math answer"
                    })
                    .to_string(),
                },
                norte::StreamEvent::Finish(norte::FinishReason::ToolCalls),
            ])
            // Turn 2 (child): answer.
            .turn_text("4")
            // Turn 3 (parent): finish.
            .turn_text("The child said 4."),
    );
    let config = subagent_config();
    let service = Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.install_subagent_runner();

    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "delegate".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    // The spawn answers at once with the job, so the model reads that answer
    // and finishes its turn; the child's "4" comes back later as a steered
    // message of the job, and the job registry holds it.
    assert!(
        events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                committed: true,
                ..
            })
        )),
        "the turn finished after the spawn: {events:?}"
    );
    let (spawned, finished) = spawned_job(&service, &events).await;
    assert_job_holds_child_answer(&service, &spawned, &finished).await;
    let parent = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("parent session");
    let children = service.children_of(&parent);
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].title.as_deref(), Some("Math answer"));
    assert_eq!(children[0].state, super::ChildSessionState::Stopped);
}

/// The spawn's answer names the child, and the job holds what that child
/// actually committed.
async fn assert_job_holds_child_answer(
    service: &Arc<Service>,
    spawned: &str,
    finished: &super::super::super::jobs::JobSummary,
) {
    assert!(spawned.contains("Child session id"), "both ids: {spawned}");
    // The child runs beside the parent, so which scripted turn it gets is a
    // race: what is not a race is that the job holds the answer the child
    // actually committed.
    let child = norte_code_wire::SessionKey::new(
        spawned
            .rsplit('`')
            .nth(1)
            .expect("the child id the answer names")
            .to_owned(),
    );
    let committed = service
        .session_history(&child)
        .await
        .expect("child history")
        .into_iter()
        .rev()
        .find_map(|(role, kind, text)| {
            (role == norte_code_wire::MessageRole::Assistant
                && kind == norte_code_wire::ReplayedKind::Text)
                .then_some(text)
        })
        .expect("the child answered");
    assert_eq!(
        finished.output.trim(),
        committed.trim(),
        "the job holds the answer"
    );
}

/// The spawn's answer, and the job it started once the child settles.
async fn spawned_job(
    service: &Arc<Service>,
    events: &[ServerEvent],
) -> (String, super::super::super::jobs::JobSummary) {
    let spawned = events
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::ToolFinished(ToolFinishedEvent { tool, output, .. })
                if tool == "spawn_agent" =>
            {
                output.clone()
            }
            _ => None,
        })
        .expect("the spawn answered");
    let job = service
        .jobs
        .list(None)
        .into_iter()
        .find(|job| job.label.contains("subagent"))
        .expect("the spawn is a job");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if service
                .jobs
                .get(&job.id)
                .is_some_and(|job| job.state == JobState::Completed)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the child finished");
    (spawned, service.jobs.get(&job.id).expect("job"))
}

#[tokio::test]

async fn idle_child_archival_uses_last_interaction_and_can_be_reopened() {
    let (service, _, child) = service_with_child_session().await;
    let mut profile = service.config();
    profile.delegation.child_idle_ttl_s = 60;
    service.replace_test_profile(profile);
    let now = chrono::Utc::now().timestamp_millis();
    {
        service
            .sessions
            .edit(&child, |record| {
                record.durable.created_at =
                    chrono::DateTime::from_timestamp_millis(now - 86_400_000).expect("yesterday");
                record.live.activity_at_ms = Some(now - 86_400_000);
                record.live.last_interaction_at_ms = Some(now);
            })
            .expect("record");
    }

    assert_eq!(service.archive_expired_child_sessions().await.unwrap(), 0);
    assert!(
        !service
            .sessions()
            .iter()
            .find(|s| s.session == child)
            .unwrap()
            .archived
    );

    service
        .sessions
        .require_mut(&child, |r| {
            r.live.last_interaction_at_ms = Some(now - 61_000);
        })
        .expect("child record");
    assert_eq!(service.archive_expired_child_sessions().await.unwrap(), 1);
    assert!(
        service
            .sessions()
            .iter()
            .find(|s| s.session == child)
            .unwrap()
            .archived
    );

    service.touch_session(&child).await.unwrap();
    assert!(
        !service
            .sessions()
            .iter()
            .find(|s| s.session == child)
            .unwrap()
            .archived
    );
}
#[tokio::test]

async fn repeated_spawn_tool_call_reuses_the_committed_child_result() {
    use super::super::super::subagents::{ChildLifetime, SubagentRequest, SubagentRunner};

    let (service, parent, _) = service_with_child_session().await;
    let parent_id = service
        .sessions
        .read(&parent, SessionRecord::id)
        .expect("record");
    let runner = Arc::clone(&service.delegation_ports.runner);
    let request = || SubagentRequest {
        prompt: "return the scripted answer".to_owned(),
        title: None,
        parent: parent_id,
        tool_call_id: "retryable-call-id".to_owned(),
        output_schema: None,
        lifetime: ChildLifetime::Turn,
        agent_id: None,
        context_mode: None,
        delete_after: false,
        child_started: None,
    };

    let first = Arc::clone(&runner)
        .run(request(), Arc::new(norte::Cancellation::new()))
        .await;
    let first_child = first.child.clone().expect("child was created");
    assert!(!first.is_error, "first call succeeds: {first:?}");
    assert_eq!(first.text, "ok");

    let count_after_first = service.children_of(&parent).len();
    let replay = Arc::clone(&runner)
        .run(request(), Arc::new(norte::Cancellation::new()))
        .await;

    assert!(
        !replay.is_error,
        "replay returns the original result: {replay:?}"
    );
    assert_eq!(replay.text, first.text);
    assert_eq!(replay.child.as_ref(), Some(&first_child));
    assert_eq!(service.children_of(&parent).len(), count_after_first);
}
#[tokio::test]

async fn delegator_question_requires_and_consumes_its_correlation_id() {
    let (service, parent, child, question_id) = asked_delegator_question().await;
    let parent_session = service
        .sessions
        .read(&parent, SessionRecord::id)
        .expect("record");
    let parent_context = ToolContext::new()
        .with_session(parent_session)
        .with_call(CallId::new());
    let messenger = super::super::super::subagents::MessageAgent::new(Arc::clone(
        &service.delegation_ports.commands.message,
    ));
    let wrong_reply = messenger
        .call_with_context(
            &parent_context,
            super::super::super::subagents::MessageArgs {
                child_session_id: child.clone(),
                content: serde_json::Value::String("Choose A".to_owned()),
                delivery: Some(super::super::super::subagents::MessageDelivery::Queue),
                reply_to_question_id: Some(uuid::Uuid::new_v4().to_string()),
            },
        )
        .await
        .expect("wrong reply result");
    assert!(
        wrong_reply
            .parts
            .iter()
            .filter_map(norte::Part::as_text)
            .any(|text| text.contains("DELEGATOR_QUESTION_MISMATCH"))
    );
    assert_eq!(
        service
            .sessions
            .read(&child, |record| record
                .live
                .pending_delegator_question_id
                .clone())
            .flatten()
            .as_deref(),
        Some(question_id.as_str()),
        "a rejected response leaves the question pending"
    );
    let correct_reply = messenger
        .call_with_context(
            &parent_context,
            super::super::super::subagents::MessageArgs {
                child_session_id: child.clone(),
                content: serde_json::Value::String("Choose A".to_owned()),
                delivery: Some(super::super::super::subagents::MessageDelivery::Queue),
                reply_to_question_id: Some(question_id.clone()),
            },
        )
        .await
        .expect("correct reply result");
    assert!(
        correct_reply
            .parts
            .iter()
            .filter_map(norte::Part::as_text)
            .any(|text| text.contains("accepted"))
    );
    assert_eq!(
        service
            .sessions
            .read(&child, |record| record
                .live
                .pending_delegator_question_id
                .clone())
            .flatten()
            .as_deref(),
        None,
        "an accepted response consumes the pending question"
    );
    assert!(
        service.children.pending_messages(&parent, &child)[0]
            .text()
            .contains(&question_id)
    );
}
#[tokio::test]

async fn inspect_agent_events_returns_bounded_replay_events() {
    let (service, parent, child) = service_with_child_session().await;
    let outcome = super::super::super::subagents::run_session_message(
        &service,
        &child,
        "inspect this child".to_owned(),
        None,
    )
    .await;
    assert!(!outcome.is_error, "child turn completed: {outcome:?}");
    let parent_id = service
        .sessions
        .read(&parent, SessionRecord::id)
        .expect("record");
    let inspector = super::super::super::subagents::InspectAgent::new(Arc::clone(
        &service.delegation_ports.commands.inspect,
    ));
    let output = inspector
        .call_with_context(
            &ToolContext::new()
                .with_session(parent_id)
                .with_call(CallId::new()),
            super::super::super::subagents::InspectArgs {
                child_session_id: child,
                view: Some(super::super::super::subagents::InspectViewKind::Events),
                from_seq: Some(0),
                limit: Some(10),
                head: None,
                tail: None,
            },
        )
        .await
        .expect("events view");
    assert!(!output.is_error);
    let payload: serde_json::Value = serde_json::from_str(
        &output
            .parts
            .iter()
            .filter_map(norte::Part::as_text)
            .collect::<String>(),
    )
    .expect("typed events payload");
    assert_eq!(payload["view"], "events");
    assert!(
        payload["events"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
}
#[tokio::test]

async fn suspended_child_message_queue_is_bounded() {
    let (service, _, child) = service_with_child_session().await;
    service
        .set_delegator_suspended(&child, true)
        .await
        .expect("suspend child");
    for index in 0..20 {
        service
            .hold_delegator_message(&child, format!("held message {index}"))
            .await
            .expect("message is within the queue limit");
    }
    assert!(matches!(
        service
            .hold_delegator_message(&child, "one too many".to_owned())
            .await,
        Err(ServiceError::Delegation(message)) if message.contains("at most 20")
    ));
}
#[tokio::test]

async fn configured_delegation_limit_bounds_held_messages() {
    let mut config = config();
    config.delegation.max_held_messages = 2;
    let (service, _) = scripted_service_with_config(config, spec("scripted"), &["ok"]);
    let session = service.start_session(None).await.expect("session");
    service
        .set_delegator_suspended(&session, true)
        .await
        .expect("suspend session");
    service
        .hold_delegator_message(&session, "first".to_owned())
        .await
        .expect("first message");
    service
        .hold_delegator_message(&session, "second".to_owned())
        .await
        .expect("second message");
    assert!(matches!(
        service
            .hold_delegator_message(&session, "third".to_owned())
            .await,
        Err(ServiceError::Delegation(message)) if message.contains("at most 2")
    ));
}
#[tokio::test]

async fn input_queue_limit_can_be_configured_after_construction() {
    let service = service();
    service.configure_input_limit(3);
    assert_eq!(
        service
            .max_queued_inputs
            .load(std::sync::atomic::Ordering::Relaxed),
        3
    );
    service.configure_input_limit(0);
    assert_eq!(
        service
            .max_queued_inputs
            .load(std::sync::atomic::Ordering::Relaxed),
        3
    );
}
#[tokio::test]

/// A plugin's catalogue is as real as the files': a pair only the plugin
/// offers is resolved, and an empty file catalogue is not a hard stop.
async fn child_registry_restores_persisted_delegation_state() {
    let (service, parent, child) = service_with_child_session().await;
    service
        .set_delegator_suspended(&child, true)
        .await
        .expect("suspend child");
    service
        .hold_delegator_message(&child, "held".to_owned())
        .await
        .expect("hold message");
    service
        .children
        .queue_message(&parent, &child, "pending".to_owned())
        .expect("queue pending message");
    service.sync_child_queue(&parent, &child);
    service.persist(&child).await.expect("persist test fixture");

    service.restore_child_registry();

    let restored = service
        .children
        .get(&parent, &child)
        .expect("restored child");
    assert!(restored.suspended);
    assert_eq!(restored.held, ["held"]);
    assert_eq!(
        restored
            .pending_messages
            .iter()
            .map(norte_code_core::supervised_work::QueuedMessage::text)
            .collect::<Vec<_>>(),
        ["pending"]
    );
    assert_eq!(restored.tool_call_id, "call-1");
}

#[tokio::test]
async fn list_agents_names_each_child_with_its_title_phase_and_result() {
    use norte::ToolContext;

    let (service, parent, child) = service_with_child_session().await;
    let parent_id = service
        .sessions
        .read(&parent, SessionRecord::id)
        .expect("record");
    service.sessions.edit(&child, |record| {
        record.durable.title = Some("research the parser".to_owned());
    });
    let output = service
        .tools(Some(&parent))
        .expect("tools")
        .execute(
            &ToolContext::new().with_session(parent_id),
            &norte::ToolName::new("list_agents").expect("tool name"),
            serde_json::json!({}),
        )
        .await
        .expect("list_agents result");
    let text = output
        .parts
        .iter()
        .find_map(|part| part.as_text())
        .expect("text");
    let listed: serde_json::Value = serde_json::from_str(text).expect("json");
    let entry = &listed["children"][0];
    assert_eq!(entry["child_session_id"], child.as_str());
    assert_eq!(entry["tool_call_id"], "call-1");
    assert_eq!(entry["title"], "research the parser");
    assert_eq!(entry["state"], "idle");
    assert_eq!(entry["phase"], "idle");
    assert!(
        entry.get("last_result").is_none(),
        "no run has answered yet"
    );
}

#[tokio::test]
async fn wait_agent_stops_when_the_childs_registered_turn_is_cancelled() {
    use norte::ToolContext;

    let (service, parent, child) = service_with_child_session().await;
    let parent_id = service
        .sessions
        .read(&parent, SessionRecord::id)
        .expect("record");
    // A turn of the child is running, and its token is registered.
    let admission = service.turns.admit(&child).await.expect("admission");
    let token = admission.cancellation();
    service.sessions.edit(&child, |record| {
        record.live.phase = norte_code_wire::Phase::Running;
    });
    let canceller = tokio::spawn({
        let token = token.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            token.cancel();
        }
    });
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        service.tools(Some(&parent)).expect("tools").execute(
            &ToolContext::new().with_session(parent_id),
            &norte::ToolName::new("wait_agent").expect("tool name"),
            serde_json::json!({ "child_session_id": child.as_str(), "timeout_s": 60 }),
        ),
    )
    .await
    .expect("the wait does not outlive the child's cancellation")
    .expect("wait_agent result");
    canceller.await.expect("canceller");
    let text = output
        .parts
        .iter()
        .find_map(|part| part.as_text())
        .expect("text");
    let waited: serde_json::Value = serde_json::from_str(text).expect("json");
    assert_eq!(waited["interrupted"], true, "{waited}");
    assert_eq!(waited["timed_out"], false, "{waited}");
}

#[tokio::test]
async fn wait_agent_stops_when_the_childs_own_handle_is_cancelled() {
    use norte::ToolContext;

    let (service, parent, child) = service_with_child_session().await;
    let parent_id = service
        .sessions
        .read(&parent, SessionRecord::id)
        .expect("record");
    // No registered turn: the handle the child's record holds is the only one,
    // which is the case once the wait outlives the registration.
    let cancel = service
        .children
        .get(&parent, &child)
        .and_then(|child| child.cancel)
        .expect("the child record holds its cancellation");
    service.sessions.edit(&child, |record| {
        record.live.phase = norte_code_wire::Phase::Running;
    });
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        service.tools(Some(&parent)).expect("tools").execute(
            &ToolContext::new().with_session(parent_id),
            &norte::ToolName::new("wait_agent").expect("tool name"),
            serde_json::json!({ "child_session_id": child.as_str(), "timeout_s": 60 }),
        ),
    )
    .await
    .expect("the wait does not outlive the child's cancellation")
    .expect("wait_agent result");
    canceller.await.expect("canceller");
    let text = output
        .parts
        .iter()
        .find_map(|part| part.as_text())
        .expect("text");
    let waited: serde_json::Value = serde_json::from_str(text).expect("json");
    assert_eq!(waited["interrupted"], true, "{waited}");
}

#[tokio::test]
async fn a_child_phase_change_is_announced_with_the_phase() {
    let (service, parent, child) = service_with_child_session().await;
    let mut events = service.delegation_rx_take().expect("single host receiver");

    service
        .set_phase(&child, norte_code_wire::Phase::Running)
        .await;
    // Both readers hear it: the child's own stream (it may be open in the
    // interface) and the parent's (its rail lists its children).
    let mut heard = Vec::new();
    while heard.len() < 2 {
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), events.recv())
            .await
            .expect("the change is announced")
            .expect("an event");
        if matches!(
            &event.kind,
            norte_code_wire::ServerEventKind::SessionPhaseChanged(_)
                | norte_code_wire::ServerEventKind::ChildSessionUpdated(_)
        ) {
            heard.push(event);
        }
    }
    let own = heard
        .iter()
        .find(|event| event.session.as_ref() == Some(&child))
        .expect("the child's own stream is told");
    assert!(matches!(
        &own.kind,
        ServerEventKind::SessionPhaseChanged(changed)
            if changed.phase == norte_code_wire::Phase::Running
    ));
    let parent_view = heard
        .iter()
        .find(|event| event.session.as_ref() == Some(&parent))
        .expect("the parent is told");
    match &parent_view.kind {
        ServerEventKind::ChildSessionUpdated(updated) => {
            assert_eq!(updated.child_session_id, child.as_str());
            assert_eq!(updated.phase, Some(norte_code_wire::Phase::Running));
            assert_eq!(updated.state, norte_code_wire::ChildState::Running);
            assert_eq!(
                updated.reason,
                norte_code_wire::ChildStateReason::PhaseChanged
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // The same phase again is not a change, so it is not announced twice.
    service
        .set_phase(&child, norte_code_wire::Phase::Running)
        .await;
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), events.recv())
            .await
            .is_err(),
        "an unchanged phase emits nothing"
    );
}

#[tokio::test]
async fn detaching_a_call_answers_nothing_and_keeps_the_turn() {
    let (service, parent, _child) = service_with_child_session().await;
    let key = parent.clone();
    let events = drain(
        &service,
        ClientRequestKind::DetachTurn {
            session: key.clone(),
        },
    )
    .await;
    // An empty answer, not a `TurnStopped`: the turn goes on, and the call's
    // own finished event says it was let go of.
    assert!(events.is_empty(), "a detach ends no turn: {events:?}");
    assert_eq!(
        service.sessions.read(&key, |record| record.live.phase),
        Some(norte_code_wire::Phase::Idle),
        "the session's phase is untouched by a detach"
    );
}

#[tokio::test]
async fn a_listed_delegate_never_shows_its_mcp_secrets() {
    use norte_code_config::McpServerConfig;

    let (service, _, _) = service_with_child_session().await;
    let mut profile = Config::clone(&service.config());
    profile.mcp_servers.insert(
        "search".to_owned(),
        McpServerConfig {
            command: "search-server".to_owned(),
            env: [("SEARCH_TOKEN".to_owned(), "s3cret".to_owned())].into(),
            headers: [("Authorization".to_owned(), "Bearer s3cret".to_owned())].into(),
            ..McpServerConfig::default()
        },
    );
    // The delegate is the parent profile itself, so the server is on it.
    let model = Arc::new(ScriptedModel::new(ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    )));
    let (service, _store) = persistent_service_with_config(profile, model).await;
    let key = service.create_session(None).await.expect("session");
    let delegates = service.delegates_for(&key);
    let serialized = serde_json::to_string(&delegates).expect("serializable");
    assert!(!serialized.contains("s3cret"), "no secret is ever listed");
    let profile = &delegates[0];
    let server = profile
        .mcp_servers
        .get("search")
        .expect("the server is listed");
    assert_eq!(
        server.env.get("SEARCH_TOKEN").map(String::as_str),
        Some("[redacted]")
    );
    assert_eq!(
        server.headers.get("Authorization").map(String::as_str),
        Some("[redacted]")
    );
}

#[tokio::test]
async fn registered_tools_reject_a_child_owned_by_another_parent() {
    use crate::service::subagents::{DeleteAgent, DeleteArgs, InspectAgent, InspectArgs};

    let (service, owner, child) = service_with_child_session().await;
    let other = service.create_session(None).await.expect("second parent");
    let other_id = service.require_record(&other).expect("parent record").0;
    let ctx = ToolContext::new()
        .with_session(other_id)
        .with_call(CallId::new());
    let commands = &service.delegation_ports.commands;
    let read = InspectAgent::new(Arc::clone(&commands.inspect))
        .call_with_context(
            &ctx,
            InspectArgs {
                child_session_id: child.clone(),
                view: None,
                from_seq: None,
                limit: None,
                head: None,
                tail: None,
            },
        )
        .await
        .expect("read result");
    let delete = DeleteAgent::new(Arc::clone(&commands.delete))
        .call_with_context(
            &ctx,
            DeleteArgs {
                child_session_id: child.clone(),
            },
        )
        .await
        .expect("delete result");
    for output in [read, delete] {
        assert!(output.is_error);
        assert!(
            output
                .parts
                .iter()
                .filter_map(norte::Part::as_text)
                .any(|text| text.contains("CHILD_NOT_FOUND"))
        );
    }
    assert!(service.children.get(&owner, &child).is_some());
    assert!(service.require_record(&child).is_ok());
}

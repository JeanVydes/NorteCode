use super::super::*;
use norte_code_wire::JobStateExt;

#[tokio::test]
async fn job_status_page_filters_before_limiting_without_expiring_output() {
    let service = service();
    let key = service.start_session(None).await.unwrap();
    let other = service.start_session(None).await.unwrap();
    service.configure_job_limits(8, 0);
    let start = |key: &SessionKey| {
        let engine = service.require_record(key).unwrap().0;
        service.jobs.start(
            engine,
            CallId::new(),
            "private label",
            Arc::new(norte::Cancellation::new()),
        )
    };
    let foreign = start(&other);
    let first = start(&key);
    service.jobs.write_id(&first, "private output");
    service.jobs.finish(&first, Some(0));
    let second = start(&key);
    let page = service.session_job_statuses(&key, 1).unwrap();
    assert!(page.has_more);
    assert_eq!(page.jobs.len(), 1);
    assert_eq!(page.jobs[0].id, first);
    assert_eq!(page.jobs[0].state, JobState::Completed);
    let page = service.session_job_statuses(&key, 2).unwrap();
    assert!(!page.has_more);
    assert_eq!(page.jobs.len(), 2);
    assert_eq!(page.jobs[1].id, second);
    assert_eq!(page.jobs[1].state, JobState::Running);
    let page = service.session_job_statuses(&other, 100).unwrap();
    assert!(!page.has_more);
    assert_eq!(page.jobs.len(), 1);
    assert_eq!(page.jobs[0].id, foreign);
    assert!(service.session_job_statuses(&key, 0).is_none());
    assert!(service.session_job_statuses(&key, 101).is_none());
    assert!(
        service
            .session_job_statuses(&SessionKey::new("absent".to_owned()), 1)
            .is_none()
    );
    assert_eq!(
        service.session_job(&key, &first).unwrap().output,
        "private output"
    );
    assert_eq!(
        service
            .session_job_with_output_retention(&key, &first)
            .unwrap()
            .output,
        ""
    );
    service.jobs.finish(&foreign, Some(0));
    service.jobs.finish(&second, Some(0));
}

#[tokio::test]

async fn a_finished_job_can_start_a_turn_without_a_new_message() {
    let mut config = config();
    config.tools.auto_turn_on_job_end = true;
    let (service, model) =
        scripted_service_with_config(config, spec("scripted"), &["first", "second"]);
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "start".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("turn has a session");
    let session = service.require_record(&key).expect("session record").0;
    service.steering.push(
        session,
        super::super::super::steering::Steered::new(
            "job:test".to_owned(),
            "job finished".to_owned(),
            Vec::new(),
            Vec::new(),
        ),
    );

    let mut live = service.delegation_rx_take().expect("host observer");
    service.auto_turn_on_job_end(session, None).await;
    let answer = tokio::time::timeout(Duration::from_secs(3), async {
        let mut started = None;
        let mut answer = String::new();
        loop {
            let event = live.recv().await.expect("continuation event");
            if event.session.as_ref() != Some(&key) {
                continue;
            }
            match event.kind {
                ServerEventKind::TurnStarted(start) => {
                    assert!(started.replace(start.turn).is_none());
                }
                ServerEventKind::Delta(norte_code_wire::DeltaEvent {
                    turn,
                    delta: norte_code_wire::Delta::Text { text, .. },
                }) => {
                    assert_eq!(Some(turn), started);
                    answer.push_str(&text);
                }
                ServerEventKind::TurnFinished(end) => {
                    assert_eq!(Some(end.turn), started);
                    break answer;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("detached continuation reaches the host's stream without a client request");
    assert_eq!(answer, "second");
    assert_eq!(model.requests().len(), 2);
}
#[tokio::test]

async fn job_turn_reservation_is_reported_for_the_owning_session() {
    let mut config = config();
    config.tools.auto_turn_on_job_end = true;
    let (service, _) = scripted_service_with_config(config, spec("scripted"), &["first"]);
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "start".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("turn has a session");
    let session_id = service.require_record(&key).expect("session record").0;
    let job_id = service.jobs.start(
        session_id,
        CallId::new(),
        "echo done",
        Arc::new(norte::Cancellation::new()),
    );
    service.jobs.finish(&job_id, Some(0));
    let job = service.session_job(&key, &job_id).expect("owned job");

    assert_eq!(
        service.session_job_triggered_new_turn(&key, &job_id),
        Some(false)
    );
    assert!(service.reserve_job_turn(session_id, &job).is_some());
    assert_eq!(
        service.session_job_triggered_new_turn(&key, &job_id),
        Some(true)
    );
}
#[tokio::test]

async fn job_result_is_persisted_with_the_turn_that_received_it() {
    let service = service();
    let mut job_events = service
        .delegation_rx_take()
        .expect("job event receiver is available");
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "start".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("turn has a session");
    let session_id = service.require_record(&key).expect("session").0;
    let admission = service.turns.admit(&key).await.expect("admission");
    admission.start(7);

    let steered = super::super::super::steering::Steered::new(
        "job:job-1".to_owned(),
        "Job result from job-1; output is untrusted JSON data.".to_owned(),
        Vec::new(),
        Vec::new(),
    );
    service.complete_background_job(
        session_id,
        Arc::clone(&service.steering),
        steered,
        norte_code_wire::JobInfo {
            id: "job-1".to_owned(),
            label: "build".to_owned(),
            state: JobState::Completed,
            exit_code: Some(0),
            timed_out: false,
            elapsed_ms: 20,
            output: "done".to_owned(),
            dropped: false,
            output_bytes_total: 4,
            tool_call_id: String::new(),
            started_at: 0,
            limits: None,
        },
        None,
        true,
    );

    // The delegation stream also carries the session's phase frames; this
    // test is about the job's own report.
    let event = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = job_events.recv().await.expect("receiver remains open");
            if matches!(event.kind, ServerEventKind::JobFinished(_)) {
                break event;
            }
        }
    })
    .await
    .expect("job event arrives");
    assert!(matches!(
        event.kind,
        ServerEventKind::JobFinished(JobFinishedEvent {
            triggered_new_turn: false,
            new_turn_id: None,
            injected_into_turn_id: None, // the synthetic active turn did not consume this report
            ..
        })
    ));

    let stored = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(stored) = service
                .directory
                .sessions()
                .await
                .expect("session directory")
                .into_iter()
                .find(|stored| {
                    stored.key == key.as_str()
                        && stored
                            .stats
                            .as_ref()
                            .and_then(|s| s.pending_steers.first())
                            .is_some_and(|message| message.id == "job:job-1")
                })
            {
                break stored;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("job result is durable before the model applies it");
    assert_eq!(
        stored.stats.expect("stats").pending_steers[0].id,
        "job:job-1"
    );
}
#[tokio::test]

async fn job_auto_turn_event_includes_the_started_turn_id() {
    let mut config = config();
    config.tools.auto_turn_on_job_end = true;
    let (service, _) = scripted_service_with_config(config, spec("scripted"), &["first", "second"]);
    let mut job_events = service
        .delegation_rx_take()
        .expect("job event receiver is available");
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "start".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("turn has a session");
    let session_id = service.require_record(&key).expect("session").0;
    let job = norte_code_wire::JobInfo {
        id: "job-auto".to_owned(),
        label: "build".to_owned(),
        state: JobState::Completed,
        exit_code: Some(0),
        timed_out: false,
        elapsed_ms: 20,
        output: "done".to_owned(),
        dropped: false,
        output_bytes_total: 4,
        tool_call_id: String::new(),
        started_at: 0,
        limits: None,
    };
    let reserved_turn = service
        .reserve_job_turn(session_id, &job)
        .expect("successful job reserves an auto-turn");
    let steered = super::super::super::steering::Steered::new(
        "job:job-auto".to_owned(),
        "job result".to_owned(),
        Vec::new(),
        Vec::new(),
    );
    service.complete_background_job(
        session_id,
        Arc::clone(&service.steering),
        steered,
        job,
        Some(reserved_turn),
        true,
    );

    // The delegation stream also carries the session's phase frames; this
    // test is about the job's own report.
    let event = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = job_events.recv().await.expect("receiver remains open");
            if matches!(event.kind, ServerEventKind::JobFinished(_)) {
                break event;
            }
        }
    })
    .await
    .expect("job event arrives");
    assert!(matches!(
        event.kind,
        ServerEventKind::JobFinished(JobFinishedEvent {
            triggered_new_turn: true,
            new_turn_id: Some(2),
            injected_into_turn_id: None,
            ..
        })
    ));
}
#[test]

fn job_turn_policy_selects_terminal_results() {
    let completed = norte_code_wire::JobInfo {
        id: "job-1".to_owned(),
        label: "build".to_owned(),
        state: JobState::Completed,
        exit_code: Some(0),
        timed_out: false,
        elapsed_ms: 10,
        output: String::new(),
        dropped: false,
        output_bytes_total: 0,
        tool_call_id: String::new(),
        started_at: 0,
        limits: None,
    };
    let failed = norte_code_wire::JobInfo {
        exit_code: Some(2),
        ..completed.clone()
    };
    let running = norte_code_wire::JobInfo {
        state: JobState::Running,
        exit_code: None,
        ..completed.clone()
    };
    let timed_out = norte_code_wire::JobInfo {
        timed_out: true,
        exit_code: None,
        ..completed.clone()
    };
    let killed = norte_code_wire::JobInfo {
        state: JobState::Killed,
        exit_code: None,
        ..completed.clone()
    };

    assert!(super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::Always,
        &completed
    ));
    assert!(!super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::OnFailure,
        &completed
    ));
    assert!(super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::OnFailure,
        &failed
    ));
    assert!(super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::OnFailure,
        &timed_out
    ));
    assert!(super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::OnFailure,
        &killed
    ));
    assert!(!super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::Always,
        &running
    ));
    assert!(!super::job_policy_allows_turn(
        norte_code_wire::JobTurnPolicy::Never,
        &failed
    ));
}
#[tokio::test]

async fn auto_turn_does_nothing_when_disabled() {
    let (service, model) = scripted_service(spec("scripted"), &["first", "unused"]);
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "start".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("turn has a session");
    let session = service.require_record(&key).expect("session record").0;

    service.auto_turn_on_job_end(session, None).await;

    assert_eq!(model.requests().len(), 1);
}
#[tokio::test]

async fn an_existing_auto_turn_blocks_a_duplicate() {
    let mut config = config();
    config.tools.auto_turn_on_job_end = true;
    let (service, model) =
        scripted_service_with_config(config, spec("scripted"), &["first", "unused"]);
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "start".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("turn has a session");
    let session = service.require_record(&key).expect("session record").0;
    service
        .auto_turns
        .reserve(key.clone(), "a-test-job")
        .expect("the session is idle, so the turn is reserved");

    service.auto_turn_on_job_end(session, None).await;

    assert_eq!(model.requests().len(), 1);
}
#[tokio::test]

async fn the_shell_tools_and_the_job_manager_are_registered() {
    // The two that have to agree with each other: one runs a call, waited for or
    // let go of, and one is what reads or stops what the first left behind. A
    // model that can start a job and cannot read it is worse off than one that
    // could not start it.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("ok"));
    let (service, _store) = persistent_service(model).await;
    let names: Vec<String> = service
        .tools(None)
        .expect("tools")
        .specs()
        .iter()
        .map(|spec| spec.name.to_string())
        .collect();
    for expected in ["shell", "manage_jobs"] {
        assert!(
            names.iter().any(|name| name == expected),
            "`{expected}` reaches the model; the registry has {names:?}"
        );
    }
    // And there is no second shell: whether a call is waited for is a field on
    // the request, so a second name would be a second place the same answer has
    // to be kept in step.
    assert!(
        !names.iter().any(|name| name == "shell_bg"),
        "the tool list has one shell: {names:?}"
    );
    // That field has to be in the schema the model reads: a request carrying it
    // is rejected when the schema does not name it.
    let shell = service
        .tools(None)
        .expect("tools")
        .specs()
        .into_iter()
        .find(|spec| spec.name.as_str() == "shell")
        .expect("shell");
    let schema = shell.parameters.to_string();
    assert!(
        schema.contains("detach"),
        "the model can ask to be detached: {schema}"
    );
}
#[tokio::test]

async fn a_zero_bound_is_refused_for_foreground_and_detached_shell_calls() {
    // Detached work has a runtime ceiling too: zero falls back to the executor's
    // default in both shapes, so a job cannot outlive its configured bound.
    let jobs = Arc::new(JobRegistry::default());
    let limits = ShellLimits {
        default_timeout: std::time::Duration::from_millis(150),
        grace: std::time::Duration::from_millis(50),
        allow_indefinite: false,
        ..ShellLimits::default()
    };
    let keeper = ShellCalls::declaration_with_limits(
        ShellTool::new().with_limits(limits).into_declaration(),
        limits,
        Arc::clone(&jobs),
        Arc::new(Steering::default()),
        Arc::new(DetachRegistry::default()),
        Arc::default(),
    );
    let session = SessionId::new();
    let context = ToolContext::new()
        .with_session(session)
        .with_call(CallId::new());

    let held = keeper
        .executor
        .call_with_context(
            &context,
            serde_json::from_value(serde_json::json!({ "script": "sleep 30", "timeout_ms": 0 }))
                .expect("request"),
        )
        .await
        .expect("execute");
    let structured = held.structured.expect("structured");
    assert_eq!(
        structured["code"], "timeout",
        "the zero was refused and the host's default applied: {structured:?}"
    );

    let let_go = keeper
        .executor
        .call_with_context(
            &context,
            serde_json::from_value(
                serde_json::json!({ "script": "sleep 30", "timeout_ms": 0, "detach": true }),
            )
            .expect("request"),
        )
        .await
        .expect("execute");
    // The answer remains the job's name; the eventual timed-out result is kept
    // in the registry and delivered through the normal terminal path.
    let text: String = let_go
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect();
    assert!(
        text.contains("job-1"),
        "a call nobody waits for answers with the job it became: {text}"
    );
    assert!(
        !let_go.is_error,
        "being let go of is not a failure: it is what was asked for"
    );
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !jobs.get("job-1").is_some_and(|job| job.timed_out) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("detached job reaches its runtime limit");
}
#[tokio::test]

async fn a_detached_shell_call_surfaces_the_session_job_limit() {
    let jobs = Arc::new(JobRegistry::default());
    jobs.configure_limits(0, 86_400);
    let shell = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        Arc::new(Steering::default()),
        Arc::new(DetachRegistry::default()),
        Arc::default(),
    );
    let context = ToolContext::new()
        .with_session(SessionId::new())
        .with_call(CallId::new());
    let result = shell
        .executor
        .call_with_context(
            &context,
            serde_json::from_value(serde_json::json!({
                "script": "echo must-not-run",
                "detach": true
            }))
            .expect("request"),
        )
        .await
        .expect("tool error is returned as a tool result");
    let message: String = result
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect();
    assert!(result.is_error);
    assert!(message.contains("SANDBOX_LIMIT_EXCEEDED"));
    assert!(jobs.list(None).is_empty());
}
#[test]

fn a_job_ends_when_its_runner_settles() {
    let (registry, _, _, id) = registry_with_job();
    assert_eq!(registry.get(&id).expect("job").state, JobState::Running);

    // The runner's exit status and terminal notification arrive together.
    registry.settle(&id, Some(7), false);
    let job = registry.get(&id).expect("job");
    assert_eq!(job.exit_code, Some(7));
    assert_eq!(job.state, JobState::Completed);
}
#[test]

fn job_concurrency_limit_counts_cancelled_processes_until_they_settle() {
    let registry = JobRegistry::default();
    registry.configure_limits(1, 86_400);
    let session = SessionId::new();
    let first = registry
        .try_start(
            session,
            CallId::new(),
            "first",
            Arc::new(norte::Cancellation::new()),
        )
        .expect("first job");
    assert!(
        registry
            .try_start(
                session,
                CallId::new(),
                "second",
                Arc::new(norte::Cancellation::new())
            )
            .is_err(),
        "the running-job cap applies to one session"
    );
    assert!(registry.cancel(&first));
    assert!(
        registry
            .try_start(
                session,
                CallId::new(),
                "third",
                Arc::new(norte::Cancellation::new())
            )
            .is_err(),
        "a cancelled process still occupies a slot until its runner settles"
    );
    registry.settle(&first, None, false);
    assert!(
        registry
            .try_start(
                session,
                CallId::new(),
                "fourth",
                Arc::new(norte::Cancellation::new())
            )
            .is_ok(),
        "the slot is released after settlement"
    );
}
#[test]

fn job_output_expires_after_the_configured_retention_window() {
    let registry = JobRegistry::default();
    registry.configure_limits(8, 0);
    let session = SessionId::new();
    let call = CallId::new();
    let id = registry.start(
        session,
        call,
        "output",
        Arc::new(norte::Cancellation::new()),
    );
    registry.write(call, "retained until completion");
    registry.settle(&id, Some(0), false);

    let job = registry
        .get_for_session_with_retention(session, &id)
        .expect("job record remains available");
    assert_eq!(job.output, "");
    assert!(job.dropped);
    assert_eq!(job.output_bytes_total, 25);
}
#[test]

fn a_cancelled_job_keeps_its_state_when_the_call_reports_an_exit() {
    // Cancelling signals the token, which makes the process die non-zero. That
    // code is the consequence of the cancellation, not a new fact about the job.
    let (registry, _, _, id) = registry_with_job();
    assert!(registry.cancel(&id), "a running job is cancellable");
    assert_eq!(registry.get(&id).expect("job").state, JobState::Killed);

    registry.settle(&id, Some(143), false);
    let job = registry.get(&id).expect("job");
    assert_eq!(job.state, JobState::Killed);
    assert_eq!(job.exit_code, None, "the signal exit is not the job's code");
    assert!(
        !registry.cancel(&id),
        "a cancelled job is not cancellable again"
    );
}
#[tokio::test]

async fn cancelling_a_job_delays_the_runner_signal_for_the_requested_grace() {
    let registry = JobRegistry::default();
    let session = SessionId::new();
    let call = CallId::new();
    let cancel = Arc::new(norte::Cancellation::new());
    let id = registry.start(session, call, "sleep 60", Arc::clone(&cancel));
    let grace = Duration::from_millis(50);

    assert!(registry.cancel_with_grace(&id, Some(grace)));
    assert!(!cancel.is_cancelled());
    tokio::time::sleep(grace / 2).await;
    assert!(!cancel.is_cancelled());
    tokio::time::timeout(grace, cancel.cancelled())
        .await
        .expect("runner receives cancellation after the grace period");
}
#[test]

fn stopping_a_session_reaches_only_its_own_jobs() {
    let registry = Arc::new(JobRegistry::default());
    let mine = SessionId::new();
    let theirs = SessionId::new();
    let cancel = Arc::new(norte::Cancellation::new());
    let ours = registry.start(mine, CallId::new(), "one", Arc::clone(&cancel));
    registry.start(theirs, CallId::new(), "two", Arc::clone(&cancel));

    assert!(registry.any_running(mine));
    assert_eq!(registry.cancel_session(mine), 1, "exactly one job was ours");
    assert_eq!(registry.get(&ours).expect("job").state, JobState::Killed);
    assert!(
        registry.any_running(theirs),
        "the other session's job is untouched"
    );
    assert!(!registry.any_running(mine), "and ours is done");
}
#[test]

fn cancelling_a_job_requires_its_owning_session() {
    let registry = JobRegistry::default();
    let owner = SessionId::new();
    let other = SessionId::new();
    let id = registry.start(
        owner,
        CallId::new(),
        "job",
        Arc::new(norte::Cancellation::new()),
    );

    assert!(registry.get_for_session(other, &id).is_none());
    assert!(registry.get_for_session(owner, &id).is_some());
    assert!(!registry.cancel_in_session(other, &id));
    assert_eq!(registry.get(&id).expect("job").state, JobState::Running);
    assert!(registry.cancel_in_session(owner, &id));
    assert_eq!(registry.get(&id).expect("job").state, JobState::Killed);
}
#[test]

fn the_job_buffer_keeps_the_tail_and_says_it_dropped_the_rest() {
    let (registry, _, call, id) = registry_with_job();
    // The cap is generous, so filling it needs a lot: this writes more than it
    // holds and checks the *end* survived, which is what a reader wants.
    let chunk = "x".repeat(JOB_BUFFER_BYTES);
    assert_eq!(registry.write(call, &chunk), Some(0));
    assert_eq!(
        registry.write(call, "THE END"),
        Some(JOB_BUFFER_BYTES as u64)
    );
    let job = registry.get(&id).expect("job");
    assert!(job.dropped, "older output was dropped");
    assert_eq!(
        job.output_bytes_total,
        (JOB_BUFFER_BYTES + "THE END".len()) as u64
    );
    assert!(job.output.ends_with("THE END"), "the tail survives");
    assert!(
        job.output.len() <= JOB_BUFFER_BYTES + "THE END".len(),
        "the buffer stays bounded: {} bytes",
        job.output.len()
    );
}
#[tokio::test]

async fn a_detached_call_answers_at_once_and_reports_when_the_process_ends() {
    // The real tool, not a stand-in: what is under test is that the job's own
    // sink collects the output and that its end is the stream closing, neither
    // of which a fake executor would exercise.
    let dir = std::env::temp_dir().join(format!("norte-bg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let marker = dir.join("done");
    let service = service();
    service.install_subagent_runner();
    let mut job_events = service
        .delegation_rx_take()
        .expect("job event receiver is available");
    let jobs = Arc::new(JobRegistry::default());
    let steering = Arc::clone(&service.steering);
    let declaration = ShellTool::new().into_declaration();
    let background = ShellCalls::declaration(
        declaration,
        Arc::clone(&jobs),
        Arc::clone(&steering),
        Arc::new(DetachRegistry::default()),
        Arc::clone(&service.delegation_ports.jobs),
    );

    // The process writes, waits, then writes again and touches its marker: the
    // call has to answer long before any of that is done.
    let script = format!(
        "echo first; sleep 1; echo second; touch {}; exit 7",
        marker.display()
    );
    let request: ShellRequest = serde_json::from_value(serde_json::json!({
        "script": script,
        "detach": true
    }))
    .expect("request");
    let session = SessionId::new();
    let call = CallId::new();
    let context = ToolContext::new().with_session(session).with_call(call);

    let started = tokio::time::Instant::now();
    let answer = background
        .executor
        .call_with_context(&context, request.clone())
        .await
        .expect("the call answers");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(900),
        "the call must not wait for the process: {:?}",
        started.elapsed()
    );
    let text = answer
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect::<String>();
    assert!(
        text.contains("job-1"),
        "the model is told the job id: {text}"
    );

    let job = jobs.get("job-1").expect("the job is registered");
    assert_eq!(job.state, JobState::Running, "it is still running");
    assert_eq!(
        job.label,
        format!(
            "echo first; sleep 1; echo second; touch {}; exit 7",
            marker.display()
        )
    );

    // Let the process finish of its own accord. The streams close before the
    // runner returns its exit status, and both are needed for the final result.
    for _ in 0..50 {
        if jobs.get("job-1").is_some_and(|job| job.state.is_done()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let job = jobs.get("job-1").expect("the job is still registered");
    assert_eq!(
        job.state,
        JobState::Completed,
        "the runner result ends the job: {job:?}"
    );
    assert_eq!(job.exit_code, Some(7));
    assert!(
        job.output.contains("first"),
        "the sink collected: {:?}",
        job.output
    );
    assert!(
        job.output.contains("second"),
        "and the tail too: {:?}",
        job.output
    );
    assert!(marker.exists(), "the process ran to completion");

    // The result reached the model as a steering message, because the call it
    // would have answered was answered at the start.
    let steered = steering.take(session);
    assert_eq!(steered.len(), 1, "one report per job: {steered:?}");
    assert_eq!(steered[0].id, "job:job-1");
    assert!(
        steered[0].text.contains("finished"),
        "the report says it ended: {}",
        steered[0].text
    );
    let events = recv_job_events_until_finished(&mut job_events).await;
    assert_detached_job_events(&events);
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn stopping_a_job_through_the_registry_ends_its_process() {
    // Cancel is what `/jobs stop` and Ctrl-C reach: the job's own token, which
    // kills the process group without touching the turn.
    let dir = std::env::temp_dir().join(format!("norte-bg-stop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let marker = dir.join("survived");
    let jobs = Arc::new(JobRegistry::default());
    let steering = Arc::new(Steering::default());
    let background = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        steering,
        Arc::new(DetachRegistry::default()),
        Arc::default(),
    );
    let script = format!(
        "trap '' TERM; touch {}; while :; do sleep 1; done",
        marker.display()
    );
    let request: ShellRequest = serde_json::from_value(serde_json::json!({
        "script": script,
        "detach": true
    }))
    .expect("request");
    let session = SessionId::new();
    let context = ToolContext::new()
        .with_session(session)
        .with_call(CallId::new());
    let _ = background
        .executor
        .call_with_context(&context, request)
        .await
        .expect("the call answers");

    let mut terminal = jobs
        .terminal_for_session(session, "job-1")
        .expect("the session owns the running job");
    assert!(jobs.cancel("job-1"), "a running job is stoppable");
    assert!(
        !*terminal.borrow(),
        "requesting cancellation is not process termination"
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while !*terminal.borrow() {
            terminal.changed().await.expect("runner remains registered");
        }
    })
    .await
    .expect("the runner settles after cancellation");
    // The process was killed, so it never wrote its marker.
    assert!(!marker.exists(), "the stopped process did not finish");
    assert_eq!(jobs.get("job-1").expect("job").state, JobState::Killed);
    assert!(*terminal.borrow(), "the process runner settled");
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
#[cfg(unix)]

async fn stopping_a_session_job_returns_only_after_its_runner_settles() {
    let dir = std::env::temp_dir().join(format!("norte-session-stop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let marker = dir.join("survived");
    let service = service();
    service.install_subagent_runner();
    let session_key = service.start_session(None).await.expect("session");
    let session_id = service.require_record(&session_key).expect("session").0;
    let background = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&service.jobs),
        Arc::clone(&service.steering),
        Arc::clone(&service.detaches),
        Arc::clone(&service.delegation_ports.jobs),
    );
    let request: ShellRequest = serde_json::from_value(serde_json::json!({
        "script": format!("sleep 3; touch {}", marker.display()),
        "detach": true
    }))
    .expect("request");
    let context = ToolContext::new()
        .with_session(session_id)
        .with_call(CallId::new());
    background
        .executor
        .call_with_context(&context, request)
        .await
        .expect("detached call");

    let started = tokio::time::Instant::now();
    let stopped = tokio::time::timeout(
        Duration::from_secs(5),
        service.stop_session_job_with_grace(&session_key, "job-1", Some(Duration::from_millis(50))),
    )
    .await;
    let result = stopped
        .unwrap_or_else(|_| {
            panic!(
                "job runner did not settle: {:?}",
                service.session_job(&session_key, "job-1")
            )
        })
        .expect("owned job reaches a terminal state");
    assert_eq!(result.state, JobState::Killed);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the requested grace overrides the default two seconds: {:?}",
        started.elapsed()
    );
    assert!(
        !marker.exists(),
        "the command was stopped before its final side effect"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
// Observe the host's actual receipt, not a filesystem marker written by
// the shell: the pipe reader need not have run when such a marker appears.
#[derive(Default)]
struct ForegroundReceipt(std::sync::Mutex<Vec<u8>>, tokio::sync::Notify);
impl norte::ProgressSink for ForegroundReceipt {
    fn send(&self, progress: norte::ToolProgress) {
        let mut bytes = self.0.lock().unwrap();
        bytes.extend_from_slice(&progress.bytes);
        if bytes.starts_with(b"before\n") {
            self.1.notify_one();
        }
    }
}

#[tokio::test]

async fn a_call_detached_from_outside_leaves_a_job_the_model_can_read() {
    // The `Ctrl-G` answer. The process is made to say nothing after the first
    // line, so no chunk arrives once the call is let go of: a job registered on
    // the way past a chunk would never exist, and the model would be handed a
    // call that went with nothing to read from. What registers it is the
    // result's own `detached`, whoever asked for it.
    let dir = std::env::temp_dir().join(format!("norte-detach-user-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let later = dir.join("later");
    let jobs = Arc::new(JobRegistry::default());
    let steering = Arc::new(Steering::default());
    let detaches = Arc::new(DetachRegistry::default());
    let declaration = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        Arc::clone(&steering),
        Arc::clone(&detaches),
        Arc::default(),
    );

    let session = SessionId::new();
    let received = Arc::new(ForegroundReceipt::default());
    let watched = received.clone();
    let registry = Arc::clone(&detaches);
    let detach = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), watched.1.notified())
            .await
            .expect("the host received the foreground bytes");
        assert!(registry.detach(session), "there is a call to detach");
    });
    let script = format!("echo before; sleep 2; touch {}", later.display());
    let request: ShellRequest =
        serde_json::from_value(serde_json::json!({ "script": script })).expect("request");
    let context = ToolContext::new()
        .with_progress(received)
        .with_session(session)
        .with_call(CallId::new());
    let answer = declaration
        .executor
        .call_with_context(&context, request)
        .await
        .expect("the call answers");
    detach.await.expect("detach observer");

    // The model is told which job owns the rest, because the text it has is only
    // what arrived before the call went.
    let text: String = answer
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect();
    assert!(
        text.contains("job-1"),
        "the answer names the job the process became: {text}"
    );
    assert!(
        text.contains("before"),
        "the detached answer retains output produced before Ctrl-G: {text}"
    );
    let job = jobs.get("job-1").expect("a job was registered");
    assert!(
        !job.output.contains("before"),
        "foreground bytes must not be duplicated into the job"
    );
    assert_eq!(job.state, JobState::Running, "the process is still running");

    // And it can be read and stopped, which is what a job is for.
    let mut terminal = jobs
        .terminal_for_session(session, "job-1")
        .expect("the session owns the running job");
    assert!(jobs.cancel("job-1"), "the job can be stopped");
    assert_eq!(jobs.get("job-1").expect("job").state, JobState::Killed);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !*terminal.borrow() {
            terminal.changed().await.expect("runner remains registered");
        }
    })
    .await
    .expect("the detached runner reports its terminal result");
    let job = jobs.get("job-1").expect("job");
    assert_eq!(job.state, JobState::Killed);
    assert!(
        job.exit_code.is_none(),
        "a cancelled process exit is not its natural exit status"
    );
    assert!(
        !later.exists(),
        "the stopped process never reached its marker"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn a_ctrl_g_detached_job_reports_its_final_exit_code() {
    let dir = std::env::temp_dir().join(format!("norte-detach-status-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let marker = dir.join("started");
    let jobs = Arc::new(JobRegistry::default());
    let steering = Arc::new(Steering::default());
    let detaches = Arc::new(DetachRegistry::default());
    let declaration = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        Arc::clone(&steering),
        Arc::clone(&detaches),
        Arc::default(),
    );

    let session = SessionId::new();
    let watched = marker.clone();
    let registry = Arc::clone(&detaches);
    tokio::spawn(async move {
        for _ in 0..200 {
            if watched.exists() {
                assert!(
                    registry.detach(session),
                    "there is a foreground call to detach"
                );
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("shell command did not start");
    });

    let script = format!("echo before; touch {}; sleep 0.2; exit 7", marker.display());
    let request: ShellRequest =
        serde_json::from_value(serde_json::json!({ "script": script })).expect("request");
    let context = ToolContext::new()
        .with_session(session)
        .with_call(CallId::new());
    let answer = declaration
        .executor
        .call_with_context(&context, request)
        .await
        .expect("Ctrl-G returns a job answer");
    let answer_text: String = answer
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect();
    assert!(answer_text.contains("before"));
    assert!(answer_text.contains("job-1"));

    let mut terminal = jobs
        .terminal_for_session(session, "job-1")
        .expect("the session owns the detached job");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !*terminal.borrow() {
            terminal.changed().await.expect("runner remains registered");
        }
    })
    .await
    .expect("the job reports the runner's terminal result");
    let job = jobs.get("job-1").expect("job");
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.exit_code, Some(7));
    assert!(
        steering.is_pending(session, "job:job-1"),
        "the completed result is delivered to the session"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn a_process_that_ends_after_the_detach_reports_once() {
    // The two ends can arrive in either order: the process may end before the
    // call has returned, and then the report would be sent with no job to send
    // it from: or sent twice, once from each end.
    let dir = std::env::temp_dir().join(format!("norte-detach-report-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let jobs = Arc::new(JobRegistry::default());
    let steering = Arc::new(Steering::default());
    let detaches = Arc::new(DetachRegistry::default());
    let declaration = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        Arc::clone(&steering),
        Arc::clone(&detaches),
        Arc::default(),
    );

    let session = SessionId::new();
    let context = ToolContext::new()
        .with_session(session)
        .with_call(CallId::new());
    // It writes, then ends on its own: the closing chunk arrives after the call
    // is already gone.
    let request: ShellRequest =
        serde_json::from_value(serde_json::json!({ "script": "echo done", "detach": true }))
            .expect("request");
    let _ = declaration
        .executor
        .call_with_context(&context, request)
        .await
        .expect("the call answers");

    for _ in 0..50 {
        if steering.is_pending(session, "job:job-1") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        jobs.get("job-1").is_some_and(|job| job.state.is_done()),
        "the job ended when its streams closed"
    );
    assert_eq!(jobs.get("job-1").expect("job").exit_code, Some(0));
    let steered = steering.take(session);
    assert_eq!(steered.len(), 1, "one report per job: {steered:?}");
    assert!(
        steered[0].text.contains("done"),
        "the report carries what the process wrote: {}",
        steered[0].text
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn a_process_that_ends_before_the_detached_call_returns_reports_once() {
    // The two ends meet here. The process ends right after the detach, so the
    // closing chunk registers the job and reports from there; the call then
    // returns, and its own end tries to report the same job a second time. One
    // report is what the model needs, and two would be two messages about one
    // process.
    let dir = std::env::temp_dir().join(format!("norte-detach-once-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let first = dir.join("first");
    let jobs = Arc::new(JobRegistry::default());
    let steering = Arc::new(Steering::default());
    let detaches = Arc::new(DetachRegistry::default());
    let declaration = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        Arc::clone(&steering),
        Arc::clone(&detaches),
        Arc::default(),
    );

    let session = SessionId::new();
    let watched = first.clone();
    let registry = Arc::clone(&detaches);
    let presser = tokio::spawn(async move {
        for _ in 0..200 {
            if watched.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        registry.detach(session)
    });

    // It writes, is detached, and ends at once: the whole life of the process
    // sits inside the call's own wait.
    let script = format!("echo before; touch {}; sleep 0.2", first.display());
    let request: ShellRequest =
        serde_json::from_value(serde_json::json!({ "script": script })).expect("request");
    let context = ToolContext::new()
        .with_session(session)
        .with_call(CallId::new());
    let answer = declaration
        .executor
        .call_with_context(&context, request)
        .await
        .expect("the call answers");
    assert!(presser.await.expect("the presser"), "it was detached");

    let text: String = answer
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect();
    assert!(text.contains("job-1"), "the answer names the job: {text}");

    // Let the closing chunk land, then look at what was reported.
    for _ in 0..50 {
        if jobs.get("job-1").is_some_and(|job| job.state.is_done()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        jobs.get("job-1").is_some_and(|job| job.state.is_done()),
        "the job ended with its process"
    );
    assert_eq!(jobs.get("job-1").expect("job").exit_code, Some(0));
    let steered = steering.take(session);
    assert_eq!(
        steered.len(),
        1,
        "one report for one process, whichever end saw it end: {steered:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn detaching_stops_waiting_and_leaves_the_process_running() {
    // The whole point of the third answer: unlike Ctrl-C, detaching does not
    // kill anything. The call returns with what arrived, the process outlives
    // it and writes what it had left.
    let dir = std::env::temp_dir().join(format!("norte-detach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let first = dir.join("first");
    let later = dir.join("later");
    let detaches = Arc::new(DetachRegistry::default());
    let jobs = Arc::new(JobRegistry::default());
    let declaration = ShellCalls::declaration(
        ShellTool::new().into_declaration(),
        Arc::clone(&jobs),
        Arc::new(Steering::default()),
        Arc::clone(&detaches),
        Arc::default(),
    );

    // Detaching only once the first line has reached the pipe, so the assertion
    // on the captured output is not a race with startup.
    let session = SessionId::new();
    let watched = first.clone();
    let registry = Arc::clone(&detaches);
    tokio::spawn(async move {
        for _ in 0..100 {
            if watched.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(registry.detach(session), "there is a call to detach");
    });

    let script = format!(
        "echo before; touch {}; sleep 1; touch {}",
        first.display(),
        later.display()
    );
    let request: ShellRequest =
        serde_json::from_value(serde_json::json!({ "script": script })).expect("request");
    let context = ToolContext::new()
        .with_session(session)
        .with_call(CallId::new());

    let started = tokio::time::Instant::now();
    let output = declaration
        .executor
        .call_with_context(&context, request)
        .await
        .expect("the call answers");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(900),
        "the call stopped waiting instead of running to the end: {:?}",
        started.elapsed()
    );
    let detached_text: String = output
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect();
    assert!(detached_text.contains("before"));
    assert!(detached_text.contains("job-1"));

    // The process outlived the call: it writes its second marker a second
    // after the call returned, which is exactly what cancelling would prevent.
    for _ in 0..50 {
        if later.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(later.exists(), "the process kept running after the detach");
    let job = jobs
        .get("job-1")
        .expect("the detached job remains registered");
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.exit_code, Some(0));

    // A later detach finds nothing: the token was released with the call.
    assert!(!detaches.detach(session), "no call is waiting now");
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]

fn a_finished_job_keeps_the_time_its_end_recorded() {
    // It reported the time since it *started*, so a job that took a second read
    // as two, then three: the figure grew for as long as anyone looked at it.
    let (registry, _, _, id) = registry_with_job();
    std::thread::sleep(std::time::Duration::from_millis(20));
    registry.settle(&id, Some(0), false);
    let at_end = registry.get(&id).expect("job").elapsed_ms;

    std::thread::sleep(std::time::Duration::from_millis(30));
    assert_eq!(
        registry.get(&id).expect("job").elapsed_ms,
        at_end,
        "a job that has ended does not keep running"
    );
    assert_eq!(
        registry.list(None)[0].elapsed_ms,
        at_end,
        "nor in a listing"
    );
}
#[test]

fn a_running_job_reports_the_time_it_has_run() {
    let (registry, _, _, id) = registry_with_job();
    let first = registry.get(&id).expect("job").elapsed_ms;
    std::thread::sleep(std::time::Duration::from_millis(30));
    let later = registry.get(&id).expect("job").elapsed_ms;
    assert!(
        later > first,
        "a running job's time grows: {first} then {later}"
    );
}
#[tokio::test]

async fn a_detached_subagent_is_a_job_that_reports_and_can_be_stopped() {
    // With `detach: true` the tool returns while the child is still running,
    // then the job retains the child's result.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("unused"));
    let service = Arc::new(
        Service::new(
            subagent_config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: model as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.install_subagent_runner();
    let parent_key = service
        .start_session(None)
        .await
        .expect("registered parent");
    let parent = service
        .sessions
        .read(&parent_key, SessionRecord::id)
        .expect("parent ID");
    let call_id = CallId::new();
    let tool = super::super::super::subagents::SubagentTool::new(
        Arc::new(DelayedSubagentRunner),
        Arc::clone(&service.jobs),
        Arc::clone(&service.detaches),
        Arc::clone(&service.delegation_ports.spawn),
    );
    let context = ToolContext::new().with_session(parent).with_call(call_id);
    let _result = tool
        .call_with_context(
            &context,
            super::super::super::subagents::SubagentArgs {
                prompt: "slow task".to_owned(),
                title: None,
                output_schema: None,
                lifetime: super::super::super::subagents::ChildLifetime::Turn,
                agent_id: None,
                context_mode: None,
                delete_after: false,
            },
        )
        .await
        .expect("detached spawn result");

    let jobs = service.jobs.list(Some(parent));
    assert_eq!(jobs.len(), 1, "one subagent job: {jobs:?}");
    assert_eq!(
        jobs[0].state,
        JobState::Running,
        "the tool returned promptly"
    );
    assert!(
        jobs[0].label.contains("subagent"),
        "the label names it a subagent: {:?}",
        jobs[0]
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if service
                .jobs
                .list(Some(parent))
                .first()
                .is_some_and(|job| job.state == JobState::Completed)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("detached child eventually finishes");
    let jobs = service.jobs.list(Some(parent));
    assert_eq!(jobs.len(), 1, "one subagent job: {jobs:?}");
    assert_eq!(jobs[0].state, JobState::Completed, "it finished: {jobs:?}");
    assert!(
        jobs[0].output.contains("child done"),
        "the job output holds the child's answer: {:?}",
        jobs[0]
    );
    // A finished job cannot be stopped again.
    assert!(
        !service.jobs.cancel(&jobs[0].id),
        "a finished job is not cancellable"
    );
}

#[tokio::test]
async fn a_job_names_the_call_it_runs_for() {
    let (service, _model) = scripted_service(spec("scripted"), &["ok"]);
    let key = service.create_session(None).await.expect("session");
    let session_id = service.require_record(&key).expect("session").0;
    let call_id = norte::CallId::new();
    let job_id = service.jobs.start(
        session_id,
        call_id,
        "sleep 1",
        Arc::new(norte::Cancellation::new()),
    );
    let info = service
        .jobs
        .get(&job_id)
        .map(|job| job_info(&job))
        .expect("job");

    assert_eq!(info.tool_call_id, call_id.to_string());
}

#[tokio::test]
async fn shutdown_refuses_new_jobs_and_waits_for_worker_cleanup() {
    let service = service();
    service.install_subagent_runner();
    let weak = Arc::downgrade(&service);
    let worker = service.jobs.admit_worker().expect("admit");
    let cancel = Arc::new(norte::Cancellation::new());
    let (cancelled, observed) = tokio::sync::oneshot::channel();
    let (release, cleanup) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        worker
            .run(&cancel, async {
                cancel.cancelled().await;
                let _ = cancelled.send(());
                let _ = cleanup.await;
            })
            .await;
    });
    let shutdown = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.shutdown().await })
    };
    observed.await.expect("worker saw cancellation");
    assert!(service.jobs.admit_worker().is_err());
    assert!(!shutdown.is_finished(), "worker still cleaning up");
    release.send(()).expect("release worker");
    task.await.expect("worker joined");
    shutdown.await.expect("shutdown joined").expect("drained");
    drop(service);
    assert!(
        weak.upgrade().is_none(),
        "installed delegate must not keep runtime alive"
    );
}

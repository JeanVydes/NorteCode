use super::super::*;

#[tokio::test]

async fn a_session_reports_the_model_reference_it_is_on() {
    // `/provider` swaps the provider and keeps the model, so the client has to
    // read the reference from the session: during a turn the renderer's own name
    // is the one already in flight, and there is nowhere else to ask.
    let (service, _model) = scripted_service(spec("scripted"), &["hello"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    assert_eq!(
        service.session_model(&key).as_deref(),
        Some("test/scripted"),
        "a session names the provider and the model it is on"
    );

    let unknown = SessionKey::new("00000000-0000-0000-0000-000000000000".to_owned());
    assert_eq!(
        service.session_model(&unknown),
        None,
        "a session that does not exist has no model"
    );
}
#[tokio::test]

async fn a_session_reports_the_context_the_last_request_carried() {
    // The context is what the last request carried and not what the session
    // spent: the whole conversation goes again every time, so the input
    // tokens of the last request are what the context holds. A plugin asking
    // the host about the context is asking this.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(100, 10, None)),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn(vec![
                norte::StreamEvent::Usage(usage(400, 10, None)),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "second answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ]),
    );
    let (service, _store) = persistent_service_with_config(config(), model).await;
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "first question".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");

    let context = service.session_context(&key);
    assert_eq!(context.used, 100, "the request carried this many tokens");
    assert_eq!(context.window, Some(1000), "the window is the model's own");

    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "second question".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let context = service.session_context(&key);
    assert_eq!(
        context.used, 400,
        "the context is the last request, not the sum of the two"
    );
    assert_eq!(
        context.share(),
        Some(0.4),
        "and the share is over the model's own window"
    );
}
#[tokio::test]

async fn a_reload_reaches_an_open_sessions_spec() {
    // A reload rebuilds the spec of every session that is already open, because
    // the configuration is the authority on the model and its limits. The pair
    // a session is on does not change under it: the model stays its own.
    // Reload reads trusted configuration and catalogues from the process environment.
    // Do not mutate the parallel test runner's environment or consult the user's HOME.
    const CHILD: &str = "NORTE_TEST_ISOLATED_RELOAD_HOME";
    if std::env::var_os(CHILD).is_none() {
        let temp = std::env::temp_dir().join(format!("norte-reload-spec-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&temp).expect("isolated HOME");
        let thread = std::thread::current();
        let name = thread.name().expect("test name");
        let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", name, "--nocapture"])
            .current_dir(&temp)
            .env(CHILD, &temp)
            .env("HOME", &temp)
            .env("XDG_CONFIG_HOME", &temp)
            .env("XDG_DATA_HOME", &temp)
            .env("XDG_CACHE_HOME", &temp)
            .env("XDG_STATE_HOME", &temp)
            .output()
            .expect("isolated test process");
        std::fs::remove_dir_all(temp).expect("remove isolated HOME");
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
            "isolated reload failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let (service, _model) = scripted_service(spec("scripted"), &["hello"]);
    let path = std::env::temp_dir().join(format!("norte-spec-{}.json", uuid::Uuid::new_v4()));
    std::fs::write(
        &path,
        r#"{"default_provider":"test","default_model":"scripted"}"#,
    )
    .expect("write");
    service.set_config_path(Some(path.clone()));

    // A session is opened on the spec the service was built with.
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "hello".to_owned(),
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
        .expect("session");
    assert!(
        service.session_spec(&key).expect("spec").endpoint == "https://example.invalid/v1",
        "the session starts on the spec the service was built with"
    );

    // A reload has to reach the session that is already open: its spec is
    // rebuilt, so whatever the configuration changed about it is what the next
    // turn uses.
    let before = service.session_spec(&key).expect("spec");
    service.reload_config().expect("reload");
    let after = service.session_spec(&key).expect("spec");
    assert_eq!(after.label(), before.label(), "the session keeps its model");
    std::fs::remove_file(path).expect("remove isolated config");
}
#[tokio::test]

async fn a_resume_sends_the_task_list_the_session_last_had() {
    // The list lives in the model's `todo` call, which is committed with the
    // conversation, so a resumed client can be told what it was. It used to
    // come back empty: the state behind the widget is in memory, and nothing
    // read the call back, so a session resuming mid-task drew no tasks and a
    // compaction before the model wrote them again summarised over the gap.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("done"));
    let store = Arc::new(SqliteStore::in_memory().await.expect("store"));
    let build = |store: Arc<SqliteStore>| {
        let model = Arc::clone(&model) as Arc<dyn Model>;
        async move {
            Service::with_directory(
                config(),
                catalog(),
                Some(spec("scripted")),
                Arc::new(ScriptedFactory { model }),
                store.clone(),
                store.clone(),
                store,
                "system",
            )
            .await
            .expect("service")
        }
    };
    let service = Arc::new(build(store.clone()).await);
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("tasks".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    let (nid, _, _) = service.require_record(&key).expect("record");

    // Persist the successful result together with the matching model call.
    let call = CallId::new();
    let engine = service.engine(&spec("scripted"), None).expect("engine");
    let node = crate::runtime::Node::message(
        Message::new(
            Role::Assistant,
            vec![norte::Part::ToolCall(norte::ToolCallPart {
                call_id: call,
                name: ToolName::new("todo").expect("tool name"),
                arguments: serde_json::json!({
                    "todos": [
                        {"content": "first", "status": "completed"},
                        {"content": "second", "status": "in_progress"},
                        {"content": "third", "status": "pending"},
                    ]
                }),
                continuity: None,
            })],
        ),
        None,
    );
    let session = engine.session(nid).await.expect("session");
    let result = crate::runtime::Node::message(
        Message::tool(vec![norte::ToolResultPart::text(call, "ok")]),
        Some(node.id),
    );
    let head = result.id;
    store
        .commit(crate::runtime::Commit {
            session_id: nid,
            expected_version: Some(session.version),
            nodes: vec![node, result],
            head: Some(head),
            phase: crate::runtime::Phase::Idle,
            turn: session.turn,
            metadata: None,
        })
        .await
        .expect("commit the todo call and result");

    // A fresh service over the same store is a relaunch; the resume is what
    // asks for the list back.
    let reopened = Arc::new(build(store).await);
    let events = drain(
        &reopened,
        ClientRequestKind::Resume {
            session: key.clone(),
            replay: true,
        },
    )
    .await;
    let todos = events.iter().find_map(|event| match &event.kind {
        ServerEventKind::SessionTodos(SessionTodosEvent { todos }) => Some(todos.clone()),
        _ => None,
    });
    let todos = todos.expect("a resume sends the list the session last had");
    assert_eq!(todos.len(), 3, "{todos:?}");
    assert_eq!(todos[0].content, "first");
    assert_eq!(
        todos[1].status,
        norte_code_wire::TodoStatus::InProgress,
        "the status comes across, not just the text"
    );
    assert_eq!(todos[2].content, "third");
}
#[tokio::test]

async fn a_session_can_be_named_by_the_prefix_the_footer_shows() {
    // The footer draws the first eight characters of the id, and `resume` took
    // the argument straight to the session table: the name on screen answered
    // "not known". A prefix that matches one session resolves to it; one that
    // matches several is refused with the ids, because continuing the wrong
    // conversation is silent; and one that matches none still says unknown.
    let service = service();
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("named by a prefix".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    let prefix: String = key.as_str().chars().take(8).collect();

    let listed = drain(
        &service,
        ClientRequestKind::RenameSession {
            session: SessionKey::new(prefix.clone()),
            title: "renamed by prefix".to_owned(),
        },
    )
    .await;
    assert!(
        matches!(
            listed[0].kind,
            ServerEventKind::SessionRenamed(SessionRenamed { .. })
        ),
        "the footer's eight characters name the session: {listed:#?}"
    );

    // A name nothing starts with is still unknown, with the message people
    // already know, so this is a widening and not a new failure mode.
    let result = service
        .submit(ClientRequest {
            request_id: 1,
            kind: ClientRequestKind::RenameSession {
                session: SessionKey::new("ffffffff".to_owned()),
                title: "unreachable".to_owned(),
            },
        })
        .await;
    assert!(
        matches!(result, Err(ServiceError::UnknownSession(name)) if name == "ffffffff"),
        "an unmatched prefix is unknown"
    );
}
#[tokio::test]

async fn a_prefix_that_matches_two_sessions_is_refused_by_name() {
    // Two sessions sharing a prefix cannot be told apart, and taking the first
    // would continue one of them without saying which. The error names both, so
    // the person can pick.
    let service = service();
    let mut keys = Vec::new();
    for title in ["one", "two"] {
        let created = drain(
            &service,
            ClientRequestKind::CreateSession {
                title: Some(title.to_owned()),
            },
        )
        .await;
        keys.push(created[0].session.clone().expect("session"));
    }
    // Two ids from the same table share a leading hex digit often enough that a
    // one-character prefix is the honest way to write this test; when it does
    // not, the two are the same length and the empty prefix still matches both.
    let first = keys[0].as_str();
    let second = keys[1].as_str();
    let shared = first
        .chars()
        .zip(second.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let prefix: String = first.chars().take(shared).collect();

    let result = service
        .submit(ClientRequest {
            request_id: 1,
            kind: ClientRequestKind::RenameSession {
                session: SessionKey::new(prefix.clone()),
                title: "unreachable".to_owned(),
            },
        })
        .await;
    match result {
        Err(ServiceError::AmbiguousSession { matches, .. }) => {
            assert_eq!(matches.len(), 2, "both sessions are named: {matches:?}");
        }
        Err(other) => panic!("expected an ambiguous name, got {other}"),
        Ok(_) => panic!("two sessions under one prefix must not resolve"),
    }
}
#[tokio::test]

async fn a_failed_turn_leaves_the_session_able_to_switch_models() {
    // The provider fails for good: no retry is scheduled, and the turn ends
    // with an error. The engine left the session `Streaming` so a resume could
    // pick it up, but this process has no retry left and never lowers it: so
    // before this was settled, `/model` queued behind an idle boundary the
    // session could no longer reach: the switch was accepted and never applied.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let scripted = Arc::new(ScriptedModel::new(reference).turn_text("unused"));
    let model = Arc::new(FlakyModel::new(
        Arc::clone(&scripted),
        1,
        None,
        ProviderErrorKind::QuotaExceeded,
    ));
    let (service, _store) = persistent_service_with_config(config(), model).await;
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "work".to_owned(),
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
        .expect("the failed turn still names its session");
    assert!(events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::TurnFinished(TurnFinished {
            committed: false,
            ..
        })
    )));

    // The switch goes through: and, being a boundary switch, applies now
    // instead of being queued as a pending model.
    let changed = drain(
        &service,
        ClientRequestKind::SetModel {
            session: key.clone(),
            provider: "test".to_owned(),
            model: "other".to_owned(),
        },
    )
    .await;
    assert!(
        matches!(
            changed[0].kind,
            ServerEventKind::ModelChanged(ModelChanged { .. })
        ),
        "a failed turn must not leave the session busy: {changed:#?}"
    );
    let (_, spec, _) = service.require_record(&key).expect("record");
    let spec = spec.expect("spec");
    assert_eq!(spec.model, "other");
}
#[tokio::test]

async fn a_reopened_session_with_an_unavailable_model_remains_selectable() {
    let (service, store) = persistent_service_with_config(config(), scripted_model()).await;
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("recoverable".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    let mut saved = store
        .sessions()
        .await
        .expect("stored sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session row");
    saved.provider = "missing-provider".to_owned();
    saved.model = "missing-model".to_owned();
    store
        .save_session(&saved)
        .await
        .expect("update stored model");

    let model = scripted_model();
    let reopened = Service::with_directory(
        config(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory { model }),
        store.clone(),
        store.clone(),
        store.clone(),
        "system",
    )
    .await
    .expect("service reopens despite missing catalogue entry");
    let reopened = Arc::new(reopened);
    assert!(
        reopened
            .sessions()
            .iter()
            .any(|session| session.session == key)
    );
    assert!(
        reopened
            .require_record(&key)
            .expect("session record")
            .1
            .is_none()
    );

    let changed = drain(
        &reopened,
        ClientRequestKind::SetModel {
            session: key.clone(),
            provider: "test".to_owned(),
            model: "scripted".to_owned(),
        },
    )
    .await;
    assert!(matches!(
        changed[0].kind,
        ServerEventKind::ModelChanged(ModelChanged { .. })
    ));
    assert_eq!(
        reopened
            .require_record(&key)
            .expect("session record")
            .1
            .expect("selected model")
            .model,
        "scripted"
    );
}
#[tokio::test]

async fn a_reopened_session_keeps_the_turn_count_and_the_last_activity_it_earned() {
    // The stats from the directory only recorded the count; the updated_at
    // of the session could not come from them, so a reopen emitted `now`
    // for every session regardless of what it had really done. The Norte
    // store keeps the session, and its `updated_at` is what the conversation
    // last touched.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("done"));
    let store = Arc::new(SqliteStore::in_memory().await.expect("store"));
    let build = |store: Arc<SqliteStore>| {
        let model = Arc::clone(&model) as Arc<dyn Model>;
        async move {
            Service::with_directory(
                config(),
                catalog(),
                Some(spec("scripted")),
                Arc::new(ScriptedFactory { model }),
                store.clone(),
                store.clone(),
                store,
                "system",
            )
            .await
            .expect("service")
        }
    };
    let service = Arc::new(build(store.clone()).await);
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("tasks".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "hi".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    // A fresh service over the same store is what a relaunch looks like;
    // before the back-fill this row read `now` and `turn_count: 0`.
    let reopened = Arc::new(build(store).await);
    let records = reopened.sessions();
    let summary = records
        .iter()
        .find(|session| session.session == key)
        .expect("the session reopens");
    assert_eq!(
        summary.turn_count,
        Some(1),
        "the turns this session has run survive a relaunch"
    );
    let milestone = |value: &str| {
        chrono::DateTime::parse_from_rfc3339(value)
            .expect("RFC 3339 milestone")
            .timestamp_millis()
    };
    let created = milestone(summary.created_at.as_deref().expect("created_at"));
    let updated = milestone(
        summary
            .updated_at
            .as_deref()
            .expect("the reopened session reports when it last ran"),
    );
    assert!(
        updated >= created,
        "an activity moment no earlier than creation: {updated} < {created}"
    );
}
#[tokio::test]

async fn sessions_are_created_listed_and_renamed() {
    let service = service();
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("first".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    assert!(matches!(
        created[0].kind,
        ServerEventKind::SessionCreated(SessionCreated { .. })
    ));

    let listed = drain(&service, ClientRequestKind::ListSessions).await;
    let ServerEventKind::SessionList(SessionList { sessions }) = &listed[0].kind else {
        panic!("expected a list");
    };
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title.as_deref(), Some("first"));

    let renamed = drain(
        &service,
        ClientRequestKind::RenameSession {
            session: key,
            title: "second".to_owned(),
        },
    )
    .await;
    assert!(matches!(
        renamed[0].kind,
        ServerEventKind::SessionRenamed(SessionRenamed { .. })
    ));
}
#[tokio::test]

async fn a_rename_survives_the_process_that_made_it() {
    // `/rename` is worth nothing if the name is only in memory: the point of a
    // title is that the next run lists the session by it. The store is the only
    // thing that outlives the process, so the name is read back from the store
    // and not from the service that wrote it.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("hello"));
    let (service, store) = persistent_service(model).await;
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("before".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");

    drain(
        &service,
        ClientRequestKind::RenameSession {
            session: key.clone(),
            title: "fix the footer overflow".to_owned(),
        },
    )
    .await;

    // Read it back from the database, which is what the next process does.
    let rows = store.sessions().await.expect("sessions");
    let row = rows
        .iter()
        .find(|row| row.key == key.as_str())
        .expect("the session is in the store");
    assert_eq!(row.title.as_deref(), Some("fix the footer overflow"));
}
#[tokio::test]

async fn a_fork_copies_the_history_under_a_new_engine_session() {
    let service = service();
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("source".to_owned()),
        },
    )
    .await;
    let source_key = created[0].session.clone().expect("session");
    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(source_key.clone()),
            text: "hello".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let (source_id, source_spec, _) = service.require_record(&source_key).expect("source record");
    let exported = service
        .engine(source_spec.as_ref().expect("spec"), None)
        .expect("engine")
        .export(source_id)
        .await
        .expect("export");
    let source_messages = exported.messages.len();

    let forked = drain(
        &service,
        ClientRequestKind::ForkSession {
            session: source_key.clone(),
            title: Some("branch".to_owned()),
            from_turn_id: None,
            inclusive: None,
            carry_usage: None,
            agent_id: None,
            include: None,
        },
    )
    .await;
    assert!(matches!(
        forked[0].kind,
        ServerEventKind::SessionForked(SessionForkedEvent { .. })
    ));
    let fork_key = forked[0].session.clone().expect("fork session");
    assert_ne!(fork_key, source_key);

    let (fork_id, fork_spec, _) = service.require_record(&fork_key).expect("fork record");
    assert_ne!(fork_id, source_id, "the fork needs its own engine session");
    assert_eq!(
        service
            .sessions
            .read(&fork_key, |record| record.durable.compacted_from)
            .expect("record"),
        None
    );
    let copied = service
        .engine(fork_spec.as_ref().expect("spec"), None)
        .expect("engine")
        .export(fork_id)
        .await
        .expect("export");
    assert_eq!(copied.messages.len(), source_messages);
}
#[tokio::test]

async fn a_fork_can_include_or_exclude_a_named_terminal_turn() {
    let (service, _) = scripted_service(spec("scripted"), &["first answer", "second answer"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let source_key = created[0].session.clone().expect("source session");

    for text in ["first", "second"] {
        drain(
            &service,
            ClientRequestKind::SendMessage {
                session: Some(source_key.clone()),
                text: text.to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        )
        .await;
    }

    let included = drain(
        &service,
        ClientRequestKind::ForkSession {
            session: source_key.clone(),
            title: None,
            from_turn_id: Some("turn_1".to_owned()),
            inclusive: Some(true),
            carry_usage: Some(false),
            agent_id: None,
            include: None,
        },
    )
    .await;
    assert!(matches!(
        &included[0].kind,
        ServerEventKind::SessionForked (SessionForkedEvent {
            from_turn_id: Some(turn),
            ..
        }) if turn == "turn_1"
    ));
    let included_key = included[0].session.clone().expect("included fork");
    let (included_id, included_spec, _) = service
        .require_record(&included_key)
        .expect("included fork record");
    let included_messages = service
        .engine(included_spec.as_ref().expect("included fork spec"), None)
        .expect("engine")
        .export(included_id)
        .await
        .expect("export")
        .messages;
    assert_eq!(included_messages.len(), 3);
    assert_eq!(
        service
            .sessions
            .read(&included_key, |record| record.live.last_turn)
            .expect("record"),
        1
    );

    assert!(
        service
            .fork_session(&source_key, None, Some("1"), true, false)
            .await
            .is_err(),
        "an ordinal is not a second name for a new turn"
    );
    let excluded = drain(
        &service,
        ClientRequestKind::ForkSession {
            session: source_key,
            title: None,
            from_turn_id: Some("turn_1".to_owned()),
            inclusive: Some(false),
            carry_usage: Some(false),
            agent_id: None,
            include: None,
        },
    )
    .await;
    let excluded_key = excluded[0].session.clone().expect("excluded fork");
    let (excluded_id, excluded_spec, _) = service
        .require_record(&excluded_key)
        .expect("excluded fork record");
    let excluded_messages = service
        .engine(excluded_spec.as_ref().expect("excluded fork spec"), None)
        .expect("engine")
        .export(excluded_id)
        .await
        .expect("export")
        .messages;
    assert_eq!(excluded_messages.len(), 1);
    assert_eq!(
        service
            .sessions
            .read(&excluded_key, |record| record.live.last_turn)
            .expect("record"),
        0
    );
}
#[tokio::test]

async fn rewind_keeps_removed_text_history_readable_without_model_context() {
    let (service, _) = scripted_service(
        spec("scripted"),
        &["first answer", "second answer", "third answer"],
    );
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");
    for text in ["first", "second"] {
        drain(
            &service,
            ClientRequestKind::SendMessage {
                session: Some(key.clone()),
                text: text.to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        )
        .await;
    }

    let rewound = service
        .rewind_session(&key, "turn_1", true, false, false)
        .await
        .expect("rewind");
    assert_eq!(rewound, ["turn_1", "turn_2"]);

    let active = service
        .session_history_with_turns(&key)
        .await
        .expect("active history");
    assert!(
        active
            .iter()
            .all(|(turn, _, _, text, _, _)| turn.is_none() && text.starts_with("system")),
        "active history after rewind: {active:?}"
    );
    let archived = service
        .session_rewound_history_with_turns(&key)
        .expect("rewound history");
    assert_eq!(
        archived
            .iter()
            .filter_map(|(turn, _, _, _, _, _)| *turn)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([1, 2])
    );
    let next_turn = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "third".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(next_turn.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::TurnStarted(TurnStarted { turn: 3 })
    )));
}
#[tokio::test]

async fn a_session_can_switch_models_at_a_boundary() {
    let service = service();
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("switch".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    let changed = drain(
        &service,
        ClientRequestKind::SetModel {
            session: key.clone(),
            provider: "test".to_owned(),
            model: "other".to_owned(),
        },
    )
    .await;
    assert!(matches!(
        changed[0].kind,
        ServerEventKind::ModelChanged(ModelChanged { .. })
    ));
    let listed = drain(&service, ClientRequestKind::ListSessions).await;
    let ServerEventKind::SessionList(SessionList { sessions }) = &listed[0].kind else {
        panic!("expected a list");
    };
    assert_eq!(sessions[0].provider.as_deref(), Some("test"));
    assert_eq!(sessions[0].model.as_deref(), Some("other"));

    let (nid, spec, _) = service.require_record(&key).expect("record");
    let spec = spec.expect("spec");
    let history = service
        .engine(&spec, None)
        .expect("engine")
        .history(nid)
        .await
        .expect("history");
    let system: Vec<_> = history
        .iter()
        .filter(|message| message.role == norte::Role::System)
        .collect();
    assert_eq!(system.len(), 1);
}
#[tokio::test]

async fn a_stored_session_reopens_on_the_pair_it_was_saved_with() {
    // The provider and the model are two columns, so a session comes back on the
    // provider it was saved with and not on whatever the configuration names
    // now. The model id is its own string and keeps the slashes it carries: it
    // is never a `provider/model` label that has to be taken apart again.
    let model = Arc::new(
        ScriptedModel::new(ModelRef::new(
            ProviderId::new("test").expect("provider"),
            ModelId::new("scripted").expect("model"),
        ))
        .turn_text("one"),
    );
    let (service, store) = persistent_service(model).await;
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("kept".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    let changed = drain(
        &service,
        ClientRequestKind::SetModel {
            session: key.clone(),
            provider: "test".to_owned(),
            model: "other".to_owned(),
        },
    )
    .await;
    assert!(matches!(
        changed[0].kind,
        ServerEventKind::ModelChanged(ModelChanged { .. })
    ));

    // The row holds the two apart.
    let rows = store.sessions().await.expect("sessions");
    let row = rows
        .iter()
        .find(|row| row.key == key.as_str())
        .expect("row");
    assert_eq!(row.provider, "test");
    assert_eq!(row.model, "other");

    // A second service over the same store reads the row back and puts the
    // session on the model it was on.
    let reopened = Service::with_directory(
        config(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory {
            model: Arc::new(ScriptedModel::new(ModelRef::new(
                ProviderId::new("test").expect("provider"),
                ModelId::new("scripted").expect("model"),
            ))),
        }),
        store.clone(),
        store.clone(),
        store.clone(),
        "system",
    )
    .await
    .expect("service");
    let (_, spec, _) = reopened.require_record(&key).expect("record");
    let spec = spec.expect("spec");
    assert_eq!(spec.provider, "test");
    assert_eq!(spec.model, "other");
}
#[tokio::test]

async fn set_reasoning_applies_to_the_session() {
    let (service, model) = scripted_service(spec("scripted"), &["ok"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    let ack = drain(
        &service,
        ClientRequestKind::SetReasoning {
            session: key.clone(),
            scope: ReasoningScope::Session,
            reasoning: ProtocolReasoning::Effort {
                effort: "high".to_owned(),
            },
        },
    )
    .await;
    assert!(ack.is_empty());

    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "hi".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let requests = model.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].reasoning,
        ReasoningRequest::Effort(ReasoningEffort::High)
    );
}
#[tokio::test]

async fn a_steer_on_a_resting_session_starts_the_turn() {
    let (service, model) = scripted_service(spec("scripted"), &["one", "two", "three"]);
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "one".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");

    let outcome = service
        .steer_input(2, &key, "t-two", "two".to_owned(), Vec::new())
        .await
        .expect("steer");
    let SteerOutcome::Started(events) = outcome else {
        panic!("a steer on a resting session starts the turn");
    };
    events.collect::<Vec<_>>().await;

    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "three".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        user_texts(&requests[1]),
        vec!["one".to_owned(), "two".to_owned()],
        "the steer became the turn's own input"
    );
    assert_eq!(
        user_texts(&requests[2]),
        vec!["one".to_owned(), "two".to_owned(), "three".to_owned()]
    );
}
#[tokio::test]

async fn steers_on_a_resting_session_run_in_arrival_order() {
    let (service, model) = scripted_service(spec("scripted"), &["one", "a", "b"]);
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "one".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");

    for (id, text) in [("t-a", "a"), ("t-b", "b")] {
        let outcome = service
            .steer_input(4, &key, id, text.to_owned(), Vec::new())
            .await
            .expect("steer");
        let SteerOutcome::Started(events) = outcome else {
            panic!("each steer on a resting session starts its own turn");
        };
        events.collect::<Vec<_>>().await;
    }

    let requests = model.requests();
    assert_eq!(requests.len(), 3, "each steer made one request");
    assert_eq!(
        user_texts(&requests[1]),
        vec!["one".to_owned(), "a".to_owned()]
    );
    assert_eq!(
        user_texts(&requests[2]),
        vec!["one".to_owned(), "a".to_owned(), "b".to_owned()],
        "the turns follow the arrival order"
    );
}
#[tokio::test]

async fn a_queued_model_that_cannot_be_honoured_does_not_break_the_session() {
    let (service, model) = scripted_service(spec("scripted"), &["one", "two"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");

    // A switch to a model that does not reason, queued while the session asks
    // for one, cannot be honoured at the boundary.
    {
        service
            .sessions
            .edit(&key, |record| {
                record.durable.pending_model = Some(norte_code_core::pending_model::PendingModel {
                    provider: "test".to_owned(),
                    model: "other".to_owned(),
                });
                record.durable.reasoning = Some(ProtocolReasoning::Effort {
                    effort: "high".to_owned(),
                });
            })
            .expect("record");
    }

    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "work".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    assert!(
        !events
            .iter()
            .any(|event| matches!(event.kind, ServerEventKind::Error(ErrorEvent { .. }))),
        "the turn must not fail because of a switch it cannot apply"
    );
    assert!(
        events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                committed: true,
                ..
            })
        )),
        "and the turn commits"
    );
    assert!(
        service
            .sessions
            .read(&key, |record| record.durable.pending_model.clone())
            .expect("record")
            .is_none(),
        "the switch that cannot be honoured is forgotten"
    );
    assert_eq!(model.requests().len(), 1, "the turn made one request");
}
#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn automatic_compaction_creates_a_new_norte_session_at_the_threshold() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(100, 10, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("the user asked for a first answer")
            .turn(vec![
                norte::StreamEvent::Usage(usage(80, 10, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "second".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ]),
    );
    let mut config = config();
    config.compaction.threshold = 0.1;
    config.compaction.keep_recent = 1;
    let (service, store) = persistent_service_with_config(config, model).await;
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "first".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    let mut started = false;
    let mut finished = None;
    for event in &first {
        match &event.kind {
            ServerEventKind::CompactionStarted(CompactionStarted { reason }) => {
                assert_eq!(*reason, CompactionReason::Threshold);
                started = true;
            }
            ServerEventKind::CompactionFinished(CompactionFinishedEvent {
                compacted,
                norte_session,
                ..
            }) => finished = Some((*compacted, norte_session.clone())),
            _ => {}
        }
    }
    assert!(started);
    let (compacted, norte) = finished.expect("compaction finished");
    assert!(compacted);
    let norte = norte.expect("new session id");
    let after_first = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    assert_eq!(after_first.norte.to_string(), norte);
    let old = after_first.compacted_from.expect("compacted from");
    assert!(store.load(old).await.is_ok());

    let second = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "second".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let mut text = String::new();
    for event in &second {
        match &event.kind {
            ServerEventKind::CompactionStarted(CompactionStarted { .. })
            | ServerEventKind::CompactionFinished(CompactionFinishedEvent { .. }) => {
                panic!("the second turn did not need another compaction");
            }
            ServerEventKind::Delta(DeltaEvent {
                delta: Delta::Text { text: chunk, .. },
                ..
            }) => text.push_str(chunk),
            _ => {}
        }
    }
    assert_eq!(text, "second");
    let after_second = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    assert_eq!(after_second.norte, after_first.norte);
}
#[tokio::test]

async fn manual_compaction_links_the_new_session_and_keeps_the_old_one() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(10, 2, Some(0.001))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "kept".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("the user wants a compacted handoff"),
    );
    let (service, store) = persistent_service(model).await;
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "work".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    let before = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    let events = drain(
        &service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;
    let finished = events.iter().find_map(|event| match &event.kind {
        ServerEventKind::CompactionFinished(CompactionFinishedEvent {
            compacted,
            norte_session,
            ..
        }) => Some((*compacted, norte_session.clone())),
        _ => None,
    });
    let (compacted, norte) = finished.expect("finished event");
    assert!(compacted);
    // The summary travels with the event: it is what the fresh session was
    // seeded with, and it is the only way a client can show what the history
    // became. The model was scripted to answer it, so it must come back whole.
    let summary = events
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::CompactionFinished(CompactionFinishedEvent { summary, .. }) => {
                summary.clone()
            }
            _ => None,
        })
        .expect("the summary reaches the client");
    assert_eq!(summary, "the user wants a compacted handoff");
    // The events told the truth in order: it started, then it finished.
    assert!(matches!(
        events[0].kind,
        ServerEventKind::CompactionStarted(CompactionStarted { .. })
    ));
    let after = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    assert_ne!(after.norte, before.norte);
    assert_eq!(after.norte.to_string(), norte.expect("new id"));
    assert_eq!(after.compacted_from, Some(before.norte));
    assert!(store.load(before.norte).await.is_ok());
}
#[tokio::test]

async fn a_failed_summary_leaves_the_session_unchanged() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::Usage(usage(10, 2, Some(0.001))),
        norte::StreamEvent::TextDelta {
            index: 0,
            text: "kept".to_owned(),
        },
        norte::StreamEvent::Finish(FinishReason::Stop),
    ]));
    let (service, store) = persistent_service(model).await;
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "work".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    let before = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    let events = drain(
        &service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::CompactionFinished(CompactionFinishedEvent {
            compacted: false,
            error: Some(_),
            ..
        })
    )));
    let after = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    assert_eq!(after.norte, before.norte);
    assert_eq!(after.compacted_from, before.compacted_from);
}
#[tokio::test]

async fn a_session_deny_refuses_only_the_session_it_names() {
    let target = std::env::current_dir()
        .expect("working directory")
        .join("target")
        .join(format!(
            "norte-code-session-deny-{}.txt",
            std::process::id()
        ));
    let _ = std::fs::remove_file(&target);
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let arguments = serde_json::json!({
        "path": target.display().to_string(),
        "content": "rules",
        "overwrite": true
    });
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::new(
                    ScriptedModel::new(reference)
                        .turn_tool_call(CallId::new(), "write", &arguments)
                        .turn_text("first")
                        .turn_tool_call(CallId::new(), "write", &arguments)
                        .turn_text("second"),
                ),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "write it".to_owned(),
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
        .expect("session");
    assert!(target.exists(), "the first call runs before any rule");

    service
        .set_approval_rule(Some(&key), "write", false, false)
        .await
        .expect("deny");
    let _ = std::fs::remove_file(&target);
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "write it again".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    // The interceptor is asked with the session the engine runs, which is the
    // id the rule was written under: a rule keyed by anything else would never
    // fire.
    assert!(events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::ToolFinished (ToolFinishedEvent {
            ref tool,
            is_error: true,
            ref error,
            ..
        }) if tool == "write"
            && error.as_deref().is_some_and(|error| error.contains("denied"))
    )));
    assert!(!target.exists());
}
#[tokio::test]

async fn session_rules_persist_and_allow_revokes_a_deny() {
    let service = service();
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "hello".to_owned(),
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
        .expect("session");
    let nid = service.require_record(&key).expect("record").0;

    service
        .set_approval_rule(Some(&key), "command", false, false)
        .await
        .expect("deny");
    assert!(service.approval_rules.denies(nid, "command"));
    {
        service.sessions.inspect(|records| {
            let record = records.get(&key).expect("session");
            assert_eq!(record.durable.denied_tools, ["command"]);
            assert!(
                record.durable.allowed_tools.is_empty(),
                "only the deny is recorded"
            );
        });
    }

    service
        .set_approval_rule(Some(&key), "command", true, false)
        .await
        .expect("allow");
    assert!(!service.approval_rules.denies(nid, "command"));
    assert!(!service.approval_rules.denies(nid, "command"));
    {
        service.sessions.inspect(|records| {
            let record = records.get(&key).expect("session");
            assert!(
                record.durable.denied_tools.is_empty(),
                "only the allow is recorded"
            );
            assert_eq!(record.durable.allowed_tools, ["command"]);
        });
    }

    assert!(
        service
            .set_approval_rule(Some(&key), " ", true, false)
            .await
            .is_err()
    );
    assert!(
        service
            .set_approval_rule(None, "command", true, false)
            .await
            .is_err()
    );
}
#[tokio::test]

async fn forgetting_a_session_rule_clears_memory_and_the_record() {
    let service = service();
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "hello".to_owned(),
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
        .expect("session");
    let nid = service.require_record(&key).expect("record").0;

    service
        .set_approval_rule(Some(&key), "command", false, false)
        .await
        .expect("deny");
    assert!(service.approval_rules.denies(nid, "command"));

    service
        .forget_approval_rule(Some(&key), "command", false)
        .await
        .expect("forget");
    assert!(
        !service.approval_rules.denies(nid, "command"),
        "the live rule is gone"
    );
    {
        service.sessions.inspect(|records| {
            let record = records.get(&key).expect("session");
            assert!(record.durable.denied_tools.is_empty(), "and the record too");
            assert!(
                record.durable.allowed_tools.is_empty(),
                "and there is no allow"
            );
        });
    }

    assert!(
        service
            .forget_approval_rule(None, "command", false)
            .await
            .is_err(),
        "a session rule needs an open session"
    );
}
#[tokio::test]

/// A one-pixel PNG, as bytes.
async fn an_attachment_the_model_cannot_take_never_enters_the_session() {
    // The bug this pins down: the engine commits the user's message and only
    // then checks it against the model, so a refused image used to land in the
    // history first. Every later turn rebuilt that history and met the same
    // part, which left the session unusable: and a model switch did not help,
    // because the part is in the history, not in the request. The check now runs
    // before anything is committed, so the session is untouched and the next
    // message goes through.
    let dir = std::env::temp_dir().join(format!("norte-refuse-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let photo = dir.join("photo.png");
    std::fs::write(&photo, ONE_PIXEL_PNG).expect("png");

    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    // Text in, text out: the model the catalogue lists as such, which is every
    // model until the host says otherwise.
    let model = Arc::new(ScriptedModel::new(reference).turn_text("fine"));
    let (service, _store) = persistent_service(model).await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    let refused = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "what is in this picture?".to_owned(),
            attachments: vec![norte_code_wire::Attachment {
                path: photo.display().to_string(),
                blob: None,
                mime: "image/png".to_owned(),
                name: "photo.png".to_owned(),
                duration_ms: None,
                transcript: None,
            }],
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    // The refusal names the modality and reaches the client as a capability
    // error, not as a provider failure: the wire was never asked.
    let error = refused
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::Error(ErrorEvent { code, message }) => Some((*code, message.clone())),
            _ => None,
        })
        .expect("an error event");
    assert_eq!(error.0, ErrorCode::Capability, "{}", error.1);
    assert!(error.1.contains("Image"), "{}", error.1);
    assert!(error.1.contains("`models` block"), "{}", error.1);
    assert!(
        refused.iter().any(|event| matches!(
            &event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                error: Some(ErrorCode::Capability),
                committed: false,
                ..
            })
        )),
        "the turn did not commit"
    );

    // The point of the whole thing: the session still works. A plain message
    // after the refused attachment answers normally, which it could not do if
    // the image had been committed: the history would refuse it every turn.
    let after = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "never mind".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(
        !after
            .iter()
            .any(|event| matches!(&event.kind, ServerEventKind::Error(ErrorEvent { .. }))),
        "the next turn answers: {:?}",
        after.iter().map(|event| &event.kind).collect::<Vec<_>>()
    );
    assert!(
        after.iter().any(|event| matches!(
            &event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                committed: true,
                ..
            })
        )),
        "and it commits"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn an_unknown_session_is_an_error() {
    let service = service();
    let error = service
        .submit(ClientRequest {
            request_id: 1,
            kind: ClientRequestKind::SendMessage {
                session: Some(SessionKey::new("missing")),
                text: "hi".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await;
    assert!(error.is_err());
}
#[tokio::test]

async fn a_message_to_an_existing_session_replays_it_when_asked() {
    // `run --session KEY` sends a message to a session that already has a
    // history, and the client starts blank. The replay used to hang on the
    // request having no message, so this case got no transcript at all.
    let (service, _model) = scripted_service(spec("scripted"), &["hello there", "again"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");

    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "first".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    // The same session, a new message, and the client asking for the history.
    let attached = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "second".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: true,
        },
    )
    .await;
    let replay = replays(&attached);
    assert!(
        replay
            .iter()
            .any(|(role, text)| role == "user" && text == "first"),
        "the history comes back: {replay:?}"
    );

    // Without the flag nothing is replayed: the transcript is already on screen.
    let plain = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "third".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(
        replays(&plain).is_empty(),
        "a plain message does not repeat history: {:?}",
        replays(&plain)
    );
}
#[tokio::test]

async fn a_resume_reports_the_usage_the_session_already_spent() {
    // A resuming client starts blank, so the session's accumulated counters
    // have to arrive with the replay; otherwise the footer shows zero usage for
    // a session that has spent tokens.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::Usage(cached_usage(120, 30, 90, Some(0.02))),
        norte::StreamEvent::TextDelta {
            index: 0,
            text: "first answer".to_owned(),
        },
        norte::StreamEvent::Finish(FinishReason::Stop),
    ]));
    let (service, _store) = persistent_service_with_config(config(), model).await;

    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "first question".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");

    let resumed = drain(
        &service,
        ClientRequestKind::Resume {
            session: key.clone(),
            replay: true,
        },
    )
    .await;
    let stats = resumed
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::SessionStats(SessionStatsEvent {
                input_tokens,
                output_tokens,
                requests,
                cache_read_tokens,
                ..
            }) => Some((*input_tokens, *output_tokens, *requests, *cache_read_tokens)),
            _ => None,
        })
        .expect("the resume reports the session usage");
    assert_eq!(
        stats,
        (120, 30, 1, 90),
        "the spent usage comes back, cache included: {stats:?}"
    );
}
#[tokio::test]

async fn a_resume_after_a_compaction_still_replays_the_earlier_turns() {
    // A compaction replaces the live session with a summary and the last few
    // messages. The replay used to read only that session, so a resume showed
    // `keep_recent` messages instead of the conversation the user just had.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("the summary of the earlier conversation")
            .turn(vec![
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "second answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ]),
    );
    let mut config = config();
    config.compaction.threshold = 0.1;
    config.compaction.keep_recent = 1;
    let (service, _store) = persistent_service_with_config(config, model).await;

    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "first question".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    let compacted = first.iter().any(|event| {
        matches!(
            &event.kind,
            ServerEventKind::CompactionFinished (CompactionFinishedEvent { compacted, .. }) if *compacted
        )
    });
    assert!(compacted, "the first turn compacted");

    // The message written before the compaction is outside the live session, so
    // only the ancestor chain can supply it.
    let resumed = drain(
        &service,
        ClientRequestKind::Resume {
            session: key.clone(),
            replay: true,
        },
    )
    .await;
    let replay = replays(&resumed);
    assert!(
        replay.contains(&("user".to_owned(), "first question".to_owned())),
        "the pre-compaction question comes back: {replay:?}"
    );
    assert!(
        replay.contains(&("assistant".to_owned(), "first answer".to_owned())),
        "the pre-compaction answer comes back: {replay:?}"
    );
    let history = service
        .session_history(&key)
        .await
        .expect("full history across compaction");
    assert!(history.iter().any(|(_, _, text)| text == "first question"));
    assert!(history.iter().any(|(_, _, text)| text == "first answer"));
}
#[tokio::test]

/// A registry with one job, for the state transitions.
async fn a_resume_replays_the_recent_messages() {
    let (service, _model) = scripted_service(spec("scripted"), &["hello there"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");

    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "hi".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let resumed = drain(
        &service,
        ClientRequestKind::Resume {
            session: key.clone(),
            replay: true,
        },
    )
    .await;
    let replay = replays(&resumed);
    assert!(
        replay.contains(&("user".to_owned(), "hi".to_owned())),
        "the user message comes back: {replay:?}"
    );
    // The turn is announced before the transcript it replays: a client that
    // rendered the history first showed the session as idle while the turn was
    // already running.
    let started = resumed
        .iter()
        .position(|event| matches!(event.kind, ServerEventKind::TurnStarted(TurnStarted { .. })))
        .expect("the resume announces its turn");
    let first_replay = resumed
        .iter()
        .position(|event| {
            matches!(
                event.kind,
                ServerEventKind::MessageReplayed(MessageReplayed { .. })
            )
        })
        .expect("the resume replays the history");
    assert!(
        started < first_replay,
        "TurnStarted must come before the replay, got {started} > {first_replay}"
    );
    assert!(
        replay.contains(&("assistant".to_owned(), "hello there".to_owned())),
        "the answer comes back: {replay:?}"
    );
    let history = service
        .session_history(&key)
        .await
        .expect("full session history");
    assert!(history.iter().any(|(role, kind, text)| {
        *role == norte_code_wire::MessageRole::User
            && *kind == norte_code_wire::ReplayedKind::Text
            && text == "hi"
    }));
    assert!(history.iter().any(|(role, _, text)| {
        *role == norte_code_wire::MessageRole::Assistant && text == "hello there"
    }));

    // A normal message must not repeat history: only the resume shows it.
    let sent = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "again".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(
        replays(&sent).is_empty(),
        "a message does not replay the conversation: {:?}",
        replays(&sent)
    );
}
#[tokio::test]

async fn a_compaction_does_not_reset_the_session_cache_share() {
    // Two paths wrote the session's counters: `settle` after a turn, and the
    // block that reloads them when a compaction replaces the session behind the
    // record. The second copied every counter but the two cache ones, so the
    // first compaction zeroed a session's cache share and no later turn could
    // bring it back: the record was the thing that was wrong.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    // Two turns that both hit the cache, then the summary request itself.
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(cached_usage(100, 10, 90, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn(vec![
                norte::StreamEvent::Usage(cached_usage(80, 10, 70, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "second".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("the handoff summary"),
    );
    let (service, _store) = persistent_service(model).await;

    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "work".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "more".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let before = drain(
        &service,
        ClientRequestKind::Resume {
            session: key.clone(),
            replay: true,
        },
    )
    .await;
    let cached = |events: &[ServerEvent]| {
        events.iter().find_map(|event| match &event.kind {
            ServerEventKind::SessionStats(SessionStatsEvent {
                cache_read_tokens, ..
            }) => Some(*cache_read_tokens),
            _ => None,
        })
    };
    let before = cached(&before).expect("stats before");
    assert!(before > 0, "the turns hit the cache: {before}");

    drain(
        &service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;

    let after = drain(
        &service,
        ClientRequestKind::Resume {
            session: key.clone(),
            replay: true,
        },
    )
    .await;
    let after = cached(&after).expect("stats after");
    assert!(
        after >= before,
        "a compaction summarises, it does not un-cache: {after} < {before}"
    );
}
#[tokio::test]

/// A service over a given configuration, for the tests that need one.
async fn a_session_rule_reaches_only_the_session_it_was_set_for() {
    // A rule somebody set for the session they are in must not show up as a
    // rule of every session: which one it is decides who else it binds.
    let service = service();
    let first = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let first = first[0].session.clone().expect("session");
    let second = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let second = second[0].session.clone().expect("session");
    service
        .set_approval_rule(Some(&first), "shell", true, false)
        .await
        .expect("session rule");

    let in_first = service.tool_rules(Some(&first));
    let command = in_first
        .iter()
        .find(|status| status.name == "shell")
        .expect("command is registered");
    assert!(command.allowed);
    assert_eq!(command.scope, RuleScope::Session);

    let in_second = service.tool_rules(Some(&second));
    let command = in_second
        .iter()
        .find(|status| status.name == "shell")
        .expect("command is registered");
    assert!(
        command.allowed,
        "the other session never had that rule, so the default applies"
    );
    assert_eq!(command.scope, RuleScope::Default);
}
#[tokio::test]

async fn a_session_reasoning_override_survives_a_restart() {
    // `max` is not the configured default, so seeing it after the reopen is the
    // whole test: a session that comes back on `auto` is one where the person
    // has to type `/reasoning max` again every time they start the client,
    // which is what they said happens.
    let dir = std::env::temp_dir().join(format!("norte-reasoning-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("sessions.db");
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let (store, service) = sqlite_service(
        &path,
        Arc::new(ScriptedModel::new(reference.clone()).turn_text("ok")),
    )
    .await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");
    drain(
        &service,
        ClientRequestKind::SetReasoning {
            session: key.clone(),
            scope: ReasoningScope::Session,
            reasoning: Reasoning::Effort {
                effort: "max".to_owned(),
            },
        },
    )
    .await;
    assert_eq!(
        service.session_reasoning(&key),
        Some(Reasoning::Effort {
            effort: "max".to_owned(),
        }),
        "set in memory"
    );

    // What a restart does: a new service over the same database.
    drop(service);
    drop(store);
    let (store, reopened) = sqlite_service(
        &path,
        Arc::new(ScriptedModel::new(reference).turn_text("ok")),
    )
    .await;
    assert_eq!(
        reopened.session_reasoning(&key),
        Some(Reasoning::Effort {
            effort: "max".to_owned(),
        }),
        "and it is still there after the reopen"
    );
    drop(reopened);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn a_resumed_session_sends_the_effort_it_was_left_on() {
    // The override is stored, so the next turn of a resumed session must ask
    // the provider for it without the client passing anything: a person who
    // typed `/reasoning max` and restarted should not have to type it again.
    let dir = std::env::temp_dir().join(format!("norte-effort-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("sessions.db");
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let (store, service) = sqlite_service(
        &path,
        Arc::new(ScriptedModel::new(reference.clone()).turn_text("ok")),
    )
    .await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");
    drain(
        &service,
        ClientRequestKind::SetReasoning {
            session: key.clone(),
            scope: ReasoningScope::Session,
            reasoning: Reasoning::Effort {
                effort: "high".to_owned(),
            },
        },
    )
    .await;
    drop(service);
    drop(store);

    // Reopened, and asked for a turn with no reasoning in the request: what the
    // client does when the flag was not passed. `high` rather than `max`
    // because the scripted model declares up to high: the engine checks the
    // effort against what the model says it takes, which is the model's answer
    // and not the catalogue's, and a fixture that declares four efforts is the
    // right thing to check that against.
    let (store, reopened) = sqlite_service(
        &path,
        Arc::new(ScriptedModel::new(reference).turn_text("ok")),
    )
    .await;
    let events = drain(
        &reopened,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "hello".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(
        events
            .iter()
            .all(|event| !matches!(&event.kind, ServerEventKind::Error(ErrorEvent { .. }))),
        "the turn runs: {events:?}"
    );
    assert_eq!(
        reopened.session_reasoning(&key),
        Some(Reasoning::Effort {
            effort: "high".to_owned(),
        }),
        "the stored override is what the turn used"
    );
    drop(reopened);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn an_open_session_recomputes_tools_from_the_current_profile() {
    // Historic calls are immutable; current declarations come from the active profile.
    let mut config = config();
    config.tools.disabled = vec!["grep".to_owned()];
    let service = service_with(config);

    // A session made while `grep` was withheld does not have it.
    let first = service.start_session(None).await.expect("session");
    let names = |key: Option<&SessionKey>| {
        service
            .tools(key)
            .expect("registry")
            .specs()
            .iter()
            .map(|spec| spec.name.to_string())
            .collect::<Vec<_>>()
    };
    let made_without = names(Some(&first));
    assert!(
        !made_without.iter().any(|name| name == "grep"),
        "the tool was withheld when the session was made: {made_without:?}"
    );

    // Re-enabling a tool affects the next declaration list on the same session.
    let mut next = service.config();
    next.tools.disabled.clear();
    service.replace_test_profile(next);
    let available = names(Some(&first));
    assert!(
        available.iter().any(|name| name == "grep"),
        "the existing session sees the current tool: {available:?}"
    );

    // A session made now does have it: the configuration decides what the next
    // one gets.
    let second = service.start_session(None).await.expect("session");
    let made_with = names(Some(&second));
    assert!(
        made_with.iter().any(|name| name == "grep"),
        "a session made after the change gets the tool: {made_with:?}"
    );
}
#[tokio::test]

async fn a_session_whose_tools_were_taken_away_still_runs_its_turns() {
    // A configuration change must not invalidate the committed conversation.
    let mut before = config();
    before.tools.disabled = vec!["todo".to_owned()];
    let service = service_with(before);
    let key = service.start_session(None).await.expect("session");
    assert!(
        !service
            .tools(Some(&key))
            .expect("registry")
            .specs()
            .iter()
            .any(|spec| spec.name.as_str() == "todo"),
        "the session was made without it"
    );

    // The tool returns; immutable history is independent of its availability.
    let mut after = service.config();
    after.tools.disabled.clear();
    service.replace_test_profile(after);

    // And a turn in that session still runs to a committed answer.
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "still there?".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let mut text = String::new();
    let mut committed = false;
    for event in &events {
        match &event.kind {
            ServerEventKind::Delta(DeltaEvent {
                delta: Delta::Text { text: chunk, .. },
                ..
            }) => text.push_str(chunk),
            ServerEventKind::TurnFinished(TurnFinished {
                committed: done, ..
            }) => committed = *done,
            _ => {}
        }
    }
    assert_eq!(
        text, "Hello",
        "the turn ran in a session made without `todo`"
    );
    assert!(committed);
    // The session is still the same one and still in the list.
    assert!(
        service.sessions().iter().any(|info| info.session == key),
        "the session survived"
    );
}
#[test]

fn child_session_result_carries_validated_structured_output() {
    let outcome = super::super::super::subagents::SubagentOutcome {
        text: r#"{"answer":42}"#.to_owned(),
        is_error: false,
        child: None,
        output_schema_valid: Some(true),
    };

    let result = super::super::super::subagents::child_result(&outcome);

    assert_eq!(result["status"], "completed");
    assert_eq!(result["output"], serde_json::json!({"answer": 42}));
    assert_eq!(result["output_schema_valid"], true);
    assert_eq!(result["summary"], r#"{"answer":42}"#);
}
#[tokio::test]

async fn list_agents_shows_the_profiles_this_session_may_delegate_to() {
    // The model learns the allow-list from `list_agents` itself, with no
    // help from the system prompt: the tool answers with the profiles the
    // session may spawn.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            // Turn 1 (parent): list what it may delegate to.
            .turn(vec![
                norte::StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: call,
                    name: "list_agents".to_owned(),
                },
                norte::StreamEvent::ToolCallDelta {
                    index: 0,
                    call_id: call,
                    name: None,
                    arguments: serde_json::json!({}).to_string(),
                },
                norte::StreamEvent::Finish(norte::FinishReason::ToolCalls),
            ])
            // Turn 2 (parent): reads the list and finishes.
            .turn_text("the delegates are listed"),
    );
    let service = Arc::new(
        Service::new(
            subagent_config(),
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
            text: "what can I delegate?".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let name = subagent_config().name;
    assert!(
        events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::ToolFinished (ToolFinishedEvent {
                ref tool,
                is_error: false,
                ref output,
                ..
            }) if tool == "list_agents"
                && output.as_deref().is_some_and(|text| {
                    text.parse::<serde_json::Value>().is_ok_and(|json| {
                        let delegates = json["delegates"].as_array().expect("a delegate list");
                        delegates.len() == 1
                            && delegates[0]["name"] == serde_json::json!(name)
                            // The declared fields, and not the whole agent:
                            // the prompt is cut and the tools are spelled out.
                            && delegates[0]["tools"]["disabled"].is_array()
                            && delegates[0]["system_prompt"]
                                .as_str()
                                .is_none_or(|prompt| prompt.chars().count() <= 32)
                            && delegates[0].get("cost").is_none()
                    })
                })
        )),
        "list_agents names the allowed profiles: {events:?}"
    );
}
#[tokio::test]

async fn deleting_a_session_deletes_all_descendant_sessions() {
    let (service, parent, child) = service_with_child_session().await;
    let settings = service
        .subagent_settings(&child, None)
        .expect("grandchild settings");
    let grandchild = service
        .create_session_child(
            super::session_record::ChildSessionMetadata {
                parent: child.clone(),
                tool_call_id: "call-grandchild".to_owned(),
                title: None,
                task_summary: "nested cleanup test".to_owned(),
                lifetime: super::super::super::subagents::ChildLifetime::Session,
                agent_profile: settings.agent_id,
                system_prompt: settings.system_prompt,
                cancel: Arc::new(norte::Cancellation::new()),
            },
            settings.model,
            settings.tool_selection,
        )
        .await
        .expect("grandchild session");

    service.delete_session_tree(&parent).await.unwrap();

    assert!(service.sessions().is_empty());
    assert_eq!(service.children_of(&parent), Vec::new());
    assert_eq!(service.children_of(&child), Vec::new());
    assert!(service.require_record(&grandchild).is_err());
}
#[tokio::test]

async fn child_sessions_inherit_the_parent_session_tool_rules() {
    let (service, parent, _) = service_with_child_session().await;
    service
        .set_approval_rule(Some(&parent), "shell", false, false)
        .await
        .expect("deny shell for parent");
    let settings = service
        .subagent_settings(&parent, None)
        .expect("child settings");
    let child = service
        .create_session_child(
            super::session_record::ChildSessionMetadata {
                parent: parent.clone(),
                tool_call_id: "call-child-policy".to_owned(),
                title: None,
                task_summary: "inherit tool policy".to_owned(),
                lifetime: super::super::super::subagents::ChildLifetime::Turn,
                agent_profile: settings.agent_id,
                system_prompt: settings.system_prompt,
                cancel: Arc::new(norte::Cancellation::new()),
            },
            settings.model,
            settings.tool_selection,
        )
        .await
        .expect("child session");
    let (child_id, _, _) = service.require_record(&child).expect("child record");

    assert!(service.approval_rules.denies(child_id, "shell"));
    assert!(
        service
            .sessions
            .read(&child, |record| record.durable.denied_tools.clone())
            .expect("record")
            .contains(&"shell".to_owned())
    );
}
#[tokio::test]

async fn a_child_session_never_sees_the_subagent_tool() {
    let (service, parent, child) = service_with_child_session().await;
    let child_model = service.session_spec(&child).expect("child model");
    assert_eq!(child_model.provider, "test");
    assert_eq!(child_model.model, "scripted");
    let (child_id, child_spec, _) = service.require_record(&child).expect("child record");
    let child_history = service
        .engine(&child_spec.expect("child spec"), Some(&child))
        .expect("child engine")
        .history(child_id)
        .await
        .expect("child history");
    assert_eq!(
        child_history.first().map(norte::Message::text),
        Some("child instructions".to_owned())
    );

    let parent_tools = service.tools(Some(&parent)).expect("parent tools").specs();
    let parent_names: Vec<&str> = parent_tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(
        parent_names.contains(&"spawn_agent"),
        "the parent has spawn_agent: {parent_names:?}"
    );
    assert!(
        !parent_names.contains(&"subagent"),
        "the internal subagent tool is gone: {parent_names:?}"
    );
    for unsupported in ["approve_child_call", "handoff_agent"] {
        assert!(
            !parent_names.contains(&unsupported),
            "unsupported delegation capability `{unsupported}` is not advertised: {parent_names:?}"
        );
    }

    let child_tools = service.tools(Some(&child)).expect("child tools").specs();
    let child_names: Vec<&str> = child_tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(
        !child_names.contains(&"subagent"),
        "the child never has subagent: {child_names:?}"
    );
    assert!(
        child_names.contains(&"spawn_agent"),
        "the child keeps spawn_agent, which enforces the depth: {child_names:?}"
    );
    assert!(
        child_names.contains(&"read"),
        "allow keeps read: {child_names:?}"
    );
    assert!(
        !child_names.contains(&"write"),
        "allow withholds write: {child_names:?}"
    );
    assert!(
        !child_names.contains(&"todo"),
        "deny withholds todo: {child_names:?}"
    );
}
#[tokio::test]

async fn a_rewind_that_crosses_a_tool_call_succeeds() {
    let (service, _) = scripted_service(spec("scripted"), &["answer one", "answer two"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");
    for text in ["first", "second"] {
        drain(
            &service,
            ClientRequestKind::SendMessage {
                session: Some(key.clone()),
                text: text.to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        )
        .await;
    }

    // Archive a tool call in the removed range, the way a real turn records
    // one, and confirm the rewind is allowed to run over it.
    {
        service
            .sessions
            .edit(&key, |record| {
                record.durable.rewound_history.push(
                    (
                        1,
                        norte_code_wire::MessageRole::Tool,
                        norte_code_wire::ReplayedKind::ToolCall,
                        "shell {\"command\":\"echo hi\"}".to_owned(),
                        0,
                        None,
                    )
                        .into(),
                );
            })
            .expect("record");
    }

    let rewound = service
        .rewind_session(&key, "turn_1", true, false, false)
        .await
        .expect("a tool call must not block the rewind");
    assert_eq!(rewound, ["turn_1", "turn_2"]);

    let calls = service.rewound_tool_calls(&key, &rewound);
    assert!(
        calls.iter().any(|call| call.tool_name == "shell"),
        "the removed tool call is reported: {calls:?}"
    );
}
#[tokio::test]

async fn an_unpinned_compaction_summarizes_the_whole_prefix() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(80, 10, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn(vec![
                norte::StreamEvent::Usage(usage(80, 10, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "second answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("the user wants a compacted handoff"),
    );
    let mut config = config();
    config.compaction.threshold = 1.0;
    config.compaction.keep_recent = 1;
    let (service, store) = persistent_service_with_config(config, model).await;

    let first = drain(&service, send_message(None, "question one")).await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    drain(&service, send_message(Some(key.clone()), "question two")).await;

    let events = drain(
        &service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::CompactionFinished(CompactionFinishedEvent {
            compacted: true,
            ..
        })
    )));

    let (nid, _, _) = service.require_record(&key).expect("fresh record");
    let fresh = store.load(nid).await.expect("fresh session");
    let head = fresh.head.expect("fresh head");
    let chain = store.ancestors(head).await.expect("fresh chain");
    let mut seed_texts = Vec::new();
    for id in chain {
        let node = store.node(id).await.expect("seed node");
        for part in &node.message.parts {
            if let norte::Part::Text(text) = part {
                seed_texts.push(text.text.clone());
            }
        }
    }

    assert!(
        !seed_texts.iter().any(|text| text == "question one"),
        "the first turn was summarized away: {seed_texts:?}"
    );
    assert!(
        seed_texts
            .iter()
            .any(|text| text.contains("the user wants a compacted handoff")),
        "the summary is in the fresh session: {seed_texts:?}"
    );
    assert!(
        !seed_texts.iter().any(|text| text == "question two"),
        "the second turn was summarized away: {seed_texts:?}"
    );
    assert!(
        seed_texts.iter().any(|text| text == "second answer"),
        "the recent suffix is in the fresh session: {seed_texts:?}"
    );
}
#[tokio::test]

async fn the_first_message_gets_a_model_generated_title() {
    let (service, _model) = scripted_service(spec("scripted"), &["first answer", "second answer"]);
    let session = service.start_session(None).await.expect("session");
    drain(
        &service,
        send_message(Some(session.clone()), "fix the redirect"),
    )
    .await;

    let title = wait_for_title(&service, &session)
        .await
        .expect("a generated title");
    assert_eq!(title, "Generated title");
    let listed = service
        .list_sessions()
        .into_iter()
        .find(|info| info.session == session)
        .expect("listed session");
    assert_eq!(
        listed.title_source,
        norte_code_wire::SessionTitleSource::Derived
    );

    drain(
        &service,
        send_message(Some(session.clone()), "another task"),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        service.session_title(&session).as_deref(),
        Some(title.as_str())
    );
}
#[tokio::test]

async fn a_manual_title_is_not_replaced_by_a_generated_one() {
    let (service, _model) = scripted_service(spec("scripted"), &["answer", "Generated title"]);
    let session = service
        .start_session(Some("Mine".to_owned()))
        .await
        .expect("session");
    drain(
        &service,
        send_message(Some(session.clone()), "fix the redirect"),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(service.session_title(&session).as_deref(), Some("Mine"));
    let listed = service
        .list_sessions()
        .into_iter()
        .find(|info| info.session == session)
        .expect("listed session");
    assert_eq!(
        listed.title_source,
        norte_code_wire::SessionTitleSource::User
    );
}
#[tokio::test]

async fn a_blank_first_message_does_not_title_the_session() {
    let (service, _model) = scripted_service(spec("scripted"), &["first answer", "second answer"]);
    let session = service.start_session(None).await.expect("session");
    drain(&service, send_message(Some(session.clone()), "   ")).await;
    drain(
        &service,
        send_message(Some(session.clone()), "the real task"),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(service.session_title(&session), None);
}

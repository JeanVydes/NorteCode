use super::super::*;

#[tokio::test]
#[cfg(unix)]

async fn cancelling_a_turn_stops_a_running_command() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::ToolCallStart {
            index: 0,
            call_id: call,
            name: "command".to_owned(),
        },
        norte::StreamEvent::ToolCallDelta {
            index: 0,
            call_id: call,
            name: None,
            arguments: serde_json::json!({
                "command": {"kind": "program", "program": "sleep", "args": ["30"]}
            })
            .to_string(),
        },
        norte::StreamEvent::Finish(norte::FinishReason::ToolCalls),
    ]));
    let config = config();
    let (service, _store) = persistent_service_with_config(config, model).await;
    let mut events = service
        .submit(ClientRequest {
            request_id: 7,
            kind: ClientRequestKind::SendMessage {
                session: None,
                text: "run it".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await
        .expect("turn");

    let mut key = None;
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = events.next().await {
            if let Some(session) = event.session {
                key = Some(session);
            }
            if matches!(
                event.kind,
                ServerEventKind::ToolStarted(ToolStartedEvent { .. })
            ) {
                break;
            }
        }
    })
    .await
    .expect("the command starts");

    let key = key.expect("session");
    let _ = service
        .submit(ClientRequest {
            request_id: 0,
            kind: ClientRequestKind::CancelTurn { session: key },
        })
        .await
        .expect("cancel");

    let rest = tokio::time::timeout(Duration::from_secs(5), events.collect::<Vec<_>>())
        .await
        .expect("the cancelled turn settles");
    assert!(
        rest.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished { .. })
        )),
        "a cancelled command must let the turn finish"
    );
}
#[tokio::test]

async fn cancelling_a_turn_before_its_first_token_stops_it() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let started = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let model = Arc::new(StallingModel {
        inner: Arc::new(ScriptedModel::new(reference)),
        started: Arc::clone(&started),
        dropped: Arc::clone(&dropped),
    });
    let (service, _store) = persistent_service_with_config(config(), model).await;
    let mut events = service
        .submit(ClientRequest {
            request_id: 7,
            kind: ClientRequestKind::SendMessage {
                session: None,
                text: "go".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await
        .expect("turn");

    let mut key = None;
    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(event) = events.next().await {
            if let Some(session) = event.session {
                key = Some(session);
            }
            if matches!(event.kind, ServerEventKind::TurnStarted(TurnStarted { .. })) {
                break;
            }
        }
    })
    .await
    .expect("the turn starts");
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("the provider request is in flight");

    let key = key.expect("session");
    let _ = service
        .submit(ClientRequest {
            request_id: 0,
            kind: ClientRequestKind::CancelTurn { session: key },
        })
        .await
        .expect("cancel");
    let rest = tokio::time::timeout(Duration::from_secs(2), events.collect::<Vec<_>>())
        .await
        .expect("the cancelled turn settles");

    assert!(
        rest.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                cancelled: true,
                committed: false,
                ..
            })
        )),
        "the turn ends cancelled: {rest:?}"
    );
    assert!(
        dropped.load(std::sync::atomic::Ordering::SeqCst),
        "the provider request future was dropped"
    );
}
#[tokio::test]

async fn cancelling_immediately_after_a_message_stops_the_turn() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let started = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let model = Arc::new(StallingModel {
        inner: Arc::new(ScriptedModel::new(reference)),
        started,
        dropped,
    });
    let (service, _store) = persistent_service_with_config(config(), model).await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");

    let events = service
        .submit(ClientRequest {
            request_id: 8,
            kind: ClientRequestKind::SendMessage {
                session: Some(key.clone()),
                text: "go".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await
        .expect("turn");
    let _ = service
        .submit(ClientRequest {
            request_id: 0,
            kind: ClientRequestKind::CancelTurn {
                session: key.clone(),
            },
        })
        .await
        .expect("cancel");
    let rest = tokio::time::timeout(Duration::from_secs(2), events.collect::<Vec<_>>())
        .await
        .expect("the cancelled turn settles");

    assert!(
        rest.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished { .. })
        )),
        "the turn ends cancelled: {rest:?}"
    );
    let (nid, spec, _) = service.require_record(&key).expect("record");
    let spec = spec.expect("spec");
    let history = service
        .engine(&spec, Some(&key))
        .expect("engine")
        .history(nid)
        .await
        .expect("history");
    assert!(
        history
            .iter()
            .any(|message| message.role == Role::User && message.text() == "go"),
        "the message is saved for the next turn"
    );
}
#[tokio::test]

async fn a_turn_an_interceptor_stopped_is_reported_as_stopped() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("never"));
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service")
        .with_interceptor(Arc::new(Stopper {
            reason: "the host said no".to_owned(),
        })),
    );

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

    let stopped = events.iter().find_map(|event| match &event.kind {
        ServerEventKind::TurnFinished(terminal) => terminal.policy_stop.clone(),
        _ => None,
    });
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.kind,
                ServerEventKind::TurnFinished(_) | ServerEventKind::TurnStopped(_)
            ))
            .count(),
        1
    );
    assert_eq!(
        stopped.as_deref(),
        Some("the host said no"),
        "the client hears why the turn ended"
    );
    assert!(
        events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                cancelled: false,
                committed: false,
                ..
            })
        )),
        "and the turn ends with nothing committed"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.kind, ServerEventKind::Error(ErrorEvent { .. }))),
        "a deliberate stop is not a failure"
    );
    assert_eq!(model.request_count(), 0, "the turn made no request");
    // The turn is over and nothing is streaming it: a session left `Streaming`
    // here would refuse every later `/model` with a queued switch that no
    // boundary could apply.
    let finished = events.iter().find_map(|event| match &event.kind {
        ServerEventKind::TurnFinished(TurnFinished { phase, .. }) => Some(*phase),
        _ => None,
    });
    assert_eq!(finished, Some(norte_code_wire::Phase::Idle));
}
#[tokio::test]

async fn a_stop_after_the_input_is_appended_leaves_the_session_idle() {
    // The stop here lands after `append_turn`, so the engine has already
    // committed `Streaming` and hands the turn back as an `Ok` outcome: not an
    // error. A host that only settled the failure path left this one streaming,
    // and every `/model` after it queued behind a boundary that never came.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("never"));
    // `with_interceptor` builds the service, so the store is made here and
    // handed to both the interceptor's service and the assertions.
    let store = Arc::new(SqliteStore::in_memory().await.expect("store"));
    let service = Arc::new(
        Service::with_directory(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            store.clone(),
            store.clone(),
            store.clone(),
            "system",
        )
        .await
        .expect("service")
        .with_interceptor(Arc::new(StopAtConsult::nth(1, "the host said no"))),
    );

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
        .expect("session");
    assert_eq!(
        events.iter().find_map(|event| match &event.kind {
            ServerEventKind::TurnFinished(TurnFinished { phase, .. }) => Some(*phase),
            _ => None,
        }),
        Some(norte_code_wire::Phase::Idle),
        "{events:#?}"
    );
    let (nid, _, _) = service.require_record(&key).expect("record");
    assert_eq!(
        store.load(nid).await.expect("session").phase,
        crate::runtime::Phase::Idle,
        "the store, not just the reported phase, must be idle"
    );

    // The boundary is usable: the switch applies now instead of queueing.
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
}

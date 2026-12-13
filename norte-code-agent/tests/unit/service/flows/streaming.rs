use super::super::*;

#[tokio::test]

async fn concurrent_messages_on_one_session_are_serialized() {
    let (service, _model) = scripted_service(spec("scripted"), &["first answer", "second answer"]);
    let session = service.start_session(None).await.expect("session");
    let first = service.submit(ClientRequest {
        request_id: 1,
        kind: ClientRequestKind::SendMessage {
            session: Some(session.clone()),
            text: "first".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    });
    let second = service.submit(ClientRequest {
        request_id: 2,
        kind: ClientRequestKind::SendMessage {
            session: Some(session.clone()),
            text: "second".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    });
    let (first, second) = tokio::join!(first, second);
    let first = first.expect("first turn").collect::<Vec<_>>().await;
    let second = second.expect("second turn").collect::<Vec<_>>().await;

    for events in [first, second] {
        assert!(
            events.iter().any(|event| matches!(
                event.kind,
                ServerEventKind::TurnFinished(TurnFinished {
                    committed: true,
                    ..
                })
            )),
            "each concurrent request should commit: {events:?}"
        );
        assert!(
            !events.iter().any(|event| matches!(
                event.kind,
                ServerEventKind::Error(ErrorEvent {
                    code: ErrorCode::Conflict,
                    ..
                })
            )),
            "serialized turns must not report a conflict: {events:?}"
        );
    }
}
#[tokio::test]

async fn a_turn_streams_text_and_commits() {
    let service = service();
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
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

    let mut text = String::new();
    let mut requests = 0;
    let mut committed = false;
    for event in &events {
        assert_eq!(event.request_id, 7);
        assert!(event.session.is_some());
        match &event.kind {
            ServerEventKind::Delta(DeltaEvent {
                delta: Delta::Text { text: chunk, .. },
                ..
            }) => text.push_str(chunk),
            ServerEventKind::RequestReconstructed(RequestReconstructed { .. }) => requests += 1,
            ServerEventKind::TurnFinished(TurnFinished {
                committed: done, ..
            }) => committed = *done,
            _ => {}
        }
    }
    assert_eq!(text, "Hello");
    assert_eq!(requests, 1);
    assert!(committed);
    assert!(matches!(
        events.first().map(|event| &event.kind),
        Some(ServerEventKind::TurnStarted(TurnStarted { .. }))
    ));
    let started = events
        .iter()
        .position(|event| matches!(event.kind, ServerEventKind::TurnStarted(TurnStarted { .. })))
        .expect("the prepared turn starts");
    let first_delta = events
        .iter()
        .position(|event| matches!(event.kind, ServerEventKind::Delta(DeltaEvent { .. })))
        .expect("the turn streams");
    assert!(started < first_delta, "the turn starts before its answer");
}
#[tokio::test]

/// A model that answers with one text turn, for the tests that care about the
/// session's state rather than about the answer.
async fn a_session_left_streaming_by_a_kill_is_settled_when_it_reopens() {
    // A process that dies mid-turn leaves `Phase::Streaming` in the store, and
    // no process is streaming a session it just loaded. The repair commits the
    // phase back to idle; it used to carry the session's own head, which a
    // commit with no nodes rejects, so the write failed and the session stayed
    // streamable-forever: the store, not just the directory row, was the thing
    // `/model` read.
    let (service, store) = persistent_service_with_config(config(), scripted_model()).await;
    let created = drain(
        &service,
        ClientRequestKind::CreateSession {
            title: Some("killed".to_owned()),
        },
    )
    .await;
    let key = created[0].session.clone().expect("session");
    let (nid, _, _) = service.require_record(&key).expect("record");

    // The head the repair must preserve, and a store left mid-stream. The
    // session already exists (creating it committed once), so the write carries
    // the version it holds.
    let current = store.load(nid).await.expect("session");
    let node = crate::runtime::Node::message(Message::user("committed"), current.head);
    let head = node.id;
    store
        .commit(crate::runtime::Commit {
            session_id: nid,
            expected_version: Some(current.version),
            nodes: vec![node],
            head: Some(head),
            phase: crate::runtime::Phase::Running,
            turn: 1,
            metadata: None,
        })
        .await
        .expect("park the session mid-stream");

    // A fresh service over the same store is what a relaunch looks like.
    let reopened = Service::with_directory(
        config(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory {
            model: scripted_model(),
        }),
        store.clone(),
        store.clone(),
        store.clone(),
        "system",
    )
    .await
    .expect("reopen");

    let session = store.load(nid).await.expect("session");
    assert_eq!(
        session.phase,
        crate::runtime::Phase::Idle,
        "reopening must settle a session no process is streaming"
    );
    assert_eq!(
        session.head,
        Some(head),
        "settling the phase must not drop the conversation"
    );
    let (_, _, phase) = reopened.require_record(&key).expect("record");
    assert_eq!(phase, norte_code_wire::Phase::Idle);
}
#[tokio::test]

async fn two_sessions_run_turns_concurrently() {
    struct FreshFactory {
        reference: ModelRef,
    }

    impl ModelFactory for FreshFactory {
        fn build(
            &self,
            _spec: &ModelSpec,
            _capabilities: &GenerationCapabilities,
        ) -> Result<Arc<dyn Model>, ServiceError> {
            Ok(
                Arc::new(ScriptedModel::new(self.reference.clone()).turn_text("ok"))
                    as Arc<dyn Model>,
            )
        }
    }

    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(FreshFactory { reference }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );

    let mut keys = Vec::new();
    for title in ["a", "b"] {
        let events = drain(
            &service,
            ClientRequestKind::CreateSession {
                title: Some(title.to_owned()),
            },
        )
        .await;
        keys.push(events[0].session.clone().expect("session"));
    }

    let first = service
        .submit(ClientRequest {
            request_id: 1,
            kind: ClientRequestKind::SendMessage {
                session: Some(keys[0].clone()),
                text: "one".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await
        .expect("first turn");
    let second = service
        .submit(ClientRequest {
            request_id: 2,
            kind: ClientRequestKind::SendMessage {
                session: Some(keys[1].clone()),
                text: "two".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await
        .expect("second turn");

    let (first, second) = tokio::join!(first.collect::<Vec<_>>(), second.collect::<Vec<_>>());
    for events in [first, second] {
        assert!(events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                committed: true,
                ..
            })
        )));
    }
}
#[tokio::test]

async fn history_preserves_turn_boundaries_in_storage() {
    let (service, _model) = scripted_service(spec("scripted"), &[]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");
    let (nid, _, _) = service.require_record(&key).expect("record");

    let first_state = service.store.load(nid).await.expect("first state");
    let first = crate::runtime::Node::message(Message::user("first turn"), first_state.head);
    service
        .store
        .commit(crate::runtime::Commit {
            session_id: nid,
            expected_version: Some(first_state.version),
            nodes: vec![first.clone()],
            head: Some(first.id),
            phase: crate::runtime::Phase::Idle,
            turn: first_state.turn,
            metadata: None,
        })
        .await
        .expect("commit first turn");
    service
        .begin_terminal_turn(&key, 1, None)
        .await
        .expect("intent");
    service
        .save_terminal_boundary(&key, 1, norte_code_wire::Phase::Idle)
        .await
        .expect("persist first boundary");

    let second_state = service.store.load(nid).await.expect("second state");
    let second =
        crate::runtime::Node::message(Message::assistant("second turn"), second_state.head);
    service
        .store
        .commit(crate::runtime::Commit {
            session_id: nid,
            expected_version: Some(second_state.version),
            nodes: vec![second.clone()],
            head: Some(second.id),
            phase: crate::runtime::Phase::Idle,
            turn: second_state.turn,
            metadata: None,
        })
        .await
        .expect("commit second turn");
    service
        .begin_terminal_turn(&key, 2, None)
        .await
        .expect("intent");
    service
        .save_terminal_boundary(&key, 2, norte_code_wire::Phase::Idle)
        .await
        .expect("persist second boundary");

    let history = service
        .session_history_with_turns(&key)
        .await
        .expect("turn-tagged history");
    assert!(
        history
            .iter()
            .any(|(turn, _, _, text, _, _)| { *turn == Some(1) && text == "first turn" })
    );
    assert!(
        history
            .iter()
            .any(|(turn, _, _, text, _, _)| { *turn == Some(2) && text == "second turn" })
    );

    let stored = service
        .directory
        .sessions()
        .await
        .expect("read persisted sessions")
        .into_iter()
        .find(|stored| stored.key == key.to_string())
        .expect("stored session");
    let boundaries = stored.stats.expect("persisted stats").turn_boundaries;
    assert_eq!(boundaries.len(), 2);
}

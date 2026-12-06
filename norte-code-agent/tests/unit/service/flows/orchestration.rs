use super::super::*;

// One scenario end to end: park, crash, reopen, refuse. The length is the
// scenario, and the `replay` field every `SendMessage` carries is what tipped it
// past the limit.
#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn a_write_that_started_before_a_crash_is_not_repeated() {
    let directory = std::env::temp_dir().join(format!(
        "norte-code-effect-restart-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&directory).expect("directory");
    let path = directory.join("sessions.db");
    // A marker beside the database it belongs to, and not in the tree: a build
    // artefact left by a test is one the next one has to clean up by hand.
    let target = directory.join(format!(
        "norte-code-effect-{}-{}.txt",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let _ = std::fs::remove_file(&target);
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(
                call,
                "write",
                &serde_json::json!({
                    "path": target.display().to_string(),
                    "content": "should not appear",
                    "overwrite": true
                }),
            )
            .turn_text("done"),
    );

    // The previous process reached the write and died in it: the journal holds
    // the intent and no finish, which is exactly the state a replay must refuse.
    // The call never ran here, so the file the assertion below looks for does
    // not exist yet.
    let (store, first) = sqlite_service(&path, Arc::clone(&model)).await;
    let created = drain(&first, ClientRequestKind::CreateSession { title: None }).await;
    let session = created[0].session.clone().expect("session");
    let norte = store
        .sessions()
        .await
        .expect("stored sessions")
        .first()
        .expect("one session")
        .norte;
    store
        .effect_started(norte, call, "write", "crashed-process")
        .await
        .expect("intent");
    assert!(
        !target.exists(),
        "the crashed process is not run by this test"
    );
    drop(first);
    drop(store);

    let (store, second) = sqlite_service(&path, model).await;
    let approved = drain(
        &second,
        ClientRequestKind::SendMessage {
            session: Some(session),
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
    assert!(approved.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::ToolFinished (ToolFinishedEvent {
            ref tool,
            is_error: true,
            ..
        }) if tool == "write"
    )));
    assert!(
        !target.exists(),
        "a write that may have run before the crash must not run again"
    );
    assert!(
        store
            .unfinished_effects()
            .await
            .expect("journal")
            .is_empty(),
        "the refusal is recorded as a finished effect"
    );
    drop(second);
    drop(store);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn restored_interactive_calls_settle_before_accepting_a_new_message() {
    for (tool, arguments) in [
        ("ask_user", serde_json::json!({"question": "Continue?"})),
        (
            "plan",
            serde_json::json!({"action": "propose", "content": "A saved plan"}),
        ),
    ] {
        let directory =
            std::env::temp_dir().join(format!("norte-retired-tool-{}", uuid::Uuid::new_v4()));
        let path = directory.join("sessions.db");
        let reference = ModelRef::new(
            ProviderId::new("test").expect("provider"),
            ModelId::new("scripted").expect("model"),
        );
        let model = Arc::new(ScriptedModel::new(reference).turn_text("recovered"));
        let (store, service) = sqlite_service(&path, Arc::clone(&model)).await;
        let key = service.start_session(None).await.expect("session");
        let (nid, _, _) = service.require_record(&key).expect("record");
        let session = store.load(nid).await.expect("engine session");
        let call = CallId::new();
        let node = crate::runtime::Node::message(
            Message::new(
                Role::Assistant,
                vec![norte::Part::ToolCall(norte::ToolCallPart {
                    call_id: call,
                    name: ToolName::new(tool).expect("tool name"),
                    arguments,
                    continuity: None,
                })],
            ),
            session.head,
        );
        store
            .commit(crate::runtime::Commit {
                session_id: nid,
                expected_version: Some(session.version),
                head: Some(node.id),
                nodes: vec![node],
                phase: crate::runtime::Phase::AwaitingTool,
                turn: session.turn,
                metadata: None,
            })
            .await
            .expect("parked tool commit");
        let mut entry = store
            .sessions()
            .await
            .expect("directory entries")
            .pop()
            .expect("entry");
        entry.model.clear();
        entry.provider.clear();
        entry.phase = norte_code_wire::Phase::AwaitingTool;
        let mut stats: super::session_stats::StoredStats =
            serde_json::from_value(entry.stats).expect("stats");
        stats.pending_model = Some("scripted".to_owned());
        stats.pending_provider = Some("test".to_owned());
        entry.stats = serde_json::to_value(stats).expect("stats");
        store
            .save_session(&entry)
            .await
            .expect("save parked session");
        drop(service);
        drop(store);

        let (store, service) = sqlite_service(&path, Arc::clone(&model)).await;
        let (_, spec, phase) = service.require_record(&key).expect("restored record");
        assert_eq!(phase, norte_code_wire::Phase::Idle);
        assert_eq!(spec.expect("queued model applied").model, "scripted");
        let session = store.load(nid).await.expect("engine session");
        assert_eq!(session.phase, crate::runtime::Phase::Idle);
        let history = store.history(session.head).await.expect("history");
        assert!(history.last().expect("settlement").parts.iter().any(|part| matches!(
            part, norte::Part::ToolResult(result) if result.call_id == call && result.is_error
        )));
        let events = drain(
            &service,
            ClientRequestKind::SendMessage {
                session: Some(key),
                text: "continue".to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        )
        .await;
        assert!(events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished {
                committed: true,
                ..
            })
        )));
        drop(service);
        drop(store);
        let _ = std::fs::remove_dir_all(directory);
    }
}

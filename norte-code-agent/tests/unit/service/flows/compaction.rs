use super::super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn eager_compaction_restarts_a_tool_turn_at_a_safe_point() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(600, 10, None)),
                norte::StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: call,
                    name: "todo".to_owned(),
                },
                norte::StreamEvent::ToolCallDelta {
                    index: 0,
                    call_id: call,
                    name: None,
                    arguments: serde_json::json!({"todos": []}).to_string(),
                },
                norte::StreamEvent::Finish(FinishReason::ToolCalls),
            ])
            .turn_text("summary of the earlier conversation")
            .turn_text("done"),
    );
    let mut config = config();
    config.compaction.threshold = 0.5;
    config.compaction.trigger = CompactionWhen::Eager;
    config.compaction.keep_recent = 1;
    let (service, store) = persistent_service_with_config(config, model).await;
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
    let mut started = 0;
    let mut finished = None;
    let mut text = String::new();
    let mut turn_finished = None;
    for event in &events {
        match &event.kind {
            ServerEventKind::CompactionStarted(CompactionStarted { reason }) => {
                assert_eq!(*reason, CompactionReason::Threshold);
                started += 1;
            }
            ServerEventKind::CompactionFinished(CompactionFinishedEvent {
                compacted,
                norte_session,
                ..
            }) => finished = Some((*compacted, norte_session.clone())),
            ServerEventKind::Delta(DeltaEvent {
                delta: Delta::Text { text: chunk, .. },
                ..
            }) => text.push_str(chunk),
            ServerEventKind::TurnFinished(TurnFinished {
                phase, committed, ..
            }) => turn_finished = Some((*phase, *committed)),
            _ => {}
        }
    }
    assert_eq!(started, 1, "{events:#?}");
    let (compacted, norte) = finished.expect("compaction finished");
    assert!(compacted);
    assert_eq!(text, "done");
    assert_eq!(turn_finished, Some((norte_code_wire::Phase::Idle, true)));
    let norte = norte.expect("new session id");
    let stored = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    assert_eq!(stored.norte.to_string(), norte);
    let old = stored.compacted_from.expect("compacted from");
    assert!(store.load(old).await.is_ok());
    let replay = service
        .session_history_with_turns(&key)
        .await
        .expect("eager history");
    let owner = service.public_turn_id(&key, 1).expect("originating turn");
    for marker in ["work", "done"] {
        let originals = replay
            .iter()
            .filter(|row| row.3 == marker)
            .collect::<Vec<_>>();
        assert_eq!(originals.len(), 1, "{marker}");
        assert_eq!(
            originals[0]
                .0
                .and_then(|turn| service.public_turn_id(&key, turn))
                .as_ref(),
            Some(&owner)
        );
    }
}
#[tokio::test]

async fn a_failed_eager_summary_stops_at_the_safe_point() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::Usage(usage(600, 10, None)),
        norte::StreamEvent::ToolCallStart {
            index: 0,
            call_id: call,
            name: "todo".to_owned(),
        },
        norte::StreamEvent::ToolCallDelta {
            index: 0,
            call_id: call,
            name: None,
            arguments: serde_json::json!({"todos": []}).to_string(),
        },
        norte::StreamEvent::Finish(FinishReason::ToolCalls),
    ]));
    let mut config = config();
    config.compaction.threshold = 0.5;
    config.compaction.trigger = CompactionWhen::Eager;
    config.compaction.keep_recent = 1;
    let (service, store) = persistent_service_with_config(config, model).await;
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
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::CompactionFinished(CompactionFinishedEvent {
            compacted: false,
            error: Some(_),
            ..
        })
    )));
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::TurnFinished(TurnFinished {
            committed: false,
            ..
        })
    )));
    let stored = store
        .sessions()
        .await
        .expect("sessions")
        .into_iter()
        .find(|session| session.key == key.as_str())
        .expect("stored session");
    assert_eq!(stored.compacted_from, None);
    assert!(store.load(stored.norte).await.is_ok());
}
#[test]

fn a_recent_suffix_never_orphans_tool_results() {
    let call = CallId::new();
    let assistant = Message::new(
        Role::Assistant,
        vec![norte::Part::ToolCall(norte::ToolCallPart {
            call_id: call,
            name: ToolName::new("read").expect("tool name"),
            arguments: serde_json::json!({}),
            continuity: None,
        })],
    );
    let tool = Message::tool(vec![norte::ToolResultPart::text(call, "ok")]);
    let messages = vec![
        Message::system("system"),
        Message::user("go"),
        assistant,
        tool,
    ];
    assert_eq!(recent_start(&messages, 1, |m| m.role), 2);
}
#[tokio::test]

async fn two_tools_in_one_answer_produce_one_request_summary() {
    // The line the client prints under an answer is a request summary, not a
    // tool summary: this pins the count to the requests the model was actually
    // asked, which the engine reports once per request. Two tool calls in one
    // answer are one request followed by one more that carries their results --
    // so two lines, and never one per call.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let first = CallId::new();
    let second = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            // One answer that asks for two reads at once, which is what makes
            // this the case worth pinning: the engine reports the request once.
            .turn(vec![
                norte::StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: first,
                    name: "read".to_owned(),
                },
                norte::StreamEvent::ToolCallDelta {
                    index: 0,
                    call_id: first,
                    name: None,
                    arguments: serde_json::json!({ "path": "uno.txt" }).to_string(),
                },
                norte::StreamEvent::ToolCallStart {
                    index: 1,
                    call_id: second,
                    name: "read".to_owned(),
                },
                norte::StreamEvent::ToolCallDelta {
                    index: 1,
                    call_id: second,
                    name: None,
                    arguments: serde_json::json!({ "path": "dos.txt" }).to_string(),
                },
                norte::StreamEvent::Finish(FinishReason::ToolCalls),
            ])
            .turn_text("done"),
    );
    let (service, _store) = persistent_service(model).await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "lee los dos archivos".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let requests: Vec<u64> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RequestReconstructed(RequestReconstructed {
                index, tools, ..
            }) => Some((*index, tools.len())),
            _ => None,
        })
        .map(|(index, _)| index)
        .collect();
    let calls = events
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                ServerEventKind::ToolStarted(ToolStartedEvent { .. })
            )
        })
        .count();
    assert_eq!(calls, 2, "the model asked for two reads and both ran");
    assert_eq!(
        requests.len(),
        2,
        "one summary per request, not per call: {requests:?}"
    );
    // And they are numbered, so a client can tell them apart and count them.
    assert_eq!(requests, vec![1, 2]);
}
#[tokio::test]

async fn the_request_summary_follows_the_answer_it_describes() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("the answer"));
    let (service, _store) = persistent_service(model).await;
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

    let last_text = events
        .iter()
        .rposition(|event| {
            matches!(
                &event.kind,
                ServerEventKind::Delta (DeltaEvent {
                    delta: Delta::Text { text, .. },
                    ..
                }) if !text.is_empty()
            )
        })
        .expect("the answer streams");
    let summary = events
        .iter()
        .position(|event| {
            matches!(
                event.kind,
                ServerEventKind::RequestReconstructed(RequestReconstructed { .. })
            )
        })
        .expect("the request is summarised");
    assert!(
        last_text < summary,
        "the summary belongs under the answer, not above it: text {last_text}, summary {summary}"
    );
}
#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn a_pinned_turn_stays_verbatim_through_compaction() {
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
                    text: "pinned answer".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn(vec![
                norte::StreamEvent::Usage(usage(80, 10, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "recent answer".to_owned(),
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
    drain(
        &service,
        ClientRequestKind::ContextPin {
            session: key.clone(),
            turn_ids: vec!["turn_1".to_owned()],
            pinned: true,
        },
    )
    .await;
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
        seed_texts.iter().any(|text| text == "question one"),
        "the pinned user message is in the fresh session: {seed_texts:?}"
    );
    assert!(
        seed_texts.iter().any(|text| text == "pinned answer"),
        "the pinned assistant message is in the fresh session: {seed_texts:?}"
    );
    assert!(
        seed_texts
            .iter()
            .any(|text| text.contains("the user wants a compacted handoff")),
        "the summary is in the fresh session: {seed_texts:?}"
    );
    assert!(
        seed_texts.iter().any(|text| text == "recent answer"),
        "the recent suffix is in the fresh session: {seed_texts:?}"
    );
    assert!(
        !seed_texts.iter().any(|text| text == "question two"),
        "the unpinned turn was summarized away: {seed_texts:?}"
    );
}

#[test]
fn legacy_checklist_restore_requires_a_successful_matching_model_tool_result() {
    use crate::service::turn::history::restored_todos;
    let id = CallId::new();
    let request = |name: &str, todos| {
        Message::new(
            Role::Assistant,
            vec![norte::Part::ToolCall(norte::ToolCallPart {
                call_id: id,
                name: ToolName::new(name).expect("valid tool"),
                arguments: serde_json::json!({"todos":todos}),
                continuity: None,
            })],
        )
    };
    let result = |is_error| {
        let mut r = norte::ToolResultPart::text(id, "result");
        r.is_error = is_error;
        Message::tool(vec![r])
    };
    let original = serde_json::json!([{"content":"first","status":"pending"}]);
    let empty = serde_json::json!([]);
    let mut history = vec![
        request("todo", original),
        result(false),
        request("todo", empty.clone()),
        result(true),
    ];
    assert_eq!(restored_todos(&history).unwrap()[0].content, "first");
    history.extend([
        request("read", empty.clone()),
        result(false),
        request("todo", empty.clone()),
    ]);
    assert_eq!(restored_todos(&history).unwrap()[0].content, "first");
    history.extend([Message::user("different round"), result(false)]);
    assert_eq!(restored_todos(&history).unwrap()[0].content, "first");
    history.extend([request("todo", empty), result(false)]);
    assert_eq!(restored_todos(&history), Some(Vec::new()));
}

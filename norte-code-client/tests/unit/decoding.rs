use super::*;

#[test]

fn decodes_a_standard_payload() {
    let mut frame = frame(
        FrameType::Standard(StandardFrameType::TokenDelta),
        "session-1",
        serde_json::json!({"delta": "canonical", "index": 2, "channel": "text"}),
    );
    frame.turn_id = raep_types::TurnId::new("opaque-client-id").ok();
    norte_code_wire::set_runtime_turn(&mut frame.ext, 7);
    let event = server_event_from_frame(&frame)
        .expect("standard token delta")
        .expect("standard token delta event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::Delta(norte_code_wire::DeltaEvent {
            turn: Some(7),
            delta: norte_code_wire::Delta::Text { index: 2, ref text }
        }) if text == "canonical"
    ));
}
#[test]

fn decodes_history_pages_with_flat_or_raep_content() {
    let payloads = [
        serde_json::json!({
            "items": [{
                "role": "assistant",
                "kind": "assistant",
                "content": "flat history content",
                "turn_id": "turn_1",
                "timestamp": 10
            }],
            "has_more": false
        }),
        serde_json::json!({
            "items": [{
                "id": "0",
                "kind": "assistant",
                "content": {
                    "role": "assistant",
                    "content": "RAEP history content"
                },
                "timestamp": 10
            }],
            "next": null
        }),
    ];

    for (payload, expected) in payloads
        .into_iter()
        .zip(["flat history content", "RAEP history content"])
    {
        let frame = frame(
            FrameType::Standard(StandardFrameType::HistoryPage),
            "session-1",
            payload,
        );
        let event = server_event_from_frame(&frame)
            .expect("history page")
            .expect("history page event");
        assert!(matches!(
            event.kind,
            norte_code_wire::ServerEventKind::HistoryPage(ref page)
                if page.items.len() == 1 && page.items[0].content == expected
        ));
    }
}
#[test]

fn decodes_history_origin_as_provenance() {
    let payload = serde_json::json!({
        "items": [{
            "role": "user",
            "kind": "user",
            "content": "a screenshot",
            "timestamp": 10,
            "origin": {"plugin_id": "browser", "call_id": "call_1"}
        }],
        "has_more": false
    });
    let frame = frame(
        FrameType::Standard(StandardFrameType::HistoryPage),
        "session-1",
        payload,
    );
    let event = server_event_from_frame(&frame)
        .expect("history page")
        .expect("history page event");

    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::HistoryPage(ref page)
            if page.items.len() == 1
                && page.items[0].provenance
                    == Some(serde_json::json!({"plugin_id": "browser", "call_id": "call_1"}))
    ));
}
#[test]

fn rejects_an_unsupported_wire_version() {
    let mut frame = frame(
        FrameType::Standard(StandardFrameType::TokenDelta),
        "",
        serde_json::json!({"delta": "hi", "index": 0}),
    );
    frame.version = "2.0".to_owned();
    let error = server_event_from_frame(&frame).expect_err("unsupported version");
    assert!(error.to_string().contains("wire version"), "{error}");
}
#[test]

fn keeps_an_accepted_turn_and_a_steer_report_apart() {
    let payload = serde_json::to_value(norte_code_wire::UserInputAccepted {
        turn_id: "turn_1".to_owned(),
        content: vec![norte_code_wire::AcceptedContentPart {
            kind: norte_code_wire::Modality::Text,
            text: Some("hello".to_owned()),
            source: None,
            mime_type: None,
            alt: None,
            detail: None,
            name: None,
            pages: None,
            duration_ms: None,
            transcript: None,
        }],
        ..Default::default()
    })
    .expect("accepted payload");
    let kind = FrameType::Standard(StandardFrameType::UserInputAccepted);

    let mut accepted = frame(kind.clone(), "session-1", payload.clone());
    accepted.turn_id = raep_types::TurnId::new("turn_1").ok();
    let event = server_event_from_frame(&accepted)
        .expect("accepted frame")
        .expect("accepted event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::InputAccepted(ref accepted) if accepted.turn_id == "turn_1" && !accepted.queued
    ));

    // The host reports applied steering on the same frame type, with the
    // steered message id in the payload and no turn id on the envelope.
    let mut steered = frame(kind, "session-1", payload);
    steered.turn_id = None;
    let event = server_event_from_frame(&steered)
        .expect("steer frame")
        .expect("steer event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::SteerApplied(ref steered)
            if steered.ids == ["turn_1".to_owned()] && steered.messages == ["hello".to_owned()]
    ));
}
#[test]

fn decodes_a_standard_tool_start() {
    let mut frame = frame(
        FrameType::Standard(StandardFrameType::ToolCallStarted),
        "session-1",
        serde_json::json!({
            "tool_call_id": "call-1",
            "tool_name": "shell",
            "arguments": {"command": "ls"}
        }),
    );
    frame.turn_id = raep_types::TurnId::new("3").ok();
    let event = server_event_from_frame(&frame)
        .expect("standard tool start")
        .expect("standard tool start event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::ToolStarted(ref started)
            if started.turn.is_none() && started.call_id == "call-1" && started.tool == "shell"
    ));
}
#[test]

fn decodes_the_legacy_model_changed_extension() {
    let frame = frame(
        FrameType::Extension("norte_code.model_changed".to_owned()),
        "session-1",
        serde_json::json!({ "from_agent": {"id": ""}, "to_agent": {"id": "tokenlab", "version": "MiniCPM-V-4.7-35B-A3B"} }),
    );
    let event = server_event_from_frame(&frame)
        .expect("legacy model changed event")
        .expect("legacy model changed event payload");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::ModelChanged(ref changed)
            if changed.provider == "tokenlab" && changed.model == "MiniCPM-V-4.7-35B-A3B"
    ));
}
#[test]

fn decodes_the_legacy_model_queued_extension() {
    let frame = frame(
        FrameType::Extension("norte_code.model_queued".to_owned()),
        "session-1",
        serde_json::json!({ "from_agent": {"id": ""}, "to_agent": {"id": "tokenlab", "version": "Qwen3.8-27B"} }),
    );
    let event = server_event_from_frame(&frame)
        .expect("legacy model queued event")
        .expect("legacy model queued event payload");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::ModelQueued(ref changed)
            if changed.provider == "tokenlab" && changed.model == "Qwen3.8-27B"
    ));
}
#[test]

fn ignores_retired_question_frames_in_replay() {
    let frame = frame(
        FrameType::Extension("norte_code.question_asked".to_owned()),
        "session-1",
        serde_json::json!({"question":"q-1"}),
    );
    assert!(
        server_event_from_frame(&frame)
            .expect("retired extension")
            .is_none()
    );
}
#[test]

fn decodes_canonical_service_data_without_the_compatibility_extension() {
    let frame = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({
            "event": "service_data",
            "kind": "tool_list",
            "data": [{
                "name": "read",
                "allowed": true,
                "scope": "default"
            }]
        }),
    );
    let event = server_event_from_frame(&frame)
        .expect("canonical service event")
        .expect("canonical service event event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::ToolList(ref listed)
            if listed.tools[0].name == "read"
    ));
}
#[test]

fn decodes_canonical_session_stats_and_jobs() {
    let stats = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({
            "event": "session_stats",
            "input_tokens": 10,
            "output_tokens": 4,
            "cache_read_tokens": 2,
            "cache_write_tokens": 1,
            "cost_usd": 0.25,
            "requests": 2,
            "context_used": 14,
            "context_window": 100
        }),
    );
    let event = server_event_from_frame(&stats)
        .expect("canonical stats")
        .expect("canonical stats event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::SessionStats(ref stats)
            if stats.context_used == 14 && stats.context_window == Some(100)
    ));

    let jobs = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({
            "event": "job_list",
            "jobs": []
        }),
    );
    let event = server_event_from_frame(&jobs)
        .expect("canonical jobs")
        .expect("canonical jobs event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::JobList(ref listed) if listed.jobs.is_empty()
    ));
}
#[test]

fn decodes_canonical_attachment_state() {
    let frame = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({
            "event": "attachment_state",
            "mode": "observer",
            "revoked": true
        }),
    );
    let event = server_event_from_frame(&frame)
        .expect("canonical attachment state")
        .expect("canonical attachment state event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::AttachmentState(ref snapshot)
            if snapshot.mode == raep_types::AttachMode::Observer && snapshot.revoked
    ));
}

#[test]
fn decodes_canonical_session_phase_changed() {
    let frame = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({
            "event": "session_phase_changed",
            "turn": 7,
            "phase": "running"
        }),
    );
    let event = server_event_from_frame(&frame)
        .expect("canonical session phase")
        .expect("canonical session phase event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::SessionPhaseChanged(ref changed)
            if changed.turn == Some(7) && changed.phase == norte_code_wire::Phase::Running
    ));
}
#[test]

fn reads_a_standard_frame_by_its_wire_type() {
    // The envelope spells the frame kind `type`; a reader that looks for
    // `kind` treats every standard frame as an unknown canonical one and
    // drops it, which is how an answer streamed into nothing while the
    // usage footer still arrived.
    let mut buffer = Vec::from(
        "event: TOKEN_DELTA\ndata: {\"version\":\"1.0\",\"session_id\":\"s\",\"timestamp\":1,\"type\":\"TOKEN_DELTA\",\"payload\":{\"channel\":\"text\",\"delta\":\"hi\",\"index\":0}}\n\n"
            .as_bytes(),
    );
    let events = take_sse_events(&mut buffer);
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0].event.kind,
        norte_code_wire::ServerEventKind::Delta(norte_code_wire::DeltaEvent {
            delta: norte_code_wire::Delta::Text { ref text, .. },
            ..
        }) if text == "hi"
    ));
}
#[test]
fn keeps_a_multibyte_character_split_across_chunks() {
    let text = "data: {\"session_id\":\"s\",\"payload\":{\"event\":\"session_created\",\"title\":\"café\"}}\n\n";
    let bytes = text.as_bytes();
    let split = text.find('é').expect("accented character") + 1;
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&bytes[..split]);
    assert!(
        drain_sse_buffer(&mut buffer).is_empty(),
        "a partial block must wait for the rest"
    );
    buffer.extend_from_slice(&bytes[split..]);
    let drained = drain_sse_buffer(&mut buffer);
    assert_eq!(drained.len(), 1);
    assert!(matches!(
        drained[0].0.as_ref().unwrap().kind,
        norte_code_wire::ServerEventKind::SessionCreated(ref created) if created.title.as_deref() == Some("café")
    ));
}
#[test]

fn decodes_bare_retry_extension_payloads() {
    let scheduled = frame(
        FrameType::Extension("norte_code.retry_scheduled".to_owned()),
        "session-1",
        serde_json::json!({
            "turn_id": 4,
            "attempt": 2,
            "delay_ms": 1500,
            "reason": "Rate limit exceeded"
        }),
    );
    let event = server_event_from_frame(&scheduled)
        .expect("retry scheduled")
        .expect("retry scheduled event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::RetryScheduled(ref retry)
            if retry.turn == 4 && retry.attempt == 2 && retry.delay_ms == 1500 && retry.reason == "Rate limit exceeded"
    ));

    let started = frame(
        FrameType::Extension("norte_code.retry_started".to_owned()),
        "session-1",
        serde_json::json!({
            "turn_id": 4,
            "attempt": 2
        }),
    );
    let event = server_event_from_frame(&started)
        .expect("retry started")
        .expect("retry started event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::RetryStarted(ref retry)
            if retry.turn == 4 && retry.attempt == 2
    ));
}
#[test]

fn surfaces_unsupported_bare_extension_as_protocol_error() {
    let unknown = frame(
        FrameType::Extension("norte_code.unknown_thing".to_owned()),
        "session-1",
        serde_json::json!({ "foo": "bar" }),
    );
    let event = server_event_from_frame(&unknown)
        .expect("protocol error event")
        .expect("protocol error event value");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::Error(ref error)
            if error.code == norte_code_wire::ErrorCode::Internal
                && error.message.contains("unsupported RAEP extension event")
    ));
}
#[test]

fn retired_panel_frames_are_skipped_but_historical_tool_transcripts_survive() {
    for (tag, payload) in [
        (
            "norte_code",
            serde_json::json!({"event":"session_todos","todos":[]}),
        ),
        (
            "norte_code",
            serde_json::json!({"event":"agent_catalog","kind":"plans","entries":[]}),
        ),
        ("norte_code.session_todos", serde_json::json!({"todos": []})),
        (
            "norte_code.plan_list",
            serde_json::json!({"event":"plan_list","plans":[]}),
        ),
        (
            "norte_code.plan_list",
            serde_json::json!({"event":"agent_catalog","kind":"plans","entries":[]}),
        ),
    ] {
        let retired = frame(FrameType::Extension(tag.to_owned()), "session-1", payload);
        assert!(server_event_from_frame(&retired).unwrap().is_none());
    }

    for name in ["todo", "plan"] {
        for (kind, role, expected) in [
            (
                "tool_call",
                "assistant",
                norte_code_wire::ReplayedKind::ToolCall,
            ),
            (
                "tool_result",
                "tool",
                norte_code_wire::ReplayedKind::ToolResult,
            ),
        ] {
            let text = format!("{name}: original {kind}");
            let saved = frame(
                FrameType::Extension("norte_code.history_message".to_owned()),
                "session-1",
                serde_json::json!({"event":"history_message","index":3,"role":role,"kind":kind,"text":text,"call_id":"original-id"}),
            );
            let event = server_event_from_frame(&saved).unwrap().unwrap();
            let norte_code_wire::ServerEventKind::MessageReplayed(message) = event.kind else {
                panic!("expected a generic transcript message")
            };
            assert_eq!(message.kind, expected);
            assert_eq!(message.text, text);
            assert_eq!(message.call_id.as_deref(), Some("original-id"));
        }
    }
}
#[test]

fn a_truncated_attachment_requests_history_recovery() {
    #[derive(serde::Serialize)]
    struct Replay {
        truncated: bool,
    }
    #[derive(serde::Serialize)]
    struct Attached {
        replay: Replay,
    }
    let mut frame = Envelope::new(
        FrameType::Standard(StandardFrameType::SessionAttached),
        serde_json::to_value(Attached {
            replay: Replay { truncated: true },
        })
        .expect("payload"),
        0,
    );
    frame.session_id = "session-1".to_owned();
    frame.seq = Some(5);
    let mut buffer = format!(
        "data: {}\n\n",
        serde_json::to_string(&frame).expect("frame")
    )
    .into_bytes();
    let events = take_sse_events(&mut buffer);
    assert!(matches!(
        events.first().map(|event| &event.event.kind),
        Some(norte_code_wire::ServerEventKind::Error(error))
            if error.code == norte_code_wire::ErrorCode::ReplayUnavailable
    ));
}

#[test]
fn every_turn_state_the_host_sends_is_understood() {
    // The canonical enum is what the host writes; a variant missing here is a
    // frame the client refuses with "unknown variant" while the turn goes on.
    let phase = |state: &str| {
        frame(
            FrameType::Extension("norte_code.turn_state_changed".to_owned()),
            "session-1",
            serde_json::json!({
                "event": "turn_state_changed",
                "turn": 3,
                "state": { "state": state },
            }),
        )
    };
    for (state, expected) in [
        ("queued", norte_code_wire::TurnPhaseName::Queued),
        ("started", norte_code_wire::TurnPhaseName::Started),
        (
            "calling_provider",
            norte_code_wire::TurnPhaseName::CallingProvider,
        ),
        ("reasoning", norte_code_wire::TurnPhaseName::Reasoning),
        ("responding", norte_code_wire::TurnPhaseName::Responding),
        (
            "preparing_tool",
            norte_code_wire::TurnPhaseName::PreparingTool,
        ),
        (
            "executing_tool",
            norte_code_wire::TurnPhaseName::ExecutingTool,
        ),
        (
            "awaiting_approval",
            norte_code_wire::TurnPhaseName::AwaitingApproval,
        ),
        ("compacting", norte_code_wire::TurnPhaseName::Compacting),
        ("retrying", norte_code_wire::TurnPhaseName::Retrying),
    ] {
        let event = server_event_from_frame(&phase(state))
            .unwrap_or_else(|error| panic!("{state} is refused: {error}"))
            .expect("an event");
        assert!(
            matches!(
                event.kind,
                norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase { phase, .. })
                    if phase == expected
            ),
            "{state} decodes as {expected:?}"
        );
    }
}

#[test]
fn a_canonical_turn_state_row_decodes_as_the_host_writes_it() {
    // The host nests the state under its own field; a client that reads the
    // row as the bare enum refuses every phase frame with "unknown variant".
    let frame = frame(
        FrameType::Extension("norte_code.turn_state_changed".to_owned()),
        "session-1",
        serde_json::json!({
            "event": "turn_state_changed",
            "turn": 3,
            "state": { "state": "reasoning" },
        }),
    );
    let event = server_event_from_frame(&frame)
        .expect("the host's own shape decodes")
        .expect("an event");
    assert!(matches!(
        event.kind,
        norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
            turn: Some(3),
            phase: norte_code_wire::TurnPhaseName::Reasoning,
        })
    ));
}

#[test]
fn unhandled_and_malformed_payloads_have_different_replay_contracts() {
    let mut input = concat!(
        "data: {\"seq\":3,\"payload\":{\"event\":\"output_part_started\",\"turn\":1,\"part_id\":\"p1\",\"index\":0,\"modality\":\"image\",\"streamed\":true}}\n\n",
        "data: {\"seq\":4,\"payload\":{\"event\":\"session_stats\",\"input_tokens\":\"invalid\"}}\n\n",
        "data: {\"seq\":5,\"payload\":{\"event\":\"session_deleted\"}}\n\n",
    ).as_bytes().to_vec();
    let events = take_sse_events(&mut input);
    assert_eq!(events.len(), 2);
    assert!(
        matches!(&events[0].event.kind, norte_code_wire::ServerEventKind::Error(e) if e.code == norte_code_wire::ErrorCode::Internal)
    );
    assert_eq!(
        events[0].seq,
        Some(3),
        "an unsupported but recognized event does not wedge replay"
    );
    assert!(
        matches!(&events[1].event.kind, norte_code_wire::ServerEventKind::Error(e) if e.code == norte_code_wire::ErrorCode::ReplayUnavailable)
    );
    assert_eq!(
        events[1].seq, None,
        "a malformed payload cannot advance replay"
    );
}

#[test]
fn stopped_turns_keep_numeric_execution_identity_without_guessing_legacy_ids() {
    for (id, expected) in [("17", None), ("turn_17", None), ("client-request-a", None)] {
        let mut stop = frame(
            FrameType::Standard(StandardFrameType::TurnStateChanged),
            "s",
            serde_json::json!({"state":"CANCELLED", "stop_reason":"cancelled"}),
        );
        stop.turn_id = raep_types::TurnId::new(id).ok();
        let event = server_event_from_frame(&stop)
            .expect("standard stop")
            .expect("event");
        assert!(
            matches!(event.kind, norte_code_wire::ServerEventKind::TurnStopped(stopped) if stopped.turn == expected)
        );
    }
    let mut policy = frame(
        FrameType::Standard(StandardFrameType::TurnStateChanged),
        "s",
        serde_json::json!({"state":"CANCELLED","stop_reason":"cancelled"}),
    );
    norte_code_wire::FrameExtension::set_policy_stop(&mut policy.ext, "review needed");
    assert!(
        matches!(server_event_from_frame(&policy).expect("decode").expect("event").kind,
        norte_code_wire::ServerEventKind::TurnStopped(stopped) if stopped.reason == "review needed")
    );
    let stopped = frame(
        FrameType::Extension("norte_code.turn_state_changed".to_owned()),
        "s",
        serde_json::json!({"event":"turn_state_changed","turn":21,"state":{"state":"stopped","reason":"cancelled"}}),
    );
    let event = server_event_from_frame(&stopped)
        .expect("canonical stop")
        .expect("event");
    assert!(
        matches!(event.kind, norte_code_wire::ServerEventKind::TurnStopped(stopped) if stopped.turn == Some(21))
    );
}

#[test]
fn strict_private_command_body_decodes_after_the_canonical_tag_is_consumed() {
    let payload = serde_json::json!({"event":"plugin_command_completed","command":"task-show","message":"found",
        "presentation":{"view":{"title":"future","content":[{"kind":"future"}]}}});
    let mut reply = frame(FrameType::Extension("norte_code".into()), "s", payload);
    assert!(
        matches!(server_event_from_frame(&reply).expect("known event").expect("private result").kind,
        norte_code_wire::ServerEventKind::PluginCommandCompleted(result) if result.command == "task-show" &&
        result.presentation.as_ref().is_some_and(|p| p.view.is_none()))
    );
    reply.payload["unrecognized_body_field"] = serde_json::json!(true);
    assert!(server_event_from_frame(&reply).is_err());
}

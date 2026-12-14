use norte_code_wire::ServerEventKind;
use norte_code_wire::events::*;

use super::*;
fn standard_event_payload(event: &ServerEventKind) -> Option<Value> {
    super::standard_event_payload(event, |ordinal| Some(format!("test-alias:{ordinal}")))
}
fn canonical_event_payload(event: &ServerEventKind) -> Value {
    super::canonical_event_payload(event, |ordinal| Some(format!("test-alias:{ordinal}")))
}

#[test]
fn tool_output_uses_canonical_job_payload_and_preserves_wire_event() {
    let payload = canonical_event_payload(&ServerEventKind::ToolOutput(ToolOutputEvent {
        turn: 3,
        call_id: "call-1".to_owned(),
        tool: "shell".to_owned(),
        stream: norte_code_wire::OutputStream::Stdout,
        text: "hello".to_owned(),
        last: true,
    }));

    assert_eq!(payload["event"], "job_progress_delta");
    assert_eq!(payload["turn"], 3);
    assert_eq!(payload["call_id"], "call-1");
    assert_eq!(payload["stream"], "stdout");
    assert_eq!(payload["last"], true);
}

#[test]
fn a_plugin_tool_call_reports_its_origin() {
    let standard = standard_event_payload(&ServerEventKind::ToolStarted(ToolStartedEvent {
        turn: 4,
        call_id: "call-2".to_owned(),
        tool: "catalog_search".to_owned(),
        arguments: None,
        source: None,
        origin: Some(norte_code_wire::payload::PluginToolOrigin {
            plugin: "catalog".to_owned(),
        }),
    }))
    .expect("standard tool start");
    assert_eq!(standard["executor"], "plugin");
    assert_eq!(standard["origin"]["plugin"], "catalog");

    let canonical = canonical_event_payload(&ServerEventKind::ToolStarted(ToolStartedEvent {
        turn: 4,
        call_id: "call-2".to_owned(),
        tool: "catalog_search".to_owned(),
        arguments: None,
        source: None,
        origin: Some(norte_code_wire::payload::PluginToolOrigin {
            plugin: "catalog".to_owned(),
        }),
    }));
    assert_eq!(canonical["event"], "tool_call_started");
    assert_eq!(canonical["origin"]["plugin"], "catalog");
}

#[test]
fn session_forked_uses_the_raep_turn_and_source_fields() {
    let payload = canonical_event_payload(&ServerEventKind::SessionForked(SessionForkedEvent {
        from: norte_code_wire::SessionKey::new("source"),
        from_turn_id: Some("turn_4".to_owned()),
        title: Some("branch".to_owned()),
    }));

    assert_eq!(
        payload,
        json!({
            "event": "session_forked",
            "from_session_id": "source",
            "from_turn_id": "turn_4",
            "title": "branch"
        })
    );
}

#[test]
fn canonical_session_phase_tag_is_shared_with_wire() {
    let payload = canonical_event_payload(&ServerEventKind::SessionPhaseChanged(
        norte_code_wire::events::SessionPhaseChanged {
            turn: Some(4),
            phase: norte_code_wire::Phase::Running,
        },
    ));

    assert_eq!(
        norte_code_wire::CanonicalEvent::decode(&payload),
        Some(norte_code_wire::CanonicalEvent::SessionPhaseChanged)
    );
}

#[test]
fn standard_payloads_match_the_raep_schemas() {
    let tool_output = standard_event_payload(&ServerEventKind::ToolOutput(ToolOutputEvent {
        turn: 2,
        call_id: "call-1".to_owned(),
        tool: "shell".to_owned(),
        stream: norte_code_wire::OutputStream::Stdout,
        text: "hello".to_owned(),
        last: false,
    }))
    .expect("standard tool output");
    assert_eq!(
        tool_output,
        json!({
            "tool_call_id": "call-1",
            "tool_name": "shell",
            "stream": "stdout",
            "delta": "hello",
            "index": 0
        })
    );
}

#[test]
fn history_page_payload_matches_the_raep_schema() {
    let history = standard_event_payload(&ServerEventKind::MessageReplayed(MessageReplayed {
        index: 1,
        role: norte_code_wire::MessageRole::User,
        kind: norte_code_wire::ReplayedKind::Text,
        text: "hi".to_owned(),
        call_id: None,
    }))
    .expect("standard history page");
    assert_eq!(
        history,
        json!({
            "items": [{
                "id": "1",
                "kind": "user",
                "content": {"role": "user", "content": "hi"},
                "created_at": 0
            }]
        })
    );

    let child =
        standard_event_payload(&ServerEventKind::ChildSessionUpdated(ChildSessionUpdated {
            child_session_id: "child-1".to_owned(),
            state: norte_code_wire::ChildState::Idle,
            phase: None,
            reason: norte_code_wire::ChildStateReason::TurnFinished,
            result: Some(json!({
                "status": "completed",
                "summary": r#"{"answer":42}"#,
                "output": {"answer": 42},
                "output_schema_valid": true,
            })),
            output_schema_valid: Some(true),
        }))
        .expect("child update");
    assert_eq!(child["result"]["output"]["answer"], 42);
    assert_eq!(child["result"]["output_schema_valid"], true);
    assert_eq!(child["output_schema_valid"], true);

    let error = standard_event_payload(&ServerEventKind::Error(ErrorEvent {
        code: norte_code_wire::ErrorCode::Internal,
        message: "boom".to_owned(),
    }))
    .expect("standard error");
    assert_eq!(error["message"], "boom");
    assert_eq!(error["retryable"], false);
    assert!(error["code"].is_string());

    let jobs = standard_event_payload(&ServerEventKind::JobList(JobListEvent {
        jobs: vec![norte_code_wire::JobInfo {
            id: "job-1".to_owned(),
            label: "sleep 1".to_owned(),
            state: norte_code_wire::JobState::Running,
            exit_code: None,
            timed_out: false,
            elapsed_ms: 10,
            output: String::new(),
            dropped: false,
            output_bytes_total: 0,
            tool_call_id: String::new(),
            started_at: 0,
            limits: None,
        }],
    }))
    .expect("standard job list");
    assert_eq!(
        jobs,
        json!({
            "jobs": [{
                "id": "job-1",
                "label": "sleep 1",
                "state": "RUNNING",
                "elapsed_ms": 10,
                "output": "",
                "dropped": false,
                "timed_out": false,
            }]
        })
    );
}

#[test]
fn child_and_error_payloads_match_the_raep_schemas() {
    let tool_output = standard_event_payload(&ServerEventKind::ToolOutput(ToolOutputEvent {
        turn: 2,
        call_id: "call-1".to_owned(),
        tool: "shell".to_owned(),
        stream: norte_code_wire::OutputStream::Stdout,
        text: "hello".to_owned(),
        last: false,
    }))
    .expect("standard tool output");
    assert_eq!(
        tool_output,
        json!({
            "tool_call_id": "call-1",
            "tool_name": "shell",
            "stream": "stdout",
            "delta": "hello",
            "index": 0
        })
    );

    let history = standard_event_payload(&ServerEventKind::MessageReplayed(MessageReplayed {
        index: 1,
        role: norte_code_wire::MessageRole::User,
        kind: norte_code_wire::ReplayedKind::Text,
        text: "hi".to_owned(),
        call_id: None,
    }))
    .expect("standard history page");
    assert_eq!(
        history,
        json!({
            "items": [{
                "id": "1",
                "kind": "user",
                "content": {"role": "user", "content": "hi"},
                "created_at": 0
            }]
        })
    );

    let child =
        standard_event_payload(&ServerEventKind::ChildSessionUpdated(ChildSessionUpdated {
            child_session_id: "child-1".to_owned(),
            state: norte_code_wire::ChildState::Idle,
            phase: None,
            reason: norte_code_wire::ChildStateReason::TurnFinished,
            result: Some(json!({
                "status": "completed",
                "summary": r#"{"answer":42}"#,
                "output": {"answer": 42},
                "output_schema_valid": true,
            })),
            output_schema_valid: Some(true),
        }))
        .expect("child update");
    assert_eq!(child["result"]["output"]["answer"], 42);
    assert_eq!(child["result"]["output_schema_valid"], true);
    assert_eq!(child["output_schema_valid"], true);

    let error = standard_event_payload(&ServerEventKind::Error(ErrorEvent {
        code: norte_code_wire::ErrorCode::Internal,
        message: "boom".to_owned(),
    }))
    .expect("standard error");
    assert_eq!(error["message"], "boom");
    assert_eq!(error["retryable"], false);
    assert!(error["code"].is_string());
}

#[test]
fn job_list_payload_matches_the_raep_schema() {
    let jobs = standard_event_payload(&ServerEventKind::JobList(JobListEvent {
        jobs: vec![norte_code_wire::JobInfo {
            id: "job-1".to_owned(),
            label: "sleep 1".to_owned(),
            state: norte_code_wire::JobState::Running,
            exit_code: None,
            timed_out: false,
            elapsed_ms: 10,
            output: String::new(),
            dropped: false,
            output_bytes_total: 0,
            tool_call_id: String::new(),
            started_at: 0,
            limits: None,
        }],
    }))
    .expect("standard job list");
    assert_eq!(
        jobs,
        json!({
            "jobs": [{
                "id": "job-1",
                "label": "sleep 1",
                "state": "RUNNING",
                "elapsed_ms": 10,
                "output": "",
                "dropped": false,
                "timed_out": false,
            }]
        })
    );
}

#[test]
fn standard_token_and_tool_payloads_match_the_raep_schemas() {
    let delta = standard_event_payload(&ServerEventKind::Delta(DeltaEvent {
        turn: 2,
        delta: Delta::Text {
            index: 3,
            text: "hello".to_owned(),
        },
    }))
    .expect("standard token delta");
    assert_eq!(
        delta,
        json!({"delta": "hello", "index": 3, "channel": "text"})
    );

    let finished = standard_event_payload(&ServerEventKind::TurnFinished(TurnFinished {
        policy_stop: None,
        error: None,
        cancelled: false,
        turn: 2,
        phase: norte_code_wire::Phase::Idle,
        committed: true,
        output_schema_valid: None,
    }))
    .expect("standard turn state");
    assert_eq!(
        finished,
        json!({"state": "COMPLETED", "stop_reason": "end_turn"})
    );
    assert_eq!(
        standard_event_payload(&ServerEventKind::TurnStarted(TurnStarted { turn: 2 }))
            .expect("turn start"),
        json!({"state": "STARTED"})
    );
    let failed = standard_event_payload(&ServerEventKind::TurnStopped(TurnStopped {
        turn: Some(2),
        reason: "provider_failure".to_owned(),
    }))
    .expect("failed turn");
    assert_eq!(failed["state"], "FAILED");
    assert_eq!(failed["stop_reason"], "error");
    assert_eq!(failed["error"]["code"], "INTERNAL");

    let started = standard_event_payload(&ServerEventKind::ToolStarted(ToolStartedEvent {
        turn: 2,
        call_id: "call-1".to_owned(),
        tool: "shell".to_owned(),
        arguments: Some(json!({"command": "ls"})),
        source: None,
        origin: None,
    }))
    .expect("standard tool start");
    assert_eq!(
        started,
        json!({
            "tool_call_id": "call-1",
            "tool_name": "shell",
            "arguments": {"command": "ls"},
            "executor": "server",
            "attempt": 1
        })
    );

    let tool_finished = standard_event_payload(&ServerEventKind::ToolFinished(ToolFinishedEvent {
        turn: 2,
        call_id: "call-1".to_owned(),
        tool: "shell".to_owned(),
        is_error: false,
        error: None,
        output: Some("done".to_owned()),
        truncated: false,
        detached: false,
        duration_ms: 12,
    }))
    .expect("standard tool finish");
    assert_eq!(
        tool_finished,
        json!({
            "tool_call_id": "call-1",
            "tool_name": "shell",
            "status": "OK",
            "duration_ms": 12,
            "result_summary": "done",
            "result_truncated": false
        })
    );
}

#[test]
fn detached_job_lifecycle_payloads_match_the_raep_schemas() {
    let started = standard_event_payload(&ServerEventKind::JobStarted(norte_code_wire::JobInfo {
        id: "job-1".to_owned(),
        label: "make".to_owned(),
        tool_call_id: "call-1".to_owned(),
        started_at: 1_700_000_000_000,
        limits: Some(norte_code_wire::JobLimits {
            timeout_s: Some(120),
            max_output_bytes: Some(1_048_576),
        }),
        state: norte_code_wire::JobState::Running,
        exit_code: None,
        timed_out: false,
        elapsed_ms: 0,
        output: String::new(),
        dropped: false,
        output_bytes_total: 0,
    }))
    .expect("job started");
    assert_eq!(started["id"], "job-1");
    assert_eq!(started["tool_call_id"], "call-1");
    assert_eq!(started["label"], "make");
    assert_eq!(started["started_at"], 1_700_000_000_000_u64);
    assert_eq!(
        started["limits"],
        json!({"timeout_s": 120, "max_output_bytes": 1_048_576})
    );

    let progress = standard_event_payload(&ServerEventKind::JobProgressDelta(JobProgressDelta {
        job_id: "job-1".to_owned(),
        stream: norte_code_wire::OutputStream::Stderr,
        delta: "warning\n".to_owned(),
        index: 17,
    }))
    .expect("job progress");
    assert_eq!(
        progress,
        json!({"job_id": "job-1", "stream": "stderr", "delta": "warning\n", "index": 17})
    );

    let finished = standard_event_payload(&ServerEventKind::JobFinished(JobFinishedEvent {
        job: JobInfo {
            id: "job-1".to_owned(),
            label: "make".to_owned(),
            state: norte_code_wire::JobState::Completed,
            exit_code: Some(0),
            timed_out: false,
            elapsed_ms: 21,
            output: "done\n".to_owned(),
            dropped: false,
            output_bytes_total: 5,
            tool_call_id: String::new(),
            started_at: 0,
            limits: None,
        },
        triggered_new_turn: true,
        new_turn_id: Some(12),
        injected_into_turn_id: None,
    }))
    .expect("job finished");
    assert_eq!(finished["status"], "COMPLETED");
    assert_eq!(finished["exit_code"], 0);
    assert_eq!(finished["summary"], "make");
    assert_eq!(finished["output_snapshot"], "done\n");
    assert_eq!(finished["triggered_new_turn"], true);
    assert_eq!(finished["new_turn_id"], "test-alias:12");
    assert!(finished["injected_into_turn_id"].is_null());
}

#[test]
fn session_stats_carries_the_context_the_footer_needs() {
    let payload = standard_event_payload(&ServerEventKind::SessionStats(SessionStatsEvent {
        input_tokens: 12_000,
        output_tokens: 340,
        cache_read_tokens: 9_600,
        cache_write_tokens: 100,
        cost_usd: 0.001,
        requests: 3,
        context_used: 12_000,
        context_window: Some(200_000),
    }))
    .expect("a stats payload");

    assert_eq!(payload["input_tokens"], 12_000);
    assert_eq!(payload["cache_read_tokens"], 9_600);
    assert_eq!(payload["cache_write_tokens"], 100);
    assert_eq!(payload["context_used"], 12_000);
    assert_eq!(payload["context_window"], 200_000);
}

struct Failing;

impl serde::Serialize for Failing {
    fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("serialization failed"))
    }
}

#[test]
fn an_unserializable_payload_becomes_null() {
    assert_eq!(serialized(Failing), Value::Null);
}

#[test]
fn cancelled_publication_never_claims_completion_on_either_wire() {
    let finished = ServerEventKind::TurnFinished(TurnFinished {
        policy_stop: None,
        error: None,
        turn: 17,
        phase: norte_code_wire::Phase::Idle,
        committed: false,
        cancelled: true,
        output_schema_valid: None,
    });
    let standard = standard_event_payload(&finished).expect("terminal frame");
    assert_eq!(
        standard,
        json!({"state":"CANCELLED","stop_reason":"cancelled"})
    );
    let canonical = canonical_event_payload(&finished);
    assert_eq!(canonical.get("turn"), Some(&json!(17)));
    assert_eq!(canonical.pointer("/state/state"), Some(&json!("stopped")));
    assert_eq!(
        canonical.pointer("/state/reason"),
        Some(&json!("cancelled"))
    );
}

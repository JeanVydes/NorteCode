use super::super::*;

#[tokio::test]

async fn the_request_table_records_usage_latency_and_metadata() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::Usage(usage(120, 30, Some(0.125))),
        norte::StreamEvent::TextDelta {
            index: 0,
            text: "hello".to_owned(),
        },
        norte::StreamEvent::Finish(FinishReason::Stop),
    ]));
    let (service, store) = persistent_service(model).await;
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
    let session = events
        .iter()
        .find_map(|event| event.session.as_ref())
        .expect("session")
        .to_string();
    let requests = store.requests(None).await.expect("requests");
    assert_eq!(requests.len(), 1);
    let record = &requests[0];
    assert_eq!(record.session, session);
    assert_eq!(record.provider, "test");
    assert_eq!(record.model, "scripted");
    assert_eq!(record.input_tokens, Some(120));
    assert_eq!(record.output_tokens, Some(30));
    assert_eq!(record.cost_usd, Some(0.125));
    assert_eq!(record.status, RequestStatus::Ok);
    assert!(record.first_token_ms.is_some());
    assert!(record.metadata.get("engine_events").is_some());
    // Every parameter is present; unset ones are null rather than omitted, so
    // the row says what was not sent as well as what was.
    assert_eq!(record.params["max_output_tokens"], serde_json::json!(100));
    assert_eq!(record.params["temperature"], serde_json::Value::Null);
}
#[test]

fn token_rate_starts_at_the_first_delta_and_ends_with_the_request() {
    // 206 tokens after the 4.278 s wait: the remaining 0.736 s is the
    // generation window.
    let rate = token_rate(Some(206), 5_014, Some(4_278)).expect("rate");
    assert!((rate - 279.9).abs() < 0.2, "{rate}");
    // A single final chunk leaves no meaningful window: use the whole
    // request instead of dividing by a sliver.
    let rate = token_rate(Some(64), 1_700, Some(1_698)).expect("rate");
    assert!((rate - 37.6).abs() < 0.2, "{rate}");
    let rate = token_rate(Some(81), 2_300, Some(2_000)).expect("rate");
    assert!((rate - 270.0).abs() < 1.0, "{rate}");
    assert_eq!(token_rate(None, 1_000, Some(10)), None);
    assert_eq!(token_rate(Some(0), 1_000, Some(10)), None);
    assert_eq!(token_rate(Some(10), 0, None), None);
}
#[tokio::test]

async fn a_reconstructed_request_carries_its_tools_and_timing() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "todo", &serde_json::json!({"todos": []}))
            .turn_text("done"),
    );
    let (service, _store) = persistent_service(model).await;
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
    let requests: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RequestReconstructed(RequestReconstructed {
                tools,
                duration_ms,
                ..
            }) => Some((tools.clone(), *duration_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].0, vec!["todo".to_owned()]);
    assert!(
        requests[1].0.is_empty(),
        "the second request offers no tools"
    );
}
#[tokio::test]

async fn the_cost_ledger_records_every_request_with_reported_or_missing_cost() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(100, 20, Some(0.25))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn(vec![
                norte::StreamEvent::Usage(usage(50, 10, None)),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "second".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ]),
    );
    let (service, store) = persistent_service(model).await;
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
    let key = first[0].session.clone().expect("session");
    let second = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "two".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(second.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::RequestReconstructed(RequestReconstructed { cost_usd: None, .. })
    )));
    let costs = store.costs(Some(key.as_str())).await.expect("costs");
    assert_eq!(costs.len(), 2);
    assert_eq!(costs[0].index, 1);
    assert_eq!(costs[0].input_tokens, Some(100));
    assert_eq!(costs[0].cost_usd, Some(0.25));
    assert!(costs[1].cost_usd.is_none());
    assert_eq!(costs[1].index, 2);
}

#[test]
fn a_rate_never_counts_the_prompt_or_the_wait_for_a_tool_as_generation() {
    // A cached prompt of a million tokens answered in 400 tokens, with a tool
    // taking most of the request's ten seconds: the old formulas reported tens
    // of thousands of tokens per second, which no provider produces.
    // The fields that matter, on a row with the rest at their defaults.
    let mut record: norte_code_protocol::request_record::RequestRecord =
        serde_json::from_value(serde_json::json!({
            "id": "row",
            "session": "session",
            "norte_session": "norte",
            "turn": 1,
            "provider": "test",
            "model": "scripted",
            "started_at": "2026-11-20T00:00:00Z",
            "duration_ms": 1,
            "cache_hit": false,
            "tool_calls": [],
            "params": {},
            "extensions": {},
            "metadata": {},
            "status": "ok"
        }))
        .expect("request record");
    record.duration_ms = 10_000;
    record.first_token_ms = Some(600);
    record.last_token_ms = Some(1_600);
    record.input_tokens = Some(1_000_000);
    record.cache_read_tokens = Some(999_000);
    // Enough answer tokens that the rate is a measurement, not noise.
    record.output_tokens = Some(400);
    record.status = norte_code_protocol::request_record::RequestStatus::Ok;
    let overview = crate::service::telemetry_overview::compute(
        &[record],
        norte_code_wire::TelemetryWindow::All,
        10,
        String::new(),
    );
    let metric = |name: &str| overview.summary.dist[name].max;
    // 400 tokens over the 1.0 s between the first and the last one.
    assert!(
        (metric("last_token_tps") - 400.0).abs() < 1.0,
        "{}",
        metric("last_token_tps")
    );
    // 400 tokens over the 9.4 s of decode (the 600 ms wait excluded), not
    // over the 10 s request: a tool's time is not generation.
    assert!(
        (metric("decode_tps") - 42.55).abs() < 0.1,
        "{}",
        metric("decode_tps")
    );
    // 400 answer tokens over the whole 10 s, tool time included.
    assert!(
        (metric("total_tps") - 40.0).abs() < 0.5,
        "{}",
        metric("total_tps")
    );
    // Only the uncached 1000 tokens were read before the first token.
    assert!(
        (metric("prefill_tps") - 1666.7).abs() < 1.0,
        "{}",
        metric("prefill_tps")
    );
}

#[test]
fn a_request_that_answered_nothing_is_not_a_zero_rate_sample() {
    // An `ok` row with no answer tokens (a reconstructed usage, a turn that
    // only called a tool) is a missing measurement, not a rate of zero.
    let mut record: norte_code_protocol::request_record::RequestRecord =
        serde_json::from_value(serde_json::json!({
            "id": "row",
            "session": "session",
            "norte_session": "norte",
            "turn": 1,
            "provider": "test",
            "model": "scripted",
            "started_at": "2026-11-20T00:00:00Z",
            "duration_ms": 2_000,
            "first_token_ms": 500,
            "last_token_ms": 1_500,
            "output_tokens": 0,
            "cache_hit": false,
            "tool_calls": [],
            "params": {},
            "extensions": {},
            "metadata": {},
            "status": "ok"
        }))
        .expect("request record");
    record.output_tokens = Some(0);
    let overview = crate::service::telemetry_overview::compute(
        &[record],
        norte_code_wire::TelemetryWindow::All,
        10,
        String::new(),
    );
    for name in ["decode_tps", "total_tps", "last_token_tps"] {
        assert!(
            !overview.summary.dist.contains_key(name),
            "{name} has no sample for an empty answer"
        );
    }
}

#[test]
fn a_handful_of_tokens_is_not_a_rate_sample() {
    // Three tokens in a 900 ms window is 3.3 t/s, but it is noise: the same
    // arithmetic on a slightly different window says ten times as much.
    let mut record: norte_code_protocol::request_record::RequestRecord =
        serde_json::from_value(serde_json::json!({
            "id": "row",
            "session": "session",
            "norte_session": "norte",
            "turn": 1,
            "provider": "test",
            "model": "scripted",
            "started_at": "2026-11-20T00:00:00Z",
            "duration_ms": 1_000,
            "first_token_ms": 100,
            "last_token_ms": 1_000,
            "output_tokens": 3,
            "cache_hit": false,
            "tool_calls": [],
            "params": {},
            "extensions": {},
            "metadata": {},
            "status": "ok"
        }))
        .expect("request record");
    record.output_tokens = Some(3);
    let overview = crate::service::telemetry_overview::compute(
        &[record],
        norte_code_wire::TelemetryWindow::All,
        10,
        String::new(),
    );
    for name in ["decode_tps", "total_tps", "last_token_tps"] {
        assert!(
            !overview.summary.dist.contains_key(name),
            "{name} needs enough tokens to mean something"
        );
    }
}

#[test]
fn a_short_last_token_window_is_not_a_rate_sample() {
    // Eight tokens in one millisecond is 8000 t/s: the same noise the minimum
    // window removes from the other rates.
    let mut record: norte_code_protocol::request_record::RequestRecord =
        serde_json::from_value(serde_json::json!({
            "id": "row",
            "session": "session",
            "norte_session": "norte",
            "turn": 1,
            "provider": "test",
            "model": "scripted",
            "started_at": "2026-11-20T00:00:00Z",
            "duration_ms": 2_000,
            "first_token_ms": 500,
            "last_token_ms": 501,
            "output_tokens": 8,
            "cache_hit": false,
            "tool_calls": [],
            "params": {},
            "extensions": {},
            "metadata": {},
            "status": "ok"
        }))
        .expect("request record");
    record.output_tokens = Some(8);
    let overview = crate::service::telemetry_overview::compute(
        &[record],
        norte_code_wire::TelemetryWindow::All,
        10,
        String::new(),
    );
    assert!(
        !overview.summary.dist.contains_key("last_token_tps"),
        "a 1 ms window has no rate"
    );
}

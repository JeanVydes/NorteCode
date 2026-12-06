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

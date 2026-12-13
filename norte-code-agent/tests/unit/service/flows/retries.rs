use super::super::*;

#[tokio::test]

async fn a_transient_failure_retries_the_same_session_using_its_own_profile() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let scripted = Arc::new(ScriptedModel::new(reference).turn_text("after retry"));
    let model = Arc::new(FlakyModel::new(
        Arc::clone(&scripted),
        1,
        Some(Duration::from_millis(1)),
        ProviderErrorKind::RateLimited,
    ));
    let mut config = config();
    config.retry.max_attempts = 1;
    config.retry.max_delay_ms = 10;
    config.retry.backoff_ms = 1;
    let mut base = config.clone();
    base.retry.max_attempts = 0;
    config.id = "retry-worker".to_owned();
    config.default_provider = Some("test".to_owned());
    config.default_model = Some("scripted".to_owned());
    let (service, _store) = persistent_service_with_config(base.clone(), model).await;
    let service = service.with_agent_profiles(std::collections::BTreeMap::from([
        (base.id.clone(), base),
        (config.id.clone(), config),
    ]));
    let key = service
        .start_session_for("retry-worker".to_owned(), None)
        .await
        .expect("named session");
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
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

    let retries: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RetryScheduled(RetryScheduled {
                attempt,
                delay_ms,
                reason,
                ..
            }) => Some((*attempt, *delay_ms, reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(retries.len(), 1);
    assert_eq!(retries[0].0, 1);
    assert_eq!(retries[0].1, 1);
    assert!(retries[0].2.contains("slow down"));
    let started: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RetryStarted(RetryStarted { attempt, .. }) => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec![1]);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.kind, ServerEventKind::Error(ErrorEvent { .. })))
    );
    let mut text = String::new();
    for event in &events {
        if let ServerEventKind::Delta(DeltaEvent {
            delta: Delta::Text { text: chunk, .. },
            ..
        }) = &event.kind
        {
            text.push_str(chunk);
        }
    }
    assert_eq!(text, "after retry");
    // The failed attempt never reached the scripted model, and the retry
    // carried the user message exactly once.
    let requests = scripted.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .count(),
        1
    );
    assert!(matches!(
        events.last().map(|event| &event.kind),
        Some(ServerEventKind::TurnFinished(TurnFinished {
            committed: true,
            ..
        }))
    ));
}
#[tokio::test]

async fn retries_report_increasing_attempts_and_backoff() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let scripted = Arc::new(ScriptedModel::new(reference).turn_text("after retries"));
    let model = Arc::new(FlakyModel::new(
        Arc::clone(&scripted),
        2,
        None,
        ProviderErrorKind::Transport,
    ));
    let mut config = config();
    config.retry.max_attempts = 2;
    config.retry.max_delay_ms = 10;
    config.retry.backoff_ms = 1;
    let (service, _store) = persistent_service_with_config(config, model).await;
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

    let retries: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RetryScheduled(RetryScheduled {
                attempt, delay_ms, ..
            }) => Some((*attempt, *delay_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(retries, vec![(1, 1), (2, 2)]);
    let started: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RetryStarted(RetryStarted { attempt, .. }) => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec![1, 2]);
    assert!(matches!(
        events.last().map(|event| &event.kind),
        Some(ServerEventKind::TurnFinished(TurnFinished {
            committed: true,
            ..
        }))
    ));
}
#[tokio::test]

async fn a_retry_count_belongs_to_one_request() {
    // A turn that runs a tool makes two requests: the tool call, then the answer
    // over its result. The first request fails twice and succeeds on its third;
    // the second request fails once. Its retry is attempt one, because the count
    // belongs to the request and not to the turn that served the previous one.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let scripted = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "manage_jobs", &serde_json::json!({}))
            .turn_text("done"),
    );
    let model = Arc::new(FailsPerRequest::new(Arc::clone(&scripted), vec![1, 2]));
    let mut config = config();
    config.retry.max_attempts = 2;
    config.retry.max_delay_ms = 10;
    config.retry.backoff_ms = 1;
    let (service, _store) = persistent_service_with_config(config, model).await;
    let session = service.start_session(None).await.expect("session");
    let events = send(&service, &session, "work").await;
    assert_eq!(attempts_of(&events), vec![1, 1, 2]);
}
#[tokio::test]

async fn a_permanent_failure_is_not_retried() {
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
    let mut config = config();
    config.retry.max_attempts = 2;
    let (service, _store) = persistent_service_with_config(config, model).await;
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

    assert!(!events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::RetryScheduled(RetryScheduled { .. })
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event.kind, ServerEventKind::Error(ErrorEvent { .. })))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::TurnFinished(TurnFinished {
            committed: false,
            ..
        })
    )));
    assert!(scripted.requests().is_empty());
}
#[test]

fn retry_plan_uses_the_provider_hint_and_caps_the_wait() {
    let config = RetryConfig {
        max_attempts: 2,
        max_delay_ms: 5_000,
        backoff_ms: 1_000,
    };

    let hinted = norte::Error::provider(
        norte::ProviderError::new(ProviderErrorKind::RateLimited, "wait")
            .with_retry_after(Duration::from_secs(60)),
    );
    assert_eq!(
        retry_plan(&hinted, &config, 0).map(|plan| plan.0),
        Some(Duration::from_millis(5_000))
    );
    assert!(retry_plan(&hinted, &config, 2).is_none());

    let unhinted = norte::Error::provider(norte::ProviderError::new(
        ProviderErrorKind::Transport,
        "down",
    ));
    assert_eq!(
        retry_plan(&unhinted, &config, 0).map(|plan| plan.0),
        Some(Duration::from_millis(1_000))
    );
    assert_eq!(
        retry_plan(&unhinted, &config, 1).map(|plan| plan.0),
        Some(Duration::from_millis(2_000))
    );

    let permanent = norte::Error::provider(norte::ProviderError::new(
        ProviderErrorKind::QuotaExceeded,
        "no credit",
    ));
    assert!(retry_plan(&permanent, &config, 0).is_none());
}
#[test]

fn the_default_retry_schedule_waits_out_a_rate_limit_window() {
    let config = RetryConfig::default();
    let limited = norte::Error::provider(norte::ProviderError::new(
        ProviderErrorKind::RateLimited,
        "wait",
    ));
    let delays: Vec<Duration> = (0..4)
        .filter_map(|used| retry_plan(&limited, &config, used).map(|plan| plan.0))
        .collect();
    assert_eq!(
        delays,
        vec![
            Duration::from_secs(5),
            Duration::from_secs(10),
            Duration::from_secs(20),
            Duration::from_secs(40),
        ]
    );
    assert!(retry_plan(&limited, &config, 4).is_none());
}

#[tokio::test]
async fn failed_stream_usage_and_committed_retry_are_each_metered_once() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let scripted = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::Usage(cached_usage(80, 12, 50, None)),
        norte::StreamEvent::TextDelta {
            index: 0,
            text: "done".to_owned(),
        },
        norte::StreamEvent::Finish(FinishReason::Stop),
    ]));
    let mut model = FlakyModel::new(scripted, 1, None, ProviderErrorKind::Transport);
    let mut partial = cached_usage(40, 6, 10, Some(0.125));
    partial.cache_write_tokens = Some(20);
    partial.reasoning_tokens = Some(2);
    model.failure_usage = Some(partial);
    let mut config = config();
    config.retry.max_attempts = 1;
    config.retry.backoff_ms = 1;
    let (service, store) = persistent_service_with_config(config, Arc::new(model)).await;
    let key = service.start_session(None).await.expect("session");
    let events = send(&service, &key, "work").await;
    assert_eq!(attempts_of(&events), vec![1]);
    let terminals: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::TurnFinished(end) => Some(end.committed),
            _ => None,
        })
        .collect();
    assert_eq!(terminals, [true]);
    let committed: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RequestReconstructed(row) => Some((row.index, row.usage.input_tokens)),
            _ => None,
        })
        .collect();
    assert_eq!(committed, [(2, Some(80))]);

    let attempts = store.requests(Some(key.as_str())).await.expect("attempts");
    assert_eq!(attempts.len(), 2);
    assert!(
        attempts
            .iter()
            .any(|r| r.status == RequestStatus::Error && r.input_tokens == Some(40))
    );
    assert!(
        attempts
            .iter()
            .any(|r| r.status == RequestStatus::Ok && r.input_tokens == Some(80))
    );
    let costs = store.costs(Some(key.as_str())).await.expect("costs");
    assert_eq!(costs.len(), 2);
    assert_eq!((costs[0].index, costs[0].reasoning_tokens), (1, Some(2)));
    assert_eq!(costs[0].model, "test/scripted");
    assert_eq!(costs[0].cost_usd, Some(0.125));
    assert_eq!((costs[1].index, costs[1].cost_usd), (2, None));

    let rows = store.sessions().await.expect("persisted sessions");
    let stats = rows
        .iter()
        .find(|row| row.key == key.as_str())
        .and_then(|row| row.stats.as_ref())
        .expect("stored counters");
    assert_eq!((stats.requests, stats.unpriced), (2, 1));
    assert!((stats.cost - 0.125).abs() < f64::EPSILON);
    assert_eq!((stats.input_tokens, stats.output_tokens), (120, 18));
    assert_eq!(
        (stats.cache_read_tokens, stats.cache_write_tokens),
        (60, 20)
    );
    assert_eq!(stats.context_used, 80);
}

#[tokio::test]
async fn a_dropped_stream_without_an_origin_retains_its_observed_usage() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    // The accumulator rejects content after Finish and drops the stream before EOF.
    let model = Arc::new(ScriptedModel::new(reference).turn(vec![
        norte::StreamEvent::Usage(usage(40, 6, None)),
        norte::StreamEvent::Finish(FinishReason::Stop),
        norte::StreamEvent::TextDelta {
            index: 0,
            text: "invalid".to_owned(),
        },
    ]));
    let mut config = config();
    config.retry.max_attempts = 0;
    let (service, store) = persistent_service_with_config(config, model).await;
    let key = service.start_session(None).await.expect("session");
    let events = send(&service, &key, "work").await;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.kind, ServerEventKind::RequestReconstructed(_)))
    );
    let rows = store.requests(Some(key.as_str())).await.expect("requests");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, RequestStatus::Cancelled);
    assert_eq!(rows[0].input_tokens, Some(40));
    let costs = store.costs(Some(key.as_str())).await.expect("costs");
    assert_eq!(costs.len(), 1);
    assert_eq!(costs[0].cost_usd, None);
    let stats = service.stats(&key, 1);
    assert_eq!(
        (stats.requests, stats.unpriced, stats.input_tokens),
        (1, 1, 40)
    );
}

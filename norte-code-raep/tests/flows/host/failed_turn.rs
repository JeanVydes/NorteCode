//! A request rejected before provider I/O is not a successful empty result.
use super::*;

#[tokio::test]
async fn rejected_inference_has_one_failed_terminal_in_live_and_replay() {
    let reference = norte::ModelRef::new(
        norte::ProviderId::new("test").expect("provider"),
        norte::ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        norte_testing::ScriptedModel::new(reference)
            .with_capabilities(scripted_spec().capabilities)
            .turn_text("should not run"),
    );
    let (host, session) = scripted_host(Arc::clone(&model), HostConfig::default()).await;
    let mut live = host.subscribe();
    let id = "protocol/failed";
    let frames = host
        .handle(user_input(&session, id, 1, json!({"prompt":"hello"})))
        .await
        .expect("host published the failed outcome");
    assert_eq!(
        model.request_count(),
        0,
        "capability preflight refused the request"
    );
    let relevant = |f: &Envelope<Value>| {
        f.kind == standard(StandardFrameType::TurnStateChanged)
            && f.turn_id.as_ref().is_some_and(|name| name.as_str() == id)
    };
    let expected: Vec<_> = frames.iter().filter(|f| relevant(f)).cloned().collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(expected[0].payload["state"], "STARTED");
    assert_eq!(expected[1].payload["state"], "FAILED");
    assert_eq!(expected[1].payload["stop_reason"], "error");
    assert_eq!(expected[1].payload["error"]["code"], "capability");
    assert!(expected[0].seq.expect("start") < expected[1].seq.expect("terminal"));
    assert!(
        frames
            .iter()
            .any(|f| f.kind == standard(StandardFrameType::Error)
                && f.payload["code"] == "capability")
    );
    let mut observed = vec![];
    while let Ok(frame) = live.try_recv() {
        if relevant(&frame) {
            observed.push(frame);
        }
    }
    assert_eq!(observed, expected);
    // The scoped extension feed sees only the published identity/outcome after
    // the actual host terminal, not the diagnostic text or the underlying model request.
    let key = SessionKey::new(&session);
    let cut = host
        .lifecycle_observation(&key, expected[0].seq)
        .await
        .expect("published terminal");
    assert_eq!(cut.kind, norte_code_plugin_api::ObservationKind::Stopped);
    assert_eq!(cut.turn_id, expected[1].turn_id);
    assert_eq!(Some(cut.sequence), expected[1].seq);
    let stale = host
        .lifecycle_observation(&key, Some(u64::MAX))
        .await
        .expect("future cursor");
    assert_eq!(stale.kind, norte_code_plugin_api::ObservationKind::Gap);
    assert!(stale.turn_id.is_none());
    let replay: Vec<_> = host
        .replay_after(&session, 0)
        .await
        .expect("replay")
        .frames
        .into_iter()
        .map(|row| row.envelope)
        .filter(relevant)
        .collect();
    assert_eq!(replay, expected);
}

struct PolicyStop;
#[async_trait::async_trait]
impl norte_code_agent::runtime::TurnInterceptor for PolicyStop {
    fn name(&self) -> &'static str {
        "policy-test"
    }
    async fn intercept(
        &self,
        ctx: &norte_code_agent::runtime::InterceptionContext<'_>,
    ) -> norte::Result<norte_code_agent::runtime::Interception> {
        Ok(
            if matches!(
                ctx.point,
                norte_code_agent::runtime::ConsultationPoint::PreInput
            ) {
                norte_code_agent::runtime::Interception::Stop {
                    reason: "review needed".into(),
                }
            } else {
                norte_code_agent::runtime::Interception::Continue
            },
        )
    }
}

#[tokio::test]
async fn a_policy_stop_after_checkpoint_has_one_correlated_non_error_terminal() {
    let model = Arc::new(
        norte_testing::ScriptedModel::new(norte::ModelRef::new(
            norte::ProviderId::new("test").expect("provider"),
            norte::ModelId::new("scripted").expect("model"),
        ))
        .turn_text("should not run"),
    );
    let host = intercepted_host(model.clone(), &Arc::new(PolicyStop));
    let session = attach_session(&host).await;
    host.service()
        .rename(&SessionKey::new(&session), "Policy fixture")
        .await
        .expect("name");
    let mut live = host.subscribe();
    let frames = host
        .handle(user_input(
            &session,
            "policy-turn",
            1,
            json!({"prompt":"controlled input"}),
        ))
        .await
        .expect("host");
    let terminals = |frame: &Envelope<Value>| {
        frame
            .turn_id
            .as_ref()
            .is_some_and(|id| id.as_str() == "policy-turn")
            && frame.kind == standard(StandardFrameType::TurnStateChanged)
            && matches!(
                frame.payload["state"].as_str(),
                Some("COMPLETED" | "FAILED" | "CANCELLED")
            )
    };
    let result: Vec<_> = frames.iter().filter(|f| terminals(f)).cloned().collect();
    assert_eq!(
        result.len(),
        1,
        "one policy decision, not an early failed terminal followed by success"
    );
    assert_eq!(result[0].payload["state"], "CANCELLED");
    assert_eq!(result[0].payload["stop_reason"], "cancelled");
    assert!(result[0].payload.get("error").is_none());
    assert_eq!(
        result[0]
            .ext
            .as_ref()
            .and_then(|e| e.pointer("/norte_code/policy_stop"))
            .and_then(Value::as_str),
        Some("review needed")
    );
    assert_eq!(model.request_count(), 0);
    let mut observed = vec![];
    while let Ok(f) = live.try_recv() {
        if terminals(&f) {
            observed.push(f);
        }
    }
    assert_eq!(result, observed);
    assert_eq!(
        result,
        host.replay_after(&session, 0)
            .await
            .expect("replay")
            .frames
            .into_iter()
            .map(|r| r.envelope)
            .filter(terminals)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn unresolved_input_media_has_one_typed_failed_receipt_before_inference() {
    use futures_util::StreamExt as _;
    let mut spec = scripted_spec();
    spec.capabilities = scripted_capabilities()
        .input(norte::Modality::Image)
        .build()
        .expect("valid image input capabilities");
    let model = Arc::new(
        norte_testing::ScriptedModel::new(norte::ModelRef::new(
            norte::ProviderId::new("test").expect("provider"),
            norte::ModelId::new("scripted").expect("model"),
        ))
        .turn_text("should not run"),
    );
    let service = test_service(Some(spec), SingleModel(model.clone()));
    let events: Vec<_> = service
        .submit(norte_code_wire::ClientRequest {
            request_id: 1,
            kind: norte_code_wire::ClientRequestKind::SendMessage {
                session: None,
                text: "read image".into(),
                attachments: vec![norte_code_wire::Attachment {
                    path: String::new(),
                    blob: Some("not-a-digest".into()),
                    mime: "image/png".into(),
                    name: "fixture".into(),
                    duration_ms: None,
                    transcript: None,
                }],
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        })
        .await
        .expect("admitted")
        .collect()
        .await;
    let terminals: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            norte_code_wire::ServerEventKind::TurnFinished(done) => Some(done),
            _ => None,
        })
        .collect();
    assert_eq!(terminals.len(), 1);
    assert_eq!(
        terminals[0].error,
        Some(norte_code_wire::ErrorCode::InvalidRequest)
    );
    assert!(!terminals[0].committed);
    assert_eq!(model.request_count(), 0);
}

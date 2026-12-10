use super::super::*;

#[test]

fn the_implicit_default_prefers_medium() {
    let capabilities = ReasoningCapability {
        supported: true,
        can_disable: false,
        efforts: BTreeSet::from([ReasoningEffort::Low, ReasoningEffort::Medium]),
        supports_budget: false,
        max_budget: None,
    };
    assert_eq!(
        resolve_reasoning(None, &serde_json::json!("auto"), &capabilities)
            .expect("medium is declared"),
        ReasoningRequest::Effort(ReasoningEffort::Medium)
    );

    let without_medium = ReasoningCapability {
        efforts: BTreeSet::from([ReasoningEffort::Low]),
        ..capabilities
    };
    assert_eq!(
        resolve_reasoning(None, &serde_json::json!("auto"), &without_medium)
            .expect("fall back to the closest lower effort"),
        ReasoningRequest::Effort(ReasoningEffort::Low)
    );

    let unsupported = ReasoningCapability {
        supported: false,
        ..without_medium
    };
    assert_eq!(
        resolve_reasoning(None, &serde_json::json!("auto"), &unsupported)
            .expect("a non-reasoning model stays automatic"),
        ReasoningRequest::Automatic
    );
}
#[tokio::test]

async fn a_message_reasoning_override_is_used_once() {
    let (service, model) = scripted_service(spec("scripted"), &["first", "second"]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    drain(
        &service,
        ClientRequestKind::SetReasoning {
            session: key.clone(),
            scope: ReasoningScope::Message,
            reasoning: ProtocolReasoning::Effort {
                effort: "high".to_owned(),
            },
        },
    )
    .await;
    for text in ["one", "two"] {
        drain(
            &service,
            ClientRequestKind::SendMessage {
                session: Some(key.clone()),
                text: text.to_owned(),
                attachments: Vec::new(),
                reasoning: None,
                output: Vec::new(),
                response_format: None,
                metadata: None,
                replay: false,
            },
        )
        .await;
    }

    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].reasoning,
        ReasoningRequest::Effort(ReasoningEffort::High)
    );
    assert_eq!(
        requests[1].reasoning,
        ReasoningRequest::Effort(ReasoningEffort::Medium)
    );
}
#[tokio::test]

async fn set_reasoning_rejects_an_unsupported_effort() {
    let (service, _) = scripted_service(spec("scripted"), &[]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    let result = service
        .submit(ClientRequest {
            request_id: 7,
            kind: ClientRequestKind::SetReasoning {
                session: key,
                scope: ReasoningScope::Session,
                reasoning: ProtocolReasoning::Effort {
                    effort: "minimal".to_owned(),
                },
            },
        })
        .await;
    assert!(matches!(result, Err(ServiceError::Reasoning(_))));
}
#[tokio::test]

async fn reasoning_and_steering_survive_a_restart() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("ok"));
    let store = Arc::new(SqliteStore::in_memory().await.expect("store"));
    let first = persistent_scripted_service(
        spec("scripted"),
        Arc::clone(&model) as Arc<dyn Model>,
        Arc::clone(&store),
    )
    .await;
    let created = drain(&first, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");
    drain(
        &first,
        ClientRequestKind::SetReasoning {
            session: key.clone(),
            scope: ReasoningScope::Session,
            reasoning: ProtocolReasoning::Effort {
                effort: "high".to_owned(),
            },
        },
    )
    .await;
    // A steer waiting for the next turn survives the restart the same way the
    // reasoning setting it rides with does.
    {
        first
            .sessions
            .edit(&key, |record| {
                record
                    .live
                    .pending_steers
                    .push(super::super::super::steering::Steered::new(
                        "t-steered".to_owned(),
                        "steered".to_owned(),
                        Vec::new(),
                        Vec::new(),
                    ));
            })
            .expect("record");
    }
    first.persist(&key).await.expect("steer persisted");
    drop(first);

    let second = persistent_scripted_service(
        spec("scripted"),
        Arc::clone(&model) as Arc<dyn Model>,
        store,
    )
    .await;
    drain(
        &second,
        ClientRequestKind::SendMessage {
            session: Some(key),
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

    let requests = model.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].reasoning,
        ReasoningRequest::Effort(ReasoningEffort::High)
    );
    assert_eq!(
        user_texts(&requests[0]),
        vec!["steered".to_owned(), "hello".to_owned()]
    );
}
#[test]

fn configured_reasoning_accepts_efforts_and_budgets() {
    assert_eq!(
        parse_configured_reasoning(&serde_json::json!("high")).expect("effort"),
        ProtocolReasoning::Effort {
            effort: "high".to_owned()
        }
    );
    assert_eq!(
        parse_configured_reasoning(&serde_json::json!("xhigh")).expect("xhigh"),
        ProtocolReasoning::Effort {
            effort: "xhigh".to_owned()
        }
    );
    assert_eq!(
        parse_configured_reasoning(&serde_json::json!("max")).expect("max"),
        ProtocolReasoning::Effort {
            effort: "max".to_owned()
        }
    );
    assert_eq!(
        parse_configured_reasoning(&serde_json::json!({"budget": 2048})).expect("budget"),
        ProtocolReasoning::Budget { tokens: 2048 }
    );
    assert!(parse_configured_reasoning(&serde_json::json!({"budget": 0})).is_err());
}

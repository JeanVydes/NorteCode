use super::super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn a_steer_during_a_running_turn_reaches_the_request_in_flight() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "todo", &serde_json::json!({"todos": []}))
            .turn_text("I will wait for the answer."),
    );
    let gate = Arc::new(PauseBeforeTool::default());
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: model.clone(),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service")
        .with_interceptor(gate.clone()),
    );
    let request = ClientRequest {
        request_id: 7,
        kind: ClientRequestKind::SendMessage {
            session: None,
            text: "do the work".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    };
    let mut stream = service.submit(request).await.expect("turn");
    wait_for_tool_pause(&gate).await;
    let key = service
        .sessions()
        .into_iter()
        .next()
        .expect("session")
        .session;
    let outcome = service
        .steer_input(
            8,
            &key,
            "steer-1",
            "also run the tests".to_owned(),
            Vec::new(),
        )
        .await
        .expect("steer");
    assert!(matches!(outcome, SteerOutcome::Injected));
    gate.release.notify_one();
    let mut session = None;
    let mut applied: Option<Vec<String>> = None;
    let mut finished = false;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("turn should not hang")
    {
        session = session.or(event.session.clone());
        if let ServerEventKind::SteerApplied(SteerApplied { ids, .. }) = &event.kind {
            applied = Some(ids.clone());
        }
        if matches!(
            event.kind,
            ServerEventKind::TurnFinished(TurnFinished { .. })
        ) {
            finished = true;
            break;
        }
    }
    assert!(finished, "the turn should finish after the tool completes");
    assert_eq!(
        applied.as_deref(),
        Some(&["user:steer-1".to_owned()][..]),
        "the engine reports the message it applied, by name"
    );

    let requests = model.requests();
    assert_eq!(requests.len(), 2, "the turn made two requests");
    assert_eq!(
        user_texts(&requests[0]),
        vec!["do the work".to_owned()],
        "the first request carries nothing from the steer"
    );
    assert_eq!(
        user_texts(&requests[1]),
        vec!["do the work".to_owned(), "also run the tests".to_owned()],
        "the steer reaches the request the turn was about to make"
    );

    // The durable copy is gone once the engine applied it.
    let key = session.expect("session");
    let (_, _, _) = service.require_record(&key).expect("record");
    assert!(
        service
            .lock_sessions()
            .get(&key)
            .expect("record")
            .live
            .pending_steers
            .is_empty(),
        "the applied steer leaves no pending copy"
    );
}
#[tokio::test]
#[allow(clippy::too_many_lines)]

async fn a_steer_with_an_attachment_reaches_the_turn_in_flight_with_its_media() {
    // The end of the paste path for a steer: the message that joins a request
    // in flight carries the picture with it, in the same message, and the
    // durable copy goes once the engine applied it.
    let dir = std::env::temp_dir().join(format!("norte-steer-media-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let photo = dir.join("photo.png");
    std::fs::write(&photo, ONE_PIXEL_PNG).expect("png");

    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let mut media = norte_testing::text_capabilities();
    media.modalities = norte::ModalityCapabilities::new(
        [norte::Modality::Text, norte::Modality::Image],
        [norte::Modality::Text],
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .with_capabilities(media)
            .turn_tool_call(call, "todo", &serde_json::json!({"todos": []}))
            .turn_text("done."),
    );
    // Text and image in, text out: the steer may carry a picture.
    let mut happy = spec("scripted");
    happy.capabilities.modalities = norte::ModalityCapabilities::new(
        [norte::Modality::Text, norte::Modality::Image],
        [norte::Modality::Text],
    );
    let (service, key, gate, stream) = parked_before_a_tool(happy, Arc::clone(&model)).await;
    let outcome = service
        .steer_input(
            9,
            &key,
            "t-photo",
            "what about this one?".to_owned(),
            vec![norte_code_wire::Attachment {
                path: photo.display().to_string(),
                blob: None,
                mime: "image/png".to_owned(),
                name: "photo.png".to_owned(),
                duration_ms: None,
                transcript: None,
            }],
        )
        .await
        .expect("steer");
    assert!(
        matches!(outcome, SteerOutcome::Injected),
        "the steer joins the parked turn"
    );

    assert!(
        release_and_finish(&gate, stream).await,
        "the turn should finish after the tool completes"
    );

    let requests = model.requests();
    assert_eq!(requests.len(), 2, "the turn made two requests");
    let steered_message = requests[1]
        .messages
        .iter()
        .find(|message| {
            message.role == Role::User
                && message
                    .parts
                    .iter()
                    .any(|part| matches!(part, norte::domain::part::Part::Media(_)))
        })
        .expect("the steered message carries its media");
    assert_eq!(
        steered_message.text(),
        "what about this one?",
        "text and media are one message"
    );
    assert!(
        service
            .lock_sessions()
            .get(&key)
            .expect("record")
            .live
            .pending_steers
            .is_empty(),
        "the applied steer leaves no pending copy"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn a_steer_with_a_blob_the_store_does_not_hold_is_refused() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "todo", &serde_json::json!({"todos": []}))
            .turn_text("done."),
    );
    let mut happy = spec("scripted");
    happy.capabilities.modalities = norte::ModalityCapabilities::new(
        [norte::Modality::Text, norte::Modality::Image],
        [norte::Modality::Text],
    );
    let (service, key, gate, stream) = parked_before_a_tool(happy, Arc::clone(&model)).await;
    let outcome = service
        .steer_input(
            9,
            &key,
            "t-photo",
            "look at this".to_owned(),
            vec![norte_code_wire::Attachment {
                path: String::new(),
                blob: Some("0".repeat(64)),
                mime: "image/png".to_owned(),
                name: "photo.png".to_owned(),
                duration_ms: None,
                transcript: None,
            }],
        )
        .await;
    let error = outcome.expect_err("the steer is refused");
    assert!(error.to_string().contains("was not found"), "{error}");
    assert!(
        service
            .lock_sessions()
            .get(&key)
            .expect("record")
            .live
            .pending_steers
            .is_empty(),
        "nothing was queued"
    );
    assert!(
        release_and_finish(&gate, stream).await,
        "the parked turn goes on unaffected"
    );
}

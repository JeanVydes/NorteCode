use super::super::*;

#[cfg(unix)]
#[tokio::test]
async fn a_read_through_an_escaping_symlink_is_denied_by_the_engine() {
    let base = std::env::temp_dir().join(format!(
        "norte-escape-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let outside = base.join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    std::fs::write(outside.join("secret"), "do not read").expect("secret");

    // The service takes its workspace root from the current directory, so
    // the symlink has to live in it.
    let root = std::env::current_dir().expect("working directory");
    let link = root.join(format!("norte-escape-link-{}.tmp", uuid::Uuid::new_v4()));
    std::os::unix::fs::symlink(&outside, &link).expect("symlink");

    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(
                call,
                "read",
                &serde_json::json!({ "path": link.join("secret").display().to_string() }),
            )
            .turn_text("done"),
    );
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory { model }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );

    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "read it".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let finished = events
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::ToolFinished(ToolFinishedEvent { error, .. }) => Some(error.clone()),
            _ => None,
        })
        .expect("the read should have been attempted and failed");
    let message = finished.unwrap_or_default();
    assert!(
        message.contains("outside the workspace root"),
        "the escape must be refused, not read: {message}"
    );

    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn configured_read_limit_is_enforced_by_the_registered_tool() {
    let path = std::env::current_dir()
        .expect("working directory")
        .join(format!("norte-read-limit-{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&path, "0123456789").expect("file");
    let mut config = config();
    config.tools.read_limits.max_file_bytes = 4;
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(
                call,
                "read",
                &serde_json::json!({ "path": path.display().to_string() }),
            )
            .turn_text("done"),
    );
    let service = Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory { model }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "read it".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let error = events
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::ToolFinished(ToolFinishedEvent { error, .. }) => error.clone(),
            _ => None,
        })
        .expect("the read should have been attempted");
    assert!(
        error.contains('4'),
        "the configured byte limit must reach the read tool: {error:?}"
    );
    let _ = std::fs::remove_file(&path);
}

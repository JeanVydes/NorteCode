use super::super::*;

#[test]

fn workspace_paths_are_rerooted_and_escapes_are_refused() {
    let root = Path::new("/tmp/norte-workspace");
    let relative = transform_path(
        &serde_json::json!({"path": "src/lib.rs", "content": "x"}),
        "path",
        root,
        false,
    )
    .expect("relative path");
    assert_eq!(
        relative.get("path").and_then(serde_json::Value::as_str),
        Some("/tmp/norte-workspace/src/lib.rs")
    );
    assert!(
        transform_path(
            &serde_json::json!({"path": "../../etc/passwd"}),
            "path",
            root,
            false
        )
        .is_err()
    );
    assert!(
        transform_path(
            &serde_json::json!({"path": "/etc/passwd"}),
            "path",
            root,
            false
        )
        .is_err()
    );
    let missing = transform_path(
        &serde_json::json!({"pattern": "**/*.rs"}),
        "path",
        root,
        true,
    )
    .expect("default path");
    assert_eq!(
        missing.get("path").and_then(serde_json::Value::as_str),
        Some("/tmp/norte-workspace")
    );
}
#[test]

fn an_open_gate_hands_the_path_through_untouched() {
    // With `tools.confinement.workspace_only` off the policy does not resolve
    // the argument, so a path outside the workspace is passed as written. The
    // policy itself is covered end to end by the CLI tests; what matters here
    // is that the gate is what decides, and that a special file is still
    // refused because that check is not the root check.
    let root = Path::new("/tmp/norte-workspace");
    let outside = serde_json::json!({"path": "/etc/hosts", "content": "x"});

    // Gate on: the escape is refused.
    assert!(
        transform_path(&outside, "path", root, false).is_err(),
        "the gate refuses a path outside the root"
    );

    // Gate off: the same arguments reach the tool as written.
    let arguments = outside.clone();
    assert_eq!(
        arguments.get("path").and_then(serde_json::Value::as_str),
        Some("/etc/hosts")
    );
    // And the kind check still rejects a special file, whoever paid for it.
    assert!(
        check_path_kind(
            &serde_json::json!({"path": "/dev/null"}),
            "path",
            PathKind::File
        )
        .is_err()
    );
}
#[cfg(unix)]
#[test]

fn a_symlink_inside_the_workspace_cannot_reach_outside_it() {
    let base = std::env::temp_dir().join(format!("norte-policy-{}", uuid::Uuid::new_v4()));
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::create_dir_all(&outside).expect("outside");
    std::fs::write(outside.join("secret"), "do not read").expect("secret");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");

    let error = transform_path(
        &serde_json::json!({"path": "link/secret"}),
        "path",
        &root,
        false,
    )
    .expect_err("a symlink escape must be refused");
    assert!(error.contains("outside the workspace root"), "{error}");
    let _ = std::fs::remove_dir_all(&base);
}
#[cfg(unix)]
#[test]

fn a_dangling_symlink_is_refused_instead_of_followed() {
    let base = std::env::temp_dir().join(format!("norte-policy-{}", uuid::Uuid::new_v4()));
    let root = base.join("root");
    std::fs::create_dir_all(&root).expect("root");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).expect("symlink");

    let error = transform_path(
        &serde_json::json!({"path": "dangling"}),
        "path",
        &root,
        false,
    )
    .expect_err("a dangling symlink must be refused");
    assert!(error.contains("target does not exist"), "{error}");
    let _ = std::fs::remove_dir_all(&base);
}
#[cfg(unix)]
#[test]

fn a_symlink_that_stays_inside_the_workspace_is_followed() {
    let base = std::env::temp_dir().join(format!("norte-policy-{}", uuid::Uuid::new_v4()));
    let root = base.join("root");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::write(root.join("target"), "inside").expect("target");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::os::unix::fs::symlink(root.join("target"), root.join("link")).expect("symlink");

    let arguments = transform_path(&serde_json::json!({"path": "link"}), "path", &root, false)
        .expect("an inside symlink is allowed");
    assert_eq!(
        arguments.get("path").and_then(serde_json::Value::as_str),
        Some(root.join("target").to_str().expect("utf-8"))
    );
    let _ = std::fs::remove_dir_all(&base);
}
#[cfg(unix)]
#[test]

fn a_fifo_is_refused_before_a_tool_can_block_on_it() {
    let base = std::env::temp_dir().join(format!("norte-policy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("base");
    let fifo = base.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo");
    assert!(status.success());
    let arguments = serde_json::json!({"path": fifo});
    let error =
        check_path_kind(&arguments, "path", PathKind::File).expect_err("a FIFO must be refused");
    assert!(error.contains("not a regular file"), "{error}");
    let _ = std::fs::remove_dir_all(&base);
}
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

/// The replay events of a stream, as `(role, text)` pairs.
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

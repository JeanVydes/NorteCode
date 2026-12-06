use super::super::*;

#[cfg(target_os = "linux")]
#[test]

fn the_command_sandbox_wraps_the_original_request_without_losing_it() {
    let workspace = PathBuf::from("/work");
    let arguments = serde_json::json!({
        "script": "echo hi",
        "shell": "sh",
        "cwd": "/work/sub",
        "env": {"A": "B"},
        "timeout_ms": 1_000
    });
    let wrapped = sandboxed_arguments(&arguments, &workspace, false, &[PathBuf::from("/cache")])
        .expect("wrap");
    let command = wrapped.as_object().expect("the request stays flat");
    assert_eq!(command["shell"], "sh");
    let script = command["script"].as_str().expect("script");
    assert!(
        script.starts_with("bwrap"),
        "the sandbox becomes the program: {script}"
    );
    let args: Vec<&str> = script.split_whitespace().collect();
    assert!(args.contains(&"--unshare-all"));
    assert!(args.contains(&"--cap-drop"));
    assert!(!args.contains(&"--share-net"));
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--chdir" && pair[1] == "/work/sub")
    );
    assert!(
        args.windows(3)
            .any(|pair| pair[0] == "--bind" && pair[1] == "/cache" && pair[2] == "/cache")
    );
    assert_eq!(wrapped["cwd"], "/work/sub");
    assert_eq!(wrapped["env"]["A"], "B");
    assert_eq!(wrapped["timeout_ms"], 1_000);

    // Same request, network allowed: the sandbox gains the sharing flag.
    let networked = sandboxed_arguments(&arguments, &workspace, true, &[]).expect("networked");
    let script = networked["script"].as_str().expect("script");
    assert!(
        script.split_whitespace().any(|word| word == "--share-net"),
        "the network is shared when asked: {script}"
    );

    // A program with arguments is a script too, so the only difference is what
    // the original text says. The sandbox still goes in front of it.
    let program = serde_json::json!({ "script": "cargo test --all" });
    let wrapped = sandboxed_arguments(&program, &workspace, false, &[]).expect("program");
    let script = wrapped["script"].as_str().expect("script");
    assert!(
        script.contains("cargo test --all"),
        "the original line survives: {script}"
    );

    // The typed path produces the same request the JSON path does.
    let request: ShellRequest = serde_json::from_value(arguments).expect("request");
    let wrapped = sandbox_request(&request, &workspace, false, &[]).expect("request wrap");
    let value = serde_json::to_value(&wrapped).expect("value");
    assert_eq!(sandbox_name(), "bwrap");
    assert!(
        value["script"]
            .as_str()
            .is_some_and(|script| script.starts_with("bwrap")),
        "the sandbox is the program now: {value}"
    );

    // A request with no script cannot be wrapped, and says so.
    let broken = serde_json::json!({ "shell": "sh" });
    assert!(sandboxed_arguments(&broken, &workspace, false, &[]).is_err());
    assert!(sandboxed_arguments(&broken, &workspace, false, &[]).is_err());
}
#[test]

fn the_macos_profile_limits_writes_and_the_network() {
    let profile = macos_profile(
        Path::new("/work"),
        false,
        &[PathBuf::from("/cache"), PathBuf::from("/tmp/a b")],
    )
    .expect("profile");
    assert!(profile.starts_with("(version 1)\n(allow default)\n"));
    assert!(profile.contains("(deny network*)"));
    assert!(profile.contains("(deny file-write*)"));
    assert!(profile.contains("(subpath \"/work\")"));
    assert!(profile.contains("(subpath \"/cache\")"));
    assert!(profile.contains("(subpath \"/tmp/a b\")"));
    assert!(profile.contains("(subpath \"/private/tmp\")"));
    assert!(profile.contains("(subpath \"/dev\")"));

    let online = macos_profile(Path::new("/work"), true, &[]).expect("online profile");
    assert!(!online.contains("(deny network*)"));

    assert!(macos_profile(Path::new("/work\n(allow default)"), false, &[]).is_err());
}
#[tokio::test]

async fn an_edit_snapshots_the_source_before_it_runs() {
    let target = std::env::current_dir()
        .expect("working directory")
        .join("target")
        .join(format!(
            "norte-code-edit-{}-{}.txt",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
    std::fs::write(&target, "one\ntwo\nthree\n").expect("editable file");
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(
                call,
                "edit",
                &serde_json::json!({
                    "path": target.display().to_string(),
                    "edits": [{"old": "two\n", "new": "TWO\n"}]
                }),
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

    let second = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "edit it".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let (arguments, source) = second
        .iter()
        .find_map(|event| match &event.kind {
            ServerEventKind::ToolStarted(ToolStartedEvent {
                tool,
                arguments,
                source,
                ..
            }) if tool == "edit" => Some((arguments.clone(), source.clone())),
            _ => None,
        })
        .expect("tool start");
    assert_eq!(
        arguments.expect("edit arguments")["path"],
        target.display().to_string()
    );
    assert_eq!(source.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!(
        std::fs::read_to_string(&target).expect("edited file"),
        "one\nTWO\nthree\n"
    );
    let _ = std::fs::remove_file(&target);
}
#[tokio::test]

async fn skills_and_tools_are_listed_over_the_protocol() {
    let service = service();
    let skills = drain(&service, ClientRequestKind::ListSkills).await;
    assert!(matches!(
        skills[0].kind,
        ServerEventKind::SkillList(SkillList { .. })
    ));
    let refreshed = drain(&service, ClientRequestKind::RefreshSkills).await;
    assert!(matches!(
        refreshed[0].kind,
        ServerEventKind::SkillsUpdated(SkillsUpdated { .. })
    ));
}
#[test]

fn configured_skill_limits_reach_discovery() {
    let mut config = config();
    config.skills.limits.max_body_bytes = 12_345;
    let workspace = std::env::current_dir().expect("working directory");
    let registry = super::skills::discover_skills(&config, &workspace);
    assert_eq!(registry.limits().max_body_bytes, 12_345);
}
#[tokio::test]

async fn shell_limits_from_config_reach_the_registered_tool() {
    let mut config = Config::default();
    config.tools.shell_limits = norte_code_protocol::config::ShellLimitsConfig {
        allow_indefinite: false,
        default_timeout_ms: 50,
        max_timeout_ms: 5_000,
    };
    let service = service_with(config);
    let registry = service.tools(None).expect("registry");
    let shell = registry
        .get(&norte::ToolName::new("shell").expect("name"))
        .expect("shell is registered");
    let context = ToolContext::new().with_call(CallId::new());
    let output = shell
        .execute(
            &context,
            &serde_json::json!({"script": "sleep 2", "timeout_ms": 0}),
        )
        .await
        .expect("tool result");
    let structured = output.structured.expect("structured");
    assert_eq!(
        structured["code"], "timeout",
        "the configured refusal and default bound reached the tool: {structured}"
    );
}
#[tokio::test]

async fn the_tool_list_is_sorted_so_a_count_and_a_reading_agree() {
    let statuses = service().tool_rules(None);
    assert!(!statuses.is_empty(), "the registry has tools");
    let mut sorted: Vec<String> = statuses.iter().map(|status| status.name.clone()).collect();
    sorted.sort();
    let listed: Vec<String> = statuses.iter().map(|status| status.name.clone()).collect();
    assert_eq!(listed, sorted, "the list reads down the names");
}
#[tokio::test]

async fn a_tool_named_in_both_lists_is_denied() {
    // Deny wins, and the tool list has to say so: naming a tool in both lists
    // is how a copied `allow` list keeps one tool out.
    let mut config = config();
    config.approvals.allow = vec!["write".to_owned()];
    config.approvals.deny = vec!["write".to_owned()];
    let service = service_with(config);
    let statuses = service.tool_rules(None);
    let write = statuses
        .iter()
        .find(|status| status.name == "write")
        .expect("write is registered");
    assert!(!write.allowed);
    assert_eq!(write.scope, RuleScope::Global);
}
#[tokio::test]

async fn a_plugin_tool_is_registered_beside_the_builtins() {
    let service = service();
    service.set_plugin_tools(vec![plugin_echo()]);
    let statuses = service.tool_rules(None);
    let echo = statuses
        .iter()
        .find(|status| status.name == "plugin_echo")
        .expect("the plugin tool is registered");
    assert!(echo.allowed);
}
#[tokio::test]

async fn a_disabled_plugin_tool_is_not_registered() {
    let mut config = config();
    config.tools.disabled = vec!["plugin_echo".to_owned()];
    let service = service_with(config);
    service.set_plugin_tools(vec![plugin_echo()]);
    let statuses = service.tool_rules(None);
    assert!(
        !statuses.iter().any(|status| status.name == "plugin_echo"),
        "a denied plugin tool is absent from the registry"
    );
}
#[tokio::test]

async fn a_withheld_tool_is_not_registered_at_all() {
    // Not registered means not in the schema the model is shown and not in the
    // registry a call is looked up in: the model cannot name it, and a call
    // that arrived anyway would find nothing to run.
    let mut config = config();
    config.tools.disabled = vec!["todo".to_owned(), "read".to_owned()];
    let service = service_with(config);
    let registry = service.tools(None).expect("registry");
    let names: Vec<String> = registry
        .specs()
        .iter()
        .map(|spec| spec.name.to_string())
        .collect();
    assert!(
        !names.iter().any(|name| name == "todo" || name == "read"),
        "a withheld tool is absent from the registry: {names:?}"
    );
    // And the ones nobody named are still there.
    assert!(names.iter().any(|name| name == "write"), "{names:?}");
}
#[tokio::test]

/// A scripted model that answers one text per turn, for a test that needs its
/// own config rather than the shared one.
async fn the_host_does_not_register_the_browser_tool() {
    let service = service_with(config());
    let registry = service.tools(None).expect("registry");
    let names: Vec<String> = registry
        .specs()
        .iter()
        .map(|spec| spec.name.to_string())
        .collect();
    assert!(
        !names.iter().any(|name| name == "browser_use"),
        "browser automation is a plugin now: {names:?}"
    );
}

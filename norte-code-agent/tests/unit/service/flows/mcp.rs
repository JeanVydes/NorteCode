use super::super::*;

#[tokio::test]
#[ignore = "starts a real MCP server over stdio; needs node and the network"]

async fn a_real_mcp_server_publishes_its_tools_into_the_service() {
    // The path a user takes: a server named in `mcpServers`, started at
    // startup, its tools in front of the model.
    let mut config = config();
    config.mcp_servers.insert(
        "everything".to_owned(),
        norte_code_config::McpServerConfig {
            command: "npx".to_owned(),
            args: vec![
                "-y".to_owned(),
                "@modelcontextprotocol/server-everything".to_owned(),
            ],
            ..norte_code_config::McpServerConfig::default()
        },
    );
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("done"));
    let service = Arc::new(
        Service::with_directory(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory { model }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            Arc::new(InMemoryDirectory::new()),
            "system",
        )
        .await
        .expect("service"),
    );

    let status = service.mcp_status();
    assert_eq!(status.len(), 1, "one server connected: {status:?}");
    let server = &status[0];
    assert_eq!(server.name, "everything");
    assert!(!server.tools.is_empty(), "the server published tools");
    // The names are the point of reporting them: they are what a person asks
    // the model for, and every one of them carries the namespace.
    assert!(
        server
            .tools
            .iter()
            .all(|tool| tool.starts_with("mcp__everything__")),
        "every tool is namespaced: {:?}",
        server.tools
    );

    // The tools are in the registry the engine reads, with the namespace.
    let registry = service.tools(None).expect("registry");
    let specs = registry.specs();
    let names: Vec<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
    assert!(
        names
            .iter()
            .any(|name| name.starts_with("mcp__everything__")),
        "an MCP tool is registered: {names:?}"
    );
    assert!(
        service.mcp_failures().is_empty(),
        "no server failed: {:?}",
        service.mcp_failures()
    );
}
#[tokio::test]

async fn mcp_status_is_available_through_the_service_wire() {
    let (service, _model) = scripted_service(spec("scripted"), &["ok"]);
    let events = drain(&service, ClientRequestKind::ListMcp).await;
    assert!(events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::McpList (McpList {
            ref servers,
            ref failures
        }) if servers.is_empty() && failures.is_empty()
    )));
}

#[tokio::test]
async fn reconcile_reuses_only_identical_mcp_connections_and_revokes_old_handles() {
    use super::super::super::mcp::{McpServer, McpServers};
    let mut profile = config();
    let id = profile.id.clone();
    // Remote entries are unsupported by this fixture transport: a reconnect would
    // fail before any network call. Seed a benign in-memory echoed function instead.
    let first = norte_code_config::McpServerConfig {
        url: Some("https://fixture.invalid/primary".into()),
        ..Default::default()
    };
    let sibling = norte_code_config::McpServerConfig {
        url: Some("https://fixture.invalid/other".into()),
        ..Default::default()
    };
    profile.mcp_servers = BTreeMap::from([
        ("first".into(), first.clone()),
        ("sibling".into(), sibling.clone()),
    ]);
    let timeout = Duration::from_millis(profile.mcp_limits.request_timeout_ms);
    let (service, _) = scripted_service_with_config(profile.clone(), spec("scripted"), &[]);
    let make = |name, c| {
        McpServer::connected(
            &service.configuration,
            &id,
            name,
            c,
            timeout,
            vec![plugin_echo()],
            vec![],
        )
    };
    let initial = make("first", &first);
    let kept = make("sibling", &sibling);
    let generation = initial.generation();
    let sibling_generation = kept.generation();
    let stale = Arc::clone(&initial.tools[0]);
    service.mcp_servers.write().expect("pool").insert(
        id.clone(),
        McpServers {
            servers: vec![initial, kept],
            failures: vec![],
        },
    );
    assert_eq!(service.reload_mcp().await, 2);
    assert_eq!(
        service.mcp_servers.read().unwrap()[&id].servers[0].generation(),
        generation
    );
    assert!(
        stale
            .execute(&ToolContext::new(), &serde_json::json!({}))
            .await
            .is_ok()
    );
    let prior = service.configuration_revision();
    assert_eq!(service.set_mcp_active("first", false), Some(false));
    assert!(service.configuration_revision() > prior);
    assert_eq!(service.set_mcp_active("first", true), Some(true));
    assert!(
        stale
            .execute(&ToolContext::new(), &serde_json::json!({}))
            .await
            .is_err()
    );
    let before_change = service.mcp_servers.read().unwrap()[&id].servers[0].tools[0].clone();
    profile
        .mcp_servers
        .get_mut("first")
        .unwrap()
        .allow
        .push("narrow".into());
    let active = service
        .configuration
        .edit(|state| {
            state.set_profiles(profile.clone(), BTreeMap::new());
            Ok(())
        })
        .unwrap();
    assert!(
        before_change
            .execute(&ToolContext::new(), &serde_json::json!({}))
            .await
            .is_err()
    );
    service.retire_changed_mcp(&active);
    assert_eq!(service.reload_mcp().await, 1);
    let pool = service.mcp_servers.read().unwrap();
    let next = &pool[&id];
    assert_eq!(next.servers[0].generation(), sibling_generation);
    assert_eq!(next.failures.len(), 1);
    assert_eq!(next.failures[0].0, "first");
}

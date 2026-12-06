use super::super::*;

#[tokio::test]
#[ignore = "starts a real MCP server over stdio; needs node and the network"]

async fn a_real_mcp_server_publishes_its_tools_into_the_service() {
    // The path a user takes: a server named in `mcpServers`, started at
    // startup, its tools in front of the model.
    let mut config = config();
    config.mcp_servers.insert(
        "everything".to_owned(),
        norte_code_protocol::config::McpServerConfig {
            command: "npx".to_owned(),
            args: vec![
                "-y".to_owned(),
                "@modelcontextprotocol/server-everything".to_owned(),
            ],
            ..norte_code_protocol::config::McpServerConfig::default()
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

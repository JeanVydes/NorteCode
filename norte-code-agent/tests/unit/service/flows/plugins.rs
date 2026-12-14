use super::super::*;

#[tokio::test]

async fn a_disabled_plugin_message_switch_leaves_the_tool_result_unchanged() {
    let (service, model) = plugin_message_service(false);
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
        &event.kind,
        ServerEventKind::PluginMessageInjected(PluginMessageInjected { .. })
    )));
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::PluginMessageRejected(PluginMessageRejected {
            reason: norte_code_wire::PluginMessageRejection::Disabled,
            ..
        })
    )));
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::ToolFinished (ToolFinishedEvent {
            output: Some(output),
            ..
        }) if output == "{\"ok\":true}"
    )));
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    assert!(!user_texts(&requests[1]).contains(&"from plugin".to_owned()));
}

#[tokio::test]
async fn withdrawing_one_plugin_publication_does_not_leave_tools_or_merge_its_routes_into_files() {
    let (service, _) = scripted_service(spec("scripted"), &["hello"]);
    let file = catalog();
    let mut model = file.all_models()[0].clone();
    model.id = "plugin-only".into();
    let offered = norte_code_wire::catalog::Models {
        models: vec![model],
    };
    let tool = plugin_echo();
    let name = tool.name().to_owned();
    service
        .initialize_plugin_resources(
            file.clone(),
            vec![tool],
            BTreeMap::from([(name.clone(), "fixture".into())]),
            norte_code_wire::catalog::Providers::default(),
            offered,
        )
        .unwrap();
    let old = service.configuration.active();
    assert_eq!(
        old.plugin_origins().get(&name).map(String::as_str),
        Some("fixture")
    );
    assert!(old.catalog().find("test", "plugin-only").is_some());
    assert!(file.find("test", "plugin-only").is_none());
    service
        .publish_plugin_resources(
            vec![],
            BTreeMap::new(),
            norte_code_wire::catalog::Providers::default(),
            norte_code_wire::catalog::Models::default(),
        )
        .unwrap();
    let current = service.configuration.active();
    assert!(current.revision() > old.revision());
    assert!(current.plugin_tools().is_empty() && current.plugin_origins().is_empty());
    assert!(current.catalog().find("test", "plugin-only").is_none());
    assert!(current.catalog().find("test", "scripted").is_some());
    assert!(old.catalog().find("test", "plugin-only").is_some());
}

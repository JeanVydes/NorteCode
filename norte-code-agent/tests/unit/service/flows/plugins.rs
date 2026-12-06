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

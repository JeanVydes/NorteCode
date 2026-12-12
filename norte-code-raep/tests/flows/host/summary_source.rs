//! An ordinary scripted turn creates a real, benign tool observation. Only the
//! separately authorized summary uses the real vendor adapter, on loopback.
use super::*;
use norte_code_agent::provider::{
    BudgetedSummaryModel, ModelFactory, ModelSpec, SummaryRefusal, VendorModels,
};
use norte_code_wire::{
    HistoryItemKind, HistoryWindowOutcome, HistoryWindowRequest, HistoryWindowVersion,
};
use norte_testing::files_server::{Answer, Server};

struct FixtureModel(Arc<norte_testing::ScriptedModel>);
impl ModelFactory for FixtureModel {
    fn build(
        &self,
        _: &ModelSpec,
        _: &norte::Capabilities,
    ) -> Result<Arc<dyn norte::Model>, norte_code_agent::ServiceError> {
        Ok(self.0.clone())
    }
    fn budgeted_summary(&self, spec: &ModelSpec) -> Result<BudgetedSummaryModel, SummaryRefusal> {
        VendorModels.budgeted_summary(spec)
    }
}
pub(super) async fn history(
    host: &NorteCodeRaepHost,
    session: &str,
) -> Vec<norte_code_wire::HistoryItemPayload> {
    let page = host
        .service()
        .transcript_window(
            &SessionKey::new(session),
            HistoryWindowRequest {
                pagination: HistoryWindowVersion::ItemsV2,
                limit: 32,
                include_rewound: false,
                cursor: None,
            },
        )
        .await
        .unwrap();
    let HistoryWindowOutcome::Page { items, .. } = page.outcome else {
        panic!("fixture history must be complete")
    };
    items
}
pub(super) async fn fixture(
    declare: bool,
    grant: bool,
) -> (Arc<NorteCodeRaepHost>, String, String, Server) {
    let mut sse = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    sse.body = [
      r#"{"type":"message_start","message":{"usage":{"input_tokens":4}}}"#,
      r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#,
      r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
      r#"{"type":"content_block_stop","index":0}"#,
      r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
      r#"{"type":"message_stop"}"#,
    ].map(|v| format!("data: {v}\n\n")).concat().into_bytes();
    let server = Server::start(vec![Answer::json(r#"{"input_tokens":4}"#), sse]);
    let mut spec = scripted_spec();
    spec.schema = norte_code_wire::catalog::WireSchema::Anthropic;
    spec.auth = Some(norte_code_wire::catalog::AuthKind::Disabled);
    spec.endpoint = server.base.clone();
    spec.capabilities = norte::Capabilities::builder()
        .input(norte::Modality::Text)
        .output(norte::Modality::Text)
        .streaming(norte::StreamingGranularity::Delta)
        .max_output(4096)
        .max_context(65536)
        .build();
    spec.capabilities
        .generation
        .supported
        .insert(norte::SupportedParam::MaxOutputTokens);
    let reference = norte::ModelRef::new("test".parse().unwrap(), "scripted".parse().unwrap());
    let model = Arc::new(
        norte_testing::ScriptedModel::new(reference)
            .turn_tool_call(norte::CallId::new(), "plugin_echo", &json!({}))
            .turn_text("ordinary reply only"),
    );
    let service = test_service(Some(spec), FixtureModel(model));
    let host = Arc::new(host_with_scope(
        Arc::new(Paused::default()),
        declare,
        grant,
        service,
    ));
    host.service().set_plugin_tools(vec![plugin_echo()]);
    let session = attach_session(&host).await;
    host.handle(user_input(
        &session,
        "fixture",
        1,
        json!({"prompt":"ordinary input only"}),
    ))
    .await
    .unwrap();
    let rows = history(&host, &session).await;
    let source = rows
        .into_iter()
        .find(|r| r.kind == Some(HistoryItemKind::ToolResult))
        .and_then(|r| r.id)
        .expect("actual tool result");
    (host, session, source, server)
}
pub(super) async fn assert_dispatch(server: &Server) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while server.recorded().len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("count and generation");
    let requests = server.recorded();
    let [count, generation] = requests.as_slice() else {
        panic!("expected one native count and one generation")
    };
    assert_eq!(count.path(), "/messages/count_tokens");
    assert_eq!(generation.path(), "/messages");
    let count: Value = serde_json::from_slice(&count.body).unwrap();
    let generation: Value = serde_json::from_slice(&generation.body).unwrap();
    assert_eq!(count["messages"], generation["messages"]);
    let input = count["messages"].to_string();
    assert!(input.contains("plugin says hi"));
    assert!(!input.contains("ordinary input only") && !input.contains("ordinary reply only"));
    assert_eq!(generation["max_tokens"], 8);
    assert!(generation.get("tools").is_none());
}

//! The public vendor factory, including its native counter and final dispatch.
use super::super::{ModelFactory as _, ModelSpec, SummaryRefusal, VendorModels};
use futures_util::TryStreamExt as _;
use norte::{
    Capabilities, Message, Modality, ModelRef, ModelRequest, StreamingGranularity, SupportedParam,
};
use norte_code_config::{ApiKey, ProviderHttpConfig};
use norte_code_wire::catalog::{AuthKind, WireSchema};
use norte_testing::files_server::{Answer, Recorded, Server};
use std::sync::Arc;

fn fixture(server: &Server) -> Result<(ModelSpec, ModelRequest), norte::Error> {
    let model = ModelRef::new("fixture".parse()?, "receipt".parse()?);
    let mut caps = Capabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .streaming(StreamingGranularity::Delta)
        .max_output(8)
        .max_context(12)
        .build();
    caps.generation
        .supported
        .insert(SupportedParam::MaxOutputTokens);
    let spec = ModelSpec {
        provider: "fixture".into(),
        model: "receipt".into(),
        endpoint: server.base.clone(),
        api_key: ApiKey::new(String::new()),
        auth: Some(AuthKind::Disabled),
        schema: WireSchema::Anthropic,
        capabilities: caps,
        quirks: norte::http::Quirks::default(),
        headers: std::collections::BTreeMap::new(),
        http: ProviderHttpConfig {
            connect_max_retries: 4,
            ..ProviderHttpConfig::default()
        },
    };
    let mut request = ModelRequest::new(model, vec![Message::user("fixture only")]);
    request.params.max_output_tokens = Some(8);
    Ok((spec, request))
}
#[tokio::test]
async fn vendor_summary_opens_once_with_the_exact_counted_prompt_and_holds_admission()
-> Result<(), Box<dyn std::error::Error>> {
    let mut sse = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    sse.body = [
        r#"{"type":"message_start","message":{"usage":{"input_tokens":4}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        r#"{"type":"message_stop"}"#,
    ].map(|data| format!("data: {data}\n\n")).concat().into_bytes();
    let server = Server::start(vec![Answer::json(r#"{"input_tokens":4}"#), sse]);
    let (spec, r) = fixture(&server)?;
    let count_lease = Arc::new(());
    let generation_lease = Arc::new(());
    let counted = VendorModels
        .budgeted_summary(&spec)?
        .prepare(r, 4, 8)?
        .count(|| Some(count_lease.clone()))
        .await?;
    assert_eq!(Arc::strong_count(&count_lease), 1);
    assert_eq!(counted.input_tokens(), 4);
    let mut stream = counted.generate(|| Some(generation_lease.clone())).await?;
    assert_eq!(Arc::strong_count(&generation_lease), 2);
    let mut stopped = false;
    while let Some(event) = stream.try_next().await? {
        stopped |= matches!(event, norte::StreamEvent::Finish(norte::FinishReason::Stop));
    }
    assert!(stopped);
    drop(stream);
    assert_eq!(Arc::strong_count(&generation_lease), 1);
    let seen = server.recorded();
    assert_eq!(
        seen.iter().map(Recorded::path).collect::<Vec<_>>(),
        ["/messages/count_tokens", "/messages"]
    );
    let [count, generate] = seen.as_slice() else {
        return Err("expected two requests".into());
    };
    let c: serde_json::Value = serde_json::from_slice(&count.body)?;
    let g: serde_json::Value = serde_json::from_slice(&generate.body)?;
    assert_eq!(c["model"], g["model"]);
    assert_eq!(c["messages"], g["messages"]);
    assert_eq!(g["max_tokens"], 8);
    assert!(g.get("tools").is_none());
    Ok(())
}

#[tokio::test]
async fn vendor_summary_fails_closed_on_denial_wire_shape_and_native_limits()
-> Result<(), Box<dyn std::error::Error>> {
    let server = Server::start(vec![
        Answer::json(r#"{"input_tokens":0}"#),
        Answer::json(r#"{"input_tokens":5}"#),
    ]);
    let (mut spec, r) = fixture(&server)?;
    spec.schema = WireSchema::OpenAI;
    assert!(matches!(
        VendorModels.budgeted_summary(&spec),
        Err(SummaryRefusal::NoCounter)
    ));
    spec.schema = WireSchema::Responses;
    assert!(matches!(
        VendorModels.budgeted_summary(&spec),
        Err(SummaryRefusal::NoCounter)
    ));
    spec.schema = WireSchema::Anthropic;
    let port = || VendorModels.budgeted_summary(&spec);
    let mut wrong = r.clone();
    wrong.model.model = "different".parse()?;
    assert!(matches!(
        port()?.prepare(wrong, 4, 8),
        Err(SummaryRefusal::ModelMismatch)
    ));
    let mut shaped = r.clone();
    shaped
        .messages
        .push(Message::assistant("no second message"));
    assert!(matches!(
        port()?.prepare(shaped, 4, 8),
        Err(SummaryRefusal::Shape)
    ));
    assert!(matches!(
        port()?.prepare(r.clone(), 4, 7),
        Err(SummaryRefusal::Budget)
    ));
    assert!(matches!(
        port()?.prepare(r.clone(), 4, 8)?.count(|| None::<()>).await,
        Err(SummaryRefusal::Denied)
    ));
    assert!(server.recorded().is_empty());
    let counted = port()?.prepare(r.clone(), 4, 8)?.count(|| Some(())).await?;
    assert_eq!(counted.input_tokens(), 0);
    assert!(matches!(
        counted.generate(|| None::<()>).await,
        Err(SummaryRefusal::Denied)
    ));
    assert!(matches!(
        port()?.prepare(r, 100, 8)?.count(|| Some(())).await,
        Err(SummaryRefusal::Budget)
    ));
    let seen = server.recorded();
    assert_eq!(
        seen.iter().map(Recorded::path).collect::<Vec<_>>(),
        ["/messages/count_tokens"; 2]
    );
    Ok(())
}
#[tokio::test]
async fn vendor_summary_never_retries_count_or_generation() -> Result<(), Box<dyn std::error::Error>>
{
    for fail_count in [false, true] {
        let mut replies = Vec::new();
        if !fail_count {
            replies.push(Answer::json(r#"{"input_tokens":1}"#));
        }
        replies.push(Answer::status("503 Service Unavailable").with_header("retry-after", "0"));
        let server = Server::start(replies);
        let (spec, r) = fixture(&server)?;
        let counted = VendorModels
            .budgeted_summary(&spec)?
            .prepare(r, 4, 8)?
            .count(|| Some(()))
            .await;
        if fail_count {
            assert!(matches!(counted, Err(SummaryRefusal::Count)));
            assert_eq!(server.recorded().len(), 1);
        } else {
            assert!(matches!(
                counted?.generate(|| Some(())).await,
                Err(SummaryRefusal::Generation)
            ));
            assert_eq!(server.recorded().len(), 2);
        }
    }
    Ok(())
}

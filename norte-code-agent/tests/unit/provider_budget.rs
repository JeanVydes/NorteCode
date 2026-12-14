//! The public vendor factory, including its native counter and final dispatch.
use super::super::{ModelFactory as _, ModelSpec, SummaryRefusal, VendorModels};
use futures_util::TryStreamExt as _;
use norte::{
    GenerationCapabilities, GenerationSupport, Message, Modality, ModelRef, ModelRequest,
    StreamingGranularity, SupportedParam,
};
use norte_code_config::{ApiKey, ProviderHttpConfig};
use norte_code_wire::catalog::{AuthKind, WireSchema};
use norte_testing::files_server::{Answer, Recorded, Server};
use std::sync::Arc;

/// The test service accepts plain text and an explicit output ceiling.
pub(super) fn summary_capabilities() -> norte::Result<GenerationCapabilities> {
    GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .streaming(StreamingGranularity::Delta)
        .max_output(8)
        .max_context(12)
        .generation(
            GenerationSupport::builder()
                .supported(SupportedParam::MaxOutputTokens)
                .build(),
        )
        .build()
}

fn fixture(server: &Server) -> Result<(ModelSpec, ModelRequest), norte::Error> {
    let model = ModelRef::new("fixture".parse()?, "receipt".parse()?);
    let spec = ModelSpec {
        provider: "fixture".into(),
        model: "receipt".into(),
        endpoint: server.base.clone(),
        api_key: ApiKey::new(String::new()),
        auth: Some(AuthKind::Disabled),
        schema: WireSchema::Anthropic,
        capabilities: summary_capabilities()?,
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
fn successful_generation() -> Answer {
    let mut sse = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    sse.body = [
        r#"{"type":"message_start","message":{"usage":{"input_tokens":4}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        r#"{"type":"message_stop"}"#,
    ].map(|data| format!("data: {data}\n\n")).concat().into_bytes();
    sse
}

#[tokio::test]
async fn vendor_summary_opens_once_with_the_exact_counted_prompt_and_holds_admission()
-> Result<(), Box<dyn std::error::Error>> {
    let server = Server::start(vec![
        Answer::json(r#"{"input_tokens":4}"#),
        successful_generation(),
    ]);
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
async fn responses_count_uses_only_the_admitted_wire_route()
-> Result<(), Box<dyn std::error::Error>> {
    let server = Server::start(vec![Answer::json(r#"{"input_tokens":3}"#)]);
    let (mut spec, request) = fixture(&server)?;
    spec.schema = WireSchema::Responses;
    let prepare = |r| VendorModels.budgeted_summary(&spec)?.prepare(r, 4, 8);
    assert!(matches!(
        prepare(request.clone())?.count(|| None::<()>).await,
        Err(SummaryRefusal::Denied)
    ));
    assert!(server.recorded().is_empty());
    let counted = prepare(request)?.count(|| Some(())).await?;
    assert_eq!(counted.input_tokens(), 3);
    let seen = server.recorded();
    assert_eq!(
        seen.iter().map(Recorded::path).collect::<Vec<_>>(),
        ["/responses/input_tokens"]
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

#[tokio::test]
async fn scoped_final_send_observes_revocation_after_preparation_and_is_single_use()
-> Result<(), Box<dyn std::error::Error>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    for authorized in [false, true] {
        let server = Server::start(vec![Answer::json(r#"{"input_tokens":4}"#)]);
        let (spec, req) = fixture(&server)?;
        let live = Arc::new(AtomicBool::new(true));
        let open = live.clone();
        let port = super::one_shot(&spec, |inner| {
            Arc::new(super::scoped::Scoped::new(inner, move || {
                open.load(Ordering::SeqCst).then_some(())
            }))
        })?;
        let counted = port.prepare(req, 4, 8)?;
        // This barrier is inside the pre-encoding host admission. Retirement therefore
        // happens strictly after preparation but before the native count reaches HTTP.
        let check = counted
            .count(|| {
                live.store(authorized, Ordering::SeqCst);
                Some(())
            })
            .await;
        if authorized {
            let result = check?.generate(|| Some(())).await;
            assert!(
                result.is_err(),
                "one permit may not forward the subsequent generation"
            );
        } else {
            assert!(check.is_err());
        }
        let seen = server.recorded();
        assert_eq!(seen.len(), usize::from(authorized));
        if let Some(r) = seen.first() {
            assert_eq!(r.path(), "/messages/count_tokens");
            let body: serde_json::Value = serde_json::from_slice(&r.body)?;
            assert!(body.get("tools").is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn scoped_final_send_fences_a_real_generation_and_never_retries()
-> Result<(), Box<dyn std::error::Error>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::oneshot;
    for (authorized, status) in [
        (false, "200 OK"),
        (true, "200 OK"),
        (true, "503 Service Unavailable"),
        (true, "307 Temporary Redirect"),
    ] {
        let response = if status == "200 OK" {
            successful_generation()
        } else {
            Answer::status(status)
                .with_header("location", "/unexpected")
                .with_header("retry-after", "0")
        };
        let server = Server::start(vec![response]);
        let (spec, request) = fixture(&server)?;
        let live = Arc::new(AtomicBool::new(true));
        let open = live.clone();
        let policy = ProviderHttpConfig {
            connect_max_retries: 0,
            ..spec.http
        };
        let port = super::build_vendor(&spec, &spec.capabilities, &policy, |tr| {
            Arc::new(super::scoped::Scoped::new(tr, move || {
                open.load(Ordering::SeqCst).then_some(())
            }))
        })?
        .model;
        let (ready, prepared) = oneshot::channel();
        let (release, resume) = oneshot::channel();
        let run = tokio::spawn(async move {
            let next = port.stream(request.clone());
            ready.send(()).unwrap();
            resume.await.unwrap();
            let result = next.await;
            if authorized && status == "200 OK" {
                let mut stream = result.expect("authorized fixture opens");
                let mut stopped = false;
                while let Some(event) = stream.try_next().await.expect("valid fixture SSE") {
                    stopped |=
                        matches!(event, norte::StreamEvent::Finish(norte::FinishReason::Stop));
                }
                assert!(stopped);
            } else {
                assert!(result.is_err());
            }
            assert!(port.stream(request).await.is_err());
        });
        prepared.await?;
        live.store(authorized, Ordering::SeqCst);
        release.send(()).unwrap();
        run.await?;
        let seen = server.recorded();
        assert_eq!(seen.len(), usize::from(authorized));
        if let Some(r) = seen.first() {
            assert_eq!(r.path(), "/messages");
            let body: serde_json::Value = serde_json::from_slice(&r.body)?;
            assert!(body.get("tools").is_none());
        }
    }
    Ok(())
}

//! Local HTTP observations, not a claim about an LLM generating a summary.
use super::{budget_tests::summary_capabilities, transport};
use norte::http::{AuthScheme, Endpoint, ServiceBinding, VendorProfile};
use norte::openai::{OpenAiResponses, WIRE_RESPONSES};
use norte::token_count::TokenCounter;
use norte::{Message, Model, ModelRequest};
use norte_code_config::ProviderHttpConfig;
use norte_testing::files_server::{Answer, Recorded, Server};
use serde_json::Value;

fn fixture(server: &Server) -> Result<(OpenAiResponses, ModelRequest), Box<dyn std::error::Error>> {
    let profile = VendorProfile::builder()
        .provider("fixture")
        .wire(WIRE_RESPONSES)
        .base_url(&server.base)
        .auth(AuthScheme::bearer("fixture-only"))
        .endpoint(Endpoint::CountTokens, "fixture/count")
        .endpoint(Endpoint::Responses, "fixture/stream")
        .build()?;
    let policy = ProviderHttpConfig {
        connect_max_retries: 0,
        ..ProviderHttpConfig::default()
    };
    let binding = ServiceBinding::builder(profile)
        .transport(transport(&policy)?)
        .build()?
        .bind_model("configured-fixture")?;
    let port = OpenAiResponses::new(binding, summary_capabilities()?)?;
    let mut r = ModelRequest::new(
        port.reference().clone(),
        vec![Message::user("observed final request")],
    );
    r.params.max_output_tokens = Some(8);
    Ok((port, r))
}

#[tokio::test]
async fn exactly_two_http_requests_for_count_and_opening_stream()
-> Result<(), Box<dyn std::error::Error>> {
    let server = Server::start(vec![
        Answer::json(r#"{"input_tokens":5}"#),
        Answer::status("200 OK").with_header("content-type", "text/event-stream"),
    ]);
    let (port, r) = fixture(&server)?;
    assert_eq!(port.count_input_tokens(&r).await?, 5);
    drop(port.stream(r).await?);
    let seen = server.recorded();
    assert_eq!(
        seen.iter().map(Recorded::path).collect::<Vec<_>>(),
        ["/fixture/count", "/fixture/stream"]
    );
    let count: Value = serde_json::from_slice(&seen[0].body)?;
    let stream: Value = serde_json::from_slice(&seen[1].body)?;
    assert_eq!(count["input"], stream["input"]);
    assert_eq!(count["model"], stream["model"]);
    assert_eq!(stream["max_output_tokens"], 8);
    Ok(())
}

#[tokio::test]
async fn redirects_and_retry_responses_do_not_send_another_request()
-> Result<(), Box<dyn std::error::Error>> {
    for status in [
        "307 Temporary Redirect",
        "429 Too Many Requests",
        "503 Service Unavailable",
    ] {
        for generation in [false, true] {
            let server = Server::start(vec![
                Answer::status(status)
                    .with_header("location", "/unexpected")
                    .with_header("retry-after", "0"),
            ]);
            let (port, r) = fixture(&server)?;
            if generation {
                assert!(port.stream(r).await.is_err());
            } else {
                assert!(port.count_input_tokens(&r).await.is_err());
            }
            let seen = server.recorded();
            let expected = if generation {
                "/fixture/stream"
            } else {
                "/fixture/count"
            };
            assert_eq!(
                seen.iter().map(Recorded::path).collect::<Vec<_>>(),
                [expected]
            );
        }
    }
    Ok(())
}

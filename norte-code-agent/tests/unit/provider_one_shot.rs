//! Local HTTP observations, not a claim about an LLM generating a summary.
use super::transport;
use norte::http::{Endpoint, WireAdapter};
use norte::openai::{OpenAiResponses, openai_responses_profile};
use norte::token_count::TokenCounter;
use norte::{Capabilities, Message, Model, ModelRef, ModelRequest};
use norte_code_config::ProviderHttpConfig;
use norte_testing::files_server::{Answer, Recorded, Server};
use serde_json::Value;

fn fixture(server: &Server) -> Result<(OpenAiResponses, ModelRequest), Box<dyn std::error::Error>> {
    let mut profile = openai_responses_profile("fixture-only")?
        .with_endpoint(Endpoint::CountTokens, "fixture/count")
        .with_endpoint(Endpoint::Responses, "fixture/stream");
    profile.base_url = server.base.parse()?;
    let model = ModelRef::new(profile.provider.clone(), "configured-fixture".parse()?);
    let policy = ProviderHttpConfig {
        connect_max_retries: 0,
        ..ProviderHttpConfig::default()
    };
    let port = OpenAiResponses::new(model.clone(), profile, Capabilities::default())?
        .with_transport(transport(&policy)?);
    let mut r = ModelRequest::new(model, vec![Message::user("observed final request")]);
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

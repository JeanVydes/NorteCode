use super::*;

#[test]
fn builds_session_paths_with_the_id_encoded() {
    assert_eq!(
        Endpoint::Session { id: "a b" }.path(),
        "/raep/v1/sessions/a%20b"
    );
    assert_eq!(
        Endpoint::SessionCommands { id: "s" }.path(),
        "/raep/v1/sessions/s/commands"
    );
    assert_eq!(
        Endpoint::SessionEvents(SessionEventsRequest {
            session: "s",
            agent: Some("norte-code"),
        })
        .path(),
        "/raep/v1/sessions/s/events?create_if_missing=false&agent_id=norte-code"
    );
}

#[test]
fn an_endpoint_with_a_request_carries_it_as_the_body() {
    let endpoint = Endpoint::CreateSession(CreateSessionRequest {
        agent_id: "norte-code".to_owned(),
        title: Some("hi".to_owned()),
        agent_override: None,
    });
    let body = endpoint.body().expect("body").expect("some body");
    assert_eq!(body["agent_id"], "norte-code");
    assert_eq!(body["title"], "hi");

    assert!(Endpoint::Info.body().expect("body").is_none());
}

#[test]
fn a_base_path_is_preserved() {
    let client = RestClient::new("https://example.test/raep-proxy/", "").expect("client");
    assert_eq!(
        client.url(&Endpoint::SessionCommands { id: "s" }),
        "https://example.test/raep-proxy/raep/v1/sessions/s/commands"
    );
}

#[test]
fn a_rejected_url_is_not_a_client() {
    assert!(RestClient::new("ftp://example.com", "").is_err());
    assert!(RestClient::new("http://example.com?x=1", "").is_err());
    assert!(RestClient::new("http://example.com", "token").is_ok());
}

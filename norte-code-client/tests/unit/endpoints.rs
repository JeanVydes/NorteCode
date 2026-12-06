use super::*;

#[test]

fn encodes_session_path_segments_without_reinterpreting_slashes() {
    assert_eq!(
        percent_encode("provider/session 1"),
        "provider%2Fsession%201"
    );
}
#[test]

fn extracts_session_from_session_scoped_requests() {
    let request = ClientRequest {
        request_id: 1,
        kind: ClientRequestKind::CancelTurn {
            session: SessionKey::new("session-1"),
        },
    };
    assert_eq!(session_from_request(&request).as_deref(), Some("session-1"));
}
#[test]

fn leaves_connection_scoped_requests_without_a_session() {
    let request = ClientRequest {
        request_id: 1,
        kind: ClientRequestKind::ListSessions,
    };
    assert_eq!(session_from_request(&request), None);
}
#[test]

fn prefixes_bearer_tokens_without_redacting_the_value() {
    let client = RemoteClient::new("http://localhost:8080", Some("secret-token"), None)
        .expect("valid bearer token");
    assert_eq!(
        client
            .bearer_token
            .as_ref()
            .and_then(|value| value.to_str().ok()),
        Some("Bearer secret-token")
    );
}
#[test]

fn event_stream_url_uses_the_session_agent() {
    let client = RemoteClient::new("http://localhost:8787", None, None).expect("client");
    client.set_session_agent("session 1", "agent/one");

    assert_eq!(
        client.events_url("session 1"),
        "http://localhost:8787/raep/v1/sessions/session%201/events?agent_id=agent%2Fone"
    );
}
#[test]

fn session_resource_agent_is_used_for_later_reconnects() {
    let client = RemoteClient::new("http://localhost:8787", None, None).expect("client");
    let summary = norte_code_wire::SessionSummary {
        session_id: "child-session".to_owned(),
        agent: Some(norte_code_wire::AgentRef {
            id: "norte-code-subagent".to_owned(),
            version: "test".to_owned(),
        }),
        ..norte_code_wire::SessionSummary::default()
    };

    client.remember_session_agent(&summary);

    assert_eq!(
        client.events_url("child-session"),
        "http://localhost:8787/raep/v1/sessions/child-session/events?agent_id=norte-code-subagent"
    );
}
#[test]

fn serializes_remote_service_requests_with_protocol_tags() {
    let request = ClientRequest {
        request_id: 7,
        kind: ClientRequestKind::ListTelemetry {
            query: norte_code_wire::request_query::RequestQuery::default(),
        },
    };
    let value = serde_json::to_value(request).expect("request serializes");
    assert_eq!(value["kind"]["type"], "list_telemetry");
}

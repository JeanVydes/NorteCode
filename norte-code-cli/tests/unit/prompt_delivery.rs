use super::*;

#[test]
fn ambiguous_submission_is_neither_a_rejection_nor_a_cancellation() {
    let error = failure(PromptError::OutcomeUnknown);
    assert_eq!(error.kind, FailureKind::OutcomeUnknown);
    assert!(error.to_json().contains("outcome_unknown"));
}

#[test]
fn refusal_diagnostics_are_never_rendered_from_remote_codes() {
    use raep_types_v2::{ErrorCode, StandardErrorCode};
    let error = failure(PromptError::Failed(ErrorCode::Standard(
        StandardErrorCode::BackendFailure,
    )));
    assert_eq!(error.kind, FailureKind::Runtime);
    assert_eq!(error.message, "execution failed");
    assert!(error.session.is_none());
}

#[test]
fn invalid_headless_input_never_opens_a_session_or_reaches_the_service() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = raep_net::Endpoint::new(
        &format!("http://{}", listener.local_addr().unwrap()),
        "fixture",
    )
    .unwrap();
    let options = Options {
        persists: true,
        ..Options::default()
    };
    for input in [String::from("  "), "é".repeat(4097)] {
        let err = run_prompt(&input, Mode::Answer, &options, endpoint.clone()).unwrap_err();
        assert_eq!(err.kind, FailureKind::Rejected);
    }
    let options = Options {
        session_id: Some(String::new()),
        ..options
    };
    let err = run_prompt("valid", Mode::Answer, &options, endpoint).unwrap_err();
    assert_eq!(err.kind, FailureKind::Configuration);
    assert!(err.message.contains("identifier"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn only_one_visible_exact_session_reference_passes_the_agent_preflight() {
    use raep_types_v2::{AgentDescriptor, AgentId, ResourceRef, SessionId};
    let session = SessionId::generate();
    let expected = AgentId::new("expected").unwrap();
    let profile = |id: &str, key: &SessionId| AgentDescriptor {
        id: AgentId::new(id).unwrap(),
        name: "expected".into(),
        description: None,
        resources: vec![ResourceRef::Session(key.clone())],
    };
    let exact = profile("expected", &session);
    let wrong = profile("other", &session);
    let unrelated = profile("expected", &SessionId::generate());
    let mut duplicate = exact.clone();
    duplicate
        .resources
        .push(ResourceRef::Session(session.clone()));
    for (profiles, kind) in [
        (vec![], FailureKind::Attach),
        (vec![unrelated.clone()], FailureKind::Attach),
        (vec![wrong.clone(), unrelated], FailureKind::AgentMismatch),
        (vec![wrong, exact.clone()], FailureKind::Attach),
        (vec![duplicate], FailureKind::Attach),
    ] {
        assert_eq!(
            configure::require_agent(&profiles, &session, &expected)
                .unwrap_err()
                .kind,
            kind
        );
    }
    assert!(configure::require_agent(&[exact], &session, &expected).is_ok());
}

#[test]
fn replay_gap_reports_only_the_safe_pre_submission_decision() {
    use raep_types_v2::{ErrorCode, StandardErrorCode};
    let failure = failure(PromptError::Rejected(ErrorCode::Standard(
        StandardErrorCode::ReplayUnavailable,
    )));
    let row: serde_json::Value = serde_json::from_str(&failure.to_json()).unwrap();
    assert_eq!(
        row,
        serde_json::json!({
            "kind":"replay_unavailable",
            "message":"session replay unavailable; no prompt sent. Resume from the original client or start a new session",
            "session":null,
        })
    );
}

use norte_code_wire::SessionKey;
use serde_json::json;

use super::inspect::validate_inspect_args;
use super::lifecycle::{validate_stop_args, validate_wait_args};
use super::management::validate_ask_delegator_args;
use super::messaging::message_text;
use crate::service::subagents::{
    AskDelegatorArgs, InspectArgs, InspectViewKind, StopArgs, WaitArgs,
};

#[test]
fn inspect_rejects_unused_and_out_of_range_pagination() {
    let status_pagination = InspectArgs {
        child_session_id: SessionKey::new("child-session"),
        view: Some(InspectViewKind::Status),
        from_seq: None,
        limit: Some(1),
        head: None,
        tail: None,
    };
    assert!(
        validate_inspect_args(&status_pagination)
            .is_some_and(|error| error.contains("UNUSED_ARGUMENT"))
    );

    let too_many_jobs = InspectArgs {
        child_session_id: SessionKey::new("child-session"),
        view: Some(InspectViewKind::Jobs),
        from_seq: None,
        limit: Some(101),
        head: None,
        tail: None,
    };
    assert!(
        validate_inspect_args(&too_many_jobs).is_some_and(|error| error.contains("INVALID_LIMIT"))
    );

    let unsupported_offset = InspectArgs {
        child_session_id: SessionKey::new("child-session"),
        view: Some(InspectViewKind::Jobs),
        from_seq: Some(1),
        limit: None,
        head: None,
        tail: None,
    };
    assert!(
        validate_inspect_args(&unsupported_offset)
            .is_some_and(|error| error.contains("UNUSED_ARGUMENT"))
    );

    let conflicting = InspectArgs {
        child_session_id: SessionKey::new("child-session"),
        view: Some(InspectViewKind::Transcript),
        from_seq: None,
        limit: None,
        head: Some(3),
        tail: Some(3),
    };
    assert!(
        validate_inspect_args(&conflicting)
            .is_some_and(|error| error.contains("CONFLICTING_ARGUMENT"))
    );

    let limit_with_head = InspectArgs {
        child_session_id: SessionKey::new("child-session"),
        view: Some(InspectViewKind::Transcript),
        from_seq: None,
        limit: Some(3),
        head: Some(3),
        tail: None,
    };
    assert!(
        validate_inspect_args(&limit_with_head)
            .is_some_and(|error| error.contains("UNUSED_ARGUMENT"))
    );
}

#[test]
fn ask_delegator_rejects_blank_and_oversized_questions_or_options() {
    let blank = AskDelegatorArgs {
        question: "  \n".to_owned(),
        options: None,
    };
    assert!(
        validate_ask_delegator_args(&blank).is_some_and(|error| error.contains("INVALID_QUESTION"))
    );

    let too_many_options = AskDelegatorArgs {
        question: "Choose".to_owned(),
        options: Some(vec!["option".to_owned(); 9]),
    };
    assert!(
        validate_ask_delegator_args(&too_many_options)
            .is_some_and(|error| error.contains("INVALID_OPTIONS"))
    );

    let oversized_option = AskDelegatorArgs {
        question: "Choose".to_owned(),
        options: Some(vec!["x".repeat(161)]),
    };
    assert!(
        validate_ask_delegator_args(&oversized_option)
            .is_some_and(|error| error.contains("INVALID_OPTION"))
    );
}

#[test]
fn stop_agent_rejects_invalid_timeout_and_reason_without_clamping() {
    let args = |reason: Option<String>, timeout_s: Option<u64>| StopArgs {
        child_session_id: SessionKey::new("child-session"),
        mode: None,
        reason,
        timeout_s,
    };

    assert!(
        validate_stop_args(&args(None, Some(0)))
            .is_some_and(|error| error.contains("INVALID_TIMEOUT"))
    );
    assert!(
        validate_stop_args(&args(None, Some(601)))
            .is_some_and(|error| error.contains("INVALID_TIMEOUT"))
    );
    assert!(
        validate_stop_args(&args(Some("  ".to_owned()), None))
            .is_some_and(|error| error.contains("INVALID_REASON"))
    );
    assert!(
        validate_stop_args(&args(Some("x".repeat(257)), None))
            .is_some_and(|error| error.contains("REASON_TOO_LONG"))
    );
    assert!(validate_stop_args(&args(Some("finished".to_owned()), Some(60))).is_none());
}

#[test]
fn wait_agent_accepts_immediate_check_but_rejects_timeout_above_limit() {
    let args = |timeout_s| WaitArgs {
        child_session_id: SessionKey::new("child-session"),
        until: None,
        timeout_s,
    };

    assert!(validate_wait_args(&args(Some(0))).is_none());
    assert!(validate_wait_args(&args(Some(600))).is_none());
    assert!(
        validate_wait_args(&args(Some(601))).is_some_and(|error| error.contains("INVALID_TIMEOUT"))
    );
    assert!(validate_wait_args(&args(None)).is_none());
}

#[test]
fn message_agent_refuses_oversized_and_non_text_parts_with_guidance() {
    let oversized_parts = json!(vec![json!({"text":"x"}); 129]);
    assert!(
        message_text(&oversized_parts)
            .expect_err("too many parts")
            .contains("128 parts")
    );

    let unsupported_field = json!([{"text":"hello", "image_url":"data"}]);
    assert!(
        message_text(&unsupported_field)
            .expect_err("only supported fields")
            .contains("only `type` and `text`")
    );

    let wrong_kind = json!([{"type":"image", "text":"hello"}]);
    assert!(
        message_text(&wrong_kind)
            .expect_err("non-text content")
            .contains("only `text` content parts")
    );

    let text_parts = json!([{"type":"text", "text":"hello"}]);
    assert_eq!(message_text(&text_parts).expect("valid text part"), "hello");
}

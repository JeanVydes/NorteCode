use norte_code_wire::{ErrorCode, ErrorEvent, ServerEventKind};

use super::{format_child_turn_result, turn_error_detail};

#[test]
fn provider_failure_details_survive_child_turn_completion() {
    let detail = turn_error_detail(&ServerEventKind::Error(ErrorEvent {
        code: ErrorCode::Provider,
        message: "gateway returned 503".to_owned(),
    }))
    .expect("error event detail");

    assert_eq!(detail, "provider: gateway returned 503");
    assert_eq!(
        format_child_turn_result("", &[detail], false),
        "child turn failed:\nprovider: gateway returned 503"
    );
}

#[test]
fn a_provider_failure_keeps_a_partial_child_response_inspectable() {
    assert_eq!(
        format_child_turn_result(
            "partial answer",
            &["provider: connection reset".to_owned()],
            false,
        ),
        "child turn failed:\nprovider: connection reset\n\nPartial child response:\npartial answer"
    );
}

#[test]
fn no_assistant_result_without_an_error_keeps_its_specific_diagnostic() {
    assert_eq!(
        format_child_turn_result("", &[], false),
        "child turn finished without an assistant message"
    );
}

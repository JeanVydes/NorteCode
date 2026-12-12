use super::{error_code, shorten_tool_output};
use norte_code_core::store::StoreError;
use norte_code_wire::ErrorCode;

#[test]
fn tool_output_is_cut_at_the_configured_character_limit() {
    let text = "a".repeat(20);
    let (shortened, truncated) = shorten_tool_output(text, 5);
    assert_eq!(shortened, "aaaaa\n… [truncated]");
    assert!(truncated);
}

#[test]
fn tool_output_within_the_configured_limit_is_untouched() {
    let (shortened, truncated) = shorten_tool_output("short".to_owned(), 5);
    assert_eq!(shortened, "short");
    assert!(!truncated);
}

#[test]
fn a_store_failure_is_not_reported_as_a_provider_failure() {
    let fault = StoreError::Failure("fixture rejected a conversation node".to_owned());
    assert_eq!(error_code(&fault.into()), ErrorCode::Internal);
}

#[test]
fn a_store_compare_and_swap_failure_remains_a_conflict() {
    let fault = StoreError::Conflict {
        session: norte::SessionId::new(),
        expected: Some(2),
        actual: 3,
    };
    assert_eq!(error_code(&fault.into()), ErrorCode::Conflict);
}

//! Validate stop and wait bounds before touching child state.
use crate::service::subagents::{
    MAX_STOP_REASON_CHARS, MAX_STOP_TIMEOUT_SECS, MAX_WAIT_TIMEOUT_SECS, StopArgs, WaitArgs,
};

pub(in crate::service::subagents::handlers) fn validate_stop_args(
    args: &StopArgs,
) -> Option<String> {
    if let Some(reason) = args.reason.as_deref() {
        if reason.trim().is_empty() {
            return Some("INVALID_REASON: reason must contain text or be omitted.".to_owned());
        }
        let chars = reason.chars().count();
        if chars > MAX_STOP_REASON_CHARS {
            return Some(format!(
                "REASON_TOO_LONG: reason is {chars} characters; the limit is {MAX_STOP_REASON_CHARS}. Use a short explanation."
            ));
        }
    }
    if let Some(timeout) = args.timeout_s
        && !(1..=MAX_STOP_TIMEOUT_SECS).contains(&timeout)
    {
        return Some(format!(
            "INVALID_TIMEOUT: stop_agent.timeout_s must be between 1 and {MAX_STOP_TIMEOUT_SECS} seconds; received {timeout}. Omit it for the 30-second default."
        ));
    }
    None
}

pub(in crate::service::subagents::handlers) fn validate_wait_args(
    args: &WaitArgs,
) -> Option<String> {
    if let Some(timeout) = args.timeout_s
        && timeout > MAX_WAIT_TIMEOUT_SECS
    {
        return Some(format!(
            "INVALID_TIMEOUT: wait_agent.timeout_s must be between 0 and {MAX_WAIT_TIMEOUT_SECS} seconds; received {timeout}. Use 0 for an immediate status check or omit it for the 300-second default."
        ));
    }
    None
}

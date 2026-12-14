//! Submit the headless turn after attachment; its receipt is not a completion.
use super::{Failure, FailureKind, RestClient};
use norte_code_client::{AttachMode, DecodedEvent, PromptSubmission, ReceivedKind};
use norte_code_wire::{AttachmentStateEvent, ErrorCode};

pub(super) async fn queue(
    api: &RestClient,
    session: &str,
    prompt: &str,
) -> Result<PromptSubmission, Failure> {
    let text = format!(
        "{prompt}\n\nThis run is headless: nobody will read a detached job's result, and no subagent can be managed after it. Do not call any subagent tool (spawn_agent, message_agent, wait_agent, inspect_agent, list_agents, stop_agent, delete_agent, ask_delegator) and do not set `detach: true` on any tool call. Do the work yourself and wait for it."
    );
    api.submit_prompt(session, Some(&text), None, None, "queue")
        .await
        .map_err(|error| {
            Failure::new(
                FailureKind::Rejected,
                format!("the message was rejected: {error}"),
            )
        })
}

pub(super) fn our_controller(
    api: &RestClient,
    state: &AttachmentStateEvent,
) -> Result<bool, Failure> {
    if !api.owns_attachment(state.client_id.as_deref()) {
        return Ok(false);
    }
    if state.revoked || state.mode != AttachMode::Controller {
        return Err(Failure::new(
            FailureKind::Attach,
            "the stream did not grant control; the prompt was not sent",
        ));
    }
    Ok(true)
}

/// Decide whether this stream event belongs to an admitted headless prompt.
/// Caller has already matched the session. Never retry the HTTP post.
pub(super) fn serves(
    submission: &mut PromptSubmission,
    event: &DecodedEvent,
) -> Result<bool, Failure> {
    if event.turn_id.is_none() {
        if matches!(&event.kind, ReceivedKind::Error(error) if error.code == ErrorCode::ReplayUnavailable)
        {
            return Err(Failure::new(
                FailureKind::Stream,
                "event delivery was interrupted; cannot confirm this prompt completed",
            ));
        }
        if matches!(
            event.kind,
            ReceivedKind::TurnFinished(_) | ReceivedKind::TurnStopped(_)
        ) {
            return Err(Failure::new(
                FailureKind::Stream,
                "the host omitted the turn identity on a terminal event; cannot confirm this prompt completed",
            ));
        }
        return Ok(false);
    }
    if event.turn_id.as_ref() != Some(submission.submitted_id()) {
        return Ok(false);
    }
    submission.observe_acceptance(event);
    if submission.admitted_id().is_none() {
        if matches!(
            event.kind,
            ReceivedKind::TurnFinished(_) | ReceivedKind::TurnStopped(_)
        ) {
            return Err(Failure::new(
                FailureKind::NoTurn,
                "the submitted turn ended without a matching admission receipt",
            ));
        }
        return Ok(matches!(event.kind, ReceivedKind::Error(_)));
    }
    Ok(true)
}

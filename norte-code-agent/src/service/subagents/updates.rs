//! Host-owned fan-out when a child stops or a queued child turn begins.
use super::{
    REPORT_LIMIT, SubagentOutcome, child_result, clip_report, parent_key, phase_of,
    run_session_message,
};
use crate::service::{Service, delegator};
use norte::{Cancellation, SessionId};
use norte_code_wire::{ChildState, ServerEvent, ServerEventKind, SessionKey};
use std::sync::Arc;

pub(super) fn emit_child_update(
    service: Arc<Service>,
    parent: SessionId,
    outcome: &SubagentOutcome,
) {
    if let Some(child) = &outcome.child
        && let Some(parent_key) = parent_key(&service, parent)
    {
        let children = &service.children;
        let was_terminal = children
            .get(&parent_key, child)
            .is_some_and(|registered| registered.is_terminal());
        if was_terminal {
            return;
        }
        let awaiting_parent_answer = service.pending_question(child).is_some();
        // The detail the parent reads in `reason`: the provider error kept by
        // the last run, when it failed. In memory only.
        if outcome.is_error {
            children.record_error(&parent_key, child, outcome.text.clone());
        }
        children.record_result(
            &parent_key,
            child,
            clip_report(&outcome.text, REPORT_LIMIT).0,
        );
        let next_message = children.finish_and_take_message(
            &parent_key,
            child,
            if outcome.is_error {
                delegator::RunEnd::Failed
            } else {
                delegator::RunEnd::Idle
            },
            awaiting_parent_answer,
        );
        let service_for_persist = Arc::clone(&service);
        let parent_for_persist = parent_key.clone();
        let child_for_persist = child.clone();
        tokio::spawn(async move {
            if let Err(error) = service_for_persist
                .persist_pending_child_messages(&parent_for_persist, &child_for_persist)
                .await
            {
                tracing::warn!(%error, child = %child_for_persist, "could not persist child message queue");
            }
        });
        let registered = children.get(&parent_key, child);
        // The run that just ended decides the report, not the state a queued
        // message may already have moved to `Running`: a failure is reported
        // as failed even when its next turn has started.
        let (state, reason) = child_end_state(registered.as_ref(), outcome);
        if let Some(child) = registered.filter(delegator::Child::is_terminal) {
            service.set_child_terminal(&child.child, child.is_failed());
        }
        service.emit_delegation(ServerEvent::new(
            0,
            Some(parent_key),
            ServerEventKind::ChildSessionUpdated(norte_code_wire::ChildSessionUpdated {
                child_session_id: child.as_str().to_owned(),
                state,
                phase: phase_of(&service, child),
                reason,
                result: Some(child_result(outcome)),
                output_schema_valid: outcome.output_schema_valid,
            }),
        ));
        if let Some(message) = next_message {
            schedule_child_turn(service, parent, child.clone(), message);
        }
    }
}

fn child_end_state(
    registered: Option<&delegator::Child>,
    outcome: &SubagentOutcome,
) -> (ChildState, norte_code_wire::ChildStateReason) {
    use norte_code_wire::ChildStateReason as Reason;
    match registered.and_then(|child| child.last_end) {
        Some(delegator::RunEnd::Failed) => (ChildState::Failed, Reason::TurnFailed),
        Some(delegator::RunEnd::Stopped) => (ChildState::Stopped, Reason::StateChange),
        Some(delegator::RunEnd::Idle)
            if registered.is_some_and(|child| child.turn_scoped && child.is_terminal()) =>
        {
            (ChildState::Stopped, Reason::TurnFinished)
        }
        Some(delegator::RunEnd::Idle) if registered.is_some_and(|child| !child.is_finished()) => {
            (ChildState::Running, Reason::TurnFinished)
        }
        // The registry may disappear on restart; preserve the real run outcome.
        None if outcome.is_error => (ChildState::Failed, Reason::TurnFailed),
        Some(delegator::RunEnd::Idle) | None => (ChildState::Idle, Reason::TurnFinished),
    }
}

pub(super) fn emit_child_state(
    service: &Service,
    parent_key: &SessionKey,
    child: &SessionKey,
    state: ChildState,
    reason: norte_code_wire::ChildStateReason,
) {
    service.emit_delegation(ServerEvent::new(
        0,
        Some(parent_key.clone()),
        ServerEventKind::ChildSessionUpdated(norte_code_wire::ChildSessionUpdated {
            child_session_id: child.as_str().to_owned(),
            state,
            phase: phase_of(service, child),
            reason,
            result: None,
            output_schema_valid: None,
        }),
    ));
}

pub(super) fn schedule_child_turn(
    service: Arc<Service>,
    parent: SessionId,
    child: SessionKey,
    message: String,
) {
    let cancel = Arc::new(Cancellation::new());
    if let Some(parent_key) = parent_key(&service, parent) {
        service
            .children
            .set_cancel(&parent_key, &child, Arc::clone(&cancel));
        emit_child_state(
            &service,
            &parent_key,
            &child,
            ChildState::Running,
            norte_code_wire::ChildStateReason::StateChange,
        );
    }
    tokio::spawn(async move {
        let outcome = run_session_message(&service, &child, message, Some(&cancel)).await;
        emit_child_update(service, parent, &outcome);
    });
}

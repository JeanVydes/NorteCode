//! Host-owned fan-out when a child stops or a queued child turn begins.
use super::{
    Permit, REPORT_LIMIT, SubagentOutcome, child_result, clip_report, phase_of, run_session_message,
};
use crate::service::{Service, delegator};
use norte::Cancellation;
use norte_code_core::supervised_work::{DeliveryPhase, QueuedMessage};
use norte_code_wire::{ChildState, ServerEvent, ServerEventKind, SessionKey};
use std::sync::Arc;

pub(super) async fn emit_child_update(
    service: Arc<Service>,
    outcome: &SubagentOutcome,
    permit: Permit,
) {
    if let Some(child) = &outcome.child {
        let parent_key = permit.parent().clone();
        let Ok(writer) = service.sessions.writer(child).await else {
            return;
        };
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
        // A queued continuation transfers this worker's reservation. An idle or
        // terminal child releases it before publishing its terminal update.
        let next_message = next_message
            .filter(|message| service.claim_child_input(child, message))
            .map(|message| (message, permit));
        let service_for_persist = Arc::clone(&service);
        service.sync_child_queue(&parent_key, child);
        drop(writer);
        let child_for_persist = child.clone();
        tokio::spawn(async move {
            if let Err(error) = service_for_persist.persist(&child_for_persist).await {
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
        if let Some((message, permit)) = next_message {
            schedule_child_turn(service, child.clone(), message, permit);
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
    child: SessionKey,
    message: QueuedMessage,
    permit: Permit,
) {
    let cancel = Arc::new(Cancellation::new());
    {
        let parent_key = permit.parent();
        service
            .children
            .set_cancel(parent_key, &child, Arc::clone(&cancel));
        emit_child_state(
            &service,
            parent_key,
            &child,
            ChildState::Running,
            norte_code_wire::ChildStateReason::StateChange,
        );
    }
    tokio::spawn(async move {
        // No external operation may precede the durable dequeue. If the process dies after
        // this write but before settlement, a restarted process cannot repeat the effect.
        let id = message.id().map(str::to_owned);
        let outcome = if service.persist(&child).await.is_ok() {
            run_session_message(&service, &child, message.into_text(), Some(&cancel)).await
        } else {
            SubagentOutcome {
                text: "Could not checkpoint child dispatch; input not executed".into(),
                child: Some(child.clone()),
                is_error: true,
                output_schema_valid: None,
            }
        };
        if let Some(id) = id {
            let phase = if outcome.is_error {
                DeliveryPhase::Indeterminate
            } else {
                DeliveryPhase::Settled
            };
            if let Err(error) = service
                .settle_child_input(permit.parent(), &child, &id, phase)
                .await
            {
                tracing::warn!(%error, "durable child delivery settlement unavailable");
            }
        }
        emit_child_update(service, &outcome, permit).await;
    });
}

impl Service {
    async fn settle_child_input(
        &self,
        parent: &SessionKey,
        child: &SessionKey,
        id: &str,
        phase: DeliveryPhase,
    ) -> Result<(), crate::ServiceError> {
        let _writer = self.sessions.writer(child).await?;
        let mut receipts = self
            .sessions
            .read(child, |r| r.durable.child_messages.clone())
            .ok_or_else(|| crate::ServiceError::UnknownSession(child.to_string()))?;
        if receipts.advance(id, DeliveryPhase::Dispatching, phase) {
            let pending = self.children.pending_messages(parent, child);
            if let Err(error) = self
                .save_proposed_child_queue(child, &pending, Some(receipts))
                .await
            {
                self.sessions.edit(child, |r| {
                    r.durable.child_messages.advance(
                        id,
                        DeliveryPhase::Dispatching,
                        DeliveryPhase::Indeterminate,
                    )
                });
                return Err(error);
            }
        }
        Ok(())
    }
    // Call with the child writer, in the same transition that removes this exact FIFO item.
    pub(in crate::service) fn claim_child_input(
        &self,
        child: &SessionKey,
        message: &QueuedMessage,
    ) -> bool {
        message.id().is_none_or(|id| {
            self.sessions.edit(child, |r| {
                r.durable.child_messages.advance(
                    id,
                    DeliveryPhase::Queued,
                    DeliveryPhase::Dispatching,
                )
            }) == Some(true)
        })
    }
}

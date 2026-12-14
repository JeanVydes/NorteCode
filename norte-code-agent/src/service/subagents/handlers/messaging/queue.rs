//! A queued message is accepted only after its own FIFO proposal is durable.
use crate::service::{
    Service,
    subagents::{Permit, QueueMessageError, SpawnControl, updates::schedule_child_turn},
};
use norte_code_wire::SessionKey;
use std::sync::Arc;

impl Service {
    pub(super) async fn queue_child_delivery(
        self: &Arc<Self>,
        parent: &SessionKey,
        child: &SessionKey,
        message: String,
        interrupt: bool,
    ) -> Result<(), String> {
        let _writer = self
            .sessions
            .writer(child)
            .await
            .map_err(|e| e.to_string())?;
        let registered = self
            .children
            .get(parent, child)
            .ok_or_else(|| queue_error(QueueMessageError::NotFound, child))?;
        let limit = self
            .profile_for_session(parent)
            .map_err(|e| e.to_string())?
            .delegation
            .max_concurrent;
        let (pending, permit) = match registered.proposed_queue(message.into(), || {
            self.subagent_gate
                .acquire(parent, limit)
                .map_err(|e| e.to_string())
        }) {
            Ok(accepted) => accepted,
            Err(QueueMessageError::MessageLimit | QueueMessageError::ByteLimit)
                if self.can_resume_accepted(parent, child, &registered) =>
            {
                // Only the already-accepted backlog is eligible; the new input remains refused.
                self.resume_accepted(parent, child)?;
                return Err(queue_error(QueueMessageError::FullBacklogResumed, child));
            }
            Err(e) => return Err(queue_error(e, child)),
        };
        self.save_proposed_child_queue(child, &pending, None)
            .await
            .map_err(|e| format!("message_agent: could not persist queued message: {e}"))?;
        self.children
            .publish_queue(parent, child, pending, permit.is_some())
            .map_err(|e| queue_error(e, child))?;
        if !registered.is_finished() && interrupt {
            if let Some(cancel) = &registered.cancel {
                cancel.cancel();
            }
            self.cancel_turn(child);
        }
        self.start_accepted_child_message(parent, child, permit);
        Ok(())
    }
    pub(in crate::service) fn can_resume_accepted(
        &self,
        parent: &SessionKey,
        child: &SessionKey,
        entry: &crate::service::delegator::Child,
    ) -> bool {
        entry.state == norte_code_wire::ChildState::Idle
            && !entry.suspended
            && !entry.turn_scoped
            && entry
                .pending_messages
                .first()
                .is_some_and(|m| !m.is_quarantined())
            && self
                .sessions
                .read(child, crate::service::SessionRecord::phase)
                == Some(norte_code_wire::Phase::Idle)
            && self.parent_of(child).as_ref() == Some(parent)
            && self.pending_question(child).is_none()
    }
    // Called only under the child writer, after checking the parent, child and idle FIFO.
    pub(in crate::service) fn resume_accepted(
        self: &Arc<Self>,
        parent: &SessionKey,
        child: &SessionKey,
    ) -> Result<(), String> {
        let profile = self.profile_for_session(child).map_err(|e| e.to_string())?;
        let parent_id = self.require_record(parent).map_err(|e| e.to_string())?.0;
        let permit = self.reserve(parent_id, Some(&profile.id))?;
        self.start_accepted_child_message(parent, child, Some(permit));
        Ok(())
    }

    pub(in crate::service) fn start_accepted_child_message(
        self: &Arc<Self>,
        parent: &SessionKey,
        child: &SessionKey,
        permit: Option<Permit>,
    ) {
        if let Some(permit) = permit
            && let Some(next) = self.children.take_queued_message(parent, child)
            && self.claim_child_input(child, &next)
        {
            self.sync_child_queue(parent, child);
            schedule_child_turn(self.clone(), child.clone(), next, permit);
            return;
        }
        self.sync_child_queue(parent, child);
    }
}
fn queue_error(error: QueueMessageError, child: &SessionKey) -> String {
    match error {
        QueueMessageError::Admission(reason) => reason,
        QueueMessageError::ReviewRequired => "CHILD_MESSAGE_REVIEW_REQUIRED: an unkeyed legacy FIFO entry may have already executed; preserved in place for reconciliation".into(),
        QueueMessageError::NotFound | QueueMessageError::Terminal => {
            format!("CHILD_NOT_ACTIVE: child `{child}` is terminal or missing")
        }
        QueueMessageError::MessageLimit => {
            "CHILD_MESSAGE_QUEUE_FULL: at most 64 messages can wait for one child".into()
        }
        QueueMessageError::FullBacklogResumed => {
            "CHILD_MESSAGE_QUEUE_FULL: new message was not accepted; previously queued work is resuming".into()
        }
        QueueMessageError::ByteLimit => {
            "CHILD_MESSAGE_QUEUE_FULL: the child message queue has reached its 1 MiB limit".into()
        }
    }
}

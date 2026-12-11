//! A queued message is accepted only after its own FIFO proposal is durable.
use crate::service::{
    Service,
    subagents::{QueueMessageError, SpawnControl, updates::schedule_child_turn},
};
use norte_code_wire::{ChildState, Phase, SessionKey};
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
        let (pending, permit) = match registered.proposed_queue(message, || {
            self.subagent_gate
                .acquire(parent, limit)
                .map_err(|e| e.to_string())
        }) {
            Ok(accepted) => accepted,
            Err(QueueMessageError::MessageLimit | QueueMessageError::ByteLimit)
                if registered.state == ChildState::Idle
                    && !registered.suspended
                    && !registered.turn_scoped
                    && !registered.pending_messages.is_empty()
                    && self
                        .sessions
                        .read(child, crate::service::SessionRecord::phase)
                        == Some(Phase::Idle)
                    && self.parent_of(child).as_ref() == Some(parent)
                    && self.pending_question(child).is_none() =>
            {
                // Restart restored an already accepted FIFO but no worker. The
                // attempted message stays rejected; only its oldest predecessor
                // is eligible, under the same current host/profile admission.
                let child_profile = self.profile_for_session(child).map_err(|e| e.to_string())?;
                let parent_id = self.require_record(parent).map_err(|e| e.to_string())?.0;
                let permit = self.reserve(parent_id, Some(&child_profile.id))?;
                let next = self
                    .children
                    .take_queued_message(parent, child)
                    .ok_or_else(|| queue_error(QueueMessageError::NotFound, child))?;
                self.sync_child_queue(parent, child);
                schedule_child_turn(Arc::clone(self), child.clone(), next, permit);
                return Err(queue_error(QueueMessageError::FullBacklogResumed, child));
            }
            Err(e) => return Err(queue_error(e, child)),
        };
        self.save_proposed_child_queue(child, &pending)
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
        if let Some(permit) = permit
            && let Some(next) = self.children.take_queued_message(parent, child)
        {
            schedule_child_turn(Arc::clone(self), child.clone(), next, permit);
        }
        self.sync_child_queue(parent, child);
        Ok(())
    }
}
fn queue_error(error: QueueMessageError, child: &SessionKey) -> String {
    match error {
        QueueMessageError::Admission(reason) => reason,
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

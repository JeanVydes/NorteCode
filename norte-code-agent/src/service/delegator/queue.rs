//! Admission and ownership of queued messages for a delegated child.
use super::{
    Child, ChildRegistry, ChildState, MAX_PENDING_CHILD_MESSAGE_BYTES, MAX_PENDING_CHILD_MESSAGES,
    QueueMessageError,
};
use norte_code_wire::SessionKey;
use std::sync::PoisonError;

pub(super) fn claim_queued_message(child: &mut Child) -> Option<String> {
    if child.state.is_terminal() || child.pending_messages.is_empty() {
        return None;
    }
    child.state = ChildState::Running;
    Some(child.pending_messages.remove(0))
}

impl Child {
    /// Prepare an undelivered FIFO without exposing it to a running child.
    /// The caller holds the session writer until the durable save and publish.
    pub(in crate::service) fn proposed_queue<T>(
        &self,
        message: String,
        reserve: impl FnOnce() -> Result<T, String>,
    ) -> Result<(Vec<String>, Option<T>), QueueMessageError> {
        if self.state.is_terminal() {
            return Err(QueueMessageError::Terminal);
        }
        if self.pending_messages.len() >= MAX_PENDING_CHILD_MESSAGES {
            return Err(QueueMessageError::MessageLimit);
        }
        let bytes = self.pending_messages.iter().map(String::len).sum::<usize>();
        if bytes.saturating_add(message.len()) > MAX_PENDING_CHILD_MESSAGE_BYTES {
            return Err(QueueMessageError::ByteLimit);
        }
        // Restored idle children can already have accepted work but no worker.
        let permit = (self.state == ChildState::Idle)
            .then(reserve)
            .transpose()
            .map_err(QueueMessageError::Admission)?;
        let mut pending = self.pending_messages.clone();
        pending.push(message);
        Ok((pending, permit))
    }
}

impl ChildRegistry {
    pub(in crate::service) fn publish_queue(
        &self,
        parent: &SessionKey,
        id: &SessionKey,
        pending: Vec<String>,
        start: bool,
    ) -> Result<(), QueueMessageError> {
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        let child = children
            .get_mut(parent)
            .and_then(|list| list.iter_mut().find(|child| child.child == *id))
            .ok_or(QueueMessageError::NotFound)?;
        if child.is_terminal() {
            return Err(QueueMessageError::Terminal);
        }
        child.pending_messages = pending;
        if start {
            child.state = ChildState::Running;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::service) fn queue_message(
        &self,
        parent: &SessionKey,
        id: &SessionKey,
        message: String,
    ) -> Result<bool, QueueMessageError> {
        let (queue, permit) = self
            .get(parent, id)
            .ok_or(QueueMessageError::NotFound)?
            .proposed_queue(message, || Ok(()))?;
        self.publish_queue(parent, id, queue, permit.is_some())?;
        Ok(permit.is_some())
    }

    pub(in crate::service) fn pending_messages(
        &self,
        parent: &SessionKey,
        id: &SessionKey,
    ) -> Vec<String> {
        let children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        children
            .get(parent)
            .and_then(|list| list.iter().find(|child| child.child == *id))
            .map_or_else(Vec::new, |child| child.pending_messages.clone())
    }

    /// Takes the next queued message for a child whose current run just ended.
    pub(in crate::service) fn take_queued_message(
        &self,
        parent: &SessionKey,
        id: &SessionKey,
    ) -> Option<String> {
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        claim_queued_message(
            children
                .get_mut(parent)
                .and_then(|list| list.iter_mut().find(|child| child.child == *id))?,
        )
    }

    /// Discards messages queued behind a run that is being stopped.
    pub(in crate::service) fn clear_pending_messages(&self, parent: &SessionKey, id: &SessionKey) {
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = children
            .get_mut(parent)
            .and_then(|list| list.iter_mut().find(|child| child.child == *id))
        {
            child.pending_messages.clear();
        }
    }
}

//! The delegator protocol between a parent and its child, one transition at
//! a time.
//!
//! Suspending a delegator, holding what arrives meanwhile, and flushing it
//! back are three steps of one conversation. They live here, each answering
//! with the state it reached and each undoing what it changed when the persist
//! fails, instead of every caller editing the record's fields itself.

use uuid::Uuid;

use norte_code_wire::{MessageOrigin, SessionKey};

use super::Service;
use super::ServiceError;
use super::steering::Steered;

impl Service {
    /// Whether `key`'s delegator is suspended.
    pub fn delegator_suspended(&self, key: &SessionKey) -> bool {
        self.sessions
            .read(key, |record| record.live.delegator_suspended)
            .unwrap_or(false)
    }

    /// Suspends or releases `key`'s delegator (RFC 8.2.11), returning the
    /// new state and how many messages were held. Releasing flushes the
    /// queue into the session's steering: a held message is a message that
    /// still has to reach the child. The updated state is persisted.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when `key` is not known or a
    /// persistence error when the updated state cannot be saved.
    pub async fn set_delegator_suspended(
        &self,
        key: &SessionKey,
        suspended: bool,
    ) -> Result<(bool, usize), ServiceError> {
        let (parent, nid, held) = {
            self.sessions.require_mut(key, |record| {
                record.live.delegator_suspended = suspended;
                let held = if suspended {
                    Vec::new()
                } else {
                    std::mem::take(&mut record.live.delegator_queue)
                };
                (
                    record.durable.delegation.parent_client.clone(),
                    record.id(),
                    held,
                )
            })?
        };
        let queued = held.len();
        if let Some(parent) = &parent {
            let _ = self.children.set_suspended(parent, key, suspended);
        }
        for text in held {
            let message = Steered::new(Uuid::new_v4().to_string(), text, Vec::new(), Vec::new())
                .from(MessageOrigin::Delegator {
                    parent_session_id: parent
                        .as_ref()
                        .map_or_else(String::new, ToString::to_string),
                });
            self.sessions.edit(key, |record| {
                record.live.pending_steers.push(message.clone());
            });
            self.steering.push(nid, message);
        }
        self.persist(key).await?;
        Ok((suspended, queued))
    }

    /// Called under the session writer: save a private FIFO proposal before
    /// publishing it. No other writer can persist the rejected proposal.
    pub(super) async fn save_proposed_child_queue(
        &self,
        child: &SessionKey,
        pending: &[norte_code_core::supervised_work::QueuedMessage],
        receipts: Option<norte_code_core::supervised_work::MessageReceipts>,
    ) -> Result<(), ServiceError> {
        let workdir = self.workspace_root.display().to_string();
        let mut row = self
            .sessions
            .read(child, |r| Self::stored_session(r, child, workdir))
            .ok_or_else(|| ServiceError::UnknownSession(child.to_string()))?;
        let stats = row.stats.get_or_insert_with(Default::default);
        stats.pending_delegator_messages = pending.to_vec();
        if let Some(receipts) = &receipts {
            stats.child_messages.clone_from(receipts);
        }
        self.directory.save_session(&row).await?;
        if let Some(receipts) = receipts {
            self.sessions
                .require_mut(child, |r| r.durable.child_messages = receipts)?;
        }
        Ok(())
    }

    /// The registry's FIFO is the live source. Call under the session writer
    /// after publishing or consuming; ordinary persists then see the same FIFO.
    pub(super) fn sync_child_queue(&self, parent: &SessionKey, child: &SessionKey) {
        let pending = self.children.pending_messages(parent, child);
        self.sessions
            .edit(child, |r| r.live.pending_delegator_messages = pending);
    }

    /// Holds a message for `key` while its delegator is suspended (RFC
    /// 8.2.11). Returns how many messages are held now.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when `key` is not known,
    /// [`ServiceError::Delegation`] when the held-message limit is reached, or
    /// a persistence error when the queue cannot be saved.
    pub async fn hold_delegator_message(
        &self,
        key: &SessionKey,
        text: String,
    ) -> Result<usize, ServiceError> {
        let max_held = self.profile_for_session(key)?.delegation.max_held_messages;
        let (parent, held) = {
            self.sessions
                .require_mut(key, |record| -> Result<_, ServiceError> {
                    if record.live.delegator_queue.len() >= max_held {
                        return Err(ServiceError::Delegation(format!(
                            "DELEGATOR_SUSPENDED: at most {max_held} messages may be queued"
                        )));
                    }
                    record.live.delegator_queue.push(text.clone());
                    Ok((
                        record.durable.delegation.parent_client.clone(),
                        record.live.delegator_queue.len(),
                    ))
                })??
        };
        if let Some(parent) = &parent {
            let _ = self.children.hold(parent, key, text.clone());
        }
        if let Err(error) = self.persist(key).await {
            self.sessions.edit(key, |record| {
                if record
                    .live
                    .delegator_queue
                    .last()
                    .is_some_and(|message| message == &text)
                {
                    record.live.delegator_queue.pop();
                }
            });
            if let Some(parent) = &parent {
                self.children.unhold_last(parent, key, &text);
            }
            return Err(error);
        }
        Ok(held)
    }
}

//! The delegator conversation of one session: the question it asked its
//! parent and the messages held while it was suspended.
//!
//! Only these transitions exist. A caller never sets one field: asking twice
//! is refused, answering checks the id, and a failed persist puts back exactly
//! what the transition changed.

use std::sync::Arc;

use super::Service;

impl Service {
    /// The question this child is waiting on, if any.
    pub(crate) fn pending_question(&self, child: &norte_code_wire::SessionKey) -> Option<String> {
        self.sessions
            .read(child, |record| {
                record.live.pending_delegator_question_id.clone()
            })
            .flatten()
    }

    /// Records that `child` asked its delegator `question_id`.
    ///
    /// # Errors
    ///
    /// Returns a message when a question is already pending, the record is
    /// gone, or it cannot be persisted - in which case nothing is left changed.
    pub(crate) async fn ask_delegator_question(
        &self,
        child: &norte_code_wire::SessionKey,
        question_id: &str,
    ) -> Result<(), String> {
        {
            self.sessions
                .edit(child, |record| {
                    if record.live.pending_delegator_question_id.is_some() {
                        return Err(
                    "DELEGATOR_QUESTION_PENDING: do not ask again; finish this turn while the \
                     original question is pending. The parent's correlated message will resume you."
                        .to_owned(),
                );
                    }
                    record.live.pending_delegator_question_id = Some(question_id.to_owned());
                    Ok(())
                })
                .ok_or_else(|| "ask_delegator: child record disappeared".to_owned())??;
        }
        if let Err(error) = self.persist(child).await {
            self.set_pending_question(child, None);
            return Err(format!(
                "ask_delegator: could not persist question: {error}"
            ));
        }
        Ok(())
    }

    /// Answers the pending question of `child`, if the id matches.
    ///
    /// # Errors
    ///
    /// Returns the id that was actually pending when the answer names another,
    /// and a message when the answer cannot be persisted - in which case the
    /// question is left pending.
    pub(crate) async fn answer_delegator_question(
        &self,
        child: &norte_code_wire::SessionKey,
        answer_to: Option<&str>,
    ) -> Result<Option<String>, String> {
        let pending = self.pending_question(child);
        let (Some(expected), Some(actual)) = (pending.clone(), answer_to) else {
            return Ok(pending);
        };
        if expected != actual {
            return Err(format!(
                "message_agent: the pending question is `{expected}`, not `{actual}`"
            ));
        }
        self.set_pending_question(child, None);
        if let Err(error) = self.persist(child).await {
            self.set_pending_question(child, Some(&expected));
            return Err(format!(
                "message_agent: could not persist question reply: {error}"
            ));
        }
        Ok(None)
    }

    /// Puts the pending question back after a failed reply, without failing.
    pub(crate) async fn restore_question(&self, child: &norte_code_wire::SessionKey, id: &str) {
        self.set_pending_question(child, Some(id));
        if let Err(error) = self.persist(child).await {
            tracing::error!(%error, child = %child, "could not restore a failed parent question reply");
        }
    }

    /// Sets the one field, under the sessions lock.
    pub(super) fn take_pending_question(
        &self,
        child: &norte_code_wire::SessionKey,
    ) -> Option<String> {
        self.sessions
            .edit(child, |r| r.live.pending_delegator_question_id.take())
            .flatten()
    }

    fn set_pending_question(&self, child: &norte_code_wire::SessionKey, id: Option<&str>) {
        self.sessions.edit(child, |record| {
            record.live.pending_delegator_question_id = id.map(str::to_owned);
        });
    }

    /// The parent this child belongs to, if it is a child.
    pub(crate) fn parent_of(
        &self,
        child: &norte_code_wire::SessionKey,
    ) -> Option<norte_code_wire::SessionKey> {
        self.sessions
            .read(child, |record| {
                record.durable.delegation.parent_client.clone()
            })
            .flatten()
    }

    /// Marks a child's delegation as terminal, persisted in the background.
    pub(crate) fn set_child_terminal(
        self: &Arc<Self>,
        child: &norte_code_wire::SessionKey,
        failed: bool,
    ) {
        self.sessions.edit(child, |record| {
            record.durable.delegation.child_terminal = Some(if failed {
                super::session_record::ChildTerminalState::Failed
            } else {
                super::session_record::ChildTerminalState::Stopped
            });
        });
        let service = Arc::clone(self);
        let child = child.clone();
        tokio::spawn(async move {
            if let Err(error) = service.persist(&child).await {
                tracing::warn!(%error, session = %child, "could not persist child terminal state");
            }
        });
    }
}

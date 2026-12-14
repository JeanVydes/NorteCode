//! Committing the new conversation before publishing its identity to readers.

use super::{Service, ServiceError, SessionKey};

impl Service {
    pub(super) fn compaction_anchor(
        &self,
        key: &SessionKey,
        state: &crate::runtime::Session,
        destination: norte::SessionId,
    ) -> Result<crate::runtime::session::compaction::SeedAnchor, ServiceError> {
        use crate::runtime::session::compaction::{SeedAnchor, Segment};
        self.sessions
            .read(key, |r| SeedAnchor {
                owner: key.clone(),
                destination,
                previous: Segment {
                    graph: state.id,
                    head: state.head,
                    compacted_from: r.durable.compacted_from,
                    seeded: r.durable.compaction_baseline,
                },
                open_turn: r.durable.pending_terminal_turn,
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))
    }

    pub(super) async fn commit_compaction(
        &self,
        key: &SessionKey,
        old: &crate::runtime::Session,
        new: norte::SessionId,
        seeded: usize,
        context_used: u64,
        pin_epoch: uuid::Uuid,
    ) -> Result<(), ServiceError> {
        let _writer = self.sessions.writer(key).await?;
        let mut next = self
            .sessions
            .read(key, |record| {
                Self::stored_session(record, key, self.workspace_root.display().to_string())
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        if self.pin_epoch(key) != Some(pin_epoch)
            || next.norte != old.id
            || self.sessions.key_for(new).is_some()
            || self.store.load(old.id).await?.head != old.head
        {
            return Err(ServiceError::Compaction(
                "the session's conversation changed during compaction".to_owned(),
            ));
        }
        next.norte = new;
        next.compacted_from = Some(old.id);
        let stats = next.stats.get_or_insert_with(Default::default);
        stats.billed = seeded;
        stats.context_used = context_used;
        stats.compaction_baseline = seeded;
        // No live reader observes the new engine if this write fails.
        self.directory.save_session(&next).await?;
        self.sessions
            .replace_conversation(key, old.id, new, |record| {
                record.durable.compacted_from = Some(old.id);
                record.durable.accounting.billed = seeded;
                record.durable.compaction_baseline = seeded;
                record.durable.accounting.context_used = context_used;
            })?;
        Ok(())
    }
}

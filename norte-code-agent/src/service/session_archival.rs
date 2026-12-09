//! Archiving child sessions after inactivity.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::Utc;
use norte_code_wire::Phase;

use super::{Service, ServiceError};

const ARCHIVAL_CHECK_INTERVAL: Duration = Duration::from_secs(60);

impl Service {
    pub(super) fn start_session_archiver(self: &Arc<Self>) {
        if self
            .session_archiver_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let service = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(ARCHIVAL_CHECK_INTERVAL);
            loop {
                interval.tick().await;
                let Some(service) = service.upgrade() else {
                    break;
                };
                if let Err(error) = service.archive_expired_child_sessions().await {
                    tracing::warn!(%error, "could not archive idle child sessions");
                }
            }
        });
    }

    /// Records an attachment or message as a session interaction.
    ///
    /// # Errors
    /// Returns [`ServiceError::UnknownSession`] when the session is unknown,
    /// or a persistence error when its activity cannot be stored.
    pub async fn touch_session(
        &self,
        key: &norte_code_wire::SessionKey,
    ) -> Result<(), ServiceError> {
        {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record.live.last_interaction_at_ms = Some(Utc::now().timestamp_millis());
            record.durable.archived = false;
        }
        self.persist(key).await
    }

    pub(super) async fn archive_expired_child_sessions(&self) -> Result<usize, ServiceError> {
        let ttl_ms = self
            .delegation_limits()
            .child_idle_ttl_s
            .saturating_mul(1_000)
            .min(i64::MAX as u64)
            .cast_signed();
        let cutoff = Utc::now().timestamp_millis().saturating_sub(ttl_ms);
        let candidates = {
            let sessions = self.lock_sessions();
            let parents_with_children: std::collections::BTreeSet<_> = sessions
                .values()
                .filter_map(|record| record.durable.delegation.parent_client.clone())
                .collect();
            sessions
                .iter()
                .filter_map(|(key, record)| {
                    (record.durable.delegation.parent_client.is_some()
                        && archive_eligible(record, cutoff)
                        && !parents_with_children.contains(key))
                    .then_some((key.clone(), record.id()))
                })
                .collect::<Vec<_>>()
        };
        let mut archived = 0;
        for (key, id) in candidates {
            if self.jobs.any_running(id) {
                continue;
            }
            let changed = {
                let mut sessions = self.lock_sessions();
                sessions.get_mut(&key).is_some_and(|record| {
                    if !archive_eligible(record, cutoff) {
                        return false;
                    }
                    record.durable.archived = true;
                    true
                })
            };
            if !changed {
                continue;
            }
            match self.persist(&key).await {
                Ok(()) => archived += 1,
                Err(error) => {
                    if let Some(record) = self.lock_sessions().get_mut(&key) {
                        record.durable.archived = false;
                    }
                    return Err(error);
                }
            }
        }
        Ok(archived)
    }
}

fn archive_eligible(record: &super::session_record::SessionRecord, cutoff: i64) -> bool {
    !record.durable.archived
        && record.phase() == Phase::Idle
        && !record.live.compacting
        && !record.live.delegator_suspended
        && record.live.delegator_queue.is_empty()
        && record.live.pending_delegator_messages.is_empty()
        && record.live.pending_delegator_question_id.is_none()
        && record.live.pending_steers.is_empty()
        && record
            .live
            .last_interaction_at_ms
            .or(record.live.activity_at_ms)
            .is_some_and(|activity| activity <= cutoff)
}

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
        let Ok(worker) = self.jobs.admit_worker() else {
            return;
        };
        let service = Arc::downgrade(self);
        tokio::spawn(async move {
            let cancel = norte::Cancellation::new();
            worker
                .run(&cancel, async {
                    let mut interval = tokio::time::interval(ARCHIVAL_CHECK_INTERVAL);
                    loop {
                        tokio::select! { biased;
                            () = cancel.cancelled() => break,
                            _ = interval.tick() => {}
                        }
                        let Some(service) = service.upgrade() else {
                            break;
                        };
                        if let Err(error) = service.archive_expired_child_sessions().await {
                            tracing::warn!(%error, "could not archive idle child sessions");
                        }
                    }
                })
                .await;
        });
    }

    /// Closes job and turn admission, cancels their work and waits for the executors
    /// and maintenance worker. A timeout means cleanup was not confirmed.
    ///
    /// # Errors
    ///
    /// Returns the elapsed deadline if a task does not acknowledge cancellation.
    pub async fn shutdown(&self) -> Result<(), tokio::time::error::Elapsed> {
        self.jobs.close();
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(self.shutdown_turns(), self.jobs.wait_closed());
        })
        .await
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
            self.sessions.require_mut(key, |record| {
                record.live.last_interaction_at_ms = Some(Utc::now().timestamp_millis());
                record.durable.archived = false;
            })?;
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
            self.sessions.inspect(|sessions| {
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
            })
        };
        let mut archived = 0usize;
        for (key, id) in candidates {
            if self.jobs.any_running(id) {
                continue;
            }
            let changed = {
                self.sessions
                    .edit(&key, |record| {
                        if !archive_eligible(record, cutoff) {
                            return false;
                        }
                        record.durable.archived = true;
                        true
                    })
                    .unwrap_or(false)
            };
            if !changed {
                continue;
            }
            match self.persist(&key).await {
                Ok(()) => archived = archived.saturating_add(1),
                Err(error) => {
                    self.sessions.edit(&key, |record| {
                        record.durable.archived = false;
                    });
                    return Err(error);
                }
            }
        }
        Ok(archived)
    }
}

fn archive_eligible(record: &super::session_index::SessionRecord, cutoff: i64) -> bool {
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

impl Drop for Service {
    fn drop(&mut self) {
        self.jobs.close();
    }
}

//! One of the service's domains, as `impl Service` blocks.
//!
//! Child modules see the service's private fields, so a domain owns its
//! behaviour here while the state stays in one place.

use std::sync::PoisonError;
use std::time::Duration;

use norte_code_wire::{JobTurnPolicy, SessionKey};

use jobs::job_info;

#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    /// Snapshot job identities and states in ascending identifier order.
    /// Returns nothing for a missing or replaced session or a limit outside
    /// 1..=100. The host must authorize observation separately.
    #[must_use]
    pub fn session_job_statuses(
        &self,
        key: &SessionKey,
        limit: u16,
    ) -> Option<norte_code_wire::SessionJobs> {
        if !(1..=100).contains(&limit) {
            return None;
        }
        let engine = self.sessions.read(key, SessionRecord::id)?;
        let page = self.jobs.statuses(engine, usize::from(limit));
        // Do not nest the directory lock with the job registry lock.
        (self.sessions.read(key, SessionRecord::id)? == engine).then_some(page)
    }

    /// Returns a background job only when it belongs to `session`.
    #[must_use]
    pub fn session_job(
        &self,
        session: &SessionKey,
        job_id: &str,
    ) -> Option<norte_code_wire::JobInfo> {
        let session_id = self.sessions.read(session, SessionRecord::id)?;
        self.jobs
            .get_for_session(session_id, job_id)
            .map(|job| job_info(&job))
    }
    /// The turn which actually applied this owned job's report. A running
    /// parent does not imply it received anything.
    pub fn session_job_receiving_turn(&self, session: &SessionKey, job_id: &str) -> Option<u64> {
        self.jobs
            .receiving_turn(self.sessions.read(session, SessionRecord::id)?, job_id)
    }
    /// Returns a session job after applying the configured output-retention window.
    #[must_use]
    pub fn session_job_with_output_retention(
        &self,
        session: &SessionKey,
        job_id: &str,
    ) -> Option<norte_code_wire::JobInfo> {
        let session_id = self.sessions.read(session, SessionRecord::id)?;
        self.jobs
            .get_for_session_with_retention(session_id, job_id)
            .map(|job| job_info(&job))
    }
    /// Sets how many inputs may wait for a turn already in flight.
    ///
    /// Zero leaves the current bound in place; a session busy check must always
    /// have a positive cap.
    pub fn configure_input_limit(&self, max_queued_inputs: usize) {
        if max_queued_inputs == 0 {
            return;
        }
        self.max_queued_inputs
            .store(max_queued_inputs, Ordering::Relaxed);
    }
    /// Sets the optional service-wide ceiling on active delegated executions.
    /// Changing the ceiling does not revoke an execution already admitted.
    pub fn configure_subagent_limit(&self, limit: Option<std::num::NonZeroUsize>) {
        self.subagent_gate.set_global_limit(limit);
    }
    /// Sets the limits applied to detached jobs owned by this service.
    pub fn configure_job_limits(&self, max_concurrent: usize, output_retention_s: u64) {
        self.jobs
            .configure_limits(max_concurrent, output_retention_s);
    }
    /// Sets the session's policy for turns caused by detached job results.
    #[must_use]
    pub fn set_job_turn_policy(&self, session: &SessionKey, policy: JobTurnPolicy) -> bool {
        let Some(session_id) = self
            .sessions
            .read(session, super::session_index::SessionRecord::id)
        else {
            return false;
        };
        self.job_turn_policies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session_id, policy);
        true
    }
    /// Cancels a job belonging to `session` and waits for its runner to settle.
    ///
    /// The job may show as killed as soon as cancellation is requested, but the
    /// final output and duration are not stable until its streams have closed.
    pub async fn stop_session_job(
        &self,
        session: &SessionKey,
        job_id: &str,
    ) -> Option<norte_code_wire::JobInfo> {
        self.stop_session_job_with_grace(session, job_id, None)
            .await
    }
    /// Cancels a job, applying an optional grace before forced process termination.
    pub async fn stop_session_job_with_grace(
        &self,
        session: &SessionKey,
        job_id: &str,
        grace: Option<Duration>,
    ) -> Option<norte_code_wire::JobInfo> {
        let session_id = self.sessions.read(session, SessionRecord::id)?;
        let mut terminal = self.jobs.terminal_for_session(session_id, job_id)?;
        let _ = self
            .jobs
            .cancel_in_session_with_grace(session_id, job_id, grace);
        while !*terminal.borrow() {
            if terminal.changed().await.is_err() {
                break;
            }
        }
        self.session_job(session, job_id)
    }
}

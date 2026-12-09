//! One of the service's domains, as `impl Service` blocks.
//!
//! The parent's imports are in scope through `super`, so the domain
//! names types the same way the service does.

use super::subagent_runner::SubagentRunnerImpl;
use norte_code_wire::{JobInfo, JobStateExt};

pub(super) fn job_policy_allows_turn(policy: JobTurnPolicy, job: &JobInfo) -> bool {
    if !job.state.is_done() {
        return false;
    }
    match policy {
        JobTurnPolicy::Always => true,
        JobTurnPolicy::OnFailure => {
            job.state == norte_code_wire::JobState::Killed
                || job.timed_out
                || job.exit_code.is_some_and(|code| code != 0)
        }
        JobTurnPolicy::Never => false,
    }
}
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    /// The delegation bounds in force, shared by spawn and child-session paths.
    pub(super) fn delegation_limits(&self) -> norte_code_config::DelegationConfig {
        self.config().delegation
    }

    /// Installs the runner the `subagent` tool asks, once the service
    /// exists as an `Arc`.
    ///
    /// `tools` is a `&self` method and cannot produce the `Arc<Self>` the
    /// runner needs; the host that builds the service through
    /// `Service::new` (which returns the service) installs one here.
    pub fn install_subagent_runner(self: &Arc<Self>) {
        *self
            .subagent_runner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Arc::new(SubagentRunnerImpl::new(Some(Arc::clone(self)))) as _);
        *self
            .job_host
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::downgrade(self));
        self.start_session_archiver();
    }
    /// Subscribes to the delegation events the service emits (RFC 8.2.10).
    ///
    /// The RAEP host is the only consumer: it drains this and emits the
    /// `CHILD_SESSION_STARTED/UPDATED` and `DELEGATOR_STATE_CHANGED` frames
    /// on the parent's stream. Returns the replaceable receiver: the host
    /// takes it once at startup.
    pub fn delegation_events(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<tokio::sync::broadcast::Receiver<ServerEvent>>> {
        self.delegation_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Takes the delegation event receiver, once.
    ///
    /// The RAEP host calls this at startup and spawns the drain that turns
    /// the service's events into standard RAEP frames. A second call
    /// returns `None`: there is only one drain.
    #[must_use]
    pub fn delegation_rx_take(&self) -> Option<tokio::sync::broadcast::Receiver<ServerEvent>> {
        self.delegation_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
    /// Emits a delegation event to the host subscribers.
    pub(super) fn emit_delegation(&self, mut event: ServerEvent) {
        // A producer inside the engine knows a session by its Norte id; the
        // wire names it by the client's key. Sending the engine id through
        // put the frame on a session that does not exist on the wire, so the
        // host dropped it: job start and progress never reached a client,
        // while job *finish* did, because that one already carries the key.
        if let Some(session) = event.session.as_ref()
            && let Some(key) = self
                .lock_sessions()
                .iter()
                .find(|(_, record)| record.id().to_string() == session.as_str())
                .map(|(key, _)| key.clone())
        {
            event.session = Some(key);
        }
        let _ = self.delegation_events.send(event);
    }
    /// The next request id for an auto-turn.
    pub(crate) fn next_auto_request_id(&self) -> u64 {
        self.auto_request_id.fetch_add(1, Ordering::Relaxed)
    }
    /// Schedules the configured automatic turn for a completed child task.
    pub(super) fn schedule_auto_turn(self: &Arc<Self>, session: norte::SessionId) {
        if !self.config().tools.auto_turn_on_job_end {
            return;
        }
        let service = Arc::clone(self);
        tokio::spawn(async move {
            service.auto_turn_on_job_end(session).await;
        });
    }
}

//! One of the service's domains, as `impl Service` blocks.
//!
//! The parent's imports are in scope through `super`, so the domain
//! names types the same way the service does.

pub(super) mod channel;
pub(super) mod ports;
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
        self.delegation_ports.install(self);
        self.start_session_archiver();
    }
    /// Takes the delegation event receiver, once.
    ///
    /// The RAEP host calls this at startup and spawns the drain that turns
    /// the service's events into standard RAEP frames. A second call
    /// returns `None`: there is only one drain.
    #[must_use]
    pub fn delegation_rx_take(&self) -> Option<channel::DelegationReceiver> {
        self.delegation_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .map(channel::DelegationReceiver::subscribe)
    }
    /// Keeps the source and all queued frames of one autonomous run ahead of
    /// later client input. No attachment is needed; the sole host drain retires
    /// the receipt when it advances beyond the last processed frame.
    pub(in crate::service) fn track_autonomous_publication(
        &self,
        key: &SessionKey,
    ) -> Arc<tokio::sync::watch::Sender<()>> {
        self.delegation_events.track(key)
    }

    /// Waits for in-flight autonomous frames of a runtime-idle session to
    /// reach the protocol host. A Service with no protocol consumer never waits.
    pub async fn wait_autonomous_publication(&self, key: &SessionKey) {
        if let Some(mut receipt) = self.delegation_events.pending(key) {
            let _ = receipt.changed().await;
        }
    }
    /// Emits a delegation event to the host subscribers.
    pub(super) fn emit_delegation(&self, event: ServerEvent) {
        self.delegation_events.status(self.routed_event(event));
    }

    pub(super) async fn publish_autonomous(&self, event: ServerEvent) {
        self.delegation_events
            .publish(self.routed_event(event))
            .await;
    }

    fn routed_event(&self, mut event: ServerEvent) -> ServerEvent {
        // A producer inside the engine knows a session by its Norte id; the
        // wire names it by the client's key. Sending the engine id through
        // put the frame on a session that does not exist on the wire, so the
        // host dropped it: job start and progress never reached a client,
        // while job *finish* did, because that one already carries the key.
        if let Some(session) = event.session.as_ref()
            && let Ok(id) = session.as_str().parse::<norte::SessionId>()
            && let Some(key) = self.sessions.key_for(id)
        {
            event.session = Some(key);
        }
        event
    }
    /// The next request id for an auto-turn.
    pub(crate) fn next_auto_request_id(&self) -> u64 {
        self.auto_request_id.fetch_add(1, Ordering::Relaxed)
    }
    /// Schedules the configured automatic turn for a completed child task.
    pub(super) fn schedule_auto_turn(self: &Arc<Self>, session: norte::SessionId, report: String) {
        if !self.config().tools.auto_turn_on_job_end {
            return;
        }
        self.schedule_pending_report(session, report);
    }

    /// The caller checked its own policy. Job-specific policies can enable a
    /// continuation even when automatic subagent responses are disabled.
    pub(super) fn schedule_pending_report(
        self: &Arc<Self>,
        session: norte::SessionId,
        report: String,
    ) {
        let Some(key) = self.sessions.key_for(session) else {
            return;
        };
        let service = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                service.auto_turns.wait_idle(&key).await;
                if service.wait_turn_slot(&key).await.is_err()
                    || !service.steering.is_pending(session, &report)
                {
                    return;
                }
                if service.auto_turn_on_job_end(session, Some(&report)).await
                    != super::auto_turns::Dispatch::ReservedElsewhere
                {
                    return;
                }
            }
        });
    }
}

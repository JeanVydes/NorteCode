//! Only the composition root can bind a command. Each consumer holds a weak
//! reference to a specific interface, never to the runtime or its registries.
use std::sync::{Arc, OnceLock, Weak};

use norte::SessionId;
use norte_code_wire::{
    JobInfo, JobProgressDelta, JobState, ServerEvent, ServerEventKind, SessionKey,
};

use super::super::{
    Service,
    background::shell_result,
    jobs::{JobSummary, job_info},
};

/// Late binding permits building and validating tool declarations before the
/// runtime lives in an Arc. Declarations never keep their owner alive.
pub(in crate::service) struct Binding<T: ?Sized>(OnceLock<Weak<T>>);
impl<T: ?Sized> Default for Binding<T> {
    fn default() -> Self {
        Self(OnceLock::new())
    }
}
pub(in crate::service) type Slot<T> = Arc<Binding<T>>;

pub(in crate::service) fn bind<T: ?Sized>(slot: &Slot<T>, port: &Arc<T>) {
    slot.0.get_or_init(|| Arc::downgrade(port));
}

pub(in crate::service) fn connected<T: ?Sized>(slot: &Slot<T>) -> Option<Arc<T>> {
    slot.0.get().and_then(Weak::upgrade)
}

#[derive(Default)]
pub(in crate::service) struct Ports {
    pub(in crate::service) jobs: Slot<dyn JobReports>,
    pub(in crate::service) runner: Slot<dyn super::super::subagents::SubagentRunner>,
    pub(in crate::service) spawn: Slot<dyn super::super::subagents::SpawnControl>,
    pub(in crate::service) commands: super::super::subagents::Commands,
}

impl Ports {
    pub(in crate::service) fn install(&self, host: &Arc<Service>) {
        bind(&self.jobs, &(host.clone() as Arc<dyn JobReports>));
        bind(
            &self.spawn,
            &(host.clone() as Arc<dyn super::super::subagents::SpawnControl>),
        );
        bind(
            &self.runner,
            &(host.clone() as Arc<dyn super::super::subagents::SubagentRunner>),
        );
        self.commands.install(host);
    }
}

/// A shell can report its own job. It cannot emit arbitrary host events,
/// select a profile, launch a turn, or choose which turn should be reserved.
pub(in crate::service) trait JobReports: Send + Sync {
    fn started(&self, session: SessionId, job: JobInfo);
    fn progress(&self, session: SessionId, delta: JobProgressDelta);
    fn finished(self: Arc<Self>, job: &JobSummary, script: &str);
}

impl JobReports for Service {
    fn started(&self, session: SessionId, job: JobInfo) {
        self.emit_delegation(ServerEvent::new(
            0,
            Some(SessionKey::new(session.to_string())),
            ServerEventKind::JobStarted(job),
        ));
    }
    fn progress(&self, session: SessionId, delta: JobProgressDelta) {
        self.emit_delegation(ServerEvent::new(
            0,
            Some(SessionKey::new(session.to_string())),
            ServerEventKind::JobProgressDelta(delta),
        ));
    }
    fn finished(self: Arc<Self>, job: &JobSummary, script: &str) {
        let info = job_info(job);
        let reserved = self.reserve_job_turn(job.session, &info);
        let announce = job.state != JobState::Killed;
        self.complete_background_job(
            job.session,
            Arc::clone(&self.steering),
            shell_result(job, script),
            info,
            reserved,
            announce,
        );
    }
}

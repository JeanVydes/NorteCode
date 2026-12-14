//! An engine ID may change during compaction. Resolve a durable claim by its
//! logical parent and host-issued call, not by whichever job matches first.
use super::{Arc, CallId, Cancellation, JobRegistry, JobStartError, SessionId};
use norte_code_wire::SessionKey;

impl JobRegistry {
    pub(in crate::service) fn try_start(
        &self,
        session: SessionId,
        call: CallId,
        label: &str,
        cancel: Arc<Cancellation>,
    ) -> Result<String, JobStartError> {
        self.register(None, session, call, label, cancel)
    }

    pub(in crate::service) fn try_start_supervised(
        &self,
        parent: &SessionKey,
        session: SessionId,
        call: CallId,
        label: &str,
        cancel: Arc<Cancellation>,
    ) -> Result<String, JobStartError> {
        self.register(Some(parent.clone()), session, call, label, cancel)
    }

    pub(in crate::service) fn active_supervised_job(
        &self,
        parent: &SessionKey,
        call: CallId,
    ) -> Option<(SessionId, String)> {
        let jobs = self.jobs();
        let mut matching = jobs.values().filter(|job| {
            !job.terminal
                && job.summary.call_id == call
                && job.supervised_parent.as_ref() == Some(parent)
        });
        let job = matching.next()?;
        matching
            .next()
            .is_none()
            .then(|| (job.summary.session, job.summary.id.clone()))
    }
}

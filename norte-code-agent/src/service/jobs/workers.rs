//! Admission, cancellation and completion of job executors.
use super::{JobRegistry, JobStartError, JobState};
use norte::Cancellation;

/// Tracks the executor, not the display status of its job.
pub(in crate::service) struct Worker {
    _tracked: tokio_util::task::task_tracker::TaskTrackerToken,
    stopping: tokio_util::sync::CancellationToken,
}

impl Worker {
    pub(in crate::service) async fn run<T>(
        self,
        cancel: &Cancellation,
        work: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(work);
        tokio::select! {
            result = &mut work => result,
            () = self.stopping.cancelled() => {
                cancel.cancel();
                work.await
            }
        }
    }
}

impl JobRegistry {
    pub(in crate::service) fn admit_worker(&self) -> Result<Worker, JobStartError> {
        let _jobs = self.jobs();
        if self.tasks.is_closed() {
            return Err(JobStartError::Closed);
        }
        Ok(Worker {
            _tracked: self.tasks.token(),
            stopping: self.stopping.clone(),
        })
    }

    pub(in crate::service) fn close(&self) {
        let mut jobs = self.jobs();
        self.tasks.close();
        self.stopping.cancel();
        for job in jobs.values_mut().filter(|job| !job.terminal) {
            job.summary.state = JobState::Killed;
            job.cancel.cancel();
        }
    }

    pub(in crate::service) async fn wait_closed(&self) {
        self.tasks.wait().await;
    }
}

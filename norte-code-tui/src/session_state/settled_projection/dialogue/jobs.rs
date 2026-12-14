//! Tab-scoped metadata and status reads on explicit refresh only. No polling, titles, job output, or implied control.
use super::{Dialogue, FutureExt, JoinHandle, PromptError, UiModel};
use crate::session_state::{JobSnapshot, UsageSnapshot};
use norte_code_wire::usage::UsageTotal;
use norte_code_wire::{JobState, SessionInfo, SessionJobs, SessionJobsRequest};
use std::task::Poll;

type Pending<T> = Option<JoinHandle<Result<T, PromptError>>>;

#[derive(Default)]
pub(super) struct Read {
    info: Pending<SessionInfo>,
    jobs: Pending<SessionJobs>,
    usage: Pending<UsageTotal>,
}

impl Drop for Read {
    fn drop(&mut self) {
        if let Some(task) = &self.info {
            task.abort();
        }
        if let Some(task) = &self.jobs {
            task.abort();
        }
        if let Some(task) = &self.usage {
            task.abort();
        }
    }
}

fn finished<T>(pending: &mut Pending<T>) -> Poll<Option<T>> {
    let Some(result) = pending.as_mut().and_then(|task| task.now_or_never()) else {
        return Poll::Pending;
    };
    *pending = None;
    Poll::Ready(result.ok().and_then(Result::ok))
}

impl Read {
    pub fn refresh_info(&mut self, client: &Dialogue) {
        if self.info.is_none() {
            let client = client.clone();
            self.info = Some(tokio::spawn(async move {
                client.lock().await.session_info().await
            }));
        }
    }

    pub fn request(&mut self, client: &Dialogue) {
        if self.jobs.is_none() {
            let client = client.clone();
            self.jobs = Some(tokio::spawn(async move {
                client
                    .lock()
                    .await
                    .jobs(SessionJobsRequest { limit: 100 })
                    .await
            }));
        }
        if self.usage.is_none() {
            let client = client.clone();
            self.usage = Some(tokio::spawn(
                async move { client.lock().await.usage().await },
            ));
        }
    }

    pub fn fold(&mut self, model: &mut UiModel) -> bool {
        let mut changed = false;
        if let Poll::Ready(Some(info)) = finished(&mut self.info) {
            changed |= super::directory::apply_info(model, info);
        }
        if let Poll::Ready(result) = finished(&mut self.jobs) {
            model.session_mut().job_snapshot =
                result.map_or(JobSnapshot::Unavailable, JobSnapshot::from);
            changed = true;
        }
        if let Poll::Ready(result) = finished(&mut self.usage) {
            model.session_mut().session_usage =
                result.map_or(UsageSnapshot::Unavailable, UsageSnapshot::Loaded);
            changed = true;
        }
        changed
    }
}

impl From<SessionJobs> for JobSnapshot {
    fn from(snapshot: SessionJobs) -> Self {
        Self::Loaded {
            running: snapshot
                .jobs
                .iter()
                .filter(|job| job.state == JobState::Running)
                .count(),
            partial: snapshot.has_more,
        }
    }
}

impl JobSnapshot {
    pub(crate) fn label(self) -> Option<String> {
        Some(match self {
            Self::NotRequested => return None,
            Self::Unavailable
            | Self::Loaded {
                running: 0,
                partial: true,
            } => "J ?".into(),
            Self::Loaded {
                running,
                partial: true,
            } => format!("J≥{running}"),
            Self::Loaded {
                running,
                partial: false,
            } => format!("J {running}"),
        })
    }
}

#[cfg(test)]
#[path = "../../../../tests/unit/settled_projection/jobs.rs"]
mod tests;

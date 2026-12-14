//! Policy and dispatch for a turn triggered by a completed job.

mod reservations;
pub(super) use reservations::AutoTurns;
use std::sync::PoisonError;

use futures_util::StreamExt as _;
use norte_code_wire::{JobInfo, JobTurnPolicy, Phase, ServerEvent, SessionKey};

use super::Service;
use super::delegation::job_policy_allows_turn;

#[derive(Eq, PartialEq)]
pub(super) enum Dispatch {
    Settled,
    ReservedElsewhere,
}

impl Service {
    /// Whether a job's reservation produced a turn.
    pub fn session_job_triggered_new_turn(&self, session: &SessionKey, job: &str) -> Option<bool> {
        self.session_job(session, job)?;
        Some(self.auto_turns.reserved(job))
    }

    /// Waits for the turn a job reserved, or `None` if it never started.
    pub async fn session_job_new_turn_id(&self, session: &SessionKey, job: &str) -> Option<u64> {
        self.session_job(session, job)?;
        self.auto_turns.turn_of(job).await
    }

    /// Starts a turn for a job's report, if the policy allows it.
    ///
    /// Returns the session it will run on when it reserved one.
    pub(super) fn reserve_job_turn(
        &self,
        session: norte::SessionId,
        job: &JobInfo,
    ) -> Option<SessionKey> {
        if !self.job_wants_turn(session, job) {
            return None;
        }
        let key = self.sessions.key_for(session)?;
        if self
            .sessions
            .read(&key, |record| record.phase() != Phase::Idle)
            .unwrap_or(true)
        {
            return None;
        }
        self.auto_turns.reserve(key, &job.id)
    }

    fn job_wants_turn(&self, session: norte::SessionId, job: &JobInfo) -> bool {
        let policy = self
            .job_turn_policies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&session)
            .copied()
            .unwrap_or_else(|| {
                if self.config().tools.auto_turn_on_job_end {
                    JobTurnPolicy::Always
                } else {
                    JobTurnPolicy::Never
                }
            });
        job_policy_allows_turn(policy, job)
    }

    /// Runs the turn a job reserved and reports it on the delegation stream.
    pub(super) async fn run_reserved_job_turn(
        self: &std::sync::Arc<Self>,
        key: SessionKey,
        report: String,
        job: JobInfo,
        emit_event: bool,
    ) {
        let _publication = self.track_autonomous_publication(&key);
        let request_id = self.next_auto_request_id();
        let mut reported = false;
        match self
            .start_turn(
                super::turn_names::TurnOrigin::for_report(request_id, Some(report)),
                Some(key.clone()),
                None,
                Vec::new(),
                None,
                false,
            )
            .await
        {
            Ok(mut stream) => {
                while let Some(event) = stream.next().await {
                    if !reported
                        && let norte_code_wire::ServerEventKind::TurnStarted(started) = &event.kind
                    {
                        self.auto_turns.started(&job.id, started.turn);
                        if emit_event {
                            self.publish_autonomous(super::auto_turns::job_end_event(
                                Some(key.clone()),
                                job.clone(),
                                true,
                                Some(started.turn),
                                None,
                            ))
                            .await;
                        }
                        reported = true;
                    }
                    // A turn started here has no request behind it, so nobody
                    // else reads its stream: forwarding it is what lets the
                    // client see the injected message, the answer and the end.
                    self.publish_autonomous(event).await;
                }
            }
            Err(error) => {
                tracing::warn!(session = %key, %error, "job-triggered turn could not start");
            }
        }
        if !reported && emit_event {
            self.publish_autonomous(super::auto_turns::job_end_event(
                Some(key.clone()),
                job.clone(),
                false,
                None,
                None,
            ))
            .await;
        }
        self.auto_turns.release(&job.id);
    }

    /// Queues a completed job's report and emits its terminal event.
    pub(crate) fn complete_background_job(
        self: &std::sync::Arc<Self>,
        session: norte::SessionId,
        steering: std::sync::Arc<super::steering::Steering>,
        steered: super::steering::Steered,
        job: JobInfo,
        reserved_turn: Option<SessionKey>,
        emit_event: bool,
    ) {
        let service = std::sync::Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = service.queue_job_result(session, &steered).await {
                tracing::warn!(session = %session, %error, "could not persist job result in session history");
            }
            let report = steered.id.clone();
            steering.push(session, steered);
            if let Some(key) = reserved_turn {
                service
                    .run_reserved_job_turn(key, report, job, emit_event)
                    .await;
            } else {
                if service.job_wants_turn(session, &job) {
                    service.schedule_pending_report(session, report);
                }
                if !emit_event {
                    return;
                }
                let injected_into_turn_id = service.jobs.receiving_turn(session, &job.id);
                service
                    .publish_autonomous(super::auto_turns::job_end_event(
                        service.sessions.key_for(session),
                        job,
                        false,
                        None,
                        injected_into_turn_id,
                    ))
                    .await;
            }
        });
    }

    /// Starts a turn on its own because a job ended with a result to read.
    pub(super) async fn auto_turn_on_job_end(
        self: &std::sync::Arc<Self>,
        session: norte::SessionId,
        report: Option<&str>,
    ) -> Dispatch {
        if report.is_none() && !self.config().tools.auto_turn_on_job_end {
            return Dispatch::Settled;
        }
        let Some(key) = self.sessions.key_for(session) else {
            return Dispatch::Settled;
        };
        if self
            .sessions
            .read(&key, |record| record.phase() != Phase::Idle)
            .unwrap_or(true)
        {
            // A new client can win admission between the wakeup and this check.
            // Wait for its real receipt rather than abandoning an unconsumed report.
            return if report.is_some() && self.turn_busy(&key) {
                Dispatch::ReservedElsewhere
            } else {
                Dispatch::Settled
            };
        }
        let Some(reserved) = self.auto_turns.reserve(key.clone(), &format!("auto:{key}")) else {
            // The later reporter waits for the winner to release and checks whether its input was consumed.
            return Dispatch::ReservedElsewhere;
        };
        debug_assert_eq!(reserved, key);
        let _publication = self.track_autonomous_publication(&key);
        let request_id = self.next_auto_request_id();
        match self
            .start_turn(
                super::turn_names::TurnOrigin::for_report(request_id, report.map(str::to_owned)),
                Some(key.clone()),
                None,
                Vec::new(),
                None,
                false,
            )
            .await
        {
            Ok(mut stream) => {
                while let Some(event) = stream.next().await {
                    self.publish_autonomous(event).await;
                }
            }
            Err(error) => {
                tracing::warn!(session = %key, %error, "auto-turn could not start");
            }
        }
        self.auto_turns.release(&format!("auto:{key}"));
        Dispatch::Settled
    }
}

/// What a job's end tells the delegation stream.
pub(super) fn job_end_event(
    session: Option<SessionKey>,
    job: JobInfo,
    triggered_new_turn: bool,
    new_turn_id: Option<u64>,
    injected_into_turn_id: Option<u64>,
) -> ServerEvent {
    ServerEvent {
        request_id: 0,
        session,
        kind: norte_code_wire::ServerEventKind::JobFinished(norte_code_wire::JobFinishedEvent {
            job,
            triggered_new_turn,
            new_turn_id,
            injected_into_turn_id,
        }),
    }
}

//! Turns that start on their own: a finished job's report, and the auto-turn
//! one flag allows.
//!
//! Two pieces of state used to be separate maps - the sessions with an
//! auto-turn running, and the job reservations with the turn each produced -
//! and every path had to update both. They are one reservation here: a job
//! reserves a turn, the turn reports its number, and the reservation ends when
//! the turn does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::PoisonError;

use futures_util::StreamExt as _;
use norte_code_wire::{JobInfo, JobTurnPolicy, Phase, ServerEvent, SessionKey};

use super::Service;
use super::delegation::job_policy_allows_turn;
use super::session_index;

/// One turn a job asked for.
#[derive(Clone, Debug)]
struct Reservation {
    session: SessionKey,
    /// The turn it became, once it started.
    turn: Option<u64>,
}

/// The auto-turns reserved, by the job that reserved them.
#[derive(Default)]
pub(super) struct AutoTurns {
    by_job: Mutex<BTreeMap<String, Reservation>>,
    /// Sessions with one running, so two jobs never start two at once.
    sessions: Mutex<BTreeSet<SessionKey>>,
    changed: tokio::sync::Notify,
}

impl AutoTurns {
    /// Reserves a turn for `job` on `session`, if the session is idle.
    pub(super) fn reserve(&self, session: SessionKey, job: &str) -> Option<SessionKey> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if !sessions.insert(session.clone()) {
            return None;
        }
        self.by_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                job.to_owned(),
                Reservation {
                    session: session.clone(),
                    turn: None,
                },
            );
        Some(session)
    }

    /// Records the turn a reservation became.
    pub(super) fn started(&self, job: &str, turn: u64) {
        if let Some(reservation) = self
            .by_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(job)
        {
            reservation.turn = Some(turn);
        }
        self.changed.notify_waiters();
    }

    /// Ends a reservation, whether it started or not.
    pub(super) fn release(&self, job: &str) {
        let reservation = self
            .by_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(job);
        if let Some(reservation) = reservation {
            self.sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&reservation.session);
        }
        self.changed.notify_waiters();
    }

    /// Whether a job reserved a turn at all.
    pub(super) fn reserved(&self, job: &str) -> bool {
        self.by_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(job)
    }

    /// Waits for the turn a reservation became, or `None` when it ended
    /// without one.
    pub(super) async fn turn_of(&self, job: &str) -> Option<u64> {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let state = self
                .by_job
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(job)
                .map(|reservation| reservation.turn);
            match state {
                Some(Some(turn)) => return Some(turn),
                Some(None) => notified.await,
                None => return None,
            }
        }
    }
}

impl Service {
    /// The turn running in a session, by the engine's session id.
    pub(crate) fn active_turn_id(&self, session: norte::SessionId) -> Option<u64> {
        let key = session_index::key_in(&self.lock_sessions(), session)?;
        self.turns.active(&key)
    }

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
        if !job_policy_allows_turn(policy, job) {
            return None;
        }
        let key = session_index::key_in(&self.lock_sessions(), session)?;
        if self
            .lock_sessions()
            .get(&key)
            .is_none_or(|record| record.phase() != Phase::Idle)
        {
            return None;
        }
        self.auto_turns.reserve(key, &job.id)
    }

    /// Runs the turn a job reserved and reports it on the delegation stream.
    pub(super) async fn run_reserved_job_turn(
        self: &std::sync::Arc<Self>,
        key: SessionKey,
        _session_id: norte::SessionId,
        job: JobInfo,
        emit_event: bool,
    ) {
        let request_id = self.next_auto_request_id();
        let mut reported = false;
        match self
            .start_turn(request_id, Some(key.clone()), None, Vec::new(), None, false)
            .await
        {
            Ok(mut stream) => {
                while let Some(event) = stream.next().await {
                    if !reported
                        && let norte_code_wire::ServerEventKind::TurnStarted(started) = &event.kind
                    {
                        self.auto_turns.started(&job.id, started.turn);
                        if emit_event {
                            self.emit_delegation(super::auto_turns::job_end_event(
                                Some(key.clone()),
                                job.clone(),
                                true,
                                Some(started.turn),
                                None,
                            ));
                        }
                        reported = true;
                    }
                    // A turn started here has no request behind it, so nobody
                    // else reads its stream: forwarding it is what lets the
                    // client see the injected message, the answer and the end.
                    self.emit_delegation(event);
                }
            }
            Err(error) => {
                tracing::warn!(session = %key, %error, "job-triggered turn could not start");
            }
        }
        if !reported && emit_event {
            self.emit_delegation(super::auto_turns::job_end_event(
                Some(key.clone()),
                job.clone(),
                false,
                None,
                None,
            ));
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
            steering.push(session, steered);
            if let Some(key) = reserved_turn {
                service
                    .run_reserved_job_turn(key, session, job, emit_event)
                    .await;
            } else if emit_event {
                let injected_into_turn_id = service.active_turn_id(session);
                service.emit_delegation(super::auto_turns::job_end_event(
                    None,
                    job,
                    false,
                    None,
                    injected_into_turn_id,
                ));
            }
        });
    }

    /// Starts a turn on its own because a job ended with a result to read.
    pub(super) async fn auto_turn_on_job_end(
        self: &std::sync::Arc<Self>,
        session: norte::SessionId,
    ) {
        if !self.config().tools.auto_turn_on_job_end {
            return;
        }
        let Some(key) = session_index::key_in(&self.lock_sessions(), session) else {
            return;
        };
        if self
            .lock_sessions()
            .get(&key)
            .is_none_or(|record| record.phase() != Phase::Idle)
        {
            return;
        }
        let Some(reserved) = self.auto_turns.reserve(key.clone(), &format!("auto:{key}")) else {
            // An auto-turn for this session is already in progress.
            return;
        };
        debug_assert_eq!(reserved, key);
        let request_id = self.next_auto_request_id();
        match self
            .start_turn(request_id, Some(key.clone()), None, Vec::new(), None, false)
            .await
        {
            Ok(mut stream) => while stream.next().await.is_some() {},
            Err(error) => {
                tracing::warn!(session = %key, %error, "auto-turn could not start");
            }
        }
        self.auto_turns.release(&format!("auto:{key}"));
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

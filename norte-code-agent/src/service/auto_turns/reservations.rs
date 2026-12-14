//! Holds one auto-turn reservation per active session and job.
use norte_code_wire::SessionKey;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

/// One turn a job asked for.
#[derive(Clone, Debug)]
struct Reservation {
    session: SessionKey,
    /// The turn it became, once it started.
    turn: Option<u64>,
}

/// The auto-turns reserved, by the job that reserved them.
#[derive(Default)]
pub(in crate::service) struct AutoTurns {
    by_job: Mutex<BTreeMap<String, Reservation>>,
    /// Sessions with one running, so two jobs never start two at once.
    sessions: Mutex<BTreeSet<SessionKey>>,
    changed: tokio::sync::Notify,
}

impl AutoTurns {
    /// Reserves a turn for `job` on `session`, if the session is idle.
    pub(in crate::service) fn reserve(&self, session: SessionKey, job: &str) -> Option<SessionKey> {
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

    /// Waits until another completion no longer holds the session reservation.
    pub(in crate::service) async fn wait_idle(&self, key: &SessionKey) {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(key)
            {
                return;
            }
            notified.await;
        }
    }

    /// Records the turn a reservation became.
    pub(in crate::service) fn started(&self, job: &str, turn: u64) {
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
    pub(in crate::service) fn release(&self, job: &str) {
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
    pub(in crate::service) fn reserved(&self, job: &str) -> bool {
        self.by_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(job)
    }

    /// Waits for the turn a reservation became, or `None` when it ended
    /// without one.
    pub(in crate::service) async fn turn_of(&self, job: &str) -> Option<u64> {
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

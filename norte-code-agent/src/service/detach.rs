//! Where a running call's detach token is published.
//!
//! A call is the one thing a turn can be stuck on, and cancelling the turn is a
//! blunt answer: it kills the work. Detaching is the other answer: the call
//! returns at once, the work keeps running as a job, and the turn carries on.
//!
//! Norte gives a tool the means (`ToolContext::detached`), but not a place for
//! the host to signal it from outside: the engine builds the context and runs
//! the call in one move. This registry is that place, and it holds every call
//! of the session, not only the last one: a session can run several tools at
//! once, and letting go of one is not letting go of the others.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use norte::{Cancellation, SessionId};

/// The detach tokens of the calls each session is running.
///
/// A call publishes its token before it runs and removes it after, so what is
/// here is exactly what a client can still let go of.
#[derive(Default)]
pub(super) struct DetachRegistry {
    running: Mutex<BTreeMap<SessionId, Vec<Arc<Cancellation>>>>,
}

impl DetachRegistry {
    /// Asks every running call of the session to stop waiting.
    ///
    /// Answers whether there was at least one call to ask: a session whose
    /// turn is between calls has none, and that is not an error: the keystroke
    /// simply had nothing to reach.
    pub(super) fn detach(&self, session: SessionId) -> bool {
        let mut running = self.lock();
        let Some(tokens) = running.get_mut(&session) else {
            return false;
        };
        let mut reached = false;
        for token in tokens.iter() {
            if !token.is_cancelled() {
                token.cancel();
                reached = true;
            }
        }
        tokens.retain(|token| !token.is_cancelled());
        if tokens.is_empty() {
            running.remove(&session);
        }
        reached
    }

    pub(super) fn attach(&self, session: SessionId, token: Arc<Cancellation>) {
        self.lock().entry(session).or_default().push(token);
    }

    /// Forgets one call's token; the other calls of the session keep theirs.
    pub(super) fn release(&self, session: SessionId, token: &Arc<Cancellation>) {
        let mut running = self.lock();
        if let Some(tokens) = running.get_mut(&session) {
            tokens.retain(|held| !Arc::ptr_eq(held, token));
            if tokens.is_empty() {
                running.remove(&session);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<SessionId, Vec<Arc<Cancellation>>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

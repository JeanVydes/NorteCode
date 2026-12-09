//! Who owns the running turn of each session, and how it ends.
//!
//! One authority answers every question about a session's execution: is one
//! running, which one, may a new one start, and what closed it. The pieces it
//! owns used to be separate maps that every method had to update in the right
//! order - an active turn, a cancellation token with its generation, an
//! admission permit - and a bug was one of them being left behind.
//!
//! A turn is identified by its session and its number. Everything that ends a
//! turn - the engine, a person cancelling, a watchdog - names that identity,
//! so a late decision about an old turn can never be applied to a new one.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// One registered turn, with what cancellation reaches.
#[derive(Debug)]
pub(super) struct CancelRegistration {
    pub(super) generation: u64,
    pub(super) token: CancellationToken,
}

/// The running turn of every session.
#[derive(Default)]
pub(super) struct TurnCoordinator {
    /// Which turn is running, by session.
    active: Mutex<BTreeMap<norte_code_wire::SessionKey, u64>>,
    /// What cancels it, with a generation so an old registration is not
    /// removed by a new turn's cleanup.
    cancels: Mutex<BTreeMap<norte_code_wire::SessionKey, CancelRegistration>>,
    next_generation: AtomicU64,
    /// One turn at a time per session: a permit, not a lock, because the turn
    /// owns it for as long as it runs.
    gates: Mutex<BTreeMap<norte_code_wire::SessionKey, Arc<Semaphore>>>,
}

impl TurnCoordinator {
    /// The admission gate of `session`.
    pub(super) fn gate(&self, session: &norte_code_wire::SessionKey) -> Arc<Semaphore> {
        self.gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(session.clone())
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone()
    }

    /// Registers `token` as what cancels the turn of `session`.
    pub(super) fn register(
        &self,
        session: norte_code_wire::SessionKey,
        token: CancellationToken,
    ) -> u64 {
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        self.cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session, CancelRegistration { generation, token });
        generation
    }

    /// Removes the registration `generation` made, if it is still the one.
    pub(super) fn remove(&self, session: &norte_code_wire::SessionKey, generation: u64) {
        let mut cancels = self.cancels.lock().unwrap_or_else(PoisonError::into_inner);
        if cancels
            .get(session)
            .is_some_and(|registration| registration.generation == generation)
        {
            cancels.remove(session);
        }
    }

    /// The token that cancels the turn of `session`, if one is registered.
    pub(super) fn cancellation(
        &self,
        session: &norte_code_wire::SessionKey,
    ) -> Option<CancellationToken> {
        self.cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .map(|registration| registration.token.clone())
    }

    /// Signals the turn of `session`, if one is registered.
    pub(super) fn cancel(&self, session: &norte_code_wire::SessionKey) -> bool {
        let cancels = self.cancels.lock().unwrap_or_else(PoisonError::into_inner);
        match cancels.get(session) {
            Some(registration) => {
                registration.token.cancel();
                true
            }
            None => false,
        }
    }

    /// The turn running for `session`.
    pub(super) fn active(&self, session: &norte_code_wire::SessionKey) -> Option<u64> {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .copied()
    }

    /// Records `turn` as the running one of `session`.
    pub(super) fn set_active(&self, session: norte_code_wire::SessionKey, turn: u64) {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session, turn);
    }

    /// Forgets `turn` if it is still the running one, answering whether it was.
    ///
    /// A later turn is never removed by an earlier turn's end.
    pub(super) fn take_active(&self, session: &norte_code_wire::SessionKey, turn: u64) -> bool {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if active.get(session) != Some(&turn) {
            return false;
        }
        active.remove(session);
        true
    }
}

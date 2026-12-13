//! Admission, cancellation and terminal publication for one live execution.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use norte_code_wire::SessionKey;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

use crate::ServiceError;

mod publication;
mod retirement;
pub(super) use publication::Publication;
use publication::Release;
use retirement::Retirement;

#[derive(Default)]
pub(super) struct TurnCoordinator {
    pub(super) windows: super::turn::observations::Windows,
    slots: Mutex<BTreeMap<SessionKey, Slot>>,
    drain: TaskTracker,
    stopping: CancellationToken,
    deadline: CancellationToken,
}

struct Slot {
    gate: Arc<Semaphore>,
    owner: Weak<Admission>,
    handoff: Arc<Mutex<()>>,
    retiring: bool,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(1)),
            owner: Weak::new(),
            handoff: Arc::default(),
            retiring: false,
        }
    }
}

/// The runner owns this gate through preflight, execution and terminal handoff.
pub(super) struct Admission {
    release: Release,
    _tracked: TaskTrackerToken,
    cancel: CancellationToken,
    state: Mutex<Execution>,
}

enum Execution {
    Preparing,
    Running(u64),
    Publishing(u64),
    Finished,
}

/// A delayed consumer can signal only its own runner, without retaining the gate.
pub(super) struct TurnReceipt(Weak<Admission>);

impl TurnReceipt {
    pub(super) fn cancel(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|owner| TurnCoordinator::signal(&owner, None).is_some())
    }
}

impl Admission {
    pub(super) fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub(super) fn start(self: &Arc<Self>, turn: u64) -> TurnReceipt {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = Execution::Running(turn);
        TurnReceipt(Arc::downgrade(self))
    }

    pub(super) fn is_running(&self, turn: u64) -> bool {
        matches!(*self.state.lock().unwrap_or_else(PoisonError::into_inner),Execution::Running(id) if id==turn)
    }

    fn active(&self) -> Option<u64> {
        match *self.state.lock().unwrap_or_else(PoisonError::into_inner) {
            Execution::Preparing | Execution::Finished => None,
            Execution::Running(id) | Execution::Publishing(id) => Some(id),
        }
    }

    fn claim(self: Arc<Self>, turn: u64) -> Option<Publication> {
        let cancelled = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !matches!(*state, Execution::Running(id) if id == turn) {
                return None;
            }
            *state = Execution::Publishing(turn);
            self.cancel.is_cancelled()
        };
        Some(Publication {
            owner: self,
            cancelled,
        })
    }
}

impl TurnCoordinator {
    fn gate(&self, session: &SessionKey) -> Result<Arc<Semaphore>, ServiceError> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if self.drain.is_closed() {
            return Err(ServiceError::TurnGateClosed);
        }
        let slot = slots.entry(session.clone()).or_default();
        if slot.retiring {
            return Err(ServiceError::TurnGateClosed);
        }
        Ok(Arc::clone(&slot.gate))
    }

    pub(super) async fn wait_slot(&self, session: &SessionKey) -> Result<(), ServiceError> {
        self.gate(session)?
            .acquire_owned()
            .await
            .map(drop)
            .map_err(|_| ServiceError::TurnGateClosed)
    }

    pub(super) async fn admit(&self, session: &SessionKey) -> Result<Arc<Admission>, ServiceError> {
        let permit = self
            .gate(session)?
            .acquire_owned()
            .await
            .map_err(|_| ServiceError::TurnGateClosed)?;
        self.install(session, permit)
    }

    pub(super) fn try_admit(&self, session: &SessionKey) -> Result<Arc<Admission>, ServiceError> {
        let permit = self
            .gate(session)?
            .try_acquire_owned()
            .map_err(|error| match error {
                tokio::sync::TryAcquireError::NoPermits => ServiceError::SessionBusy,
                tokio::sync::TryAcquireError::Closed => ServiceError::TurnGateClosed,
            })?;
        self.install(session, permit)
    }

    fn install(
        &self,
        session: &SessionKey,
        permit: OwnedSemaphorePermit,
    ) -> Result<Arc<Admission>, ServiceError> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if self.drain.is_closed() {
            return Err(ServiceError::TurnGateClosed);
        }
        let Some(slot) = slots.get_mut(session) else {
            return Err(ServiceError::TurnGateClosed);
        };
        if slot.retiring || !Arc::ptr_eq(&slot.gate, permit.semaphore()) {
            return Err(ServiceError::TurnGateClosed);
        }
        let _handoff = slot.handoff.lock().unwrap_or_else(PoisonError::into_inner);
        let owner = Arc::new(Admission {
            _tracked: self.drain.token(),
            release: Release::new(permit, Arc::clone(&slot.handoff)),
            cancel: self.stopping.child_token(),
            state: Mutex::new(Execution::Preparing),
        });
        slot.owner = Arc::downgrade(&owner);
        Ok(owner)
    }

    pub(super) fn retire(&self, key: &SessionKey) -> Result<Retirement<'_>, ServiceError> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if self.drain.is_closed() {
            return Err(ServiceError::TurnGateClosed);
        }
        let slot = slots.entry(key.clone()).or_default();
        if slot.retiring {
            return Err(ServiceError::SessionBusy);
        }
        slot.retiring = true;
        if let Some(owner) = slot.owner.upgrade() {
            owner.cancel.cancel();
        }
        Ok(Retirement {
            table: self,
            key: key.clone(),
            gate: Arc::clone(&slot.gate),
            permit: None,
        })
    }

    pub(super) fn deadline(&self) -> CancellationToken {
        self.deadline.clone()
    }

    pub(super) async fn shutdown(&self) {
        {
            let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            self.drain.close();
            for slot in slots.values() {
                slot.gate.close();
            }
        }
        self.stopping.cancel();
        if tokio::time::timeout(
            std::time::Duration::from_secs(super::types::CANCEL_CLOSE_GRACE),
            self.drain.wait(),
        )
        .await
        .is_err()
        {
            // A blocked client or provider must not hold the host open forever.
            self.deadline.cancel();
            self.drain.wait().await;
        }
    }

    fn owner(&self, session: &SessionKey) -> Option<Arc<Admission>> {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)?
            .owner
            .upgrade()
    }

    pub(super) fn busy(&self, session: &SessionKey) -> bool {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .is_some_and(|slot| slot.gate.available_permits() == 0)
    }

    pub(super) fn cancellation(&self, session: &SessionKey) -> Option<CancellationToken> {
        self.owner(session).map(|owner| owner.cancellation())
    }

    /// Both signalling and any later watchdog refer to this exact admission,
    /// including cancellation before the engine has assigned a turn number.
    pub(super) fn cancel(&self, session: &SessionKey) -> Option<Cancelled> {
        Self::signal(&self.owner(session)?, None)
    }

    pub(super) fn cancel_active(&self, session: &SessionKey, turn: u64) -> Option<Cancelled> {
        Self::signal(&self.owner(session)?, Some(turn))
    }

    fn signal(owner: &Arc<Admission>, target: Option<u64>) -> Option<Cancelled> {
        let state = owner.state.lock().unwrap_or_else(PoisonError::into_inner);
        let cancellable = match *state {
            Execution::Preparing => target.is_none(),
            Execution::Running(id) => target.is_none_or(|expected| expected == id),
            Execution::Publishing(_) | Execution::Finished => false,
        };
        if !cancellable {
            return None;
        }
        owner.cancel.cancel();
        Some(Cancelled(Arc::downgrade(owner)))
    }

    pub(super) fn preparing_or_running_lease(
        &self,
        session: &SessionKey,
    ) -> Option<Weak<Admission>> {
        self.owner(session).as_ref().map(Arc::downgrade)
    }

    pub(super) fn active_lease(&self, session: &SessionKey, turn: u64) -> Option<Weak<Admission>> {
        let owner = self.owner(session)?;
        owner.is_running(turn).then(|| Arc::downgrade(&owner))
    }

    pub(super) fn active(&self, session: &SessionKey) -> Option<u64> {
        self.owner(session)?.active()
    }

    pub(super) fn publish(&self, session: &SessionKey, turn: u64) -> Option<Publication> {
        self.owner(session)?.claim(turn)
    }
}

/// Sleeping watchdogs do not hold an admission permit.
pub(super) struct Cancelled(Weak<Admission>);

impl Cancelled {
    pub(super) fn claim(&self) -> Option<(u64, Publication)> {
        let owner = self.0.upgrade()?;
        let turn = owner.active()?;
        Some((turn, owner.claim(turn)?))
    }
}

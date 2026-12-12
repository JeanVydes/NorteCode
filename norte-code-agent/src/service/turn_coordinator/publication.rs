//! Terminal notification belongs to the same permit as the old runner's final writes.
use super::{Admission, Arc, Execution, Mutex, OwnedSemaphorePermit, PoisonError};
use norte_code_wire::ServerEvent;
use tokio::sync::mpsc;

type Notice = (mpsc::OwnedPermit<ServerEvent>, ServerEvent);

pub(super) struct Release {
    permit: Option<OwnedSemaphorePermit>,
    handoff: Arc<Mutex<()>>,
    notice: Mutex<Option<Notice>>,
}

impl Release {
    pub(super) fn new(permit: OwnedSemaphorePermit, handoff: Arc<Mutex<()>>) -> Self {
        Self {
            permit: Some(permit),
            handoff,
            notice: Mutex::default(),
        }
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        // Last owner alone reaches this point, after all its work (including
        // compaction). The successor can acquire the semaphore now, but cannot
        // install a new runner before the old terminal is enqueued.
        let _handoff = self.handoff.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.permit.take());
        if let Some((slot, event)) = self
            .notice
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            slot.send(event);
        }
    }
}

/// Exactly one publisher may settle a turn. Its owner remains visible and the
/// successor remains gated until the terminal event has been handed off.
pub(in crate::service) struct Publication {
    pub(super) owner: Arc<Admission>,
    pub(in crate::service) cancelled: bool,
}

impl Drop for Publication {
    fn drop(&mut self) {
        *self
            .owner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Execution::Finished;
    }
}

impl Publication {
    pub(in crate::service) async fn after_release(
        &self,
        tx: &mpsc::Sender<ServerEvent>,
        event: ServerEvent,
    ) -> bool {
        let Ok(slot) = tx.clone().reserve_owned().await else {
            return false;
        };
        *self
            .owner
            .release
            .notice
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((slot, event));
        true
    }
}

//! Draining one logical session for destructive cleanup.

use super::{
    Arc, OwnedSemaphorePermit, PoisonError, Semaphore, ServiceError, SessionKey, TurnCoordinator,
};

/// Prevents admission throughout a destructive operation. On cancellation or
/// an I/O error the same gate reopens; a previous owner is never bypassed.
pub(in crate::service) struct Retirement<'a> {
    pub(super) table: &'a TurnCoordinator,
    pub(super) key: SessionKey,
    pub(super) gate: Arc<Semaphore>,
    pub(super) permit: Option<OwnedSemaphorePermit>,
}

impl Retirement<'_> {
    pub(in crate::service) async fn drain(&mut self) -> Result<(), ServiceError> {
        self.permit = Some(
            tokio::time::timeout(
                std::time::Duration::from_secs(
                    crate::service::types::CANCEL_CLOSE_GRACE.saturating_add(1),
                ),
                Arc::clone(&self.gate).acquire_owned(),
            )
            .await
            .map_err(|_| ServiceError::SessionBusy)?
            .map_err(|_| ServiceError::TurnGateClosed)?,
        );
        Ok(())
    }

    pub(in crate::service) fn finish(self) {
        self.table
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

impl Drop for Retirement<'_> {
    fn drop(&mut self) {
        let mut slots = self
            .table
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = slots.get_mut(&self.key)
            && Arc::ptr_eq(&slot.gate, &self.gate)
        {
            slot.retiring = false;
        }
    }
}

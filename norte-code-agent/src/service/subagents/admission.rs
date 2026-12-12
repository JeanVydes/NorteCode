//! Process-local admission of delegated executions. Restored child records are
//! not workers: they reserve nothing until the next execution actually starts.
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError};

use norte_code_wire::SessionKey;

#[derive(Debug, Default)]
struct Occupancy {
    by_parent: HashMap<SessionKey, usize>,
    total: usize,
    global_limit: Option<NonZeroUsize>,
}

/// Distinct limits keep per-parent policy separate from machine capacity.
#[derive(Debug, thiserror::Error)]
pub(in crate::service) enum AdmissionDenied {
    #[error(
        "PARENT_SUBAGENT_LIMIT_EXCEEDED: parent `{parent}` has {running}/{limit} delegated runs; wait for a child to finish"
    )]
    Parent {
        parent: SessionKey,
        running: usize,
        limit: usize,
    },
    #[error(
        "GLOBAL_SUBAGENT_LIMIT_EXCEEDED: service has {total}/{global} delegated runs; parent `{parent}` has {running}/{limit}"
    )]
    Global {
        parent: SessionKey,
        running: usize,
        limit: usize,
        total: usize,
        global: NonZeroUsize,
    },
}

/// All registries share the host ledger, not one parent's budget.
#[derive(Debug, Default)]
pub(in crate::service) struct Gate(Mutex<Occupancy>, tokio::sync::watch::Sender<()>);

impl Gate {
    pub(in crate::service) fn changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.1.subscribe()
    }
    pub(in crate::service) fn notify_change(&self) {
        self.1.send_replace(());
    }
    pub(in crate::service) fn set_global_limit(&self, limit: Option<NonZeroUsize>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .global_limit = limit;
        self.1.send_replace(());
    }

    pub(in crate::service) fn acquire(
        self: &Arc<Self>,
        parent: &SessionKey,
        limit: usize,
    ) -> Result<Permit, AdmissionDenied> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let active = book.by_parent.get(parent).copied().unwrap_or(0);
        if active >= limit {
            return Err(AdmissionDenied::Parent {
                parent: parent.clone(),
                running: active,
                limit,
            });
        }
        if let Some(global) = book.global_limit
            && book.total >= global.get()
        {
            return Err(AdmissionDenied::Global {
                parent: parent.clone(),
                running: active,
                limit,
                total: book.total,
                global,
            });
        }
        book.by_parent
            .insert(parent.clone(), active.saturating_add(1));
        book.total = book.total.saturating_add(1);
        Ok(Permit {
            gate: Arc::clone(self),
            parent: parent.clone(),
        })
    }
}

/// Non-cloneable ownership follows the worker, including launch and cancellation.
#[derive(Debug)]
pub(in crate::service) struct Permit {
    gate: Arc<Gate>,
    parent: SessionKey,
}

impl Permit {
    pub(in crate::service) fn parent(&self) -> &SessionKey {
        &self.parent
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut book = self.gate.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = book.by_parent.get_mut(&self.parent) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                book.by_parent.remove(&self.parent);
            }
            book.total = book.total.saturating_sub(1);
            drop(book);
            self.gate.1.send_replace(());
        }
    }
}

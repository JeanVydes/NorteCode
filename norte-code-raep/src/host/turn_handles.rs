//! The event-stream tasks that outlive the command that started them.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::task::{Id, JoinHandle};

pub(super) struct TurnHandles {
    entries: Mutex<Option<HashMap<Id, JoinHandle<()>>>>,
}

impl Default for TurnHandles {
    fn default() -> Self {
        Self {
            entries: Mutex::new(Some(HashMap::new())),
        }
    }
}

impl TurnHandles {
    /// A task owns its registration, independently of client request identities.
    pub(super) fn spawn(self: &Arc<Self>, work: impl Future<Output = ()> + Send + 'static) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(entries) = entries.as_mut() else {
            return;
        };
        let tasks = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let _guard = Registration(tasks, tokio::task::id());
            work.await;
        });
        entries.insert(handle.id(), handle);
    }

    pub(super) async fn abort_all(&self) {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        Self::join_cancelled(entries).await;
    }

    pub(super) async fn shutdown(&self) {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_default();
        Self::join_cancelled(entries).await;
    }

    async fn join_cancelled(entries: HashMap<Id, JoinHandle<()>>) {
        let handles = entries.into_values().collect::<Vec<_>>();
        for handle in &handles {
            handle.abort();
        }
        for handle in handles {
            let _ = handle.await;
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map_or(0, HashMap::len)
    }
}

struct Registration(Arc<TurnHandles>, Id);

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(entries) = self
            .0
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            entries.remove(&self.1);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host/turn_handles.rs"]
mod tests;

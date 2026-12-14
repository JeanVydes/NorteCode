//! The event-stream tasks that outlive the command that started them.

use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use tokio::task::{Id, JoinHandle};

/// Forwarders can stop after domain shutdown. A scheduled steer already
/// admitted must finish its service attempt and report its outcome.
#[derive(Clone, Copy)]
enum Finish {
    Abort,
    Drain,
}

#[derive(Default)]
pub(super) struct TurnHandles {
    entries: Mutex<HashMap<Id, (Finish, JoinHandle<()>)>>,
    tasks: tokio_util::task::TaskTracker,
}

impl TurnHandles {
    pub(super) fn spawn(self: &Arc<Self>, work: impl Future<Output = ()> + Send + 'static) {
        self.register(&tokio::runtime::Handle::current(), Finish::Abort, work);
    }

    pub(super) fn steer_on(
        self: &Arc<Self>,
        runtime: &tokio::runtime::Handle,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> bool {
        self.register(runtime, Finish::Drain, work)
    }

    fn register(
        self: &Arc<Self>,
        runtime: &tokio::runtime::Handle,
        finish: Finish,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> bool {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.tasks.is_closed() {
            return false;
        }
        let tasks = Arc::clone(self);
        let handle = self.tasks.spawn_on(
            async move {
                let _guard = Registration(tasks, tokio::task::id());
                work.await;
            },
            runtime,
        );
        entries.insert(handle.id(), (finish, handle));
        true
    }

    pub(super) async fn abort_all(&self) {
        let entries = std::mem::take(
            &mut *self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for (_, handle) in entries.values() {
            handle.abort();
        }
        for (_, handle) in entries.into_values() {
            let _ = handle.await;
        }
    }

    pub(super) fn close_admission(&self) {
        let _entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.tasks.close();
    }

    pub(super) async fn shutdown(&self) {
        {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.tasks.close();
            for (finish, handle) in entries.values() {
                if matches!(finish, Finish::Abort) {
                    handle.abort();
                }
            }
        }
        // The tracker owns completion, even if an earlier shutdown waiter was cancelled.
        self.tasks.wait().await;
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

/// Exactly one phased shutdown outlives any individual caller awaiting it.
/// The shared join never owns the host itself, only its two task groups.
#[derive(Default)]
pub(super) struct Shutdown(OnceLock<Shared<BoxFuture<'static, ()>>>);

impl Shutdown {
    pub(super) async fn wait(
        &self,
        turns: &Arc<TurnHandles>,
        writers: &Arc<super::emission::Writers>,
    ) {
        let join = self.0.get_or_init(|| {
            turns.close_admission();
            let turns = Arc::clone(turns);
            let writers = Arc::clone(writers);
            tokio::spawn(async move {
                turns.shutdown().await;
                writers.shutdown().await;
            })
            .map(|outcome| {
                if let Err(error) = outcome {
                    tracing::error!(%error, "RAEP background shutdown task stopped");
                }
            })
            .boxed()
            .shared()
        });
        join.clone().await;
    }
}

struct Registration(Arc<TurnHandles>, Id);

impl Drop for Registration {
    fn drop(&mut self) {
        self.0
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.1);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host/turn_handles.rs"]
mod tests;

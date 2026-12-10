//! One live event stream per session.
//!
//! The host exposes an SSE stream per session, so a client that wants several
//! conversations running at once has to hold several streams. This module owns
//! them: it opens one per mounted session, labels every event with the session
//! it came from, and reconnects each stream on its own schedule so that one
//! unhealthy session cannot destabilise the rest.
//!
//! There is no client-side cap. The server decides how many connections it
//! serves through its own semaphore, and a stream that is refused is simply a
//! session that retries with backoff.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use norte_code_wire::SessionKey;
use tokio::sync::{Notify, mpsc::Sender};
use tokio::task::JoinHandle;

use crate::client::ClientEvent;

/// A boxed future, so the hub can own streams of any shape.
pub(crate) type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Every stream the interface currently holds, keyed by session.
#[derive(Default)]
pub(crate) struct ConnectionHub {
    streams: HashMap<SessionKey, SessionStream>,
}

struct SessionStream {
    task: JoinHandle<()>,
    retry: Arc<Notify>,
    take_control: Arc<AtomicBool>,
}

impl ConnectionHub {
    /// Open a stream for a session that does not have one yet.
    ///
    /// `open` receives the session and the channel the stream reports on, and
    /// returns the future that drives that stream for its whole life. Returns
    /// whether a new stream was opened: a session that already has one keeps
    /// it, and the caller then refreshes what is on screen itself.
    pub(crate) fn mount<F>(
        &mut self,
        session: &SessionKey,
        events: Sender<ClientEvent>,
        open: F,
    ) -> bool
    where
        F: FnOnce(SessionKey, Sender<ClientEvent>, Arc<Notify>, Arc<AtomicBool>) -> BoxFuture,
    {
        if self
            .streams
            .get(session)
            .is_some_and(|stream| stream.task.is_finished())
        {
            self.streams.remove(session);
        }
        if let Entry::Vacant(entry) = self.streams.entry(session.clone()) {
            let target = entry.key().clone();
            let retry = Arc::new(Notify::new());
            let take_control = Arc::new(AtomicBool::new(false));
            let task = tokio::spawn(open(
                target,
                events,
                Arc::clone(&retry),
                Arc::clone(&take_control),
            ));
            entry.insert(SessionStream {
                task,
                retry,
                take_control,
            });
            return true;
        }
        false
    }
    pub(crate) fn retry(&self, session: &SessionKey) {
        if let Some(stream) = self.streams.get(session) {
            stream.retry.notify_one();
        }
    }

    /// Reopen the stream and explicitly take control from its current owner.
    pub(crate) fn take_control(&self, session: &SessionKey) -> bool {
        if let Some(stream) = self.streams.get(session) {
            if stream.task.is_finished() {
                return false;
            }
            stream.take_control.store(true, Ordering::Release);
            stream.retry.notify_one();
            return true;
        }
        false
    }

    pub(crate) async fn unmount(&mut self, session: &SessionKey) {
        if let Some(stream) = self.streams.remove(session) {
            stream.task.abort();
            let _ = stream.task.await;
        }
    }

    /// Stop every stream; used when the connection is torn down.
    pub(crate) fn shutdown(&mut self) {
        for (_, stream) in self.streams.drain() {
            stream.task.abort();
        }
    }
}

impl Drop for ConnectionHub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

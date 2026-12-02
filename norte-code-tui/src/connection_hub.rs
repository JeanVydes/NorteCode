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

use norte_code_wire::SessionKey;
use tokio::sync::mpsc::Sender;
use tokio::task::JoinHandle;

use crate::client::ClientEvent;

/// A boxed future, so the hub can own streams of any shape.
pub(crate) type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Every stream the interface currently holds, keyed by session.
#[derive(Default)]
pub(crate) struct ConnectionHub {
    streams: HashMap<SessionKey, JoinHandle<()>>,
}

impl ConnectionHub {
    /// Open a stream for a session that does not have one yet.
    ///
    /// `open` receives the session and the channel the stream reports on, and
    /// returns the future that drives that stream for its whole life.
    pub(crate) fn mount<F>(&mut self, session: &SessionKey, events: Sender<ClientEvent>, open: F)
    where
        F: FnOnce(SessionKey, Sender<ClientEvent>) -> BoxFuture,
    {
        if let Entry::Vacant(entry) = self.streams.entry(session.clone()) {
            let target = entry.key().clone();
            entry.insert(tokio::spawn(open(target, events)));
        }
    }
    /// Stop every stream; used when the connection is torn down.
    pub(crate) fn shutdown(&mut self) {
        for (_, task) in self.streams.drain() {
            task.abort();
        }
    }
}

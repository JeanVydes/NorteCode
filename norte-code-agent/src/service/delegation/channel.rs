//! Bounded, single-consumer ingress for host publication. Turn producers await
//! space; synchronous status callbacks leave an ordered recovery barrier on overflow.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use norte_code_wire::{ServerEvent, SessionKey};
use tokio::sync::Notify;

const CAPACITY: usize = 256;
type Receipt = Arc<tokio::sync::watch::Sender<()>>;
type Entry = Result<(ServerEvent, Option<Receipt>), DelegationError>;

/// Why a detached event could not be read.
#[derive(Debug, thiserror::Error)]
pub enum DelegationError {
    /// The service was dropped.
    #[error("delegation stream closed")]
    Closed,
    /// A status callback or pre-subscription stream exceeded the bounded queue. An empty session
    /// set means the number of affected sessions also exceeded the bound.
    #[error("{count} session notifications were lost")]
    Lagged {
        /// Number of omitted notifications. Active host subscriptions backpressure full turns.
        count: u64,
        /// True only if a full event was lost before subscription; advisory lag preserves active turns.
        lifecycle_lost: bool,
        /// Sessions whose status projection must be refreshed.
        sessions: Vec<SessionKey>,
    },
}

#[derive(Default)]
struct State {
    entries: VecDeque<Entry>,
    owners: HashMap<SessionKey, Weak<tokio::sync::watch::Sender<()>>>,
    subscribed: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    writable: Notify,
    readable: Notify,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(in crate::service) struct Sender(Arc<Shared>);

/// Ordered ingress from detached executions and synchronous status reporters.
pub struct DelegationReceiver {
    shared: Arc<Shared>,
    processing: Option<Receipt>,
}

pub(in crate::service) fn channel() -> (Sender, DelegationReceiver) {
    let shared = Arc::new(Shared::default());
    (
        Sender(Arc::clone(&shared)),
        DelegationReceiver {
            shared,
            processing: None,
        },
    )
}

fn enqueue(state: &mut State, event: ServerEvent, owner: Option<Receipt>, lifecycle: bool) {
    if state.closed {
        return;
    }
    if state.entries.len() < CAPACITY {
        state.entries.push_back(Ok((event, owner)));
    } else if let Some(Err(DelegationError::Lagged {
        count,
        sessions,
        lifecycle_lost,
    })) = state.entries.back_mut()
    {
        *count = count.saturating_add(1);
        *lifecycle_lost |= lifecycle;
        if !sessions.is_empty()
            && let Some(key) = event.session
            && !sessions.contains(&key)
        {
            if sessions.len() < CAPACITY {
                sessions.push(key);
            } else {
                sessions.clear();
            }
        }
    } else {
        // At most one extra slot, so a full event queue can always report the gap.
        state.entries.push_back(Err(DelegationError::Lagged {
            count: 1,
            lifecycle_lost: lifecycle,
            sessions: event.session.into_iter().collect(),
        }));
    }
}

impl Sender {
    pub(in crate::service) fn track(&self, key: &SessionKey) -> Receipt {
        let mut state = self.0.lock();
        state.owners.retain(|_, owner| owner.strong_count() != 0);
        if let Some(owner) = state.owners.get(key).and_then(Weak::upgrade) {
            return owner;
        }
        let owner = Arc::new(tokio::sync::watch::channel(()).0);
        state.owners.insert(key.clone(), Arc::downgrade(&owner));
        owner
    }

    pub(in crate::service) fn pending(
        &self,
        key: &SessionKey,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        let state = self.0.lock();
        if !state.subscribed || state.closed {
            return None;
        }
        state
            .owners
            .get(key)?
            .upgrade()
            .map(|owner| owner.subscribe())
    }

    pub(in crate::service) fn status(&self, event: ServerEvent) {
        enqueue(&mut self.0.lock(), event, None, false);
        self.0.readable.notify_one();
    }

    pub(in crate::service) async fn publish(&self, event: ServerEvent) {
        loop {
            let space = self.0.writable.notified();
            {
                let mut state = self.0.lock();
                if state.closed {
                    return;
                }
                if !state.subscribed || state.entries.len() < CAPACITY {
                    // A standalone Service has no protocol consumer. It still runs;
                    // a later subscriber can distinguish pre-subscription overflow.
                    let owner = event
                        .session
                        .as_ref()
                        .and_then(|key| state.owners.get(key))
                        .and_then(Weak::upgrade);
                    enqueue(&mut state, event, owner, true);
                    self.0.readable.notify_one();
                    return;
                }
            }
            space.await;
        }
    }
}

impl DelegationReceiver {
    pub(in crate::service) fn subscribe(self) -> Self {
        self.shared.lock().subscribed = true;
        self
    }

    /// Receives one event or a barrier identifying lost advisory notifications.
    /// Full turn streams are backpressured while this receiver is subscribed.
    ///
    /// # Errors
    /// Returns a lag count for an overflow barrier or closure when the service exits.
    pub async fn recv(&mut self) -> Result<ServerEvent, DelegationError> {
        self.processing.take();
        loop {
            let ready = self.shared.readable.notified();
            {
                let mut state = self.shared.lock();
                if let Some(entry) = state.entries.pop_front() {
                    drop(state);
                    self.shared.writable.notify_waiters();
                    return entry.map(|(event, owner)| {
                        self.processing = owner;
                        event
                    });
                }
                if state.closed {
                    return Err(DelegationError::Closed);
                }
            }
            ready.await;
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.readable.notify_waiters();
    }
}

impl Drop for DelegationReceiver {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.closed = true;
        state.entries.clear();
        drop(state);
        self.shared.writable.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use norte_code_wire::ServerEventKind;

    fn event(n: u64) -> ServerEvent {
        ServerEvent::new(
            n,
            Some(SessionKey::new("parent")),
            ServerEventKind::SessionDeleted,
        )
    }

    #[tokio::test]
    async fn producer_release_does_not_overtake_a_queued_or_unpublished_event() {
        let (send, recv) = channel();
        let mut recv = recv.subscribe();
        let key = SessionKey::new("parent");
        let producer = send.track(&key);
        send.publish(event(1)).await;
        drop(producer);
        let mut barrier = send.pending(&key).expect("pending publication");
        assert!(send.pending(&SessionKey::new("independent")).is_none());
        assert!(futures_util::poll!(Box::pin(barrier.changed())).is_pending());
        assert_eq!(recv.recv().await.expect("data").request_id, 1);
        assert!(futures_util::poll!(Box::pin(barrier.changed())).is_pending());
        assert!(futures_util::poll!(Box::pin(recv.recv())).is_pending());
        assert!(barrier.changed().await.is_err());
        assert!(send.pending(&key).is_none());
    }

    #[tokio::test]
    async fn a_turn_lost_before_subscribing_is_reported_as_lifecycle_loss() {
        let (send, recv) = channel();
        let size = u64::try_from(CAPACITY).expect("capacity");
        for i in 0..=size {
            send.publish(event(i)).await;
        }
        let mut recv = recv.subscribe();
        for i in 0..size {
            assert_eq!(recv.recv().await.expect("event retained").request_id, i);
        }
        assert!(matches!(recv.recv().await, Err(DelegationError::Lagged {
            count: 1, lifecycle_lost: true, sessions
        }) if sessions == [SessionKey::new("parent")]));
    }

    #[tokio::test]
    async fn bounded_ingress_backpressures_turns_and_orders_status_recovery() {
        let (send, recv) = channel();
        let mut recv = recv.subscribe();
        let size = u64::try_from(CAPACITY).expect("capacity");
        for i in 0..size {
            send.publish(event(i)).await;
        }
        send.status(event(size));
        send.status(event(size + 1));
        let pending = send.publish(event(size + 2));
        tokio::pin!(pending);
        assert!(futures_util::poll!(pending.as_mut()).is_pending());
        for i in 0..size {
            assert_eq!(recv.recv().await.expect("queued event").request_id, i);
        }
        pending.await;
        assert!(
            matches!(recv.recv().await, Err(DelegationError::Lagged { count: 2, sessions,lifecycle_lost:false }) if sessions == [SessionKey::new("parent")])
        );
        assert_eq!(
            recv.recv().await.expect("complete turn event").request_id,
            size + 2
        );
    }
}

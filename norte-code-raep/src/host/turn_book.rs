//! RAEP request reservations, queued inputs and client-visible turn identities.
//! The runtime coordinator owns running executions; this book correlates the protocol.

use std::collections::{HashMap, VecDeque};

use raep_types::TurnId;

use super::stores::QueuedTurn;

/// Only the dispatching future owns a reservation. Dropping it closes the
/// watch and permits the next input even when no runtime event was emitted.
pub(super) struct DispatchLease {
    id: TurnId,
    signal: tokio::sync::watch::Sender<DispatchStage>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum DispatchStage {
    Pending,
    CancelRequested,
    Started,
}

/// What the host knows about the turns of every session.
#[derive(Default)]
pub(super) struct TurnBook {
    reservations: HashMap<String, std::sync::Weak<DispatchLease>>,
    queue: HashMap<String, VecDeque<QueuedTurn>>,
    aliases: HashMap<(String, u64), TurnId>,
    alias_order: VecDeque<(String, u64)>,
}

impl TurnBook {
    /// The named HTTP or stream dispatch waiting for its first runtime event.
    pub(super) fn reserved(&self, session: &str) -> Option<TurnId> {
        self.reservations
            .get(session)?
            .upgrade()
            .map(|lease| lease.id.clone())
    }

    pub(super) fn waiter(
        &self,
        session: &str,
    ) -> Option<tokio::sync::watch::Receiver<DispatchStage>> {
        self.reservations
            .get(session)?
            .upgrade()
            .map(|lease| lease.signal.subscribe())
    }

    pub(super) fn reserve(
        &mut self,
        session: &str,
        turn: TurnId,
    ) -> Option<std::sync::Arc<DispatchLease>> {
        self.reservations
            .retain(|_, lease| lease.strong_count() != 0);
        if self.reservations.contains_key(session) {
            return None;
        }
        let lease = std::sync::Arc::new(DispatchLease {
            id: turn,
            signal: tokio::sync::watch::channel(DispatchStage::Pending).0,
        });
        self.reservations
            .insert(session.to_owned(), std::sync::Arc::downgrade(&lease));
        Some(lease)
    }

    pub(super) fn defer_cancel(&self, session: &str, turn: &TurnId) -> bool {
        let Some(lease) = self
            .reservations
            .get(session)
            .and_then(std::sync::Weak::upgrade)
            .filter(|lease| lease.id == *turn)
        else {
            return false;
        };
        lease.signal.send_replace(DispatchStage::CancelRequested);
        true
    }

    pub(super) fn started(&mut self, session: &str, turn: &TurnId) -> bool {
        let Some(lease) = self
            .reservations
            .get(session)
            .and_then(std::sync::Weak::upgrade)
            .filter(|lease| lease.id == *turn)
        else {
            return false;
        };
        self.reservations.remove(session);
        lease.signal.send_replace(DispatchStage::Started) == DispatchStage::CancelRequested
    }

    pub(super) fn release(&mut self, session: &str, turn: &TurnId) {
        self.started(session, turn);
    }

    /// How many inputs wait behind the running turn.
    pub(super) fn queue_len(&self, session: &str) -> usize {
        self.queue.get(session).map_or(0, VecDeque::len)
    }

    /// Queues an input, at the front when it replaces the running turn.
    ///
    /// Returns its position, counting from one.
    pub(super) fn enqueue(&mut self, session: &str, turn: QueuedTurn, front: bool) -> u64 {
        let queue = self.queue.entry(session.to_owned()).or_default();
        if front {
            queue.push_front(turn);
            1
        } else {
            queue.push_back(turn);
            u64::try_from(queue.len()).unwrap_or(u64::MAX)
        }
    }

    /// Takes the next queued input, dropping an empty queue.
    pub(super) fn dequeue(&mut self, session: &str) -> Option<QueuedTurn> {
        let queue = self.queue.get_mut(session)?;
        let next = queue.pop_front();
        if queue.is_empty() {
            self.queue.remove(session);
        }
        next
    }

    /// Drops one queued input by id.
    pub(super) fn remove_queued(&mut self, session: &str, turn: &TurnId) -> bool {
        let Some(queue) = self.queue.get_mut(session) else {
            return false;
        };
        let Some(position) = queue.iter().position(|queued| &queued.turn_id == turn) else {
            return false;
        };
        queue.remove(position);
        if queue.is_empty() {
            self.queue.remove(session);
        }
        true
    }

    /// The client id the service's numeric turn was given.
    pub(super) fn alias(&self, session: &str, turn: u64) -> Option<TurnId> {
        self.aliases.get(&(session.to_owned(), turn)).cloned()
    }

    /// Records the client id for a service turn, bounded like the requests.
    pub(super) fn set_alias(&mut self, session: &str, turn: u64, id: TurnId, capacity: usize) {
        let key = (session.to_owned(), turn);
        if self.aliases.insert(key.clone(), id).is_some() {
            return;
        }
        self.alias_order.push_back(key);
        while self.alias_order.len() > capacity {
            if let Some(oldest) = self.alias_order.pop_front() {
                self.aliases.remove(&oldest);
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host/turn_book.rs"]
mod tests;

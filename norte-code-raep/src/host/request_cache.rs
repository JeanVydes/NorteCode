//! The answers kept for a repeated request id.
//!
//! A client may resend a frame it did not read an answer for: the same id must
//! then answer the same way and run once. The map is the whole of that rule -
//! a cached answer, and the ids currently running - so the check and the claim
//! are one step under one lock.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use raep_types::FrameId;
use tokio::sync::Notify;

use super::stores::CachedRequest;

/// What a request id has already done, or is doing now.
#[derive(Default)]
pub(crate) struct RequestCache {
    answers: HashMap<(String, FrameId), CachedRequest>,
    order: VecDeque<(String, FrameId)>,
    running: HashMap<(String, FrameId), Arc<Notify>>,
}

impl RequestCache {
    /// The answer kept for `key`, if there is one.
    pub(super) fn get(&self, key: &(String, FrameId)) -> Option<&CachedRequest> {
        self.answers.get(key)
    }

    /// Claims `key` for a run, or reports what already holds it.
    ///
    /// A returned notification means another copy is running: wait on it and
    /// ask again. `None` means the caller owns the key and must release it.
    pub(super) fn claim(&mut self, key: (String, FrameId)) -> Option<Arc<Notify>> {
        if let Some(running) = self.running.get(&key) {
            return Some(Arc::clone(running));
        }
        let running = Arc::new(Notify::new());
        self.running.insert(key, Arc::clone(&running));
        None
    }

    /// Releases a claimed key, waking whoever waits for it.
    pub(super) fn release(&mut self, key: &(String, FrameId)) -> Option<Arc<Notify>> {
        self.running.remove(key)
    }

    /// Keeps an answer, bounded: the oldest is forgotten past `capacity`.
    pub(super) fn remember(
        &mut self,
        key: (String, FrameId),
        answer: CachedRequest,
        capacity: usize,
    ) {
        self.answers.insert(key.clone(), answer);
        self.order.push_back(key);
        while self.order.len() > capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.answers.remove(&oldest);
            }
        }
    }
}

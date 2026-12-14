//! The answers kept for a repeated request id.
//!
//! A client may resend a frame it did not read an answer for: the same id must
//! then answer the same way and run once. The map is the whole of that rule -
//! a cached answer, and the ids currently running - so the check and the claim
//! are one step under one lock.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use raep_types::FrameId;
use tokio::sync::watch;

use super::stores::CachedRequest;

/// A connection-scoped command has no session ID, so the principal must be part of its cache key.
pub(super) type RequestKey = (Option<String>, String, FrameId);

/// What a request id has already done, or is doing now.
#[derive(Default)]
pub(crate) struct RequestCache {
    answers: HashMap<RequestKey, CachedRequest>,
    order: VecDeque<RequestKey>,
    pub(super) running: Claims<RequestKey>,
}

impl RequestCache {
    /// The answer kept for `key`, if there is one.
    pub(super) fn get(&self, key: &RequestKey) -> Option<&CachedRequest> {
        self.answers.get(key)
    }

    /// Keeps an answer, bounded: the oldest is forgotten past `capacity`.
    pub(super) fn remember(&mut self, key: RequestKey, answer: CachedRequest, capacity: usize) {
        self.answers.insert(key.clone(), answer);
        self.order.push_back(key);
        while self.order.len() > capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.answers.remove(&oldest);
            }
        }
    }
}

/// A dropped request releases the claim, including on cancellation and early validation errors.
/// Closing the watch sender wakes duplicates even if they haven't begun waiting yet.
pub(super) struct Claims<K>(Arc<Mutex<HashMap<K, watch::Sender<()>>>>);

impl<K> Default for Claims<K> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

pub(crate) struct Claim<K: Eq + Hash> {
    entries: Arc<Mutex<HashMap<K, watch::Sender<()>>>>,
    key: K,
}

impl<K: Eq + Hash + Clone> Claims<K> {
    pub(super) fn claim(&self, key: K) -> Result<Claim<K>, watch::Receiver<()>> {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(sender) = entries.get(&key) {
            return Err(sender.subscribe());
        }
        entries.insert(key.clone(), watch::channel(()).0);
        Ok(Claim {
            entries: Arc::clone(&self.0),
            key,
        })
    }
}

impl<K: Eq + Hash> Drop for Claim<K> {
    fn drop(&mut self) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

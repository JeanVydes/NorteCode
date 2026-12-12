//! Bounded per-session exclusion for journal I/O; clear and inventory are barriers.

use std::hash::{BuildHasher, RandomState};
use std::sync::Mutex;

#[derive(Debug, Default)]
pub(super) struct Locks {
    stripes: [Mutex<()>; 32],
    hash: RandomState,
}

impl Locks {
    pub(super) fn stripe(&self, session: &str) -> Option<usize> {
        let hash = self.hash.hash_one(session);
        usize::try_from(hash.checked_rem(self.stripes.len() as u64)?).ok()
    }

    pub(super) fn with<T>(&self, stripe: Option<usize>, work: impl FnOnce() -> T) -> T {
        if let Some(lock) = stripe.and_then(|index| self.stripes.get(index)) {
            let _guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            return work();
        }
        // Global operations take every stripe in a consistent order.
        let _guards: Vec<_> = self
            .stripes
            .iter()
            .map(|lock| {
                lock.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            })
            .collect();
        work()
    }
}

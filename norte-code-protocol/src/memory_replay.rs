//! An in-memory [`ReplayJournal`], for tests and hosts that need no disk.
//!
//! It keeps the same contract as the file-backed one: a per-session log capped
//! by bytes, the newest half kept when it overflows, and a window that reports
//! whether older frames were dropped.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use async_trait::async_trait;

use crate::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};

/// A replay journal that keeps every session in memory.
///
/// It is lost when the process ends, which is the point: a host that has no
/// durable store still has a well-formed replay for the life of its run.
#[derive(Debug)]
pub struct MemoryReplayJournal {
    max_bytes: u64,
    sessions: Mutex<BTreeMap<String, VecDeque<ReplayFrame>>>,
}

impl MemoryReplayJournal {
    /// A journal keeping at most `max_bytes` of frames per session.
    #[must_use]
    pub fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes: max_bytes.max(1),
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    /// The bytes one session's frames occupy, as they would be written.
    fn size(frames: &VecDeque<ReplayFrame>) -> u64 {
        frames.iter().fold(0_u64, |total, frame| {
            let line = serde_json::to_vec(&frame.envelope).map_or(0, |line| line.len() as u64);
            total.saturating_add(line.saturating_add(1))
        })
    }

    /// Drops the oldest frames until the session fits the cap.
    fn trim(&self, frames: &mut VecDeque<ReplayFrame>) {
        while Self::size(frames) > self.max_bytes {
            frames.pop_front();
        }
    }
}

#[async_trait]
impl ReplayJournal for MemoryReplayJournal {
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError> {
        if frame.session.is_empty() {
            return Ok(());
        }
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frames = sessions.entry(frame.session.clone()).or_default();
        frames.push_back(frame.clone());
        self.trim(frames);
        Ok(())
    }

    async fn after(&self, session: &str, after: u64) -> Result<ReplayWindow, ReplayError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(frames) = sessions.get(session) else {
            return Ok(ReplayWindow {
                frames: Vec::new(),
                meta: crate::replay::window_meta(after, after, after > 0),
            });
        };
        let first = frames.iter().find_map(ReplayFrame::seq);
        let truncated = first.is_some_and(|first| after.saturating_add(1) < first);
        let kept: Vec<ReplayFrame> = frames
            .iter()
            .filter(|frame| frame.seq().is_some_and(|seq| seq > after))
            .cloned()
            .collect();
        let to_seq = kept.last().and_then(ReplayFrame::seq).unwrap_or(after);
        Ok(ReplayWindow {
            frames: kept,
            meta: crate::replay::window_meta(after, to_seq, truncated),
        })
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(sessions
            .get(session)
            .and_then(|frames| frames.iter().rev().find_map(ReplayFrame::seq)))
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frames = sessions.values().map(VecDeque::len).sum::<usize>() as u64;
        let bytes = sessions.values().map(Self::size).sum::<u64>();
        Ok((frames, bytes))
    }

    async fn remove(&self, session: &str) -> Result<(), ReplayError> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
        Ok(())
    }

    async fn clear(&self) -> Result<(), ReplayError> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/replay.rs"]
mod tests;

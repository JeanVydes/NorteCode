//! An in-memory [`ReplayJournal`], for tests and hosts that need no disk.
//!
//! It keeps the same contract as the file-backed one: a per-session log capped
//! by bytes, the oldest evicted when it overflows, and a window that reports
//! whether older frames were dropped.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use async_trait::async_trait;

use norte_code_core::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};

/// A replay journal that keeps every session in memory.
///
/// It is lost when the process ends, which is the point: a host that has no
/// durable store still has a well-formed replay for the life of its run.
#[derive(Debug)]
pub struct MemoryReplayJournal {
    max_bytes: u64,
    sessions: Mutex<BTreeMap<String, SessionFrames>>,
}

#[derive(Debug, Default)]
struct SessionFrames {
    frames: VecDeque<(u64, ReplayFrame)>,
    bytes: u64,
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
}

#[async_trait]
impl ReplayJournal for MemoryReplayJournal {
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError> {
        if frame.session.is_empty() {
            return Ok(());
        }
        let bytes = (serde_json::to_vec(&frame.envelope)?.len() as u64).saturating_add(1);
        let record = (bytes, frame.clone());
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frames = sessions.entry(frame.session.clone()).or_default();
        frames.frames.push_back(record);
        frames.bytes = frames.bytes.saturating_add(bytes);
        while frames.bytes > self.max_bytes {
            let Some((removed, _)) = frames.frames.pop_front() else {
                break;
            };
            frames.bytes = frames.bytes.saturating_sub(removed);
        }
        Ok(())
    }

    async fn after_bounded(
        &self,
        session: &str,
        after: u64,
        limit: std::num::NonZeroUsize,
    ) -> Result<ReplayWindow, ReplayError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(frames) = sessions.get(session) else {
            return Ok(ReplayWindow {
                frames: Vec::new(),
                meta: norte_code_wire::ReplayMeta::after(after, after, after > 0),
            });
        };
        let first = frames.frames.iter().find_map(|(_, frame)| frame.seq());
        let truncated = first.is_some_and(|first| after.saturating_add(1) < first);
        let kept: Vec<ReplayFrame> = frames
            .frames
            .iter()
            .map(|(_, frame)| frame)
            .filter(|frame| frame.seq().is_some_and(|seq| seq > after))
            .take(limit.get())
            .cloned()
            .collect();
        let to_seq = kept.last().and_then(ReplayFrame::seq).unwrap_or(after);
        Ok(ReplayWindow {
            frames: kept,
            meta: norte_code_wire::ReplayMeta::after(after, to_seq, truncated),
        })
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(sessions.get(session).and_then(|frames| {
            frames
                .frames
                .iter()
                .rev()
                .find_map(|(_, frame)| frame.seq())
        }))
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frames = sessions.values().map(|s| s.frames.len()).sum::<usize>() as u64;
        let bytes = sessions.values().map(|s| s.bytes).sum::<u64>();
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

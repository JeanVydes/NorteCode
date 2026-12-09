//! The replay journal kept as one JSON Lines file per session.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use norte_code_protocol::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};
use raep_types::Envelope;

/// A replay journal backed by files under one root.
///
/// Each session has one append-only file, capped by bytes: when it outgrows
/// the cap its newest half is kept, and a window that starts before what is
/// left says it was truncated.
#[derive(Debug)]
pub struct JsonlReplayJournal {
    root: PathBuf,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl JsonlReplayJournal {
    /// Opens the journal at `root`, keeping at most `max_bytes` per session.
    #[must_use]
    pub fn open(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes: max_bytes.max(1),
            lock: Mutex::new(()),
        }
    }

    /// The file of one session.
    fn path(&self, session: &str) -> PathBuf {
        let mut safe = String::with_capacity(session.len());
        for byte in session.bytes() {
            if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
                safe.push(char::from(byte));
            } else {
                use std::fmt::Write as _;
                let _ = write!(safe, "%{byte:02X}");
            }
        }
        self.root.join(format!("{safe}.jsonl"))
    }

    /// Runs `work` with the journal locked.
    fn locked<T>(&self, work: impl FnOnce() -> T) -> T {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        work()
    }

    /// The frames one session's file holds, in order.
    fn frames(&self, session: &str) -> Vec<ReplayFrame> {
        let Ok(text) = std::fs::read_to_string(self.path(session)) else {
            return Vec::new();
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| match serde_json::from_str::<Envelope>(line) {
                Ok(envelope) => Some(ReplayFrame {
                    session: session.to_owned(),
                    envelope,
                }),
                Err(_) => None,
            })
            .collect()
    }

    /// Rewrites a session's file, keeping the newest half when it is too big.
    fn trim(&self, session: &str, frames: &mut VecDeque<ReplayFrame>) -> Result<(), ReplayError> {
        let size = |frames: &VecDeque<ReplayFrame>| {
            frames.iter().fold(0_u64, |total, frame| {
                let line = serde_json::to_vec(&frame.envelope).map_or(0, |line| line.len() as u64);
                total.saturating_add(line.saturating_add(1))
            })
        };
        if size(frames) <= self.max_bytes {
            return Ok(());
        }
        while size(frames) > self.max_bytes / 2 {
            if frames.pop_front().is_none() {
                break;
            }
        }
        let mut text = String::new();
        for frame in frames {
            let line = serde_json::to_string(&frame.envelope)?;
            text.push_str(&line);
            text.push('\n');
        }
        let path = self.path(session);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ReplayError::Backend(format!("replay directory: {error}")))?;
        }
        std::fs::write(&path, text)
            .map_err(|error| ReplayError::Backend(format!("replay trim: {error}")))
    }
}

#[async_trait]
impl ReplayJournal for JsonlReplayJournal {
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError> {
        use std::io::Write as _;

        if frame.session.is_empty() {
            return Ok(());
        }
        let mut line = serde_json::to_vec(&frame.envelope)?;
        line.push(b'\n');
        self.locked(|| {
            let path = self.path(&frame.session);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ReplayError::Backend(format!("replay directory: {error}")))?;
            }
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|error| ReplayError::Backend(format!("replay file: {error}")))?;
            file.write_all(&line)
                .map_err(|error| ReplayError::Backend(format!("replay append: {error}")))?;
            let size = file
                .metadata()
                .map_err(|error| ReplayError::Backend(format!("replay metadata: {error}")))?
                .len();
            drop(file);
            if size > self.max_bytes {
                let mut frames: VecDeque<ReplayFrame> = self.frames(&frame.session).into();
                self.trim(&frame.session, &mut frames)?;
            }
            Ok(())
        })
    }

    async fn after(&self, session: &str, after: u64) -> Result<ReplayWindow, ReplayError> {
        Ok(self.locked(|| {
            let frames = self.frames(session);
            let first = frames.iter().find_map(ReplayFrame::seq);
            let truncated = first.is_some_and(|first| after.saturating_add(1) < first);
            let kept: Vec<ReplayFrame> = frames
                .into_iter()
                .filter(|frame| frame.seq().is_some_and(|seq| seq > after))
                .collect();
            let to_seq = kept.last().and_then(ReplayFrame::seq).unwrap_or(after);
            ReplayWindow {
                frames: kept,
                meta: norte_code_wire::ReplayMeta::after(after, to_seq, truncated),
            }
        }))
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        Ok(self.locked(|| self.frames(session).iter().rev().find_map(ReplayFrame::seq)))
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        Ok(self.locked(|| {
            let Ok(entries) = std::fs::read_dir(&self.root) else {
                return (0, 0);
            };
            let mut frames = 0;
            let mut bytes = 0;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                    continue;
                }
                bytes += entry.metadata().map(|meta| meta.len()).unwrap_or_default();
                if let Ok(text) = std::fs::read_to_string(&path) {
                    frames += text.lines().filter(|line| !line.trim().is_empty()).count() as u64;
                }
            }
            (frames, bytes)
        }))
    }

    async fn remove(&self, session: &str) -> Result<(), ReplayError> {
        self.locked(|| {
            let _ = std::fs::remove_file(self.path(session));
        });
        Ok(())
    }

    async fn clear(&self) -> Result<(), ReplayError> {
        self.locked(|| {
            let entries = match std::fs::read_dir(&self.root) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => {
                    return Err(ReplayError::Backend(format!("replay directory: {error}")));
                }
            };
            for entry in entries {
                let entry = entry
                    .map_err(|error| ReplayError::Backend(format!("replay entry: {error}")))?;
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "jsonl")
                {
                    std::fs::remove_file(entry.path()).map_err(|error| {
                        ReplayError::Backend(format!("replay removal: {error}"))
                    })?;
                }
            }
            Ok(())
        })
    }
}

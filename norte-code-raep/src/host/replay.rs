//! The session replay journal: the frames a client missed while detached.
//!
//! One append-only JSONL file per session, capped by bytes. A session that
//! outgrows its cap keeps its newest half, and an attach that asks for a
//! sequence older than what is still on disk is told the window was
//! truncated. There is no second database and no in-memory copy: the file is
//! the log, so the same process and a restarted one read the same frames.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use norte_code_protocol::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};
use raep_types::Envelope;
use serde_json::Value;

/// The per-session replay files.
pub struct FileReplayJournal {
    root: PathBuf,
    max_bytes: u64,
    /// Serializes appends, trims and reads. The files are small and the
    /// critical section does not await.
    lock: Mutex<()>,
}

impl FileReplayJournal {
    /// Opens the journal at `root`, keeping at most `max_bytes` per session.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes: max_bytes.max(1),
            lock: Mutex::new(()),
        }
    }

    /// The file a session's frames live in.
    ///
    /// Session ids come from the protocol, not the filesystem: anything
    /// outside the safe set becomes `_`, so an id cannot escape the replay
    /// directory.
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

    /// Appends one line and trims the file if it grew past the cap.
    fn append_locked(&self, session: &str, line: &[u8]) -> Result<(), ReplayError> {
        let path = self.path(session);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| ReplayError::Backend(format!("replay directory: {error}")))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| ReplayError::Backend(format!("replay file: {error}")))?;
        file.write_all(line)
            .map_err(|error| ReplayError::Backend(format!("replay append: {error}")))?;
        let size = file
            .metadata()
            .map_err(|error| ReplayError::Backend(format!("replay metadata: {error}")))?
            .len();
        drop(file);
        if size > self.max_bytes {
            self.trim(&path)?;
        }
        Ok(())
    }

    /// Keeps the newest half of the log, at a line boundary.
    fn trim(&self, path: &Path) -> Result<(), ReplayError> {
        let content = fs::read(path)
            .map_err(|error| ReplayError::Backend(format!("replay read: {error}")))?;
        let keep_from = content.len().saturating_sub((self.max_bytes / 2) as usize);
        let boundary = content.get(keep_from..).map_or(content.len(), |tail| {
            tail.iter()
                .position(|byte| *byte == b'\n')
                .map_or(content.len(), |offset| keep_from + offset + 1)
        });
        let trimmed = content
            .get(boundary.min(content.len())..)
            .unwrap_or_default();
        let temporary = path.with_extension("jsonl.tmp");
        fs::write(&temporary, trimmed)
            .map_err(|error| ReplayError::Backend(format!("replay trim: {error}")))?;
        fs::rename(&temporary, path)
            .map_err(|error| ReplayError::Backend(format!("replay rotate: {error}")))?;
        Ok(())
    }
}

#[async_trait]
impl ReplayJournal for FileReplayJournal {
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError> {
        if frame.session.is_empty() {
            return Ok(());
        }
        let mut line = serde_json::to_vec(&frame.envelope)?;
        line.push(b'\n');
        self.locked(|| self.append_locked(&frame.session, &line))
    }

    async fn after(&self, session: &str, after: u64) -> Result<ReplayWindow, ReplayError> {
        Ok(self.locked(|| {
            let path = self.path(session);
            let Ok(file) = File::open(&path) else {
                return ReplayWindow {
                    frames: Vec::new(),
                    meta: norte_code_wire::ReplayMeta {
                        from_seq: Some(after.saturating_add(1)),
                        to_seq: Some(after),
                        truncated: after > 0,
                    },
                };
            };
            let mut frames = VecDeque::new();
            let mut first_seq = None;
            for line in BufReader::new(file).lines() {
                let Ok(line) = line else { continue };
                let Ok(frame) = serde_json::from_str::<Envelope<Value>>(&line) else {
                    continue;
                };
                if let Some(seq) = frame.seq {
                    first_seq.get_or_insert(seq);
                }
                frames.push_back(frame);
            }
            let truncated = first_seq.is_some_and(|first| after.saturating_add(1) < first);
            let frames: Vec<ReplayFrame> = frames
                .into_iter()
                .filter(|frame| frame.seq.is_some_and(|seq| seq > after))
                .map(|envelope| ReplayFrame {
                    session: envelope.session_id.clone(),
                    envelope,
                })
                .collect();
            let to_seq = frames
                .last()
                .and_then(norte_code_protocol::replay::ReplayFrame::seq)
                .unwrap_or(after);
            ReplayWindow {
                frames,
                meta: norte_code_wire::ReplayMeta {
                    from_seq: Some(after.saturating_add(1)),
                    to_seq: Some(to_seq),
                    truncated,
                },
            }
        }))
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        Ok(self.locked(|| {
            let Ok(file) = File::open(self.path(session)) else {
                return None;
            };
            let mut last = None;
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                if let Ok(frame) = serde_json::from_str::<Envelope<Value>>(&line)
                    && let Some(seq) = frame.seq
                {
                    last = Some(seq);
                }
            }
            last
        }))
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        Ok(self.locked(|| {
            let Ok(entries) = fs::read_dir(&self.root) else {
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
                if let Ok(file) = File::open(&path) {
                    frames += BufReader::new(file).lines().map_while(Result::ok).count() as u64;
                }
            }
            (frames, bytes)
        }))
    }

    async fn remove(&self, session: &str) -> Result<(), ReplayError> {
        self.locked(|| {
            let _ = fs::remove_file(self.path(session));
        });
        Ok(())
    }

    async fn clear(&self) -> Result<(), ReplayError> {
        self.locked(|| {
            let entries = match fs::read_dir(&self.root) {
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
                    fs::remove_file(entry.path()).map_err(|error| {
                        ReplayError::Backend(format!("replay removal: {error}"))
                    })?;
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host/replay.rs"]
mod tests;

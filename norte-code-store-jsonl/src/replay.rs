//! The replay journal kept as one JSON Lines file per session.
//!
//! The file is the log: an append is one synced line, a trim rewrites the
//! kept half through a temporary file and a rename, and a read reports what it
//! could not parse instead of pretending the line was never written.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use norte_code_core::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};
use raep_types::Envelope;

/// A replay journal backed by files under one root.
///
/// Each session has one append-only file, capped by bytes: when it outgrows
/// the cap its newest half is kept, and a window that starts before what is
/// left says it was truncated.
#[derive(Clone, Debug)]
pub struct JsonlReplayJournal {
    root: PathBuf,
    max_bytes: u64,
    lock: Arc<Mutex<()>>,
}

impl JsonlReplayJournal {
    /// Opens the journal at `root`, keeping at most `max_bytes` per session.
    #[must_use]
    pub fn open(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes: max_bytes.max(1),
            lock: Arc::new(Mutex::new(())),
        }
    }

    /// The file of one session.
    fn path(&self, session: &str) -> PathBuf {
        self.root.join(format!("{}.jsonl", file_stem(session)))
    }

    /// The lock outlives a cancelled waiter, along with its file operation.
    async fn locked<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, ReplayError> + Send + 'static,
    ) -> Result<T, ReplayError> {
        let journal = self.clone();
        norte_code_core::offload::offload(move || {
            let _guard = journal
                .lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            work(&journal)
        })
        .await
        .map_err(|error| ReplayError::Backend(error.to_string()))?
    }

    /// The frames one session's file holds, in order.
    ///
    /// A file that does not exist has no frames. A line that cannot be read or
    /// parsed is an error: it is a frame the client would otherwise never learn
    /// it lost, and the port's answer is a `Result` for exactly this.
    fn frames(&self, session: &str) -> Result<Vec<ReplayFrame>, ReplayError> {
        let text = match std::fs::read_to_string(self.path(session)) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(ReplayError::Backend(format!("replay read: {error}"))),
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let envelope = serde_json::from_str::<Envelope>(line).map_err(|error| {
                    ReplayError::Backend(format!("replay line is corrupt: {error}"))
                })?;
                Ok(ReplayFrame {
                    session: session.to_owned(),
                    envelope,
                })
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
        write_atomic(&path, text.as_bytes())
    }
}

/// A session id as a file name: only the bytes a path can hold safely.
///
/// Session ids come from the protocol, not the filesystem, so anything outside
/// the safe set is percent-encoded: an id can never leave the journal root.
fn file_stem(session: &str) -> String {
    let mut safe = String::with_capacity(session.len());
    for byte in session.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            safe.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(safe, "%{byte:02X}");
        }
    }
    safe
}

/// Writes `bytes` beside `path` and renames them over it.
///
/// A trim never truncates the file it is replacing: a crash halfway through
/// leaves the old journal whole, not the half of the new one that was written.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ReplayError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ReplayError::Backend(format!("replay directory: {error}")))?;
    }
    let temporary = path.with_extension("jsonl.tmp");
    std::fs::write(&temporary, bytes)
        .map_err(|error| ReplayError::Backend(format!("replay trim: {error}")))?;
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        ReplayError::Backend(format!("replay rotate: {error}"))
    })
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
        let session = frame.session.clone();
        self.locked(move |journal| {
            let path = journal.path(&session);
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
            // The frame is already promised to the client: a crash after this
            // answer must not lose it.
            file.sync_data()
                .map_err(|error| ReplayError::Backend(format!("replay sync: {error}")))?;
            let size = file
                .metadata()
                .map_err(|error| ReplayError::Backend(format!("replay metadata: {error}")))?
                .len();
            drop(file);
            if size > journal.max_bytes {
                let mut frames: VecDeque<ReplayFrame> = journal.frames(&session)?.into();
                journal.trim(&session, &mut frames)?;
            }
            Ok(())
        })
        .await
    }

    async fn after(&self, session: &str, after: u64) -> Result<ReplayWindow, ReplayError> {
        let session = session.to_owned();
        self.locked(move |journal| {
            let frames = journal.frames(&session)?;
            let first = frames.iter().find_map(ReplayFrame::seq);
            let truncated = first.is_some_and(|first| after.saturating_add(1) < first);
            let kept: Vec<ReplayFrame> = frames
                .into_iter()
                .filter(|frame| frame.seq().is_some_and(|seq| seq > after))
                .collect();
            let to_seq = kept.last().and_then(ReplayFrame::seq).unwrap_or(after);
            Ok(ReplayWindow {
                frames: kept,
                meta: norte_code_wire::ReplayMeta::after(after, to_seq, truncated),
            })
        })
        .await
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        let session = session.to_owned();
        self.locked(move |journal| {
            Ok(journal
                .frames(&session)?
                .iter()
                .rev()
                .find_map(ReplayFrame::seq))
        })
        .await
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        self.locked(move |journal| {
            let entries = match std::fs::read_dir(&journal.root) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
                Err(error) => {
                    return Err(ReplayError::Backend(format!("replay directory: {error}")));
                }
            };
            let mut frames = 0_u64;
            let mut bytes = 0_u64;
            for entry in entries {
                let entry = entry
                    .map_err(|error| ReplayError::Backend(format!("replay entry: {error}")))?;
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                    continue;
                }
                bytes = bytes.saturating_add(
                    entry
                        .metadata()
                        .map_err(|error| ReplayError::Backend(format!("replay metadata: {error}")))?
                        .len(),
                );
                let text = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(ReplayError::Backend(format!("replay read: {error}")));
                    }
                };
                frames = frames.saturating_add(
                    text.lines().filter(|line| !line.trim().is_empty()).count() as u64,
                );
            }
            Ok((frames, bytes))
        })
        .await
    }

    async fn remove(&self, session: &str) -> Result<(), ReplayError> {
        let session = session.to_owned();
        self.locked(
            move |journal| match std::fs::remove_file(journal.path(&session)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(ReplayError::Backend(format!("replay removal: {error}"))),
            },
        )
        .await
    }

    async fn clear(&self) -> Result<(), ReplayError> {
        self.locked(move |journal| {
            let entries = match std::fs::read_dir(&journal.root) {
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
        .await
    }
}

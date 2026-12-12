//! The replay journal kept as one JSON Lines file per session.
//!
//! The file is the log: an append is one synced line, a trim rewrites the
//! kept half through a temporary file and a rename, and a read reports what it
//! could not parse instead of pretending the line was never written.

use std::path::PathBuf;
use std::sync::Arc;

mod file;
use file::{file_stem, write_atomic};
mod locks;
use locks::Locks;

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
    locks: Arc<Locks>,
}

impl JsonlReplayJournal {
    /// Opens the journal at `root`, keeping at most `max_bytes` per session.
    #[must_use]
    pub fn open(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes: max_bytes.max(1),
            locks: Arc::default(),
        }
    }

    /// The file of one session.
    fn path(&self, session: &str) -> PathBuf {
        self.root.join(format!("{}.jsonl", file_stem(session)))
    }

    /// The lock outlives a cancelled waiter, along with its file operation.
    async fn locked<T: Send + 'static>(
        &self,
        session: Option<&str>,
        work: impl FnOnce(&Self) -> Result<T, ReplayError> + Send + 'static,
    ) -> Result<T, ReplayError> {
        let journal = self.clone();
        let stripe = session.and_then(|key| self.locks.stripe(key));
        norte_code_core::offload::offload(move || journal.locks.with(stripe, || work(&journal)))
            .await
            .map_err(|error| ReplayError::Backend(error.to_string()))?
    }

    /// Validate every line, keeping only envelopes requested by the caller.
    fn scan(&self, session: &str, mut visit: impl FnMut(Envelope)) -> Result<(), ReplayError> {
        use std::io::{BufRead as _, BufReader};
        let file = match std::fs::File::open(self.path(session)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(ReplayError::Backend(format!("replay read: {error}"))),
        };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        while reader
            .read_line(&mut line)
            .map_err(|error| ReplayError::Backend(format!("replay read: {error}")))?
            != 0
        {
            if !line.trim().is_empty() {
                visit(decode(&line)?);
            }
            line.clear();
        }
        Ok(())
    }

    /// Keeps whole lines in the newest half; a corrupt record never disappears silently.
    fn trim(&self, session: &str) -> Result<(), ReplayError> {
        let text = std::fs::read_to_string(self.path(session))
            .map_err(|error| ReplayError::Backend(format!("replay read: {error}")))?;
        let mut offset = 0_usize;
        let mut remaining = text.len();
        for line in text.split_inclusive('\n') {
            if !line.trim().is_empty() {
                decode(line)?;
            }
            if remaining as u64 > self.max_bytes / 2 {
                offset = offset.saturating_add(line.len());
                remaining = remaining.saturating_sub(line.len());
            }
        }
        let kept = text
            .as_bytes()
            .get(offset..)
            .ok_or_else(|| ReplayError::Backend("invalid journal boundary".to_owned()))?;
        write_atomic(&self.path(session), kept)
    }
}

fn decode(line: &str) -> Result<Envelope, ReplayError> {
    serde_json::from_str(line)
        .map_err(|error| ReplayError::Backend(format!("replay line is corrupt: {error}")))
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
        self.locked(Some(&frame.session), move |journal| {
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
                journal.trim(&session)?;
            }
            Ok(())
        })
        .await
    }

    async fn after_bounded(
        &self,
        session: &str,
        after: u64,
        limit: std::num::NonZeroUsize,
    ) -> Result<ReplayWindow, ReplayError> {
        let owned = session.to_owned();
        self.locked(Some(session), move |journal| {
            let mut first = None;
            let mut kept = Vec::new();
            journal.scan(&owned, |envelope| {
                if let Some(seq) = envelope.seq {
                    first.get_or_insert(seq);
                    if seq > after && kept.len() < limit.get() {
                        kept.push(ReplayFrame {
                            session: owned.clone(),
                            envelope,
                        });
                    }
                }
            })?;
            let truncated = first.is_some_and(|first| after.saturating_add(1) < first);
            let to_seq = kept.last().and_then(ReplayFrame::seq).unwrap_or(after);
            Ok(ReplayWindow {
                frames: kept,
                meta: norte_code_wire::ReplayMeta::after(after, to_seq, truncated),
            })
        })
        .await
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        let owned = session.to_owned();
        self.locked(Some(session), move |journal| {
            let mut last = None;
            journal.scan(&owned, |envelope| {
                if let Some(seq) = envelope.seq {
                    last = Some(seq);
                }
            })?;
            Ok(last)
        })
        .await
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        self.locked(None, move |journal| {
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
        let owned = session.to_owned();
        self.locked(Some(session), move |journal| {
            match std::fs::remove_file(journal.path(&owned)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(ReplayError::Backend(format!("replay removal: {error}"))),
            }
        })
        .await
    }

    async fn clear(&self) -> Result<(), ReplayError> {
        self.locked(None, move |journal| {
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

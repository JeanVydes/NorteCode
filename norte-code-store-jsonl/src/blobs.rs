//! Content-addressed bytes kept as one JSON Lines record per blob.
//!
//! The file is the store: a blob is appended once and synced, and a read opens
//! the file instead of keeping every byte resident. Its records are replayed
//! at open only to know what exists, not to hold what it holds - a media blob
//! is as large as the media, and a store of many of them must not cost their
//! whole sum in memory.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use norte::{BlobId, BlobStore, Error, Result};
use serde::{Deserialize, Serialize};

/// One stored blob.
#[derive(Deserialize, Serialize)]
struct Record {
    id: BlobId,
    bytes: Vec<u8>,
}

/// A blob store backed by one JSON Lines file.
#[derive(Debug)]
pub struct JsonlBlobStore {
    path: PathBuf,
    /// What the file holds. The bytes stay on disk.
    known: Mutex<HashSet<BlobId>>,
}

impl JsonlBlobStore {
    /// Opens the store at `path`, replaying what is already there.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or holds a line this
    /// build cannot parse.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let mut known = HashSet::new();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                for line in text.lines().filter(|line| !line.trim().is_empty()) {
                    let record: Record = serde_json::from_str(line).map_err(|error| {
                        Error::Other(format!("jsonl blobs is corrupt: {error}"))
                    })?;
                    known.insert(record.id);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Other(format!("jsonl blobs: {error}"))),
        }
        Ok(Self {
            path,
            known: Mutex::new(known),
        })
    }

    /// Appends one record and syncs it before the id is published.
    fn append(&self, record: &Record) -> Result<()> {
        use std::io::Write as _;

        let line = serde_json::to_string(record)
            .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?;
        writeln!(file, "{line}").map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?;
        file.sync_data()
            .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))
    }

    /// Finds one blob's bytes by replaying the file up to its record.
    ///
    /// The last record for an id wins, exactly as at open.
    fn read(&self, id: BlobId) -> Result<Vec<u8>> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::BlobNotFound(id));
            }
            Err(error) => return Err(Error::Other(format!("jsonl blobs: {error}"))),
        };
        let mut found = None;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let record: Record = serde_json::from_str(line)
                .map_err(|error| Error::Other(format!("jsonl blobs is corrupt: {error}")))?;
            if record.id == id {
                found = Some(record.bytes);
            }
        }
        found.ok_or(Error::BlobNotFound(id))
    }
}

#[async_trait]
impl BlobStore for JsonlBlobStore {
    async fn put(&self, bytes: &[u8]) -> Result<BlobId> {
        let id = BlobId::of(bytes);
        // Content-addressed: a second put of the same bytes has nothing to
        // write. The lock is released before the write is awaited, because a
        // guard held across an await is neither `Send` nor allowed.
        let already = self
            .known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&id);
        if already {
            return Ok(id);
        }
        let record = Record {
            id,
            bytes: bytes.to_vec(),
        };
        let path = self.path.clone();
        norte_code_core::offload::offload(move || {
            JsonlBlobStore {
                path,
                known: Mutex::new(HashSet::new()),
            }
            .append(&record)
        })
        .await
        .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))??;
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id);
        Ok(id)
    }

    async fn get(&self, id: BlobId) -> Result<Vec<u8>> {
        let path = self.path.clone();
        norte_code_core::offload::offload(move || {
            JsonlBlobStore {
                path,
                known: Mutex::new(HashSet::new()),
            }
            .read(id)
        })
        .await
        .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?
    }

    async fn contains(&self, id: BlobId) -> Result<bool> {
        Ok(self
            .known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&id))
    }
}

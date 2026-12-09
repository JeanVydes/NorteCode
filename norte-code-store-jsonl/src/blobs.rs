//! Content-addressed bytes kept as one JSON Lines record per blob.
//!
//! The file is the store: a blob is appended once and synced, and a read opens
//! the file instead of keeping every byte resident. Its records are replayed
//! at open only to know what exists, not to hold what it holds - a media blob
//! is as large as the media, and a store of many of them must not cost their
//! whole sum in memory.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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
#[derive(Clone, Debug)]
pub struct JsonlBlobStore {
    path: PathBuf,
    /// What the file holds. The bytes stay on disk.
    known: Arc<Mutex<HashSet<BlobId>>>,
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
        scan(&path, |record| {
            known.insert(record.id);
            Ok(())
        })?;
        Ok(Self {
            path,
            known: Arc::new(Mutex::new(known)),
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
        let mut found = None;
        scan(&self.path, |record| {
            if record.id == id {
                if BlobId::of(&record.bytes) != id {
                    return Err(Error::Other(format!(
                        "jsonl blob {id} failed its content hash"
                    )));
                }
                found = Some(record.bytes);
            }
            Ok(())
        })?;
        found.ok_or(Error::BlobNotFound(id))
    }
}

/// Streams records so opening or reading one blob never buffers the whole file.
fn scan(path: &std::path::Path, mut visit: impl FnMut(Record) -> Result<()>) -> Result<()> {
    use std::io::{BufRead, BufReader};
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::Other(format!("jsonl blobs: {error}"))),
    };
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?;
        if !line.trim().is_empty() {
            let record = serde_json::from_str(&line)
                .map_err(|error| Error::Other(format!("jsonl blobs is corrupt: {error}")))?;
            visit(record)?;
        }
    }
    Ok(())
}

#[async_trait]
impl BlobStore for JsonlBlobStore {
    async fn put(&self, bytes: &[u8]) -> Result<BlobId> {
        let record = Record {
            id: BlobId::of(bytes),
            bytes: bytes.to_vec(),
        };
        let store = self.clone();
        norte_code_core::offload::offload(move || {
            let mut known = store
                .known
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !known.contains(&record.id) {
                store.append(&record)?;
                known.insert(record.id);
            }
            Ok(record.id)
        })
        .await
        .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?
    }

    async fn get(&self, id: BlobId) -> Result<Vec<u8>> {
        let store = self.clone();
        norte_code_core::offload::offload(move || {
            let known = store
                .known
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !known.contains(&id) {
                return Err(Error::BlobNotFound(id));
            }
            store.read(id)
        })
        .await
        .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))?
    }

    async fn contains(&self, id: BlobId) -> Result<bool> {
        let known = Arc::clone(&self.known);
        norte_code_core::offload::offload(move || {
            known
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(&id)
        })
        .await
        .map_err(|error| Error::Other(format!("jsonl blobs: {error}")))
    }
}

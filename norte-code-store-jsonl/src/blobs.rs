//! Content-addressed bytes kept as one JSON Lines record per blob.

use std::collections::HashMap;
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
    blobs: Mutex<HashMap<BlobId, Vec<u8>>>,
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
        let mut blobs = HashMap::new();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                for line in text.lines().filter(|line| !line.trim().is_empty()) {
                    let record: Record = serde_json::from_str(line).map_err(|error| {
                        Error::Other(format!("jsonl blobs is corrupt: {error}"))
                    })?;
                    blobs.insert(record.id, record.bytes);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Other(format!("jsonl blobs: {error}"))),
        }
        Ok(Self {
            path,
            blobs: Mutex::new(blobs),
        })
    }
}

#[async_trait]
impl BlobStore for JsonlBlobStore {
    async fn put(&self, bytes: &[u8]) -> Result<BlobId> {
        use std::io::Write as _;

        let id = BlobId::of(bytes);
        let mut blobs = self
            .blobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Content-addressed: a second put of the same bytes has nothing to
        // write.
        if blobs.contains_key(&id) {
            return Ok(id);
        }
        let line = serde_json::to_string(&Record {
            id,
            bytes: bytes.to_vec(),
        })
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
        blobs.insert(id, bytes.to_vec());
        Ok(id)
    }

    async fn get(&self, id: BlobId) -> Result<Vec<u8>> {
        self.blobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
            .cloned()
            .ok_or(Error::BlobNotFound(id))
    }

    async fn contains(&self, id: BlobId) -> Result<bool> {
        Ok(self
            .blobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&id))
    }
}

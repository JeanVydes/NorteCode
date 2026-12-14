//! Upload metadata kept as one JSON Lines record per upload.
//!
//! Every write is a read-modify-write under one lock: the file is the durable
//! truth and the maps are its decoded copy, so a change is persisted first and
//! published second, and a reader never sees a value the file does not hold.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
mod codec;
mod owners;
use codec::{append_line, apply, decode, write_atomic};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use norte_code_core::uploads::{ArtifactRef, UploadError, UploadIndex, UploadRecord};

/// Takes the index's lock.
///
/// A poisoned lock is still usable: the maps are the state and a panic in one
/// writer left them consistent, so the guard is taken through the poison.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Everything the file holds, decoded.
#[derive(Clone, Debug, Default)]
struct Index {
    uploads: HashMap<String, UploadRecord>,
    owners: HashMap<String, String>,
    globals: HashMap<String, HashSet<String>>,
}

/// An upload index backed by one JSON Lines file.
///
/// A record is appended when it is written and the file is replayed on open,
/// so the last line for an id is the one that counts.
#[derive(Clone)]
pub struct JsonlUploadIndex {
    path: PathBuf,
    blobs: Arc<dyn norte::BlobStore>,
    /// The decoded file and the lock every write holds across its own
    /// persist-then-publish step.
    index: Arc<Mutex<Index>>,
}

/// One line of the file.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Record {
    /// An upload's metadata.
    Upload(UploadRecord),
    /// The principal bound to a session.
    Owner { session: String, owner: String },
    /// Uploads retained after a message referenced them, as one durable batch.
    Referenced { ids: Vec<String> },
    /// A public artifact's blob and owner.
    Global { blob_id: String, owner: String },
    /// Adds an owner without replacing other grants on these same bytes.
    Grant { blob_id: String, owner: String },
}

impl JsonlUploadIndex {
    /// Opens the index at `path`, replaying it.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the file cannot be read or holds a line
    /// this build cannot parse.
    pub fn open(
        path: impl Into<PathBuf>,
        blobs: Arc<dyn norte::BlobStore>,
    ) -> Result<Self, UploadError> {
        let path = path.into();
        let index = match std::fs::read_to_string(&path) {
            Ok(text) => decode(&text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Index::default(),
            Err(error) => return Err(UploadError::Index(format!("jsonl uploads: {error}"))),
        };
        Ok(Self {
            path,
            blobs,
            index: Arc::new(Mutex::new(index)),
        })
    }

    /// Runs each persist-and-publish operation under one blocking-pool guard.
    async fn locked<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self, &mut Index) -> Result<T, UploadError> + Send + 'static,
    ) -> Result<T, UploadError> {
        let store = self.clone();
        norte_code_core::offload::offload(move || work(&store, &mut lock(&store.index)))
            .await
            .map_err(|error| UploadError::Index(error.to_string()))?
    }

    /// Appends one record to the file.
    fn append(&self, record: &Record) -> Result<(), UploadError> {
        let line = serde_json::to_string(record)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        }
        append_line(&self.path, &line)
    }

    /// Persists `record`, then applies it to the decoded copy.
    ///
    /// The caller holds the lock, so no other writer can append between this
    /// line and the map it changes: the file's order and the map's content are
    /// the same order.
    fn commit(&self, index: &mut Index, record: Record) -> Result<(), UploadError> {
        self.append(&record)?;
        apply(index, record)
    }
}

#[async_trait]
impl UploadIndex for JsonlUploadIndex {
    async fn insert(&self, record: UploadRecord) -> Result<(), UploadError> {
        self.locked(move |store, index| store.commit(index, Record::Upload(record)))
            .await
    }

    async fn claim_session(&self, session: &str, owner: &str) -> Result<(), UploadError> {
        let (session, owner) = (session.to_owned(), owner.to_owned());
        self.locked(move |store, index| {
            if index.owners.get(&session).is_some_and(|old| old != &owner) {
                return Err(UploadError::ClaimRejected);
            }
            owners::claim(&store.path, &session, &owner)
        })
        .await
    }

    async fn session_owner(&self, session: &str) -> Result<Option<String>, UploadError> {
        let session = session.to_owned();
        self.locked(move |store, index| {
            owners::lookup(&store.path, &session, index.owners.get(&session))
        })
        .await
    }

    async fn session_owners(&self) -> Result<HashMap<String, String>, UploadError> {
        self.locked(|store, index| owners::list(&store.path, index.owners.clone()))
            .await
    }

    async fn store_global(
        &self,
        mime: &str,
        bytes: &[u8],
        owner: &str,
    ) -> Result<Option<ArtifactRef>, UploadError> {
        let artifact = ArtifactRef {
            id: self
                .blobs
                .put(bytes)
                .await
                .map_err(|error| UploadError::Index(error.to_string()))?
                .to_string(),
            mime_type: mime.to_owned(),
            bytes: bytes.len() as u64,
        };
        let record = Record::Grant {
            blob_id: artifact.id.clone(),
            owner: owner.to_owned(),
        };
        self.locked(move |store, index| store.commit(index, record))
            .await?;
        Ok(Some(artifact))
    }

    async fn owns_global(&self, id: &str, owner: &str) -> Result<bool, UploadError> {
        let (id, owner) = (id.to_owned(), owner.to_owned());
        self.locked(move |_, index| {
            Ok(index
                .globals
                .get(&id)
                .is_some_and(|owners| owners.contains(&owner)))
        })
        .await
    }

    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, UploadError> {
        let (session, owner) = (session.to_owned(), owner.map(str::to_owned));
        self.locked(move |_, index| {
            Ok(index
                .uploads
                .values()
                .filter(|record| record.visible(&session, owner.as_deref()))
                .cloned()
                .collect())
        })
        .await
    }

    async fn delete_session(&self, session: &str) -> Result<Vec<String>, UploadError> {
        let session = session.to_owned();
        self.locked(move |store, index| {
            let mut next = index.clone();
            let mut removed = Vec::new();
            next.uploads.retain(|_, record| {
                if record.session_id != session {
                    return true;
                }
                removed.push(record.blob_id.clone());
                false
            });
            next.owners.remove(&session);
            write_atomic(&store.path, &next)?;
            owners::remove(&store.path, &session)?;
            *index = next;
            Ok(removed)
        })
        .await
    }

    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, UploadError> {
        let id = id.to_owned();
        self.locked(move |_, index| Ok(index.uploads.get(&id).cloned()))
            .await
    }

    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), UploadError> {
        if ids.is_empty() {
            return Ok(());
        }
        let (session, owner, ids) = (
            session_id.to_owned(),
            owner.map(str::to_owned),
            ids.to_vec(),
        );
        self.locked(move |store, index| {
            for id in &ids {
                if index
                    .uploads
                    .get(id)
                    .is_none_or(|record| !record.visible(&session, owner.as_deref()))
                {
                    return Err(UploadError::NotFound(id.clone()));
                }
            }
            store.commit(index, Record::Referenced { ids })
        })
        .await
    }

    async fn clear(&self) -> Result<(), UploadError> {
        self.locked(|store, index| {
            match std::fs::remove_file(&store.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(UploadError::Index(format!("jsonl uploads: {error}"))),
            }
            owners::clear(&store.path)?;
            *index = Index::default();
            Ok(())
        })
        .await
    }
}

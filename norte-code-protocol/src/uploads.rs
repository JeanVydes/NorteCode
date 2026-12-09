//! Upload indexing: what is kept about an uploaded file.
//!
//! An upload is two things: bytes in a [`norte::BlobStore`] and a row of
//! metadata that points at them. This module owns the metadata port and its
//! in-memory implementation; a durable index is an adapter beside its backend.

use std::collections::HashMap;

use async_trait::async_trait;
use norte_code_wire::{ArtifactId, ArtifactOrigin, SessionArtifact};
use thiserror::Error;
use tokio::sync::Mutex;

use crate::time::now_millis;

/// A failure while storing or reading upload metadata.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum UploadError {
    /// The backing index could not be read or written.
    #[error("upload index failed: {0}")]
    Index(String),
    /// The requested upload does not exist, or is not visible to the caller.
    #[error("upload not found: {0}")]
    NotFound(String),
    /// A stored row holds a value this build cannot read.
    #[error("stored upload {id} is corrupt: {reason}")]
    Corrupt {
        /// The upload id the row belongs to.
        id: String,
        /// What could not be read.
        reason: String,
    },
}

/// Metadata for a session-scoped upload.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct UploadRecord {
    /// Opaque upload identifier returned to the client.
    pub id: String,
    /// Owning session.
    pub session_id: String,
    /// Owning authenticated principal, when authentication is enabled.
    pub owner: Option<String>,
    /// Content-addressed blob identifier in the Norte store.
    pub blob_id: String,
    /// Validated MIME type.
    pub mime_type: String,
    /// Number of uploaded bytes.
    pub bytes: u64,
    /// SHA-256 digest in lowercase hexadecimal.
    pub sha256: String,
    /// Expiration time in Unix milliseconds; referenced uploads do not expire.
    pub expires_at: i64,
    /// Whether a turn has referenced this upload.
    pub referenced: bool,
    /// Producer information for the session inventory.
    pub details: Option<ArtifactDetails>,
}

/// Descriptive information kept with an indexed artifact.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ArtifactDetails {
    /// Where this reference came from.
    pub origin: ArtifactOrigin,
    /// The producer-supplied name.
    pub name: Option<String>,
    /// When the host accepted the bytes.
    pub created_at: i64,
}

impl UploadRecord {
    /// The inventory entry this record describes.
    #[must_use]
    pub fn summary(&self) -> SessionArtifact {
        SessionArtifact {
            id: ArtifactId::new(self.id.clone()),
            origin: self.details.as_ref().map_or_else(
                || {
                    if self.id.starts_with("out_") {
                        ArtifactOrigin::AssistantOutput {
                            turn: None,
                            part_index: None,
                        }
                    } else {
                        ArtifactOrigin::UserUpload
                    }
                },
                |details| details.origin.clone(),
            ),
            name: self
                .details
                .as_ref()
                .and_then(|details| details.name.clone()),
            created_at: self.details.as_ref().map(|details| details.created_at),
            blob_id: self.blob_id.clone(),
            mime_type: self.mime_type.clone(),
            bytes: self.bytes,
        }
    }

    /// Whether `session` and `owner` may see this upload: it belongs to them
    /// and it has not expired unless a turn referenced it.
    #[must_use]
    pub fn visible(&self, session: &str, owner: Option<&str>) -> bool {
        self.session_id == session
            && self.owner.as_deref() == owner
            && (self.referenced || self.expires_at > now_millis())
    }
}

/// Durable or in-memory index for session-scoped upload metadata.
#[async_trait]
pub trait UploadIndex: Send + Sync {
    /// Inserts a new upload record.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the index rejects the write.
    async fn insert(&self, record: UploadRecord) -> Result<(), UploadError>;

    /// Persists the principal bound to a session.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the ownership cannot be stored.
    async fn claim_session(&self, session: &str, owner: &str) -> Result<(), UploadError> {
        let _ = (session, owner);
        Ok(())
    }

    /// The principals already bound to sessions, for a restart.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the ownership index cannot be read.
    async fn session_owners(&self) -> Result<HashMap<String, String>, UploadError> {
        Ok(HashMap::new())
    }

    /// Stores a public artifact's bytes with its authenticated owner.
    ///
    /// `None` means this index keeps no global artifacts and the caller falls
    /// back to the artifact store.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the artifact cannot be stored.
    async fn store_global(
        &self,
        mime: &str,
        bytes: &[u8],
        owner: &str,
    ) -> Result<Option<ArtifactRef>, UploadError> {
        let _ = (mime, bytes, owner);
        Ok(None)
    }

    /// Checks a durable ownership claim for a public artifact.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the claim cannot be read.
    async fn owns_global(&self, id: &str, owner: &str) -> Result<bool, UploadError> {
        let _ = (id, owner);
        Ok(false)
    }

    /// Reads the accessible entries for a session.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the index cannot be read.
    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, UploadError>;

    /// Removes a session's entries and returns the blobs only they held.
    ///
    /// A backend that shares a transaction with the session graph may return
    /// an empty list, because that transaction already collected them.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the entries cannot be removed.
    async fn delete_session(&self, session: &str) -> Result<Vec<String>, UploadError>;

    /// Looks up an upload by its opaque identifier.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the index cannot be read.
    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, UploadError>;

    /// Keeps uploads referenced by an accepted turn for the session lifetime.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError::NotFound`] when one id is not a live upload of
    /// that session and owner.
    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), UploadError>;

    /// Removes every persisted upload receipt.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the entries cannot be removed.
    async fn clear(&self) -> Result<(), UploadError>;
}

/// An opaque reference to stored artifact bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactRef {
    /// Content-addressed identifier, the blob id as text.
    pub id: String,
    /// MIME type supplied by the client.
    pub mime_type: String,
    /// Number of stored bytes.
    pub bytes: u64,
}

/// In-memory upload index, useful for embedded hosts and tests.
#[derive(Default)]
pub struct MemoryUploadIndex {
    uploads: Mutex<HashMap<String, UploadRecord>>,
}

#[async_trait]
impl UploadIndex for MemoryUploadIndex {
    async fn insert(&self, record: UploadRecord) -> Result<(), UploadError> {
        self.uploads.lock().await.insert(record.id.clone(), record);
        Ok(())
    }

    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, UploadError> {
        Ok(self
            .uploads
            .lock()
            .await
            .values()
            .filter(|record| record.visible(session, owner))
            .cloned()
            .collect())
    }

    async fn delete_session(&self, session: &str) -> Result<Vec<String>, UploadError> {
        let mut uploads = self.uploads.lock().await;
        let removed: Vec<String> = uploads
            .values()
            .filter(|record| record.session_id == session)
            .map(|record| record.blob_id.clone())
            .collect();
        uploads.retain(|_, record| record.session_id != session);
        Ok(removed)
    }

    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, UploadError> {
        Ok(self.uploads.lock().await.get(id).cloned())
    }

    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), UploadError> {
        let mut uploads = self.uploads.lock().await;
        for id in ids {
            let record = uploads
                .get_mut(id)
                .filter(|record| {
                    record.session_id == session_id && record.owner.as_deref() == owner
                })
                .ok_or_else(|| UploadError::NotFound(id.clone()))?;
            record.referenced = true;
        }
        Ok(())
    }

    async fn clear(&self) -> Result<(), UploadError> {
        self.uploads.lock().await.clear();
        Ok(())
    }
}
